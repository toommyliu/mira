mod assets;
mod catalog;
mod commands;
mod devices;
mod server;
mod setups;
mod tabs;
mod tailscale;

use std::{
    fs::{File, OpenOptions},
    future::Future,
    io,
    net::{Ipv4Addr, TcpListener},
    os::fd::AsRawFd as _,
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};

use gpui::{App, AppContext as _, AsyncApp, BorrowAppContext as _, Global, SharedString, Task};
use hyper::body::Bytes;
use tokio::sync::{oneshot, watch};

use devices::Devices;
pub(crate) use devices::now;
pub(crate) use devices::{Device, DeviceId, Role};
use tailscale::Problem;

use crate::ruffle_view::{LogCursor, LogPage};

pub(crate) const PORT: u16 = 47613;
pub(crate) const LOOPBACK: &str = "http://127.0.0.1:47613";
const API: u32 = 1;
const RETRY: Duration = Duration::from_secs(15);

enum Request {
    Paired,
    Attach(oneshot::Sender<()>),
    Detach,
    Follow {
        tab: u64,
        reply: oneshot::Sender<Option<watch::Receiver<()>>>,
    },
    Unfollow {
        tab: u64,
    },
    Read {
        tab: u64,
        after: Option<LogCursor>,
        reply: oneshot::Sender<Option<LogPage>>,
    },
    Command {
        command: commands::Command,
        reply: oneshot::Sender<Result<(), commands::Refusal>>,
    },
    Scripts(oneshot::Sender<Arc<catalog::Listing>>),
    Setup {
        command: setups::Command,
        reply: setups::Reply,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Status {
    Loading,
    Off,
    On,
    Failed(SharedString),
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Reach {
    Off,
    Checking,
    Connected(SharedString),
    Failed { problem: SharedString, https: bool },
}

enum Owner {
    Loading,
    Ready { devices: Arc<Devices>, _lock: File },
    Elsewhere,
    Broken(SharedString),
}

struct Running {
    serve: watch::Sender<Option<server::Serve>>,
    reach: Reach,
    route: Option<tailscale::Route>,
    connecting: Option<(watch::Sender<()>, Task<()>)>,
    catalog: catalog::Catalog,
    _server: server::Handle,
    _requests: Task<()>,
}

pub(crate) struct Remote {
    owner: Owner,
    instance: Arc<str>,
    scripts: PathBuf,
    accounts: PathBuf,
    running: Option<Running>,
    failure: Option<SharedString>,
    saves: u64,
    unsaved: Option<SharedString>,
}

impl Global for Remote {}

pub(crate) fn init(data: PathBuf, scripts: PathBuf, accounts: PathBuf, cx: &mut App) {
    let mut random = [0; 4];
    getrandom::getrandom(&mut random).expect("the system random source works");
    cx.set_global(Remote {
        owner: Owner::Loading,
        instance: hex::encode(random).into(),
        scripts,
        accounts,
        running: None,
        failure: None,
        saves: 0,
        unsaved: None,
    });
    let opened = cx.background_spawn(async move { open(&data) });
    cx.spawn(async move |cx| {
        let owner = match opened.await {
            Ok(Some((devices, lock))) => Owner::Ready {
                devices: Arc::new(devices),
                _lock: lock,
            },
            Ok(None) => Owner::Elsewhere,
            Err(error) => {
                tracing::error!(%error, "couldn't open the remote access devices");
                Owner::Broken(format!("Couldn’t read paired devices: {error}").into())
            }
        };
        cx.update(|cx| {
            cx.global_mut::<Remote>().owner = owner;
            sync(cx);
        });
    })
    .detach();
}

fn open(data: &std::path::Path) -> io::Result<Option<(Devices, File)>> {
    let lock = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(data.join("remote.lock"))?;
    if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        let error = io::Error::last_os_error();
        return match error.raw_os_error() {
            Some(libc::EWOULDBLOCK) => Ok(None),
            _ => Err(error),
        };
    }
    let devices = Devices::load(data.join("remote-devices.json"), now())?;
    Ok(Some((devices, lock)))
}

pub(crate) fn sync(cx: &mut App) {
    let wanted = crate::settings::remote_access(cx);
    let remote = cx.global_mut::<Remote>();
    match (wanted, remote.running.is_some()) {
        (true, false) => start(cx),
        (false, true) => {
            remote.running = None;
            remote.failure = None;
            if let Owner::Ready { devices, .. } = &remote.owner {
                devices.cancel_grant();
            }
            cx.remove_global::<tabs::Watching>();
        }
        (false, false) => remote.failure = None,
        (true, true) => {}
    }
    let serving = reach(cx).map(|reach| reach != Reach::Off);
    match (crate::settings::tailscale(cx), serving) {
        (true, Some(false)) => keep_serving(tailscale::Cli::find, cx),
        (false, Some(true)) => {
            if let Some(running) = cx.global_mut::<Remote>().running.as_mut() {
                running.connecting = None;
            }
            stop_serving(Reach::Off, cx);
        }
        _ => {}
    }
    changed(cx);
}

fn changed(cx: &mut App) {
    cx.update_global::<Remote, _>(|_, _| {});
}

fn start(cx: &mut App) {
    let remote = cx.global_mut::<Remote>();
    let Owner::Ready { devices, .. } = &remote.owner else {
        return;
    };
    let devices = devices.clone();
    let listener = match TcpListener::bind((Ipv4Addr::LOCALHOST, PORT))
        .and_then(|listener| listener.set_nonblocking(true).map(|()| listener))
    {
        Ok(listener) => listener,
        Err(error) => {
            tracing::warn!(%error, port = PORT, "couldn't listen for remote access");
            remote.failure = Some(match error.kind() {
                io::ErrorKind::AddrInUse => format!("Another app is using port {PORT}.").into(),
                _ => format!("Couldn’t listen on port {PORT}: {error}").into(),
            });
            return;
        }
    };
    let (requests, received) = async_channel::unbounded();
    let snapshots = watch::Sender::new(Bytes::new());
    let serve = watch::Sender::new(None);
    let server = match server::spawn(
        listener,
        server::Shared {
            devices,
            requests,
            snapshots: snapshots.subscribe(),
            serve: serve.subscribe(),
            instance: remote.instance.clone(),
        },
    ) {
        Ok(server) => server,
        Err(error) => {
            tracing::error!(%error, "couldn't start the remote access server");
            remote.failure = Some(format!("Couldn’t start: {error}").into());
            return;
        }
    };
    let task = cx.spawn(async move |cx| {
        while let Ok(request) = received.recv().await {
            cx.update(|cx| tabs::handle(request, cx));
        }
    });
    cx.set_global(tabs::Watching::new(snapshots));
    let remote = cx.global_mut::<Remote>();
    remote.failure = None;
    remote.running = Some(Running {
        serve,
        reach: Reach::Off,
        route: None,
        connecting: None,
        catalog: catalog::Catalog::default(),
        _server: server,
        _requests: task,
    });
    tracing::info!(port = PORT, "remote access is listening");
}

pub(crate) fn reach(cx: &App) -> Option<Reach> {
    Some(cx.try_global::<Remote>()?.running.as_ref()?.reach.clone())
}

fn keep_serving(find: impl Fn() -> Option<tailscale::Cli> + Clone + Send + 'static, cx: &mut App) {
    let remote = cx.global_mut::<Remote>();
    let instance = remote.instance.clone();
    let Some(running) = remote.running.as_mut() else {
        return;
    };
    running.reach = Reach::Checking;
    let (stop, stopped) = watch::channel(());
    let task = cx.spawn(async move |cx| {
        loop {
            let problem = connect(find.clone(), instance.clone(), stopped.clone(), cx).await;
            cx.update(|cx| fail(problem, cx));
            cx.background_executor().timer(RETRY).await;
        }
    });
    if let Some(running) = cx.global_mut::<Remote>().running.as_mut() {
        running.connecting = Some((stop, task));
    }
}

async fn connect(
    find: impl FnOnce() -> Option<tailscale::Cli> + Send + 'static,
    instance: Arc<str>,
    mut stopped: watch::Receiver<()>,
    cx: &mut AsyncApp,
) -> Problem {
    let found = cx
        .background_spawn(async move {
            let cli = find().ok_or(Problem::Missing)?;
            let name = block_on(async {
                tokio::select! {
                    biased;
                    _ = stopped.changed() => Err(Problem::Stopped(String::new())),
                    name = cli.check(LOOPBACK) => name,
                }
            })??;
            Ok::<_, Problem>((cli, name))
        })
        .await;
    let (cli, name) = match found {
        Ok(found) => found,
        Err(problem) => return problem,
    };
    let host = format!("{name}:{}", tailscale::PORT);
    let origin = format!("https://{host}");
    let exited = match cli.serve(LOOPBACK) {
        Ok((route, exited)) => {
            cx.update(|cx| {
                if let Some(running) = cx.global_mut::<Remote>().running.as_mut() {
                    running.route = Some(route);
                    running.serve.send_replace(Some(server::Serve {
                        host,
                        origin: origin.clone(),
                        verified: false,
                    }));
                }
            });
            exited
        }
        Err(error) => {
            return Problem::Failed(format!("Couldn’t start Tailscale Serve: {error}"));
        }
    };
    let verified = {
        let exited = exited.clone();
        cx.background_spawn(async move {
            block_on(async {
                tokio::select! {
                    verified = cli.verify(&name, LOOPBACK, &instance) => verified,
                    said = exited.recv() => Err(Problem::Stopped(said.unwrap_or_default())),
                }
            })?
        })
        .await
    };
    if let Err(problem) = verified {
        return problem;
    }
    cx.update(|cx| {
        let remote = cx.global_mut::<Remote>();
        let Some(running) = remote.running.as_mut() else {
            return;
        };
        running.serve.send_modify(|serve| {
            if let Some(serve) = serve {
                serve.verified = true;
            }
        });
        running.reach = Reach::Connected(origin.clone().into());
        tracing::info!(%origin, "remote access is reachable through Tailscale");
        if let Some(devices) = devices(cx)
            && devices.revoke_origins_except(&[LOOPBACK, &origin])
        {
            save(devices, cx);
        }
    });
    Problem::Stopped(exited.recv().await.unwrap_or_default())
}

fn block_on<T>(future: impl Future<Output = T>) -> Result<T, Problem> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|error| Problem::Failed(format!("Couldn’t check Tailscale: {error}")))?;
    Ok(runtime.block_on(future))
}

fn fail(problem: Problem, cx: &mut App) {
    let failed = Reach::Failed {
        https: problem == Problem::NoHttps,
        problem: problem.message().into(),
    };
    let unchanged = cx
        .global::<Remote>()
        .running
        .as_ref()
        .is_some_and(|running| running.reach == failed && running.route.is_none());
    if unchanged {
        return;
    }
    tracing::warn!(?problem, "remote access isn't reachable through Tailscale");
    stop_serving(failed, cx);
}

fn stop_serving(reach: Reach, cx: &mut App) {
    if let Some(devices) = devices(cx) {
        devices.cancel_grant_except(LOOPBACK);
    }
    if let Some(running) = cx.global_mut::<Remote>().running.as_mut() {
        running.route = None;
        running.serve.send_replace(None);
        running.reach = reach;
    }
}

pub(crate) fn status(cx: &App) -> Status {
    let Some(remote) = cx.try_global::<Remote>() else {
        return Status::Off;
    };
    match (&remote.owner, &remote.failure, &remote.running) {
        (Owner::Loading, _, _) => Status::Loading,
        (Owner::Elsewhere, _, _) => {
            Status::Failed("Another copy of Mira is running with remote access.".into())
        }
        (Owner::Broken(problem), _, _) => Status::Failed(problem.clone()),
        (Owner::Ready { .. }, Some(failure), _) => Status::Failed(failure.clone()),
        (Owner::Ready { .. }, None, Some(_)) => Status::On,
        (Owner::Ready { .. }, None, None) => Status::Off,
    }
}

fn devices(cx: &App) -> Option<Arc<Devices>> {
    match &cx.try_global::<Remote>()?.owner {
        Owner::Ready { devices, .. } => Some(devices.clone()),
        _ => None,
    }
}

pub(crate) fn paired(cx: &App) -> Vec<Device> {
    devices(cx).map_or_else(Vec::new, |devices| devices.list(now()))
}

pub(crate) struct Invite {
    pub(crate) link: SharedString,
    origin: SharedString,
    grant: String,
    expires: Instant,
}

impl Invite {
    pub(crate) fn tailscale(&self) -> bool {
        self.origin != LOOPBACK
    }
}

pub(crate) fn invite(role: Role, cx: &App) -> Option<Invite> {
    let origin: SharedString = match &cx.try_global::<Remote>()?.running.as_ref()?.reach {
        Reach::Connected(origin) => origin.clone(),
        Reach::Off | Reach::Checking | Reach::Failed { .. } => LOOPBACK.into(),
    };
    invite_on(origin, role, cx)
}

pub(crate) fn invite_here(role: Role, cx: &App) -> Option<Invite> {
    cx.try_global::<Remote>()?.running.as_ref()?;
    invite_on(LOOPBACK.into(), role, cx)
}

fn invite_on(origin: SharedString, role: Role, cx: &App) -> Option<Invite> {
    let grant = devices(cx)?.grant(&origin, role, now());
    let lifetime = Duration::from_secs(devices::GRANT_LIFETIME);
    cx.spawn(async move |cx| {
        cx.background_executor().timer(lifetime).await;
        cx.update(changed);
    })
    .detach();
    Some(Invite {
        link: format!("{origin}/pair#{grant}").into(),
        origin,
        grant,
        expires: cx.background_executor().now() + lifetime,
    })
}

pub(crate) fn waiting(invite: &Invite, cx: &App) -> bool {
    let Some(running) = cx
        .try_global::<Remote>()
        .and_then(|remote| remote.running.as_ref())
    else {
        return false;
    };
    let served = invite.origin == LOOPBACK
        || matches!(&running.reach, Reach::Connected(origin) if *origin == invite.origin);
    served
        && cx.background_executor().now() < invite.expires
        && devices(cx).is_some_and(|devices| devices.awaits(&invite.grant))
}

pub(crate) fn unsaved(cx: &App) -> Option<SharedString> {
    cx.try_global::<Remote>()?.unsaved.clone()
}

pub(crate) fn revoke(device: Option<DeviceId>, cx: &mut App) {
    let Some(devices) = devices(cx) else {
        return;
    };
    match &device {
        Some(device) => devices.revoke(device),
        None => devices.revoke_all(),
    }
    save(devices, cx);
}

pub(crate) fn save_devices(cx: &mut App) {
    if let Some(devices) = devices(cx) {
        save(devices, cx);
    }
}

fn save(devices: Arc<Devices>, cx: &mut App) {
    let remote = cx.global_mut::<Remote>();
    remote.saves += 1;
    let save = remote.saves;
    let saved = cx.background_spawn(async move { devices.persist() });
    cx.spawn(async move |cx| {
        let saved = saved.await;
        cx.update(|cx| {
            let remote = cx.global_mut::<Remote>();
            if remote.saves != save {
                return;
            }
            remote.unsaved = saved.err().map(|error| {
                tracing::error!(%error, "couldn't save the paired devices");
                error.to_string().into()
            });
        });
    })
    .detach();
}

#[cfg(test)]
pub(crate) fn fake(
    folder: &std::path::Path,
    paired: &[(&str, &str, u64)],
    reach: Option<Reach>,
    unsaved: Option<&str>,
    cx: &mut App,
) {
    let devices = Arc::new(Devices::load(folder.join("remote-devices.json"), now()).unwrap());
    for (label, origin, days) in paired {
        let used = now() - days * 24 * 60 * 60;
        let grant = devices.grant(origin, Role::View, used);
        devices
            .redeem(&grant, origin, (*label).to_owned(), used)
            .unwrap();
    }
    let running = reach.map(|reach| {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        listener.set_nonblocking(true).unwrap();
        let snapshots = watch::Sender::new(Bytes::new());
        let (requests, _) = async_channel::unbounded();
        cx.set_global(tabs::Watching::new(snapshots.clone()));
        let serve = watch::Sender::new(None);
        Running {
            _server: server::spawn(
                listener,
                server::Shared {
                    devices: devices.clone(),
                    requests,
                    snapshots: snapshots.subscribe(),
                    serve: serve.subscribe(),
                    instance: "test".into(),
                },
            )
            .unwrap(),
            serve,
            reach,
            route: None,
            connecting: None,
            catalog: catalog::Catalog::default(),
            _requests: Task::ready(()),
        }
    });
    let lock = File::create(folder.join("remote.lock")).unwrap();
    cx.set_global(Remote {
        owner: Owner::Ready {
            devices,
            _lock: lock,
        },
        instance: "test".into(),
        scripts: folder.join("scripts"),
        accounts: folder.join("accounts.json"),
        running,
        failure: None,
        saves: 0,
        unsaved: unsaved.map(|problem| problem.to_owned().into()),
    });
}

#[cfg(test)]
pub(crate) fn watch(folder: &std::path::Path, cx: &mut App) {
    fake(folder, &[], Some(Reach::Checking), None, cx);
    let (reply, _) = oneshot::channel();
    tabs::handle(Request::Attach(reply), cx);
}

#[cfg(test)]
pub(crate) fn redeem(link: &str, cx: &App) -> Option<Role> {
    let (origin, grant) = link.split_once("/pair#")?;
    let (device, _) = devices(cx)?
        .redeem(grant, origin, "Test".into(), now())
        .ok()?;
    Some(device.role)
}

#[cfg(test)]
pub(crate) fn published(cx: &App) -> serde_json::Value {
    serde_json::from_slice(&tabs::published(cx)).unwrap()
}

#[cfg(test)]
mod tests {
    use std::{cell::Cell, fs::Permissions, os::unix::fs::PermissionsExt as _, rc::Rc};

    use super::*;

    #[gpui::test]
    fn a_revocation_that_cannot_be_saved_says_so_until_it_is_saved(cx: &mut gpui::TestAppContext) {
        let folder = crate::storyboard::scratch("remote-unsaved-revocation");
        cx.update(|cx| fake(&folder, &[("Safari on Mac", LOOPBACK, 0)], None, None, cx));
        cx.update(|cx| devices(cx).unwrap().persist().unwrap());
        let writable = |on: bool| {
            std::fs::set_permissions(
                &folder,
                Permissions::from_mode(if on { 0o755 } else { 0o555 }),
            )
            .unwrap();
        };
        let saved = || {
            Devices::load(folder.join("remote-devices.json"), now())
                .unwrap()
                .list(now())
                .len()
        };

        writable(false);
        cx.update(|cx| revoke(None, cx));
        cx.run_until_parked();
        writable(true);
        assert!(cx.update(|cx| paired(cx).is_empty()));
        assert!(cx.update(|cx| unsaved(cx)).is_some());
        assert_eq!(saved(), 1);

        cx.update(|cx| tabs::handle(Request::Paired, cx));
        assert!(cx.update(|cx| unsaved(cx)).is_some());

        cx.update(save_devices);
        cx.run_until_parked();
        assert_eq!(cx.update(|cx| unsaved(cx)), None);
        assert_eq!(saved(), 0);
    }

    #[gpui::test]
    fn a_tailscale_link_stops_working_when_its_route_stops(cx: &mut gpui::TestAppContext) {
        let folder = crate::storyboard::scratch("remote-route-stopped");
        let origin = "https://studio.example.ts.net:8443";
        let reach = |reach: Reach, cx: &mut gpui::TestAppContext| {
            cx.update(|cx| cx.global_mut::<Remote>().running.as_mut().unwrap().reach = reach);
        };
        let connected = || Reach::Connected(origin.into());
        cx.update(|cx| fake(&folder, &[], Some(connected()), None, cx));

        let link = cx.update(|cx| invite(Role::View, cx)).unwrap();
        assert!(cx.update(|cx| waiting(&link, cx)));
        cx.update(|cx| fail(Problem::Stopped(String::new()), cx));
        reach(connected(), cx);
        assert!(!cx.update(|cx| waiting(&link, cx)));

        reach(Reach::Checking, cx);
        let local = cx.update(|cx| invite(Role::View, cx)).unwrap();
        cx.update(|cx| fail(Problem::Stopped(String::new()), cx));
        assert!(cx.update(|cx| waiting(&local, cx)));
    }

    #[gpui::test]
    fn a_pairing_link_stops_waiting_when_it_expires_and_not_when_the_link_it_replaced_does(
        cx: &mut gpui::TestAppContext,
    ) {
        let folder = crate::storyboard::scratch("remote-link-expires");
        cx.update(|cx| fake(&folder, &[], Some(Reach::Off), None, cx));
        let minutes = |minutes: u64| Duration::from_secs(minutes * 60);

        cx.update(|cx| invite(Role::View, cx)).unwrap();
        cx.executor().advance_clock(minutes(4));
        let link = cx.update(|cx| invite(Role::View, cx)).unwrap();
        let shown = Rc::new(Cell::new(true));
        let _settings = cx.update(|cx| {
            let shown = shown.clone();
            cx.observe_global::<Remote>(move |cx| shown.set(waiting(&link, cx)))
        });

        cx.executor().advance_clock(minutes(1));
        assert!(shown.get());

        cx.executor().advance_clock(minutes(4));
        assert!(!shown.get());
    }

    #[gpui::test]
    fn mira_asks_tailscale_again_on_its_own_after_a_failure(cx: &mut gpui::TestAppContext) {
        let folder = crate::storyboard::scratch("remote-tailscale-retry");
        cx.update(|cx| fake(&folder, &[], Some(Reach::Off), None, cx));
        let problem = |cx: &mut gpui::TestAppContext| match cx.update(|cx| reach(cx)) {
            Some(Reach::Failed { problem, .. }) => Some(problem.to_string()),
            _ => None,
        };
        let https_off = r#"{"BackendState":"Running","Self":{"DNSName":"studio.example.ts.net."},"CertDomains":null}"#;

        let cli = tailscale::tests::answering("retry", r#"{"BackendState":"Stopped"}"#, "{}");
        cx.update(|cx| keep_serving(move || Some(cli.clone()), cx));
        cx.run_until_parked();
        assert_eq!(problem(cx), Some(Problem::NotRunning.message()));

        tailscale::tests::answering("retry", https_off, "{}");
        cx.executor().advance_clock(RETRY);
        cx.run_until_parked();
        assert_eq!(problem(cx), Some(Problem::NoHttps.message()));
    }
}
