use std::{
    any::Any,
    collections::HashMap,
    io,
    path::{Path, PathBuf},
    thread::{self, JoinHandle, ThreadId},
};

use futures::{
    FutureExt as _,
    future::{Shared, join_all},
};
use gpui::{App, AppContext as _, Global, Task};
use tokio::sync::{oneshot, watch};

#[must_use]
pub(crate) struct Worker {
    thread: JoinHandle<()>,
    exiting: oneshot::Receiver<()>,
}

impl Worker {
    pub(crate) fn spawn(name: &str, work: impl FnOnce() + Send + 'static) -> io::Result<Self> {
        let (exit, exiting) = oneshot::channel();
        let thread = thread::Builder::new().name(name.into()).spawn(move || {
            let _exit = exit;
            work();
        })?;
        Ok(Self { thread, exiting })
    }

    pub(crate) async fn join(self) {
        let _ = self.exiting.await;
        let _ = self.thread.join();
    }

    pub(crate) fn track<T: 'static>(
        self,
        keep_alive: T,
        storage: Option<(PathBuf, watch::Receiver<()>)>,
        cx: &mut App,
    ) {
        let id = self.thread.thread().id();
        let joined = cx.background_spawn(self.join()).shared();
        cx.default_global::<Workers>().0.insert(
            id,
            Pending {
                joined: joined.clone(),
                storage,
                _keep_alive: Box::new(keep_alive),
            },
        );
        cx.spawn(async move |cx| {
            joined.await;
            cx.update(|cx| {
                cx.global_mut::<Workers>().0.remove(&id);
            });
        })
        .detach();
    }
}

struct Pending {
    joined: Shared<Task<()>>,
    storage: Option<(PathBuf, watch::Receiver<()>)>,
    _keep_alive: Box<dyn Any>,
}

#[derive(Default)]
struct Workers(HashMap<ThreadId, Pending>);

impl Global for Workers {}

pub(crate) fn uses_folder(folder: &Path, cx: &App) -> bool {
    cx.try_global::<Workers>().is_some_and(|workers| {
        workers.0.values().any(|worker| {
            worker
                .storage
                .as_ref()
                .is_some_and(|(path, _)| path.starts_with(folder))
        })
    })
}

pub(crate) struct PlayerStorage {
    folder: PathBuf,
    saves: Vec<Shared<Task<()>>>,
}

impl PlayerStorage {
    pub(crate) fn new(folder: PathBuf, cx: &App) -> Self {
        let mut saves = Vec::new();
        if let Some(workers) = cx.try_global::<Workers>() {
            for worker in workers.0.values() {
                if let Some((path, running)) = &worker.storage
                    && path == &folder
                    && running.has_changed().is_err()
                {
                    saves.push(worker.joined.clone());
                }
            }
        }
        Self { folder, saves }
    }

    pub(crate) async fn open(self, mut running: watch::Receiver<()>) -> Option<PathBuf> {
        tokio::select! {
            biased;
            _ = running.changed() => None,
            _ = join_all(self.saves) => Some(self.folder),
        }
    }
}

pub(crate) fn on_quit(cx: &mut App, after: impl FnOnce() + 'static) {
    // GPUI clears windows before polling quit futures and allows only 200 ms
    // for asynchronous cleanup. Wait at quit even if a worker takes longer.
    let mut after = Some(after);
    cx.on_app_quit(move |cx| {
        let executor = cx.foreground_executor().clone();
        let workers = std::mem::take(&mut cx.default_global::<Workers>().0);
        let after = after.take();
        async move {
            executor.block_on(join_all(
                workers.values().map(|worker| worker.joined.clone()),
            ));
            drop(workers);
            if let Some(after) = after {
                after();
            }
        }
    })
    .detach();
}
