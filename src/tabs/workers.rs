use super::{registry::TabRegistry, resume::ResumeFile};
use crate::{ruffle::shared_objects::PlayerStorage, worker::Worker};
use futures::{
    FutureExt as _,
    future::{BoxFuture, Shared, join_all},
};
use gpui::{App, AppContext as _, Task};
use std::{
    any::Any,
    collections::HashMap,
    path::{Path, PathBuf},
    thread::ThreadId,
};
use tokio::sync::watch;

impl TabRegistry {
    pub(crate) fn track<T: 'static>(
        worker: Worker,
        keep_alive: T,
        storage: Option<(PathBuf, watch::Receiver<()>)>,
        cx: &mut App,
    ) {
        let id = worker.id();
        let joined = cx.background_spawn(worker.join()).shared();
        cx.default_global::<Self>().workers.pending.insert(
            id,
            PendingWorker {
                joined: joined.clone(),
                storage,
                _keep_alive: Box::new(keep_alive),
            },
        );
        cx.spawn(async move |cx| {
            joined.await;
            cx.update(|cx| {
                cx.global_mut::<Self>().workers.pending.remove(&id);
            });
        })
        .detach();
    }
}

struct PendingWorker {
    joined: Shared<Task<()>>,
    storage: Option<(PathBuf, watch::Receiver<()>)>,
    _keep_alive: Box<dyn Any>,
}

#[derive(Default)]
pub(super) struct Workers {
    pending: HashMap<ThreadId, PendingWorker>,
}

impl TabRegistry {
    pub(crate) fn uses_folder(folder: &Path, cx: &App) -> bool {
        cx.try_global::<Self>().is_some_and(|registry| {
            registry.workers.pending.values().any(|worker| {
                worker
                    .storage
                    .as_ref()
                    .is_some_and(|(path, _)| path.starts_with(folder))
            })
        })
    }

    pub(crate) fn storage(
        source: PathBuf,
        character: Option<PathBuf>,
        cx: &mut App,
    ) -> PlayerStorage {
        let registry = cx.default_global::<Self>();
        registry.folders.storage(source, character, |folder| {
            registry.workers.final_saves(folder)
        })
    }

    pub(crate) fn on_quit(cx: &mut App, after: impl FnOnce() + 'static) {
        // GPUI clears windows before polling quit futures and allows only 200 ms
        // for asynchronous cleanup. Wait at quit even if a worker takes longer.
        let mut after = Some(after);
        cx.on_app_quit(move |cx| {
            let resuming = Self::capture_for_resume(cx);
            let executor = cx.foreground_executor().clone();
            let registry = cx.default_global::<Self>();
            registry.inspector.stop();
            let workers = std::mem::take(&mut registry.workers.pending);
            let after = after.take();
            async move {
                executor.block_on(join_all(
                    workers.values().map(|worker| worker.joined.clone()),
                ));
                drop(workers);
                if let Some((data, accounts)) = resuming {
                    let accounts: Vec<_> = accounts
                        .into_iter()
                        .filter_map(|(account, work)| work.settle(account))
                        .collect();
                    if !accounts.is_empty()
                        && let Err(error) = ResumeFile::new(accounts).write(&data)
                    {
                        tracing::error!(%error, "couldn't save the scripts to restart");
                    }
                }
                if let Some(after) = after {
                    after();
                }
            }
        })
        .detach();
    }
}

impl Workers {
    fn final_saves(&self, folder: &Path) -> Vec<BoxFuture<'static, ()>> {
        let mut saves = Vec::new();
        for worker in self.pending.values() {
            if let Some((path, running)) = &worker.storage
                && path == folder
                && running.has_changed().is_err()
            {
                saves.push(worker.joined.clone().boxed());
            }
        }
        saves
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ruffle::shared_objects::seed, test_support::scratch};
    use std::fs;

    fn write(path: &Path, contents: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, contents).unwrap();
    }

    fn read(path: &Path) -> String {
        fs::read_to_string(path).unwrap()
    }

    #[gpui::test]
    async fn a_first_copy_waits_for_the_shared_players_final_save(cx: &mut gpui::TestAppContext) {
        use crate::worker::Worker;
        use futures::FutureExt as _;
        use std::{sync::mpsc, time::Duration};

        cx.executor().allow_parking();
        let data = scratch("closing-seed");
        let source = seed(&data);
        let options = source.join("options.sol");
        write(&options, "old");
        let existing = data.join("characters/alice");
        write(&seed(&existing).join("options.sol"), "own");
        let first = data.join("characters/bob");
        let (finish, pending) = mpsc::channel();
        let (active, closing) = watch::channel(());
        let (running, next) = watch::channel(());
        let (new, established) = cx.update(|cx| {
            TabRegistry::track(
                Worker::spawn("player", move || {
                    pending.recv_timeout(Duration::from_secs(5)).unwrap();
                    write(&options, "saved");
                })
                .unwrap(),
                (),
                Some((source.clone(), closing)),
                cx,
            );
            drop(active);
            (
                TabRegistry::storage(source.clone(), Some(first.clone()), cx),
                TabRegistry::storage(source, Some(existing.clone()), cx),
            )
        });
        let opening = new.open(next);
        futures::pin_mut!(opening);
        assert!(futures::poll!(&mut opening).is_pending());
        assert!(!seed(&first).exists());
        let opened = established
            .open(running.subscribe())
            .now_or_never()
            .unwrap()
            .unwrap();
        assert_eq!(opened, Some(seed(&existing)));
        finish.send(()).unwrap();
        let ready = opening.await.unwrap().unwrap();
        assert_eq!(read(&ready.join("options.sol")), "saved");
        fs::remove_dir_all(data).unwrap();
    }
}
