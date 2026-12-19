use std::{
    cell::RefCell,
    collections::HashMap,
    rc::{Rc, Weak},
    sync::Arc,
};

use serde::Deserialize;
use serde_json::{Map, Value};

use super::{
    calls::{CallResult, OperationError},
    events::Group,
};
use crate::{
    bridge::{Drained, Event, Queue, UnboundedSubscription},
    domain::events::GameEventKind,
};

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
    _source: Source,
}

enum Source {
    Single { _task: async_task::Task<()> },
    Events { _group: Rc<Group> },
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum Topic {
    Game(GameEventKind),
    Packets,
}

pub(crate) struct Feeds {
    schedule: Schedule,
    open: RefCell<HashMap<FeedId, Rc<Open>>>,
    groups: RefCell<HashMap<Topic, Weak<Group>>>,
}

impl Feeds {
    pub(crate) fn new(schedule: Schedule) -> Self {
        Self {
            schedule,
            open: RefCell::default(),
            groups: RefCell::default(),
        }
    }

    pub(super) fn spawn(&self, future: impl Future<Output = ()> + 'static) -> async_task::Task<()> {
        let schedule = self.schedule.clone();
        let (runnable, task) = async_task::spawn_local(future, move |runnable| schedule(runnable));
        runnable.schedule();
        task
    }

    pub(super) fn group(&self, topic: Topic, create: impl FnOnce() -> Group) -> Rc<Group> {
        let mut groups = self.groups.borrow_mut();
        let entry = groups.entry(topic).or_default();
        entry.upgrade().unwrap_or_else(|| {
            let group = Rc::new(create());
            *entry = Rc::downgrade(&group);
            group
        })
    }

    pub(super) fn open_events(&self, id: FeedId, group: Rc<Group>, matches: Rc<Queue<Value>>) {
        self.open.borrow_mut().insert(
            id,
            Rc::new(Open {
                matches,
                _source: Source::Events { _group: group },
            }),
        );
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
        let task = self.spawn(drain(events, read, matches.clone()));
        self.open.borrow_mut().insert(
            id,
            Rc::new(Open {
                matches,
                _source: Source::Single { _task: task },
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

pub(super) async fn serve(feeds: &Feeds, request: Request) -> CallResult {
    match request {
        Request::Next { id } => {
            let feed = feeds.open.borrow().get(&id).cloned();
            let Drained { events, lagged } =
                feed.ok_or(OperationError::Closed)?.matches.drain().await;
            Ok(Value::Object(Map::from_iter([
                ("items".into(), Value::Array(events)),
                ("lagged".into(), Value::Bool(lagged)),
            ])))
        }
        Request::Close { id } => {
            feeds.open.borrow_mut().remove(&id);
            Ok(Value::Null)
        }
    }
}
