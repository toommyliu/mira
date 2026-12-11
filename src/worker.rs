use std::{
    collections::HashMap,
    io,
    thread::{self, JoinHandle, ThreadId},
};

use futures::{
    FutureExt as _,
    future::{LocalBoxFuture, Shared},
};
use gpui::{App, AppContext as _, Global};
use tokio::sync::oneshot;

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

    pub(crate) fn track<T: 'static>(self, keep_alive: T, cx: &mut App) {
        let id = self.thread.thread().id();
        let joined = cx
            .background_spawn(self.join())
            .map(move |_| drop(keep_alive))
            .boxed_local()
            .shared();
        cx.default_global::<Workers>().0.insert(id, joined.clone());
        cx.spawn(async move |cx| {
            joined.await;
            cx.update(|cx| {
                cx.global_mut::<Workers>().0.remove(&id);
            });
        })
        .detach();
    }
}

#[derive(Default)]
struct Workers(HashMap<ThreadId, Shared<LocalBoxFuture<'static, ()>>>);

impl Global for Workers {}

pub(crate) fn on_quit(cx: &mut App, after: impl FnOnce() + 'static) {
    // GPUI clears windows before polling quit futures and allows only 200 ms
    // for asynchronous cleanup. Wait at quit even if a worker takes longer.
    let mut after = Some(after);
    cx.on_app_quit(move |cx| {
        let executor = cx.foreground_executor().clone();
        let workers = std::mem::take(&mut cx.default_global::<Workers>().0);
        let after = after.take();
        async move {
            executor.block_on(futures::future::join_all(workers.into_values()));
            if let Some(after) = after {
                after();
            }
        }
    })
    .detach();
}
