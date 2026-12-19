use std::{
    io,
    thread::{self, JoinHandle, ThreadId},
};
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

    pub(crate) fn id(&self) -> ThreadId {
        self.thread.thread().id()
    }
}
