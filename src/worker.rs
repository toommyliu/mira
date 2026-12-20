use once_cell::sync::OnceCell;
use std::{
    io, panic,
    rc::Rc,
    sync::Arc,
    thread::{self, JoinHandle, ThreadId},
};
use tokio::{
    runtime::{Builder, Handle, Runtime},
    sync::oneshot,
};

#[derive(Default)]
pub(crate) struct AppIoRuntime(OnceCell<Runtime>);

impl AppIoRuntime {
    pub(crate) fn handle(&self) -> io::Result<Handle> {
        self.start(|| {
            Builder::new_multi_thread()
                .worker_threads(2)
                .thread_name("mira-app-io")
                .enable_all()
                .build()
        })
    }

    fn start(
        &self,
        build: impl FnOnce() -> io::Result<Runtime> + panic::UnwindSafe,
    ) -> io::Result<Handle> {
        let runtime = self.0.get_or_try_init(|| {
            panic::catch_unwind(build)
                .map_err(|_| io::Error::other("Couldn't start the app I/O runtime"))?
        })?;
        Ok(runtime.handle().clone())
    }
}

impl Drop for AppIoRuntime {
    fn drop(&mut self) {
        if let Some(runtime) = self.0.take() {
            runtime.shutdown_background();
        }
    }
}

pub(crate) struct LocalTasks {
    schedule: Arc<dyn Fn(async_task::Runnable) + Send + Sync>,
    active: Rc<()>,
}

impl LocalTasks {
    pub(crate) fn new(schedule: impl Fn(async_task::Runnable) + Send + Sync + 'static) -> Rc<Self> {
        Rc::new(Self {
            schedule: Arc::new(schedule),
            active: Rc::default(),
        })
    }

    pub(crate) fn is_empty(&self) -> bool {
        Rc::strong_count(&self.active) == 1
    }

    pub(crate) fn prepare(
        &self,
        future: impl Future<Output = ()> + 'static,
    ) -> (async_task::Runnable, async_task::Task<()>) {
        let active = self.active.clone();
        let schedule = self.schedule.clone();
        async_task::spawn_local(
            async move {
                let _active = active;
                future.await
            },
            move |runnable| schedule(runnable),
        )
    }

    pub(crate) fn spawn(&self, future: impl Future<Output = ()> + 'static) -> async_task::Task<()> {
        let (runnable, task) = self.prepare(future);
        runnable.schedule();
        task
    }
}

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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn app_io_retries_after_a_failed_runtime_start() {
        let io = AppIoRuntime::default();
        assert!(
            io.start(|| Err(io::Error::other("out of resources")))
                .is_err()
        );
        assert!(io.start(|| panic!("couldn't spawn worker")).is_err());
        let handle = io.handle().unwrap();
        assert_eq!(io.handle().unwrap().id(), handle.id());
    }

    #[test]
    fn app_io_keeps_driving_requests_while_a_caller_is_blocked() {
        use std::{sync::mpsc, time::Duration};

        let io = AppIoRuntime::default();
        let (send, receive) = mpsc::channel();
        let handle = io.handle().unwrap();
        let background = io.handle().unwrap();
        handle.block_on(async move {
            background.spawn(async move {
                tokio::time::sleep(Duration::from_millis(1)).await;
                send.send(Handle::current().id()).unwrap();
            });
            assert_eq!(
                receive.recv_timeout(Duration::from_secs(2)).unwrap(),
                Handle::current().id()
            );
        });
    }
}
