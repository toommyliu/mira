use std::{cell::RefCell, marker::PhantomData, rc::Rc, sync::mpsc};

use crate::worker::LocalTasks;

pub(crate) struct Executor<M: Send + 'static> {
    local: Rc<LocalTasks>,
    tasks: RefCell<Vec<async_task::Task<()>>>,
    message: PhantomData<fn(M)>,
}

impl<M: Send + 'static> Executor<M> {
    pub(crate) fn new(schedule: impl Fn(async_task::Runnable) + Send + Sync + 'static) -> Rc<Self> {
        Rc::new(Self {
            local: LocalTasks::new(schedule),
            tasks: RefCell::default(),
            message: PhantomData,
        })
    }

    pub(crate) fn local(&self) -> Rc<LocalTasks> {
        self.local.clone()
    }

    pub(crate) fn spawn_local(&self, future: impl Future<Output = ()> + 'static) {
        let task = self.local.spawn(future);
        let mut tasks = self.tasks.borrow_mut();
        tasks.retain(|task| !task.is_finished());
        tasks.push(task);
    }

    pub(crate) fn cancel_on_drop<'a>(&'a self, rx: &'a mpsc::Receiver<M>) -> Shutdown<'a, M> {
        Shutdown { executor: self, rx }
    }

    pub(crate) fn cancel(&self, rx: &mpsc::Receiver<M>) {
        self.tasks.borrow_mut().clear();
        // A background wake can mark a local task scheduled before its runnable reaches the inbox.
        while !self.local.is_empty() {
            drop(
                rx.recv()
                    .expect("executor channel closed with pending tasks"),
            );
        }
    }
}

pub(crate) struct Shutdown<'a, M: Send + 'static> {
    executor: &'a Executor<M>,
    rx: &'a mpsc::Receiver<M>,
}

impl<M: Send + 'static> Drop for Shutdown<'_, M> {
    fn drop(&mut self) {
        self.executor.cancel(self.rx);
    }
}

#[cfg(test)]
mod tests {
    use std::{
        sync::{Arc, Barrier},
        thread,
    };

    use super::*;

    #[test]
    fn shutdown_waits_for_a_background_wake_before_the_inbox_closes() {
        struct Report(mpsc::Sender<thread::ThreadId>);

        impl Drop for Report {
            fn drop(&mut self) {
                self.0.send(thread::current().id()).unwrap();
            }
        }

        struct Release(Arc<Barrier>);

        impl Drop for Release {
            fn drop(&mut self) {
                self.0.wait();
            }
        }

        let (inbox, rx) = mpsc::channel();
        let owner = thread::current().id();
        let paused = Arc::new(Barrier::new(2));
        let wake = paused.clone();
        let executor = Executor::new(move |runnable| {
            if thread::current().id() != owner {
                wake.wait();
                wake.wait();
            }
            inbox.send(runnable).unwrap();
        });
        let shutdown = executor.cancel_on_drop(&rx);
        let (send, dropped) = mpsc::channel();
        let report = Report(send);
        executor.spawn_local(async move {
            let _report = report;
            std::future::pending::<()>().await;
        });
        let first = rx.try_recv().unwrap();
        let waker = first.waker();
        first.run();
        let worker = thread::spawn(move || waker.wake());
        paused.wait();

        let release = Release(paused);
        executor.spawn_local(async move {
            let _release = release;
            panic!("shutdown polled a ready task");
        });
        drop(shutdown);
        worker.join().unwrap();
        assert_eq!(dropped.try_recv(), Ok(owner));
    }
}
