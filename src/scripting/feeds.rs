use std::{
    cell::RefCell,
    collections::HashMap,
    rc::{Rc, Weak},
};

#[cfg(test)]
use std::sync::Arc;

use serde::Deserialize;
use serde_json::{Map, Value};
use tokio::sync::Notify;

use super::{
    calls::{CallResult, OperationError},
    events::Group,
};
use crate::{
    bridge::{Event, MAILBOX_CAPACITY, UnboundedSubscription},
    domain::{counter_attack::Observer, events::GameEventKind},
    worker::LocalTasks,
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

#[derive(Default)]
struct Batch {
    items: Vec<Value>,
    lagged: bool,
}

pub(super) struct FeedQueue {
    pending: RefCell<Option<Batch>>,
    ready: Notify,
}

impl FeedQueue {
    pub(super) fn new() -> Rc<Self> {
        Rc::new(Self {
            pending: RefCell::new(Some(Batch::default())),
            ready: Notify::new(),
        })
    }

    pub(super) fn push(&self, item: Value) {
        let mut pending = self.pending.borrow_mut();
        let Some(batch) = pending.as_mut() else {
            return;
        };
        if batch.items.len() == MAILBOX_CAPACITY {
            batch.lagged = true;
            let lost = batch
                .items
                .drain(..)
                .chain([item])
                .find(|row| row["lost"] == true);
            batch.items.extend(lost);
            return;
        }
        batch.items.push(item);
        if batch.items.len() == 1 {
            drop(pending);
            self.ready.notify_waiters();
        }
    }

    async fn next(&self) -> Result<Batch, OperationError> {
        loop {
            {
                let mut pending = self.pending.borrow_mut();
                let batch = pending.as_mut().ok_or(OperationError::Closed)?;
                if batch.lagged || !batch.items.is_empty() {
                    return Ok(std::mem::take(batch));
                }
            }
            self.ready.notified().await;
        }
    }
}

async fn drain(events: UnboundedSubscription, read: Read, matches: Rc<FeedQueue>) {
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
    matches: Rc<FeedQueue>,
    source: Source,
}

impl Drop for Open {
    fn drop(&mut self) {
        self.matches.pending.take();
        self.matches.ready.notify_waiters();
    }
}

enum Source {
    Single {
        _task: async_task::Task<()>,
        counters: Option<Rc<Observer>>,
    },
    Events {
        _group: Rc<Group>,
    },
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum Topic {
    Game(GameEventKind),
    Packets,
}

pub(crate) struct Feeds {
    local: Rc<LocalTasks>,
    open: RefCell<HashMap<FeedId, Open>>,
    groups: RefCell<HashMap<Topic, Weak<Group>>>,
    counter_handler: RefCell<Weak<Observer>>,
}

impl Feeds {
    pub(crate) fn new(local: Rc<LocalTasks>) -> Self {
        Self {
            local,
            open: RefCell::default(),
            groups: RefCell::default(),
            counter_handler: RefCell::default(),
        }
    }

    pub(super) fn spawn(&self, future: impl Future<Output = ()> + 'static) -> async_task::Task<()> {
        self.local.spawn(future)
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

    pub(super) fn open_events(&self, id: FeedId, group: Rc<Group>, matches: Rc<FeedQueue>) {
        self.open.borrow_mut().insert(
            id,
            Open {
                matches,
                source: Source::Events { _group: group },
            },
        );
    }

    pub(super) fn protects_combat(&self) -> bool {
        self.counter_handler.borrow().strong_count() > 0
    }

    pub(super) fn watch_counters(
        &self,
        id: FeedId,
        protect: bool,
        watch: impl FnOnce(Rc<FeedQueue>) -> Option<Rc<Observer>>,
    ) -> Result<(), OperationError> {
        let mut open = self.open.borrow_mut();
        let Some(Open {
            matches,
            source: Source::Single { counters, .. },
        }) = open.get_mut(&id)
        else {
            return Err(OperationError::Closed);
        };
        *counters = watch(matches.clone());
        // Closing the run's event feed also releases its combat pause.
        *self.counter_handler.borrow_mut() = counters
            .as_ref()
            .filter(|_| protect)
            .map(Rc::downgrade)
            .unwrap_or_default();
        Ok(())
    }

    pub(super) fn open(&self, id: FeedId, feed: Feed) {
        let Feed {
            events,
            read,
            primed,
        } = feed;
        let matches = FeedQueue::new();
        for item in primed {
            matches.push(item);
        }
        let task = self.spawn(drain(events, read, matches.clone()));
        self.open.borrow_mut().insert(
            id,
            Open {
                matches,
                source: Source::Single {
                    _task: task,
                    counters: None,
                },
            },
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
        Feeds::new(LocalTasks::new(move |runnable| {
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
    Ok(match request {
        Request::Next { id } => reply!(serde_json::Value, {
            let matches = feeds
                .open
                .borrow()
                .get(&id)
                .ok_or(OperationError::Closed)?
                .matches
                .clone();
            let Batch { items, lagged } = matches.next().await?;
            Value::Object(Map::from_iter([
                ("items".into(), Value::Array(items)),
                ("lagged".into(), Value::Bool(lagged)),
            ]))
        }),
        Request::Close { id } => reply!((), {
            feeds.open.borrow_mut().remove(&id);
        }),
    })
}
