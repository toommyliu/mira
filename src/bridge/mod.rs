mod boosts;
mod decode;
mod game_action;
#[expect(
    clippy::too_many_arguments,
    reason = "bindings add a loader to the exported game function's arguments"
)]
mod generated;
mod moves;
pub(crate) mod packets;
pub(crate) mod paths;
pub(crate) mod rows;
#[cfg(test)]
pub(crate) mod testing;

use std::{
    cell::{Cell, RefCell},
    collections::VecDeque,
    future::poll_fn,
    rc::{Rc, Weak},
    task::{Poll, Waker},
};

pub(crate) use boosts::BoostUses;
pub(crate) use decode::DecodeError;
use decode::{arg, decode};
pub(crate) use game_action::GameAction;
pub(crate) use generated::*;
pub(crate) use moves::Moves;
pub(crate) use packets::{Format, Interruption, Packet, Packets, Response};
pub(crate) use ruffle_core::external::Value;

pub(crate) fn from_json(json: serde_json::Value) -> Value {
    match json {
        serde_json::Value::Null => Value::Null,
        serde_json::Value::Bool(flag) => Value::Bool(flag),
        serde_json::Value::Number(number) => Value::Number(number.as_f64().unwrap_or(f64::NAN)),
        serde_json::Value::String(text) => Value::String(text),
        serde_json::Value::Array(items) => Value::List(items.into_iter().map(from_json).collect()),
        serde_json::Value::Object(fields) => Value::Object(
            fields
                .into_iter()
                .map(|(key, field)| (key, from_json(field)))
                .collect(),
        ),
    }
}

pub(crate) fn to_json(value: Value) -> serde_json::Value {
    match value {
        Value::Undefined | Value::Null => serde_json::Value::Null,
        Value::Bool(flag) => serde_json::Value::Bool(flag),
        Value::Number(number) => serde_json::Number::from_f64(number)
            .map_or(serde_json::Value::Null, serde_json::Value::Number),
        Value::String(text) => serde_json::Value::String(text),
        Value::List(items) => serde_json::Value::Array(items.into_iter().map(to_json).collect()),
        Value::Object(fields) => serde_json::Value::Object(
            fields
                .into_iter()
                .map(|(key, field)| (key, to_json(field)))
                .collect(),
        ),
    }
}

pub(crate) const MAILBOX_CAPACITY: usize = 256;

#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub(crate) enum BridgeError {
    #[error("the loader hasn't registered {0}")]
    Unavailable(&'static str),
    #[error("{0} ran before the loader was ready")]
    NotReady(&'static str),
    #[error("{callback} threw: {message}")]
    Threw {
        callback: &'static str,
        message: String,
    },
    #[error("{0} was called while the player was running")]
    Reentrant(&'static str),
    #[error("Lite doesn’t support {0}. Switch to regular Mira to use it.")]
    Unsupported(String),
    #[error("{0}")]
    Native(String),
    #[error("{0}")]
    BankUnavailable(String),
    #[error("the player has stopped")]
    Stopped,
    #[error(transparent)]
    Decode(#[from] DecodeError),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("loader events were dropped because the subscriber fell behind")]
pub(crate) struct Lagged;

pub(crate) trait Loader {
    fn call(&self, callback: &'static str, args: Vec<Value>) -> Result<Value, BridgeError>;

    fn moves(&self) -> &Moves;

    fn boost_uses(&self) -> &BoostUses;

    fn progress(&self) -> Option<tokio::sync::watch::Receiver<Result<(), BridgeError>>> {
        None
    }

    /// The character is still connected but its current map could not be loaded.
    fn failed_map(&self) -> bool {
        false
    }

    /// The connection and area a native client can reload, even after a failed map download.
    fn reloadable_room(&self) -> Option<(u64, mira_protocol::AreaId)> {
        None
    }

    fn bank_error(&self) -> Option<BridgeError> {
        None
    }

    fn purchase_receipt(&self) -> Option<mira_protocol::state::Receipt> {
        None
    }

    fn pickup_receipt(
        &self,
        _item: mira_protocol::ItemId,
    ) -> Option<mira_protocol::state::Receipt> {
        None
    }

    fn servers(&self) -> Option<Vec<mira_protocol::model::auth::Server>> {
        None
    }

    fn credentials(&self) -> Option<mira_protocol::model::auth::Credentials> {
        None
    }

    fn action_deadline(&self, _action: GameAction) -> Option<tokio::time::Instant> {
        None
    }
}

#[derive(Default)]
pub(crate) struct Events(RefCell<Vec<Weak<Mailbox>>>);

impl Events {
    pub(crate) fn subscribe(&self, wants: impl Fn(&Event) -> bool + 'static) -> Subscription {
        Subscription(self.open(wants, MAILBOX_CAPACITY))
    }

    pub(crate) fn subscribe_unbounded(
        &self,
        wants: impl Fn(&Event) -> bool + 'static,
    ) -> UnboundedSubscription {
        UnboundedSubscription(self.open(wants, usize::MAX))
    }

    fn open(&self, wants: impl Fn(&Event) -> bool + 'static, capacity: usize) -> Rc<Mailbox> {
        let mailbox = Rc::new(Mailbox {
            wants: Box::new(wants),
            queue: Queue::new(capacity),
            disconnected: Cell::new(false),
        });
        let mut mailboxes = self.0.borrow_mut();
        if mailboxes.len() == mailboxes.capacity() {
            mailboxes.retain(|mailbox| mailbox.strong_count() > 0);
        }
        mailboxes.push(Rc::downgrade(&mailbox));
        mailbox
    }

    #[cfg(test)]
    pub(crate) fn mailbox_capacity(&self) -> usize {
        self.0.borrow().capacity()
    }

    #[cfg(test)]
    pub(crate) fn subscribers(&self) -> usize {
        self.0
            .borrow()
            .iter()
            .filter(|mailbox| mailbox.strong_count() > 0)
            .count()
    }

    pub(crate) fn publish(&self, event: &Event) {
        let mailboxes: Vec<_> = {
            let mut mailboxes = self.0.borrow_mut();
            mailboxes.retain(|mailbox| mailbox.strong_count() > 0);
            mailboxes.iter().filter_map(Weak::upgrade).collect()
        };
        let disconnected = packets::disconnected(event);
        for mailbox in mailboxes {
            mailbox.deliver(event, disconnected);
        }
    }
}

pub(crate) struct Subscription(Rc<Mailbox>);

impl Subscription {
    pub(crate) async fn next(&self) -> Result<Event, Lagged> {
        self.0.queue.next().await
    }

    pub(crate) async fn drain(&self) -> Drained {
        self.0.queue.drain().await
    }

    pub(crate) fn try_drain(&self) -> Option<Drained> {
        self.0.queue.try_drain()
    }

    pub(crate) fn clear(&self) {
        self.0.queue.clear();
        self.0.disconnected.set(false);
    }

    pub(crate) fn saw_disconnect(&self) -> bool {
        self.0.disconnected.get()
    }
}

pub(crate) struct UnboundedSubscription(Rc<Mailbox>);

impl From<UnboundedSubscription> for Subscription {
    fn from(events: UnboundedSubscription) -> Self {
        Self(events.0)
    }
}

impl UnboundedSubscription {
    pub(crate) async fn next(&self) -> Event {
        self.0
            .queue
            .next()
            .await
            .expect("an unbounded subscription cannot lag")
    }

    pub(crate) fn pending(&self) -> usize {
        self.0.queue.len()
    }

    pub(crate) async fn drain(&self) -> Vec<Event> {
        self.0.queue.drain().await.events
    }
}

#[derive(Debug, PartialEq)]
pub(crate) struct Drained {
    pub(crate) events: Vec<Event>,
    pub(crate) lagged: bool,
}

struct Queue(RefCell<Queued>);

struct Queued {
    capacity: usize,
    items: VecDeque<Event>,
    lagged: bool,
    waker: Option<Waker>,
}

impl Queue {
    fn new(capacity: usize) -> Self {
        Self(RefCell::new(Queued {
            capacity,
            items: VecDeque::new(),
            lagged: false,
            waker: None,
        }))
    }

    fn len(&self) -> usize {
        self.0.borrow().items.len()
    }

    fn push(&self, item: Event) {
        let waker = {
            let mut state = self.0.borrow_mut();
            if state.items.len() == state.capacity {
                state.items.clear();
                state.lagged = true;
            } else {
                state.items.push_back(item);
            }
            state.waker.take()
        };
        if let Some(waker) = waker {
            waker.wake();
        }
    }

    async fn next(&self) -> Result<Event, Lagged> {
        poll_fn(|cx| {
            let mut state = self.0.borrow_mut();
            if std::mem::take(&mut state.lagged) {
                return Poll::Ready(Err(Lagged));
            }
            if let Some(item) = state.items.pop_front() {
                return Poll::Ready(Ok(item));
            }
            state.waker = Some(cx.waker().clone());
            Poll::Pending
        })
        .await
    }

    async fn drain(&self) -> Drained {
        poll_fn(|cx| match self.try_drain() {
            Some(drained) => Poll::Ready(drained),
            None => {
                self.0.borrow_mut().waker = Some(cx.waker().clone());
                Poll::Pending
            }
        })
        .await
    }

    fn try_drain(&self) -> Option<Drained> {
        let mut state = self.0.borrow_mut();
        let lagged = std::mem::take(&mut state.lagged);
        (lagged || !state.items.is_empty()).then(|| Drained {
            events: state.items.drain(..).collect(),
            lagged,
        })
    }

    fn clear(&self) {
        let mut state = self.0.borrow_mut();
        state.items.clear();
        state.lagged = false;
    }
}

struct Mailbox {
    wants: Box<dyn Fn(&Event) -> bool>,
    queue: Queue,
    // A bounded queue can lose the disconnect itself when it overflows.
    disconnected: Cell<bool>,
}

impl Mailbox {
    fn deliver(&self, event: &Event, disconnected: bool) {
        if (self.wants)(event) {
            if disconnected {
                self.disconnected.set(true);
            }
            self.queue.push(event.clone());
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    struct Recorder {
        calls: RefCell<Vec<(&'static str, Vec<Value>)>>,
        reply: Value,
        moves: Moves,
        boost_uses: BoostUses,
    }

    impl Loader for Recorder {
        fn call(&self, callback: &'static str, args: Vec<Value>) -> Result<Value, BridgeError> {
            self.calls.borrow_mut().push((callback, args));
            Ok(self.reply.clone())
        }

        fn moves(&self) -> &Moves {
            &self.moves
        }

        fn boost_uses(&self) -> &BoostUses {
            &self.boost_uses
        }
    }

    fn replying(value: Value) -> Recorder {
        Recorder {
            calls: RefCell::default(),
            reply: value,
            moves: Moves::default(),
            boost_uses: BoostUses::default(),
        }
    }

    #[test]
    #[expect(clippy::disallowed_methods, reason = "checks the generated arguments")]
    fn omitted_arguments_send_the_loader_defaults() {
        let loader = replying(Value::Bool(true));
        player::join_map(&loader, "battleon", None, None).unwrap();
        player::join_map(&loader, "battleon", Some("r2"), Some("Left")).unwrap();
        world::set_spawn_point(&loader, None, None).unwrap();
        shops::sell(&loader, Value::String("Sword".into()), None).unwrap();
        assert_eq!(
            loader.calls.into_inner(),
            vec![
                (
                    "player.joinMap",
                    vec!["battleon".into(), "Enter".into(), "Spawn".into()]
                ),
                (
                    "player.joinMap",
                    vec!["battleon".into(), "r2".into(), "Left".into()]
                ),
                ("world.setSpawnPoint", vec![Value::Null, Value::Null]),
                ("shops.sell", vec!["Sword".into(), Value::Number(-1.0)]),
            ]
        );
    }

    #[test]
    fn an_omitted_number_defaults_to_nan() {
        let loader = replying(Value::Bool(true));
        player::walk_to(&loader, 10, 20, None).unwrap();
        let calls = loader.calls.into_inner();
        assert!(matches!(
            calls.as_slice(),
            [("player.walkTo", args)] if matches!(
                args.as_slice(),
                [Value::Number(10.0), Value::Number(20.0), Value::Number(speed)] if speed.is_nan()
            )
        ));
    }

    #[test]
    fn game_actions_are_sent_with_the_game_spelling() {
        let loader = replying(Value::Bool(true));
        assert_eq!(
            world::is_action_available(&loader, GameAction::TryQuestComplete),
            Ok(true)
        );
        assert_eq!(
            loader.calls.into_inner(),
            [("world.isActionAvailable", vec!["tryQuestComplete".into()])]
        );
    }

    #[test]
    fn replies_decode_to_the_declared_type() {
        assert_eq!(auth::is_logged_in(&replying(Value::Bool(true))), Ok(true));
        assert_eq!(flash::get_conn_mc_text(&replying(Value::Null)), Ok(None));
        assert!(matches!(
            auth::is_logged_in(&replying(Value::String("yes".into()))),
            Err(BridgeError::Decode(_))
        ));
        assert!(matches!(
            bank::get_slots(&replying(Value::Number(1.5))),
            Err(BridgeError::Decode(_))
        ));
    }

    #[test]
    fn loader_events_parse_by_name() {
        assert_eq!(
            Event::parse("onConnection", &["OnConnectionLost".into()]),
            Ok(Some(Event::Connection {
                status: "OnConnectionLost".into()
            }))
        );
        assert_eq!(Event::parse("onLoaded", &[]), Ok(Some(Event::Loaded)));
        assert_eq!(Event::parse("somethingElse", &[]), Ok(None));
        assert!(Event::parse("onConnection", &[]).is_err());
    }
}
