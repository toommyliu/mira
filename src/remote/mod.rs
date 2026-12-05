mod assets;
mod catalog;
mod commands;
mod devices;
mod server;
mod setups;
pub(crate) mod socket;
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
        reply: oneshot::Sender<Result<Option<u64>, commands::Refusal>>,
    },
    Run {
        tab: u64,
        run: u64,
        after: Option<LogCursor>,
        reply: oneshot::Sender<Option<tabs::RunPage>>,
    },
    Scripts(oneshot::Sender<Arc<catalog::Listing>>),
    LocalScripts(oneshot::Sender<Bytes>),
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

struct Server {
    handle: server::Handle,
    serve: watch::Sender<Option<server::Serve>>,
    catalog: catalog::Catalog,
    web: Option<Web>,
    cli: Option<Cli>,
    _requests: Task<()>,
}

struct Web {
    reach: Reach,
    route: Option<tailscale::Route>,
    connecting: Option<Task<()>>,
    _acceptor: server::Acceptor,
}

struct Cli {
    _acceptor: server::Acceptor,
    _socket: socket::Bound,
}

pub(crate) struct Remote {
    owner: Owner,
    instance: Arc<str>,
    scripts: PathBuf,
    accounts: PathBuf,
    server: Option<Server>,
    failure: Option<SharedString>,
    cli_failure: Option<SharedString>,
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
        server: None,
        failure: None,
        cli_failure: None,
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
    let web = crate::settings::remote_access(cx);
    let cli = crate::settings::command_line(cx);
    let remote = cx.global_mut::<Remote>();
    if !web {
        remote.failure = None;
        if let Some(server) = &mut remote.server
            && server.web.take().is_some()
        {
            server.serve.send_replace(None);
            if let Owner::Ready { devices, .. } = &remote.owner {
                devices.cancel_grant();
            }
        }
    }
    if !cli {
        remote.cli_failure = None;
        if let Some(server) = &mut remote.server {
            server.cli = None;
        }
    }
    if web && !serving(cx, |server| server.web.is_some()) {
        start_web(cx);
    }
    if cli && !serving(cx, |server| server.cli.is_some()) {
        start_cli(cx);
    }
    if serving(cx, |server| server.web.is_none() && server.cli.is_none()) {
        cx.global_mut::<Remote>().server = None;
        cx.remove_global::<tabs::Watching>();
    }
    changed(cx);
}

fn serving(cx: &App, f: impl FnOnce(&Server) -> bool) -> bool {
    cx.global::<Remote>().server.as_ref().is_some_and(f)
}

fn changed(cx: &mut App) {
    cx.update_global::<Remote, _>(|_, _| {});
}

fn start_server(cx: &mut App) -> Result<(), SharedString> {
    let remote = cx.global_mut::<Remote>();
    if remote.server.is_some() {
        return Ok(());
    }
    let Owner::Ready { devices, .. } = &remote.owner else {
        return Err("Remote access isn’t ready.".into());
    };
    let (requests, received) = async_channel::unbounded();
    let snapshots = watch::Sender::new(Bytes::new());
    let serve = watch::Sender::new(None);
    let handle = server::spawn(server::Shared {
        devices: devices.clone(),
        requests,
        snapshots: snapshots.subscribe(),
        serve: serve.subscribe(),
        instance: remote.instance.clone(),
    })
    .map_err(|error| {
        tracing::error!(%error, "couldn't start the remote access server");
        SharedString::from(format!("Couldn’t start: {error}"))
    })?;
    let task = cx.spawn(async move |cx| {
        while let Ok(request) = received.recv().await {
            cx.update(|cx| tabs::handle(request, cx));
        }
    });
    cx.set_global(tabs::Watching::new(snapshots));
    cx.global_mut::<Remote>().server = Some(Server {
        handle,
        serve,
        catalog: catalog::Catalog::default(),
        web: None,
        cli: None,
        _requests: task,
    });
    Ok(())
}

fn start_web(cx: &mut App) {
    if !matches!(cx.global::<Remote>().owner, Owner::Ready { .. }) {
        return;
    }
    let listener = match TcpListener::bind((Ipv4Addr::LOCALHOST, PORT))
        .and_then(|listener| listener.set_nonblocking(true).map(|()| listener))
    {
        Ok(listener) => listener,
        Err(error) => {
            tracing::warn!(%error, port = PORT, "couldn't listen for remote access");
            cx.global_mut::<Remote>().failure = Some(match error.kind() {
                io::ErrorKind::AddrInUse => format!("Another app is using port {PORT}.").into(),
                _ => format!("Couldn’t listen on port {PORT}: {error}").into(),
            });
            return;
        }
    };
    let started = start_server(cx);
    let remote = cx.global_mut::<Remote>();
    remote.failure = started.err();
    let Some(server) = remote.server.as_mut() else {
        return;
    };
    server.web = Some(Web {
        reach: Reach::Checking,
        route: None,
        connecting: None,
        _acceptor: server.handle.listen(server::Listener::Web(listener)),
    });
    tracing::info!(port = PORT, "remote access is listening");
    check_tailscale(cx);
}

fn start_cli(cx: &mut App) {
    if !matches!(cx.global::<Remote>().owner, Owner::Ready { .. }) {
        return;
    }
    let (listener, bound) = match socket::path().and_then(|path| socket::bind(&path)) {
        Ok(bound) => bound,
        Err(error) => {
            tracing::warn!(%error, "couldn't open the command line socket");
            cx.global_mut::<Remote>().cli_failure = Some(error.to_string().into());
            return;
        }
    };
    let started = start_server(cx);
    let remote = cx.global_mut::<Remote>();
    remote.cli_failure = started.err();
    let Some(server) = remote.server.as_mut() else {
        return;
    };
    server.cli = Some(Cli {
        _acceptor: server.handle.listen(server::Listener::Local(listener)),
        _socket: bound,
    });
    tracing::info!("the command line is listening");
}

pub(crate) fn command_line_open(cx: &App) -> bool {
    cx.try_global::<Remote>()
        .and_then(|remote| remote.server.as_ref())
        .is_some_and(|server| server.cli.is_some())
}

fn web(cx: &App) -> Option<&Web> {
    cx.try_global::<Remote>()?.server.as_ref()?.web.as_ref()
}

fn web_mut(cx: &mut App) -> Option<&mut Web> {
    cx.global_mut::<Remote>().server.as_mut()?.web.as_mut()
}

pub(crate) fn reach(cx: &App) -> Option<Reach> {
    Some(web(cx)?.reach.clone())
}

pub(crate) fn check_tailscale(cx: &mut App) {
    let instance = cx.global::<Remote>().instance.clone();
    let Some(web) = web_mut(cx) else {
        return;
    };
    web.connecting = None;
    stop_serving(Reach::Checking, cx);
    let task = cx.spawn(async move |cx| connect(instance, cx).await);
    if let Some(web) = web_mut(cx) {
        web.connecting = Some(task);
    }
}

async fn connect(instance: Arc<str>, cx: &mut AsyncApp) {
    let found = cx
        .background_spawn(async move {
            let cli = tailscale::Cli::find().ok_or(Problem::Missing)?;
            let name = block_on(cli.check(LOOPBACK))??;
            Ok::<_, Problem>((cli, name))
        })
        .await;
    let (cli, name) = match found {
        Ok(found) => found,
        Err(problem) => return cx.update(|cx| fail(problem, cx)),
    };
    let host = format!("{name}:{}", tailscale::PORT);
    let origin = format!("https://{host}");
    let exited = match cli.serve(LOOPBACK) {
        Ok((route, exited)) => {
            cx.update(|cx| {
                let Some(server) = cx.global_mut::<Remote>().server.as_mut() else {
                    return;
                };
                if let Some(web) = server.web.as_mut() {
                    web.route = Some(route);
                    server.serve.send_replace(Some(server::Serve {
                        host,
                        origin: origin.clone(),
                        verified: false,
                    }));
                }
            });
            exited
        }
        Err(error) => {
            let problem = Problem::Failed(format!("Couldn’t start Tailscale Serve: {error}"));
            return cx.update(|cx| fail(problem, cx));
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
        return cx.update(|cx| fail(problem, cx));
    }
    cx.update(|cx| {
        let Some(server) = cx.global_mut::<Remote>().server.as_mut() else {
            return;
        };
        let Some(web) = server.web.as_mut() else {
            return;
        };
        server.serve.send_modify(|serve| {
            if let Some(serve) = serve {
                serve.verified = true;
            }
        });
        web.reach = Reach::Connected(origin.clone().into());
        tracing::info!(%origin, "remote access is reachable through Tailscale");
        if let Some(devices) = devices(cx)
            && devices.revoke_origins_except(&[LOOPBACK, &origin])
        {
            save(devices, cx);
        }
    });
    let said = exited.recv().await.unwrap_or_default();
    cx.update(|cx| fail(Problem::Stopped(said), cx));
}

fn block_on<T>(future: impl Future<Output = T>) -> Result<T, Problem> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|error| Problem::Failed(format!("Couldn’t check Tailscale: {error}")))?;
    Ok(runtime.block_on(future))
}

fn fail(problem: Problem, cx: &mut App) {
    tracing::warn!(?problem, "remote access isn't reachable through Tailscale");
    let reach = Reach::Failed {
        https: problem == Problem::NoHttps,
        problem: problem.message().into(),
    };
    stop_serving(reach, cx);
}

fn stop_serving(reach: Reach, cx: &mut App) {
    if let Some(devices) = devices(cx) {
        devices.cancel_grant_except(LOOPBACK);
    }
    if let Some(server) = cx.global_mut::<Remote>().server.as_mut()
        && let Some(web) = server.web.as_mut()
    {
        web.route = None;
        server.serve.send_replace(None);
        web.reach = reach;
    }
}

pub(crate) fn status(cx: &App) -> Status {
    let Some(remote) = cx.try_global::<Remote>() else {
        return Status::Off;
    };
    let web = remote
        .server
        .as_ref()
        .is_some_and(|server| server.web.is_some());
    remote.status(&remote.failure, web)
}

pub(crate) fn command_line_status(cx: &App) -> Status {
    let Some(remote) = cx.try_global::<Remote>() else {
        return Status::Off;
    };
    remote.status(&remote.cli_failure, command_line_open(cx))
}

impl Remote {
    fn status(&self, failure: &Option<SharedString>, on: bool) -> Status {
        match (&self.owner, failure) {
            (Owner::Loading, _) => Status::Loading,
            (Owner::Elsewhere, _) => Status::Failed("Another copy of Mira is open.".into()),
            (Owner::Broken(problem), _) => Status::Failed(problem.clone()),
            (Owner::Ready { .. }, Some(failure)) => Status::Failed(failure.clone()),
            (Owner::Ready { .. }, None) if on => Status::On,
            (Owner::Ready { .. }, None) => Status::Off,
        }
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
}

impl Invite {
    pub(crate) fn tailscale(&self) -> bool {
        self.origin != LOOPBACK
    }
}

pub(crate) fn invite(role: Role, cx: &App) -> Option<Invite> {
    let origin: SharedString = match &web(cx)?.reach {
        Reach::Connected(origin) => origin.clone(),
        Reach::Checking | Reach::Failed { .. } => LOOPBACK.into(),
    };
    invite_on(origin, role, cx)
}

pub(crate) fn invite_here(role: Role, cx: &App) -> Option<Invite> {
    web(cx)?;
    invite_on(LOOPBACK.into(), role, cx)
}

fn invite_on(origin: SharedString, role: Role, cx: &App) -> Option<Invite> {
    let grant = devices(cx)?.grant(&origin, role, now());
    Some(Invite {
        link: format!("{origin}/pair#{grant}").into(),
        origin,
        grant,
    })
}

pub(crate) fn waiting(invite: &Invite, cx: &App) -> bool {
    let Some(web) = web(cx) else {
        return false;
    };
    let served = invite.origin == LOOPBACK
        || matches!(&web.reach, Reach::Connected(origin) if *origin == invite.origin);
    served && devices(cx).is_some_and(|devices| devices.awaits(&invite.grant))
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
    let server = reach.map(|reach| {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        listener.set_nonblocking(true).unwrap();
        let snapshots = watch::Sender::new(Bytes::new());
        let (requests, _) = async_channel::unbounded();
        cx.set_global(tabs::Watching::new(snapshots.clone()));
        let serve = watch::Sender::new(None);
        let handle = server::spawn(server::Shared {
            devices: devices.clone(),
            requests,
            snapshots: snapshots.subscribe(),
            serve: serve.subscribe(),
            instance: "test".into(),
        })
        .unwrap();
        Server {
            web: Some(Web {
                reach,
                route: None,
                connecting: None,
                _acceptor: handle.listen(server::Listener::Web(listener)),
            }),
            handle,
            serve,
            catalog: catalog::Catalog::default(),
            cli: None,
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
        server,
        failure: None,
        cli_failure: None,
        saves: 0,
        unsaved: unsaved.map(|problem| problem.to_owned().into()),
    });
}

#[cfg(test)]
pub(crate) fn fake_command_line(cx: &mut App) -> PathBuf {
    let mut random = [0; 4];
    getrandom::getrandom(&mut random).unwrap();
    let folder = std::env::temp_dir().join(format!("mira-{}", hex::encode(random)));
    let path = folder.join("cli.sock");
    let (listener, bound) = socket::bind(&path).unwrap();
    start_server(cx).unwrap();
    let server = cx.global_mut::<Remote>().server.as_mut().unwrap();
    server.cli = Some(Cli {
        _acceptor: server.handle.listen(server::Listener::Local(listener)),
        _socket: bound,
    });
    path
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
    use std::{fs::Permissions, os::unix::fs::PermissionsExt as _};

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
    fn the_command_line_and_the_dashboard_turn_off_on_their_own(cx: &mut gpui::TestAppContext) {
        for (settings, web, cli) in [
            (r#"{"remoteAccess":true}"#, Status::On, false),
            (r#"{"commandLine":true}"#, Status::Off, true),
        ] {
            let folder = crate::storyboard::scratch("remote-turn-off-alone");
            std::fs::write(folder.join("settings.json"), settings).unwrap();
            cx.update(|cx| {
                mira_ui::init(cx);
                crate::settings::init(folder.join("settings.json"), |_| {}, cx);
                fake(&folder, &[], Some(Reach::Checking), None, cx);
                let socket = fake_command_line(cx);
                sync(cx);
                assert_eq!(status(cx), web, "{settings}");
                assert_eq!(command_line_open(cx), cli, "{settings}");
                assert_eq!(socket.exists(), cli, "{settings}");
                assert!(cx.has_global::<tabs::Watching>());
            });
        }
    }

    #[gpui::test]
    fn a_tailscale_link_stops_working_when_its_route_stops(cx: &mut gpui::TestAppContext) {
        let folder = crate::storyboard::scratch("remote-route-stopped");
        let origin = "https://studio.example.ts.net:8443";
        let reach = |reach: Reach, cx: &mut gpui::TestAppContext| {
            cx.update(|cx| web_mut(cx).unwrap().reach = reach);
        };
        let connected = || Reach::Connected(origin.into());
        cx.update(|cx| fake(&folder, &[], Some(connected()), None, cx));

        for stop in [
            |cx: &mut App| fail(Problem::Stopped(String::new()), cx),
            check_tailscale,
        ] {
            reach(connected(), cx);
            let link = cx.update(|cx| invite(Role::View, cx)).unwrap();
            assert!(cx.update(|cx| waiting(&link, cx)));
            cx.update(stop);
            reach(connected(), cx);
            assert!(!cx.update(|cx| waiting(&link, cx)));
        }

        reach(Reach::Checking, cx);
        let local = cx.update(|cx| invite(Role::View, cx)).unwrap();
        cx.update(|cx| fail(Problem::Stopped(String::new()), cx));
        assert!(cx.update(|cx| waiting(&local, cx)));
    }
}
