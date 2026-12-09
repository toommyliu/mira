use std::{cell::RefCell, collections::HashMap, rc::Rc, sync::Arc};

use serde::Deserialize;
use serde_json::{Value, json};

use super::calls::Reply;
use crate::bridge::{CallError, Drained, Event, Queue, UnboundedSubscription};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Deserialize)]
#[serde(transparent)]
pub(crate) struct FeedId(pub(super) u64);

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(
    tag = "op",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub(crate) enum Request {
    Next { id: FeedId },
    Close { id: FeedId },
}

pub(crate) type Schedule = Arc<dyn Fn(async_task::Runnable) + Send + Sync>;

type Read = Box<dyn Fn(Event, &mut Vec<Value>)>;

pub(crate) struct Feed {
    events: UnboundedSubscription,
    read: Read,
    primed: Vec<Value>,
}

impl Feed {
    pub(super) fn new(
        events: UnboundedSubscription,
        read: impl Fn(Event, &mut Vec<Value>) + 'static,
    ) -> Self {
        Self {
            events,
            read: Box::new(read),
            primed: Vec::new(),
        }
    }

    pub(super) fn primed(self, primed: Vec<Value>) -> Self {
        Self { primed, ..self }
    }
}

async fn drain(events: UnboundedSubscription, read: Read, matches: Rc<Queue<Value>>) {
    let mut items = Vec::new();
    loop {
        for event in events.drain().await {
            read(event, &mut items);
            for item in items.drain(..) {
                matches.push(item);
            }
        }
    }
}

struct Open {
    matches: Rc<Queue<Value>>,
    _drain: async_task::Task<()>,
}

pub(crate) struct Feeds {
    schedule: Schedule,
    open: RefCell<HashMap<FeedId, Rc<Open>>>,
}

impl Feeds {
    pub(crate) fn new(schedule: Schedule) -> Self {
        Self {
            schedule,
            open: RefCell::default(),
        }
    }

    pub(super) fn open(&self, id: FeedId, feed: Feed) {
        let Feed {
            events,
            read,
            primed,
        } = feed;
        let matches = Rc::new(Queue::default());
        for item in primed {
            matches.push(item);
        }
        let schedule = self.schedule.clone();
        let (runnable, drain) =
            async_task::spawn_local(drain(events, read, matches.clone()), move |runnable| {
                schedule(runnable)
            });
        runnable.schedule();
        self.open.borrow_mut().insert(
            id,
            Rc::new(Open {
                matches,
                _drain: drain,
            }),
        );
    }
}

#[cfg(test)]
#[derive(Default)]
pub(crate) struct Tab(Arc<std::sync::Mutex<Vec<async_task::Runnable>>>);

#[cfg(test)]
impl Tab {
    pub(crate) fn feeds(&self) -> Feeds {
        let queued = Arc::downgrade(&self.0);
        Feeds::new(Arc::new(move |runnable| {
            if let Some(queued) = queued.upgrade() {
                queued.lock().unwrap().push(runnable);
            }
        }))
    }

    pub(crate) fn turn(&self) {
        loop {
            let queued = std::mem::take(&mut *self.0.lock().unwrap());
            if queued.is_empty() {
                return;
            }
            for runnable in queued {
                runnable.run();
            }
        }
    }
}

pub(super) async fn serve(feeds: &Feeds, request: Request) -> Reply {
    match request {
        Request::Next { id } => {
            let feed = feeds.open.borrow().get(&id).cloned();
            let Drained { events, lagged } = feed.ok_or(CallError::Closed)?.matches.drain().await;
            Ok(json!({ "items": events, "lagged": lagged }))
        }
        Request::Close { id } => {
            feeds.open.borrow_mut().remove(&id);
            Ok(Value::Null)
        }
    }
}
