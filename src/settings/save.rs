use std::{cell::Cell, io, rc::Rc};

use gpui::{App, AppContext as _, Subscription};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum SaveState {
    Saved,
    Pending,
    Failed(io::ErrorKind),
    Retrying(io::ErrorKind),
}

impl SaveState {
    pub(crate) fn problem(self) -> Option<io::ErrorKind> {
        match self {
            Self::Saved | Self::Pending => None,
            Self::Failed(error) | Self::Retrying(error) => Some(error),
        }
    }
}

pub(crate) struct SaveProblemsChanged;

impl gpui::Global for SaveProblemsChanged {}

pub(crate) enum Queue {
    /// Each snapshot includes every edit so far.
    Latest,
    /// Edits and folder moves depend on every earlier operation.
    All,
}

pub(crate) struct Writer<T> {
    jobs: async_channel::Sender<(u64, T)>,
    state: Rc<Cell<(u64, SaveState)>>,
    _quit: Subscription,
}

impl<T: Send + 'static> Writer<T> {
    pub(crate) fn new(
        queue: Queue,
        mut save: impl FnMut(T) -> Option<io::ErrorKind> + Send + 'static,
        cx: &App,
    ) -> Self {
        let (jobs, pending) = match queue {
            Queue::Latest => async_channel::bounded(1),
            Queue::All => async_channel::unbounded(),
        };
        // Each result describes all outstanding failures for this writer.
        let (done, results) = async_channel::bounded(1);
        let mut worker = Some(cx.background_spawn(async move {
            while let Ok((id, value)) = pending.recv().await {
                let _ = done.force_send((id, save(value)));
            }
        }));
        let state = Rc::new(Cell::new((0, SaveState::Saved)));
        let progress = state.clone();
        cx.spawn(async move |cx| {
            while let Ok((id, error)) = results.recv().await {
                let (latest, previous) = progress.get();
                if id != latest {
                    continue;
                }
                progress.set((id, error.map_or(SaveState::Saved, SaveState::Failed)));
                if previous.problem().is_some() || error.is_some() {
                    cx.update(|cx| {
                        if previous.problem() != error {
                            cx.set_global(SaveProblemsChanged);
                        }
                        cx.refresh_windows();
                    });
                }
            }
        })
        .detach();
        let close = jobs.clone();
        let quit = cx.on_app_quit(move |cx| {
            let executor = cx.foreground_executor().clone();
            let worker = worker.take();
            let close = close.clone();
            async move {
                // GPUI collects every quit callback before polling these futures.
                // AccountsStore can still enqueue a rename or removal in its callback.
                close.close();
                if let Some(worker) = worker {
                    executor.block_on(worker);
                }
            }
        });
        Self {
            jobs,
            state,
            _quit: quit,
        }
    }

    pub(crate) fn submit(&self, value: T) {
        let (id, previous) = self.state.get();
        let pending = previous
            .problem()
            .map_or(SaveState::Pending, SaveState::Retrying);
        let state = match self.jobs.force_send((id + 1, value)) {
            Ok(_) => pending,
            Err(_) => {
                tracing::error!("settings writer stopped before the change was saved");
                SaveState::Failed(io::ErrorKind::BrokenPipe)
            }
        };
        self.state.set((id + 1, state));
    }

    pub(crate) fn state(&self) -> SaveState {
        self.state.get().1
    }
}
