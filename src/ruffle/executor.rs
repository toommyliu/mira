use std::{cell::RefCell, rc::Rc};

use super::{Inbox, Msg};

pub(super) type Tasks = Rc<RefCell<Vec<async_task::Task<()>>>>;

pub(super) fn schedule(inbox: &Inbox) -> impl Fn(async_task::Runnable) + Send + Sync + 'static {
    let inbox = inbox.clone();
    move |runnable| inbox.post(Msg::Poll(runnable))
}

pub(super) fn spawn(
    inbox: &Inbox,
    future: impl Future<Output = ()> + 'static,
) -> async_task::Task<()> {
    let (runnable, task) = async_task::spawn_local(future, schedule(inbox));
    runnable.schedule();
    task
}

#[derive(Clone)]
pub(super) struct Executor {
    pub(super) inbox: Inbox,
    pub(super) tasks: Tasks,
}

impl Executor {
    pub(super) fn new(inbox: Inbox) -> Self {
        Self {
            inbox,
            tasks: Tasks::default(),
        }
    }

    pub(super) fn spawn_local(&self, future: impl Future<Output = ()> + 'static) {
        let task = spawn(&self.inbox, future);
        let mut tasks = self.tasks.borrow_mut();
        tasks.retain(|task| !task.is_finished());
        tasks.push(task);
    }
}
