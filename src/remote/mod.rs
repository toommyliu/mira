mod assets;
mod devices;
mod server;
mod tabs;

use std::{
    fs::{File, OpenOptions},
    io,
    net::{Ipv4Addr, TcpListener},
    os::fd::AsRawFd as _,
    path::PathBuf,
    sync::Arc,
};

use gpui::{App, AppContext as _, BorrowAppContext as _, Global, SharedString, Task};
use hyper::body::Bytes;
use tokio::sync::{oneshot, watch};

use devices::Devices;
pub(crate) use devices::now;
pub(crate) use devices::{Device, DeviceId, Role};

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
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Status {
    Loading,
    Off,
    On,
    Failed(SharedString),
}

enum Owner {
    Loading,
    Ready { devices: Arc<Devices>, _lock: File },
    Elsewhere,
    Broken(SharedString),
}

struct Running {
    _server: server::Handle,
    _requests: Task<()>,
}

pub(crate) struct Remote {
    owner: Owner,
    instance: Arc<str>,
    running: Option<Running>,
    failure: Option<SharedString>,
    saves: u64,
    unsaved: Option<SharedString>,
}

impl Global for Remote {}

pub(crate) fn init(data: PathBuf, cx: &mut App) {
    let mut random = [0; 4];
    getrandom::getrandom(&mut random).expect("the system random source works");
    cx.set_global(Remote {
        owner: Owner::Loading,
        instance: hex::encode(random).into(),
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
                Owner::Broken(format!("Couldn't read paired devices: {error}").into())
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
                _ => format!("Couldn't listen on port {PORT}: {error}").into(),
            });
            return;
        }
    };
    let (requests, received) = async_channel::unbounded();
    let snapshots = watch::Sender::new(Bytes::new());
    let server = match server::spawn(
        listener,
        server::Shared {
            devices,
            requests,
            snapshots: snapshots.subscribe(),
            instance: remote.instance.clone(),
        },
    ) {
        Ok(server) => server,
        Err(error) => {
            tracing::error!(%error, "couldn't start the remote access server");
            remote.failure = Some(format!("Couldn't start: {error}").into());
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
        _server: server,
        _requests: task,
    });
    tracing::info!(port = PORT, "remote access is listening");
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

pub(crate) fn pair_link(role: Role, cx: &App) -> Option<String> {
    cx.try_global::<Remote>()?.running.as_ref()?;
    let grant = devices(cx)?.grant(LOOPBACK, role, now());
    Some(format!("{LOOPBACK}/pair#{grant}"))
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
    paired: &[(&str, u64)],
    on: bool,
    unsaved: Option<&str>,
    cx: &mut App,
) {
    let devices = Arc::new(Devices::load(folder.join("remote-devices.json"), now()).unwrap());
    for (label, days) in paired {
        let used = now() - days * 24 * 60 * 60;
        let grant = devices.grant(LOOPBACK, Role::View, used);
        devices
            .redeem(&grant, LOOPBACK, (*label).to_owned(), used)
            .unwrap();
    }
    let running = on.then(|| {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        listener.set_nonblocking(true).unwrap();
        let snapshots = watch::Sender::new(Bytes::new());
        let (requests, _) = async_channel::unbounded();
        cx.set_global(tabs::Watching::new(snapshots.clone()));
        Running {
            _server: server::spawn(
                listener,
                server::Shared {
                    devices: devices.clone(),
                    requests,
                    snapshots: snapshots.subscribe(),
                    instance: "test".into(),
                },
            )
            .unwrap(),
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
        running,
        failure: None,
        saves: 0,
        unsaved: unsaved.map(|problem| problem.to_owned().into()),
    });
}

#[cfg(test)]
mod tests {
    use std::{fs::Permissions, os::unix::fs::PermissionsExt as _};

    use super::*;

    #[gpui::test]
    fn a_revocation_that_cannot_be_saved_says_so_until_it_is_saved(cx: &mut gpui::TestAppContext) {
        let folder = crate::storyboard::scratch("remote-unsaved-revocation");
        cx.update(|cx| fake(&folder, &[("Safari on Mac", 0)], false, None, cx));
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
}
