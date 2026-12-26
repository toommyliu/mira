mod assets;
mod catalog;
mod commands;
mod devices;
mod server;
mod setups;
mod tabs;
mod tailscale;

use std::{
    fs::OpenOptions,
    future::Future,
    io,
    net::{Ipv4Addr, TcpListener},
    path::{Path, PathBuf},
    sync::Arc,
    thread,
    time::{Duration, Instant},
};

use gpui::{
    App, AppContext as _, AsyncApp, BorrowAppContext as _, Entity, Global, SharedString, Task,
};
use hyper::body::Bytes;
use tokio::sync::{oneshot, watch};

#[cfg(test)]
pub(crate) use commands::{Sent, send};
use devices::Devices;
pub(crate) use devices::now;
pub(crate) use devices::{Device, DeviceId};
#[cfg(test)]
pub(crate) use setups::{start_setup, stop_setup};
#[cfg(test)]
pub(crate) use tabs::sent;
use tailscale::Problem;

use crate::{tabs::script_log, worker::AppIoRuntime};

pub(crate) const PORT: u16 = 47613;
pub(crate) const LOOPBACK: &str = "http://127.0.0.1:47613";
const API: u32 = 4;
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
        after: Option<script_log::Cursor>,
        reply: oneshot::Sender<Option<script_log::ScriptLogPage>>,
    },
    Command {
        command: commands::Command,
        reply: oneshot::Sender<Result<(), commands::Refusal>>,
    },
    Scripts(oneshot::Sender<Bytes>),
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
    Failed(SharedString),
}

enum Owner {
    Idle,
    Loading,
    Ready(Arc<Devices>),
    Elsewhere,
    Broken(SharedString),
}

enum Claim {
    Busy,
    Done(io::Result<Devices>),
}

struct Running {
    watching: Entity<tabs::Watching>,
    serve: watch::Sender<Option<server::Serve>>,
    reach: Reach,
    route: Option<tailscale::Route>,
    connecting: Option<(watch::Sender<()>, Task<()>)>,
    catalog: Option<catalog::ScriptListingCache>,
    _server: server::Handle,
    _requests: Task<()>,
}

pub(crate) struct RemoteService {
    io: Arc<AppIoRuntime>,
    wanted: bool,
    owner: Owner,
    data: PathBuf,
    instance: Arc<str>,
    running: Option<Running>,
    confirmations: setups::Confirmations,
    failure: Option<SharedString>,
    saves: u64,
    unsaved: Option<SharedString>,
}

impl Global for RemoteService {}

impl RemoteService {
    pub(crate) fn new(data: PathBuf, io: Arc<AppIoRuntime>) -> Self {
        let mut random = [0; 4];
        getrandom::getrandom(&mut random).expect("the system random source works");
        Self {
            io,
            wanted: false,
            owner: Owner::Idle,
            data,
            instance: hex::encode(random).into(),
            running: None,
            confirmations: Default::default(),
            failure: None,
            saves: 0,
            unsaved: None,
        }
    }

    pub(crate) fn start(self, cx: &mut App) {
        cx.set_global(self);
        sync(cx);
    }
}

fn claim(cx: &mut App) {
    let remote = cx.global_mut::<RemoteService>();
    let data = remote.data.clone();
    let (steps, claimed) = async_channel::bounded(2);
    let waiting = thread::Builder::new()
        .name("mira-remote-lock".into())
        .spawn(move || {
            let devices = open(&data, || {
                let _ = steps.send_blocking(Claim::Busy);
            });
            let _ = steps.send_blocking(Claim::Done(devices));
        });
    remote.owner = match waiting {
        Ok(_) => Owner::Loading,
        Err(error) => {
            tracing::error!(%error, "couldn't start the remote access lock thread");
            Owner::Broken(format!("Couldn’t start: {error}").into())
        }
    };
    cx.spawn(async move |cx| {
        while let Ok(step) = claimed.recv().await {
            cx.update(|cx| {
                let remote = cx.global_mut::<RemoteService>();
                remote.owner = match step {
                    Claim::Busy => Owner::Elsewhere,
                    Claim::Done(Ok(devices)) if remote.wanted => Owner::Ready(Arc::new(devices)),
                    Claim::Done(Ok(_)) => Owner::Idle,
                    Claim::Done(Err(error)) => {
                        tracing::error!(%error, "couldn't open the remote access devices");
                        Owner::Broken(format!("Couldn’t read paired devices: {error}").into())
                    }
                };
                sync(cx);
            });
        }
    })
    .detach();
}

fn open(data: &Path, busy: impl FnOnce()) -> io::Result<Devices> {
    let lock = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(data.join("remote.lock"))?;
    match retry_interrupted(|| lock.try_lock().map_err(io::Error::from)) {
        Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
            busy();
            retry_interrupted(|| lock.lock())?;
        }
        result => result?,
    }
    Devices::load(data.join("remote-devices.json"), lock, now())
}

fn retry_interrupted(lock: impl Fn() -> io::Result<()>) -> io::Result<()> {
    loop {
        match lock() {
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            result => return result,
        }
    }
}

pub(crate) fn sync(cx: &mut App) {
    let wanted = crate::settings::remote_access(cx);
    let remote = cx.global_mut::<RemoteService>();
    remote.wanted = wanted;
    if wanted {
        match &remote.owner {
            Owner::Idle => claim(cx),
            Owner::Ready(_) if remote.running.is_none() => start(cx),
            Owner::Ready(_) | Owner::Loading | Owner::Elsewhere | Owner::Broken(_) => {}
        }
    } else {
        remote.failure = None;
        remote.running = None;
        remote.confirmations = Default::default();
        match &remote.owner {
            Owner::Ready(devices) => {
                devices.cancel_grant();
                let devices = devices.clone();
                save(devices, cx);
            }
            Owner::Broken(_) => remote.owner = Owner::Idle,
            Owner::Idle | Owner::Loading | Owner::Elsewhere => {}
        }
    }
    let serving = reach(cx).map(|reach| reach != Reach::Off);
    match (crate::settings::tailscale(cx), serving) {
        (true, Some(false)) => keep_serving(tailscale::Cli::find, cx),
        (false, Some(true)) => {
            if let Some(running) = cx.global_mut::<RemoteService>().running.as_mut() {
                running.connecting = None;
            }
            stop_serving(Reach::Off, cx);
        }
        _ => {}
    }
    changed(cx);
}

fn changed(cx: &mut App) {
    cx.update_global::<RemoteService, _>(|_, _| {});
}

fn start(cx: &mut App) {
    let remote = cx.global_mut::<RemoteService>();
    let Owner::Ready(devices) = &remote.owner else {
        return;
    };
    let devices = devices.clone();
    let port = if cfg!(test) { 0 } else { PORT };
    let listener = match TcpListener::bind((Ipv4Addr::LOCALHOST, port))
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
    let watching = cx.new(|_| tabs::Watching::new(snapshots));
    let remote = cx.global_mut::<RemoteService>();
    remote.failure = None;
    remote.running = Some(Running {
        watching,
        serve,
        reach: Reach::Off,
        route: None,
        connecting: None,
        catalog: None,
        _server: server,
        _requests: task,
    });
    tracing::info!(port = PORT, "remote access is listening");
}

pub(crate) fn reach(cx: &App) -> Option<Reach> {
    Some(
        cx.try_global::<RemoteService>()?
            .running
            .as_ref()?
            .reach
            .clone(),
    )
}

fn keep_serving(find: impl Fn() -> Option<tailscale::Cli> + Clone + Send + 'static, cx: &mut App) {
    let remote = cx.global_mut::<RemoteService>();
    let io = remote.io.clone();
    let instance = remote.instance.clone();
    let Some(running) = remote.running.as_mut() else {
        return;
    };
    running.reach = Reach::Checking;
    let (stop, stopped) = watch::channel(());
    let task = cx.spawn(async move |cx| {
        loop {
            let problem = connect(&io, find.clone(), instance.clone(), stopped.clone(), cx).await;
            cx.update(|cx| fail(problem, cx));
            cx.background_executor().timer(RETRY).await;
        }
    });
    if let Some(running) = cx.global_mut::<RemoteService>().running.as_mut() {
        running.connecting = Some((stop, task));
    }
}

async fn connect(
    io: &Arc<AppIoRuntime>,
    find: impl FnOnce() -> Option<tailscale::Cli> + Send + 'static,
    instance: Arc<str>,
    mut stopped: watch::Receiver<()>,
    cx: &mut AsyncApp,
) -> Problem {
    let runtime = io.clone();
    let found = cx
        .background_spawn(async move {
            let cli = find().ok_or(Problem::Missing)?;
            let name = block_on(&runtime, async {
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
                if let Some(running) = cx.global_mut::<RemoteService>().running.as_mut() {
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
        let io = io.clone();
        let exited = exited.clone();
        cx.background_spawn(async move {
            block_on(&io, async {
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
        let remote = cx.global_mut::<RemoteService>();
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

fn block_on<T>(io: &AppIoRuntime, future: impl Future<Output = T>) -> Result<T, Problem> {
    let runtime = io
        .handle()
        .map_err(|error| Problem::Failed(format!("Couldn’t check Tailscale: {error}")))?;
    Ok(runtime.block_on(future))
}

fn fail(problem: Problem, cx: &mut App) {
    let failed = Reach::Failed(problem.message().into());
    let unchanged = cx
        .global::<RemoteService>()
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
    if let Some(running) = cx.global_mut::<RemoteService>().running.as_mut() {
        running.route = None;
        running.serve.send_replace(None);
        running.reach = reach;
    }
}

pub(crate) fn status(cx: &App) -> Status {
    let Some(remote) = cx
        .try_global::<RemoteService>()
        .filter(|remote| remote.wanted)
    else {
        return Status::Off;
    };
    match (&remote.owner, &remote.failure, &remote.running) {
        (Owner::Elsewhere, _, _) => {
            Status::Failed("Another copy of Mira is running with remote access.".into())
        }
        (Owner::Broken(problem), _, _) => Status::Failed(problem.clone()),
        (Owner::Ready(_), Some(failure), _) => Status::Failed(failure.clone()),
        (Owner::Ready(_), None, Some(_)) => Status::On,
        (Owner::Idle | Owner::Loading, _, _) | (Owner::Ready(_), None, None) => Status::Loading,
    }
}

fn devices(cx: &App) -> Option<Arc<Devices>> {
    match &cx.try_global::<RemoteService>()?.owner {
        Owner::Ready(devices) => Some(devices.clone()),
        Owner::Idle | Owner::Loading | Owner::Elsewhere | Owner::Broken(_) => None,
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
    _wake: gpui::Subscription,
}

impl Invite {
    pub(crate) fn tailscale(&self) -> bool {
        self.origin != LOOPBACK
    }
}

pub(crate) fn invite(cx: &App) -> Option<Invite> {
    let origin: SharedString = match &cx.try_global::<RemoteService>()?.running.as_ref()?.reach {
        Reach::Connected(origin) => origin.clone(),
        Reach::Off | Reach::Checking | Reach::Failed(_) => LOOPBACK.into(),
    };
    invite_on(origin, now(), cx)
}

pub(crate) fn invite_here(cx: &App) -> Option<Invite> {
    cx.try_global::<RemoteService>()?.running.as_ref()?;
    invite_on(LOOPBACK.into(), now(), cx)
}

fn invite_on(origin: SharedString, issued: u64, cx: &App) -> Option<Invite> {
    let grant = devices(cx)?.grant(&origin, issued);
    let lifetime = Duration::from_secs(devices::GRANT_LIFETIME);
    let expires = cx.background_executor().now() + lifetime;
    let remaining =
        move || Duration::from_secs((issued + devices::GRANT_LIFETIME).saturating_sub(now()));
    let wake = cx.on_system_wake(expiry_timer(expires, remaining, cx));
    Some(Invite {
        link: format!("{origin}/pair#{grant}").into(),
        origin,
        grant,
        expires,
        _wake: wake,
    })
}

fn expiry_timer<F: Fn() -> Duration + Clone + 'static>(
    expires: Instant,
    remaining: F,
    cx: &App,
) -> impl FnMut(&mut App) + use<F> {
    // The executor clock stops while the Mac sleeps. Re-arm the timer for
    // the time left on the link when the Mac wakes.
    let schedule = move |cx: &App| {
        let remaining = remaining.clone();
        cx.spawn(async move |cx| {
            loop {
                let delay = remaining()
                    .min(expires.saturating_duration_since(cx.background_executor().now()));
                if delay.is_zero() {
                    break;
                }
                cx.background_executor().timer(delay).await;
            }
            cx.update(changed);
        })
    };
    let mut timer = schedule(cx);
    move |cx| {
        if !timer.is_ready() {
            timer = schedule(cx);
        }
    }
}

pub(crate) fn waiting(invite: &Invite, cx: &App) -> bool {
    let Some(running) = cx
        .try_global::<RemoteService>()
        .and_then(|remote| remote.running.as_ref())
    else {
        return false;
    };
    let served = invite.origin == LOOPBACK
        || matches!(&running.reach, Reach::Connected(origin) if *origin == invite.origin);
    served
        && cx.background_executor().now() < invite.expires
        && devices(cx).is_some_and(|devices| devices.awaits(&invite.grant, now()))
}

pub(crate) fn unsaved(cx: &App) -> Option<SharedString> {
    cx.try_global::<RemoteService>()?.unsaved.clone()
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
    let remote = cx.global_mut::<RemoteService>();
    remote.saves += 1;
    let save = remote.saves;
    let saved = cx.background_spawn(async move { devices.persist() });
    cx.spawn(async move |cx| {
        let saved = saved.await;
        cx.update(|cx| {
            let remote = cx.global_mut::<RemoteService>();
            if remote.saves != save {
                return;
            }
            remote.unsaved = saved.err().map(|error| {
                tracing::error!(%error, "couldn't save the paired devices");
                error.to_string().into()
            });
            if !remote.wanted && remote.unsaved.is_none() {
                remote.owner = Owner::Idle;
            }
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
    if !cx.has_global::<crate::accounts::AccountsStore>() {
        crate::accounts::install_from(folder, cx);
    }
    let lock = std::fs::File::create(folder.join("remote.lock")).unwrap();
    let devices = Arc::new(Devices::load(folder.join("remote-devices.json"), lock, now()).unwrap());
    for (label, origin, days) in paired {
        let used = now() - days * 24 * 60 * 60;
        let grant = devices.grant(origin, used);
        devices
            .redeem(&grant, origin, (*label).to_owned(), used)
            .unwrap();
    }
    let running = reach.map(|reach| {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        listener.set_nonblocking(true).unwrap();
        let snapshots = watch::Sender::new(Bytes::new());
        let (requests, _) = async_channel::unbounded();
        let serve = watch::Sender::new(None);
        Running {
            watching: cx.new(|_| tabs::Watching::new(snapshots.clone())),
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
            catalog: None,
            _requests: Task::ready(()),
        }
    });
    cx.set_global(RemoteService {
        io: Arc::default(),
        wanted: running.is_some(),
        owner: Owner::Ready(devices),
        data: folder.to_owned(),
        instance: "test".into(),
        running,
        confirmations: Default::default(),
        failure: None,
        saves: 0,
        unsaved: unsaved.map(|problem| problem.to_owned().into()),
    });
}

#[cfg(test)]
pub(crate) fn watch(folder: &std::path::Path, cx: &mut App) {
    fake(folder, &[], Some(Reach::Checking), None, cx);
    attach(cx);
}

#[cfg(test)]
pub(crate) fn attach(cx: &mut App) {
    let (reply, _) = oneshot::channel();
    tabs::handle(Request::Attach(reply), cx);
}

#[cfg(test)]
pub(crate) fn redeem(link: &str, cx: &App) -> bool {
    link.split_once("/pair#").is_some_and(|(origin, grant)| {
        devices(cx)
            .is_some_and(|devices| devices.redeem(grant, origin, "Test".into(), now()).is_ok())
    })
}

#[cfg(test)]
pub(crate) fn published(cx: &App) -> serde_json::Value {
    serde_json::from_slice(&tabs::published(cx)).unwrap()
}

#[cfg(test)]
mod tests {
    use std::{cell::Cell, fs::Permissions, os::unix::fs::PermissionsExt as _, rc::Rc};

    use super::*;

    #[test]
    fn opening_the_device_store_waits_for_the_previous_owner_and_keeps_the_lock() {
        let dir = tempfile::tempdir().unwrap();
        let mut first = Some(open(dir.path(), || panic!("no previous owner")).unwrap());
        let next = open(dir.path(), || first = None).unwrap();
        assert!(first.is_none());

        let probe = std::fs::File::open(dir.path().join("remote.lock")).unwrap();
        assert!(matches!(
            probe.try_lock(),
            Err(std::fs::TryLockError::WouldBlock)
        ));
        drop(next);
        probe.try_lock().unwrap();
    }

    #[gpui::test]
    fn a_revocation_that_cannot_be_saved_says_so_until_it_is_saved(cx: &mut gpui::TestAppContext) {
        let folder = crate::test_support::scratch("remote-unsaved-revocation");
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
            let lock = std::fs::File::open(folder.join("remote.lock")).unwrap();
            Devices::load(folder.join("remote-devices.json"), lock, now())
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
        let folder = crate::test_support::scratch("remote-route-stopped");
        let origin = "https://studio.example.ts.net:8443";
        let reach = |reach: Reach, cx: &mut gpui::TestAppContext| {
            cx.update(|cx| {
                cx.global_mut::<RemoteService>()
                    .running
                    .as_mut()
                    .unwrap()
                    .reach = reach
            });
        };
        let connected = || Reach::Connected(origin.into());
        cx.update(|cx| fake(&folder, &[], Some(connected()), None, cx));

        let link = cx.update(|cx| invite(cx)).unwrap();
        assert!(cx.update(|cx| waiting(&link, cx)));
        cx.update(|cx| fail(Problem::Stopped(String::new()), cx));
        reach(connected(), cx);
        assert!(!cx.update(|cx| waiting(&link, cx)));

        reach(Reach::Checking, cx);
        let local = cx.update(|cx| invite(cx)).unwrap();
        cx.update(|cx| fail(Problem::Stopped(String::new()), cx));
        assert!(cx.update(|cx| waiting(&local, cx)));
    }

    #[gpui::test]
    fn waking_after_pairing_expires_notifies_settings_without_advancing_the_executor(
        cx: &mut gpui::TestAppContext,
    ) {
        let folder = crate::test_support::scratch("remote-link-wake");
        cx.update(|cx| fake(&folder, &[], Some(Reach::Off), None, cx));
        let lifetime = Duration::from_secs(devices::GRANT_LIFETIME);
        let remaining = Rc::new(Cell::new(lifetime));
        let notified = Rc::new(Cell::new(false));
        let _settings = cx.update(|cx| {
            let notified = notified.clone();
            cx.observe_global::<RemoteService>(move |_| notified.set(true))
        });
        let mut wake = cx.update(|cx| {
            let remaining = remaining.clone();
            expiry_timer(
                cx.background_executor().now() + lifetime,
                move || remaining.get(),
                cx,
            )
        });
        cx.run_until_parked();
        assert!(!notified.get());

        remaining.set(Duration::ZERO);
        cx.update(&mut wake);
        cx.run_until_parked();
        assert!(notified.get());
    }

    #[gpui::test]
    fn a_pairing_link_stops_waiting_when_it_expires_and_not_when_the_link_it_replaced_does(
        cx: &mut gpui::TestAppContext,
    ) {
        let folder = crate::test_support::scratch("remote-link-expires");
        cx.update(|cx| fake(&folder, &[], Some(Reach::Off), None, cx));
        let minutes = |minutes: u64| Duration::from_secs(minutes * 60);

        let slept = cx
            .update(|cx| invite_on(LOOPBACK.into(), now() - devices::GRANT_LIFETIME, cx))
            .unwrap();
        assert!(
            !cx.update(|cx| waiting(&slept, cx)),
            "the grant expired while the executor clock stood still"
        );

        let _replaced = cx.update(|cx| invite(cx)).unwrap();
        cx.executor().advance_clock(minutes(4));
        let link = cx.update(|cx| invite(cx)).unwrap();
        let shown = Rc::new(Cell::new(false));
        let _settings = cx.update(|cx| {
            let shown = shown.clone();
            cx.observe_global::<RemoteService>(move |cx| shown.set(waiting(&link, cx)))
        });

        cx.executor().advance_clock(minutes(1));
        assert!(shown.get());

        cx.executor().advance_clock(minutes(4));
        assert!(!shown.get());
    }

    #[gpui::test]
    fn mira_asks_tailscale_again_on_its_own_after_a_failure(cx: &mut gpui::TestAppContext) {
        let folder = crate::test_support::scratch("remote-tailscale-retry");
        cx.update(|cx| fake(&folder, &[], Some(Reach::Off), None, cx));
        let problem = |cx: &mut gpui::TestAppContext| match cx.update(|cx| reach(cx)) {
            Some(Reach::Failed(problem)) => Some(problem.to_string()),
            _ => None,
        };
        let https_off = r#"{"BackendState":"Running","Self":{"DNSName":"studio.example.ts.net."},"CertDomains":null}"#;

        let cli = tailscale::tests::answering(&folder, r#"{"BackendState":"Stopped"}"#, "{}");
        cx.update(|cx| keep_serving(move || Some(cli.clone()), cx));
        cx.run_until_parked();
        assert_eq!(problem(cx), Some(Problem::NotRunning.message()));

        std::fs::write(folder.join("status.json"), https_off).unwrap();
        cx.executor().advance_clock(RETRY);
        cx.run_until_parked();
        assert_eq!(problem(cx), Some(Problem::NoHttps.message()));
    }
}
