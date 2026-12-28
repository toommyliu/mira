use std::{cell::RefCell, rc::Rc, sync::mpsc};

use super::{Inbox, Msg, Session};
use crate::worker::LocalTasks;

#[derive(Clone)]
pub(super) struct Executor {
    pub(super) inbox: Inbox,
    pub(super) local: Rc<LocalTasks>,
    tasks: Rc<RefCell<Vec<async_task::Task<()>>>>,
}

impl Executor {
    pub(super) fn new(inbox: Inbox) -> Self {
        let queue = inbox.clone();
        Self {
            inbox,
            local: LocalTasks::new(move |runnable| queue.post(Msg::Poll(runnable))),
            tasks: Rc::default(),
        }
    }

    pub(super) fn spawn_local(&self, future: impl Future<Output = ()> + 'static) {
        let task = self.local.spawn(future);
        let mut tasks = self.tasks.borrow_mut();
        tasks.retain(|task| !task.is_finished());
        tasks.push(task);
    }

    pub(super) fn spawn_when_ready(
        &self,
        bridge: &Session,
        task: impl Future<Output = ()> + 'static,
    ) {
        let bridge = bridge.clone();
        self.spawn_local(async move {
            bridge.ready().await;
            task.await
        });
    }

    pub(super) fn cancel_on_drop<'a>(&'a self, rx: &'a mpsc::Receiver<Msg>) -> Shutdown<'a> {
        Shutdown { executor: self, rx }
    }

    pub(super) fn cancel(&self, rx: &mpsc::Receiver<Msg>) {
        self.tasks.borrow_mut().clear();
        // A background wake can mark a local task scheduled before its runnable reaches the inbox.
        while !self.local.is_empty() {
            drop(rx.recv().expect("the executor holds an inbox sender"));
        }
    }
}

pub(super) struct Shutdown<'a> {
    executor: &'a Executor,
    rx: &'a mpsc::Receiver<Msg>,
}

impl Drop for Shutdown<'_> {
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

        let (session, rx) = crate::ruffle::Runtime::observed();
        let inbox = session.inbox.clone();
        let owner = thread::current().id();
        let paused = Arc::new(Barrier::new(2));
        let wake = paused.clone();
        let mut executor = Executor::new(inbox.clone());
        executor.local = LocalTasks::new(move |runnable| {
            if thread::current().id() != owner {
                wake.wait();
                wake.wait();
            }
            inbox.post(Msg::Poll(runnable));
        });
        let shutdown = executor.cancel_on_drop(&rx);
        let (send, dropped) = mpsc::channel();
        let report = Report(send);
        executor.spawn_local(async move {
            let _report = report;
            std::future::pending::<()>().await;
        });
        let Msg::Poll(first) = rx.try_recv().unwrap() else {
            panic!("expected the task to start");
        };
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
