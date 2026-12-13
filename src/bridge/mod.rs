mod decode;
mod game_action;
mod generated;
mod moves;
#[cfg(test)]
pub(crate) mod packet_bench;
pub(crate) mod packets;
#[cfg(test)]
mod state_tests;

use std::{
    cell::{Cell, OnceCell, RefCell},
    collections::VecDeque,
    future::poll_fn,
    rc::{Rc, Weak},
    sync::{self, Arc, Mutex, TryLockError},
    task::{Poll, Waker},
};

use crate::domain::state::{Session, TabState};
use ruffle_core::{
    Player,
    context::UpdateContext,
    external::{CallbackError, ExternalInterfaceProvider},
};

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
pub(crate) enum CallError {
    #[error("the loader hasn't registered {0}")]
    Unavailable(&'static str),
    #[error("Mira doesn't expose {0} to Skua scripts")]
    NotExposed(String),
    #[error("{0} ran before the loader was ready")]
    NotReady(&'static str),
    #[error("{callback} threw: {message}")]
    Threw {
        callback: &'static str,
        message: String,
    },
    #[error("Flash.{method}({path:?}) failed: {message}")]
    Flash {
        method: &'static str,
        path: String,
        message: String,
    },
    #[error("{0} was called while the player was running")]
    Reentrant(&'static str),
    #[error("the player has stopped")]
    Stopped,
    #[error("the subscription is closed")]
    Closed,
    #[error(transparent)]
    Decode(#[from] DecodeError),
    #[error(transparent)]
    Army(#[from] crate::army::ArmyError),
    #[error("{0}")]
    Refused(&'static str),
    #[error(transparent)]
    Profile(#[from] crate::domain::profiles::ProfileError),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("loader events were dropped because the subscriber fell behind")]
pub(crate) struct Lagged;

pub(crate) trait Loader {
    fn call(&self, callback: &'static str, args: Vec<Value>) -> Result<Value, CallError>;

    fn moves(&self) -> &Moves;

    fn state(&self) -> Option<&TabState> {
        None
    }
}

#[derive(Clone, Default)]
pub(crate) struct Bridge(Rc<Shared>);

#[derive(Default)]
struct Shared {
    player: RefCell<sync::Weak<Mutex<Player>>>,
    loaded: Cell<bool>,
    events: Events,
    moves: Moves,
    state: TabState,
}

impl Bridge {
    pub(crate) fn attach(&self, player: &Arc<Mutex<Player>>) {
        self.0.player.replace(Arc::downgrade(player));
    }

    pub(crate) fn detach(&self) {
        self.0.player.take();
        self.0.state.reset();
    }

    pub(crate) fn loaded(&self) -> bool {
        self.0.loaded.get()
    }

    pub(crate) async fn ready(&self) {
        if self.loaded() {
            return;
        }
        let loads = self.subscribe(|event| *event == Event::Loaded);
        while !self.loaded() {
            let _ = loads.next().await;
        }
    }

    pub(crate) fn subscribe(&self, wants: impl Fn(&Event) -> bool + 'static) -> Subscription {
        let mut subscription = self.0.events.subscribe(wants);
        subscription.session = Some(Rc::downgrade(&self.0.state.session()));
        subscription
    }

    pub(crate) fn subscribe_unbounded(
        &self,
        wants: impl Fn(&Event) -> bool + 'static,
    ) -> UnboundedSubscription {
        self.0.events.subscribe_unbounded(wants)
    }
}

#[derive(Default)]
pub(crate) struct Events {
    slots: RefCell<Vec<Weak<Mailbox>>>,
    deliveries: Cell<Vec<Rc<Mailbox>>>,
}

impl Events {
    pub(crate) fn subscribe(&self, wants: impl Fn(&Event) -> bool + 'static) -> Subscription {
        Subscription {
            mailbox: self.open(wants, MAILBOX_CAPACITY),
            session: None,
        }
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
            first: OnceCell::new(),
            queue: Queue::new(capacity),
        });
        let mut slots = self.slots.borrow_mut();
        if slots.len() == slots.capacity() {
            slots.retain(|slot| slot.strong_count() > 0);
        }
        slots.push(Rc::downgrade(&mailbox));
        mailbox
    }

    #[cfg(test)]
    pub(crate) fn subscribers(&self) -> usize {
        self.slots
            .borrow()
            .iter()
            .filter(|mailbox| mailbox.strong_count() > 0)
            .count()
    }

    pub(crate) fn publish(&self, event: &Event) {
        // Drop the slots borrow before filters run. Nested delivery gets its own buffer.
        let mut deliveries = self.deliveries.take();
        self.slots.borrow_mut().retain(|slot| {
            let Some(mailbox) = slot.upgrade() else {
                return false;
            };
            deliveries.push(mailbox);
            true
        });
        for mailbox in deliveries.drain(..) {
            mailbox.deliver(event);
        }
        self.deliveries.set(deliveries);
    }
}

impl Loader for Bridge {
    fn state(&self) -> Option<&TabState> {
        Some(&self.0.state)
    }

    fn call(&self, callback: &'static str, args: Vec<Value>) -> Result<Value, CallError> {
        let player = self.0.player.borrow().upgrade().ok_or(CallError::Stopped)?;
        let mut player = player.try_lock().map_err(|error| match error {
            TryLockError::WouldBlock => CallError::Reentrant(callback),
            TryLockError::Poisoned(_) => CallError::Stopped,
        })?;
        self.0.state.before_call(callback);
        player.mutate_with_update_context(|context| {
            let function = context
                .external_interface
                .get_callback(callback)
                .ok_or(CallError::Unavailable(callback))?;
            function
                .call_result(context, callback, args)
                .map_err(|error| match error {
                    CallbackError::NotReady => CallError::NotReady(callback),
                    CallbackError::Thrown(message) | CallbackError::ReplyConversion(message) => {
                        CallError::Threw { callback, message }
                    }
                })
        })
    }

    fn moves(&self) -> &Moves {
        &self.0.moves
    }
}

impl ExternalInterfaceProvider for Bridge {
    fn call_method(&self, _context: &mut UpdateContext<'_>, name: &str, args: &[Value]) -> Value {
        match Event::parse(name, args) {
            Ok(Some(event)) => {
                if event == Event::Loaded {
                    self.0.loaded.set(true);
                }
                self.publish(&event);
            }
            Ok(None) => tracing::debug!(callback = name, "unhandled loader call"),
            Err(error) => {
                if matches!(name, "onExtensionResponse" | "onConnection") {
                    self.0.state.reset();
                }
                tracing::warn!(%error, "couldn't read a loader event");
            }
        }
        Value::Undefined
    }

    fn on_callback_available(&self, name: &str) {
        tracing::trace!(callback = name, "loader callback registered");
    }

    fn get_id(&self) -> Option<String> {
        None
    }
}

impl Bridge {
    fn publish(&self, event: &Event) {
        self.0.state.observe(event);
        self.0.events.publish(event);
    }
}

pub(crate) struct Subscription {
    mailbox: Rc<Mailbox>,
    session: Option<Weak<Session>>,
}

impl Subscription {
    pub(crate) async fn expired(&self) {
        let session = match &self.session {
            Some(current) => match current.upgrade() {
                Some(session) => Some(session),
                None => return,
            },
            None => None,
        };
        Session::expired(session.as_deref()).await;
    }

    pub(crate) fn first_matching(self, select: impl Fn(&Event) -> bool + 'static) -> Self {
        let done = Cell::new(false);
        let first = move |event: &Event| {
            if done.get() || !select(event) {
                return false;
            }
            !done.replace(true)
        };
        assert!(self.mailbox.first.set(Box::new(first)).is_ok());
        self
    }

    pub(crate) async fn next(&self) -> Result<Event, Lagged> {
        self.mailbox.queue.next().await
    }

    pub(crate) async fn drain(&self) -> Drained {
        self.mailbox.queue.drain().await
    }

    pub(crate) fn try_drain(&self) -> Option<Drained> {
        self.mailbox.queue.try_drain()
    }

    pub(crate) fn clear(&self) {
        self.mailbox.queue.clear();
    }
}

pub(crate) struct UnboundedSubscription(Rc<Mailbox>);

impl UnboundedSubscription {
    pub(crate) fn pending(&self) -> usize {
        self.0.queue.len()
    }

    pub(crate) async fn drain(&self) -> Vec<Event> {
        self.0.queue.drain().await.events
    }
}

#[derive(Debug, PartialEq)]
pub(crate) struct Drained<T = Event> {
    pub(crate) events: Vec<T>,
    pub(crate) lagged: bool,
}

pub(crate) struct Queue<T>(RefCell<Queued<T>>);

struct Queued<T> {
    capacity: usize,
    items: VecDeque<T>,
    lagged: bool,
    waker: Option<Waker>,
}

impl<T> Default for Queue<T> {
    fn default() -> Self {
        Self::new(MAILBOX_CAPACITY)
    }
}

impl<T> Queue<T> {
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

    pub(crate) fn push(&self, item: T) {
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

    pub(crate) async fn next(&self) -> Result<T, Lagged> {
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

    pub(crate) async fn drain(&self) -> Drained<T> {
        poll_fn(|cx| match self.try_drain() {
            Some(drained) => Poll::Ready(drained),
            None => {
                self.0.borrow_mut().waker = Some(cx.waker().clone());
                Poll::Pending
            }
        })
        .await
    }

    pub(crate) fn try_drain(&self) -> Option<Drained<T>> {
        let mut state = self.0.borrow_mut();
        let lagged = std::mem::take(&mut state.lagged);
        (lagged || !state.items.is_empty()).then(|| Drained {
            events: state.items.drain(..).collect(),
            lagged,
        })
    }

    pub(crate) fn clear(&self) {
        let mut state = self.0.borrow_mut();
        state.items.clear();
        state.lagged = false;
    }
}

type Filter = Box<dyn Fn(&Event) -> bool>;

struct Mailbox {
    wants: Filter,
    first: OnceCell<Filter>,
    queue: Queue<Event>,
}

impl Mailbox {
    fn deliver(&self, event: &Event) {
        if (self.wants)(event) && self.first.get().is_none_or(|accept| accept(event)) {
            self.queue.push(event.clone());
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::{
        cell::RefCell,
        pin::pin,
        sync::atomic::{AtomicUsize, Ordering},
        task::{Context, Wake},
    };

    use ruffle_core::{PlayerBuilder, tag_utils::SwfMovie};
    use swf::avm1::types::{Action, DefineFunction, Push, Value as Avm1};

    use super::*;

    struct Recorder {
        calls: RefCell<Vec<(&'static str, Vec<Value>)>>,
        reply: Value,
        moves: Moves,
    }

    impl Loader for Recorder {
        fn call(&self, callback: &'static str, args: Vec<Value>) -> Result<Value, CallError> {
            self.calls.borrow_mut().push((callback, args));
            Ok(self.reply.clone())
        }

        fn moves(&self) -> &Moves {
            &self.moves
        }
    }

    fn replying(value: Value) -> Recorder {
        Recorder {
            calls: RefCell::default(),
            reply: value,
            moves: Moves::default(),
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
            Err(CallError::Decode(_))
        ));
        assert!(matches!(
            bank::get_slots(&replying(Value::Number(1.5))),
            Err(CallError::Decode(_))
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

    fn text(value: &str) -> &swf::SwfStr {
        swf::SwfStr::from_utf8_str(value)
    }

    fn push(values: Vec<Avm1<'_>>) -> Action<'_> {
        Action::Push(Push { values })
    }

    fn external_interface() -> [Action<'static>; 6] {
        [
            push(vec![Avm1::Str(text("flash"))]),
            Action::GetVariable,
            push(vec![Avm1::Str(text("external"))]),
            Action::GetMember,
            push(vec![Avm1::Str(text("ExternalInterface"))]),
            Action::GetMember,
        ]
    }

    fn bytes(actions: &[Action<'_>]) -> Vec<u8> {
        let mut output = Vec::new();
        let mut writer = swf::avm1::write::Writer::new(&mut output, 10);
        for action in actions {
            writer.write_action(action).unwrap();
        }
        output
    }

    fn calling<'a>(method: &'a str, mut args: Vec<Action<'a>>, count: i32) -> Vec<Action<'a>> {
        args.push(push(vec![Avm1::Int(count)]));
        args.extend(external_interface());
        args.extend([
            push(vec![Avm1::Str(text(method))]),
            Action::CallMethod,
            Action::Pop,
        ]);
        args
    }

    fn fixture_swf() -> Vec<u8> {
        let echo = bytes(&[
            push(vec![Avm1::Str(text("x"))]),
            Action::GetVariable,
            Action::Return,
        ]);
        let throw = bytes(&[push(vec![Avm1::Str(text("boom"))]), Action::Throw]);
        let raising = |event: &'static str, param: &'static str| {
            let mut raise = calling(
                "call",
                vec![
                    push(vec![Avm1::Str(text(param))]),
                    Action::GetVariable,
                    push(vec![Avm1::Str(text(event))]),
                ],
                2,
            );
            raise.extend([push(vec![Avm1::Bool(true)]), Action::Return]);
            bytes(&raise)
        };
        let raise = raising("onConnection", "status");
        let send = raising("onSmartFoxDebug", "line");
        let mut main = Vec::new();
        for (name, params, body) in [
            ("probe.echo", vec![text("x")], echo.as_slice()),
            ("probe.throw", vec![], throw.as_slice()),
            ("probe.raise", vec![text("status")], raise.as_slice()),
            ("probe.send", vec![text("line")], send.as_slice()),
        ] {
            main.push(Action::DefineFunction(DefineFunction {
                name: text(""),
                params,
                actions: body,
            }));
            main.extend(calling(
                "addCallback",
                vec![push(vec![Avm1::Null, Avm1::Str(text(name))])],
                3,
            ));
        }
        main.extend(calling(
            "call",
            vec![push(vec![Avm1::Str(text("onLoaded"))])],
            1,
        ));
        main.push(Action::Stop);
        let main = bytes(&main);
        let header = swf::Header {
            compression: swf::Compression::None,
            version: 10,
            stage_size: swf::Rectangle {
                x_min: swf::Twips::ZERO,
                x_max: swf::Twips::from_pixels(100.0),
                y_min: swf::Twips::ZERO,
                y_max: swf::Twips::from_pixels(100.0),
            },
            frame_rate: swf::Fixed8::from_f32(24.0),
            num_frames: 1,
        };
        let mut output = Vec::new();
        swf::write_swf(
            &header,
            &[swf::Tag::DoAction(&main), swf::Tag::ShowFrame],
            &mut output,
        )
        .unwrap();
        output
    }

    pub(crate) fn fixture() -> (Arc<Mutex<Player>>, Bridge) {
        let (player, bridge) = unloaded_fixture(&fixture_swf());
        player.lock().unwrap().run_frame();
        (player, bridge)
    }

    fn unloaded_fixture(bytes: &[u8]) -> (Arc<Mutex<Player>>, Bridge) {
        let movie =
            SwfMovie::from_data(bytes, "file:///mira/fixture.swf".into(), None, None).unwrap();
        let bridge = Bridge::default();
        let player = PlayerBuilder::new()
            .with_movie(movie)
            .with_external_interface(Box::new(bridge.clone()))
            .build();
        bridge.attach(&player);
        (player, bridge)
    }

    fn ready<T>(future: impl Future<Output = T>) -> Option<T> {
        match pin!(future).poll(&mut Context::from_waker(Waker::noop())) {
            Poll::Ready(value) => Some(value),
            Poll::Pending => None,
        }
    }

    fn connection(status: &str) -> Event {
        Event::Connection {
            status: status.into(),
        }
    }

    pub(crate) fn as3_fixture(source: &str, output: &str) -> (Arc<Mutex<Player>>, Bridge) {
        let sdk = std::env::var_os("AS3_SDK")
            .or_else(|| std::env::var_os("FLEX_HOME"))
            .unwrap();
        let status = std::process::Command::new(std::path::Path::new(&sdk).join("bin/mxmlc"))
            .args([
                &format!("-source-path={source},as3/src"),
                "-target-player=32.0",
                "-static-link-runtime-shared-libraries=true",
                "-default-frame-rate=1",
                &format!("-output={output}"),
                &format!("{source}/mira/Main.as"),
            ])
            .status()
            .unwrap();
        assert!(status.success());
        let (player, bridge) = unloaded_fixture(&std::fs::read(output).unwrap());
        player.lock().unwrap().run_frame();
        (player, bridge)
    }

    #[test]
    #[ignore = "requires AS3_SDK or FLEX_HOME with bin/mxmlc"]
    fn skua_scoped_reads_keep_the_original_rows_for_full_queries() {
        use serde_json::json;

        let (_player, bridge) = as3_fixture("as3/tests/reads", "target/skua-reads.swf");
        let world = json!({
            "strFrame":"Enter",
            "monsters":[
                {"objData":{"strFrame":"Enter","strMonFileName":"frog.swf","MonMapID":1},
                 "dataLeaf":{"strFrame":"r2","intHP":37,"intState":1}},
                {"objData":{"strFrame":"enter","MonMapID":2}},
                {"objData":{"strFrame":"r2","MonMapID":3}}
            ],
            "myAvatar":{"items":[
                {"ItemID":4,"sName":" Dust ","iQty":2,"sType":"Item","sDesc":"Full item"},
                {"ItemID":5,"sName":"Dust","iQty":3,"sType":"Class"}
            ]}
        });
        bridge.call("setWorld", vec![from_json(world)]).unwrap();
        let parse =
            |s: Option<String>| serde_json::from_str::<serde_json::Value>(&s.unwrap()).unwrap();
        let all = parse(skua::get_monsters(&bridge, None).unwrap());
        let here = parse(skua::get_monsters(&bridge, Some(true)).unwrap());
        assert_eq!(all.as_array().unwrap().len(), 3);
        assert_eq!(here, json!([all[0]]));
        assert_eq!(here[0]["intHP"], 37);
        assert_eq!(here[0]["strMonFileName"], "frog.swf");

        let path = "world.myAvatar.items";
        let rows = parse(skua::find_items_by_name(&bridge, path, "Dust", Some(true)).unwrap());
        assert_eq!(
            rows,
            json!([
                {"ItemID":4,"sName":" Dust ","iQty":2,"sType":"Item"},
                {"ItemID":5,"sName":"Dust","iQty":3,"sType":"Class"}
            ])
        );
        let full = parse(skua::find_items_by_id(&bridge, path, 4, None).unwrap());
        assert_eq!(full[0]["sDesc"], "Full item");
    }

    #[test]
    #[ignore = "requires AS3_SDK or FLEX_HOME with bin/mxmlc"]
    fn monster_rows_cross_the_bridge_only_for_the_requested_cell() {
        let (_player, bridge) = as3_fixture("as3/tests/reads", "target/monsters.swf");
        let world = serde_json::json!({"monsters": [
            {"objData": {}, "dataLeaf": {"MonMapID": 1, "strFrame": "Éa"}},
            null, {"objData": {}}, {"dataLeaf": {"MonMapID": 2}},
            {"objData": {}, "dataLeaf": {"MonMapID": 3, "strFrame": "éA"}},
            {"objData": {}, "dataLeaf": {"MonMapID": 4}},
            {"objData": {}, "dataLeaf": {"MonMapID": 5, "strFrame": "ÉA"}},
            {"objData": {}, "dataLeaf": {"MonMapID": 6, "strFrame": ""}},
            {"objData": {}, "dataLeaf": {"MonMapID": 7, "strFrame": "r1"}}
        ]});
        bridge.call("setWorld", vec![from_json(world)]).unwrap();
        let ids = |cell| {
            let rows = to_json(world::get_monsters(&bridge, cell).unwrap());
            rows.as_array()
                .unwrap()
                .iter()
                .map(|row| row["monMapId"].as_f64().unwrap())
                .collect::<Vec<_>>()
        };
        assert_eq!(ids(None), [1.0, 3.0, 4.0, 5.0, 6.0, 7.0]);
        assert_eq!(ids(Some("R1")), [7.0]);
        assert_eq!(ids(Some("")), [4.0, 6.0]);
        assert!(ids(Some("É")).is_empty());

        let matches = |cell| {
            crate::domain::world::monsters(&bridge, Some(cell))
                .unwrap()
                .into_iter()
                .map(|monster| monster.mon_map_id)
                .collect::<Vec<_>>()
        };
        assert_eq!(matches("ÉA"), [1.0, 5.0]);
        assert_eq!(matches("éa"), [3.0]);

        bridge
            .call("setCellCodeUnit", vec![Value::Number(f64::from(0xd800))])
            .unwrap();
        assert_eq!(matches("\u{fffd}"), [1.0]);
    }

    #[test]
    #[ignore = "requires AS3_SDK or FLEX_HOME with bin/mxmlc"]
    fn boost_reads_only_transfer_server_use_candidates_from_each_list() {
        use serde_json::json;

        let (_player, bridge) = as3_fixture("as3/tests/reads", "target/boosts.swf");
        let carried = json!([
            {"ItemID": 1, "sName": "Cape", "sType": "Cape", "sLink": "xpboost"},
            {"ItemID": 2, "sName": "XP", "sType": "sErVeRuSe", "sLink": "XPBoost::20", "iQty": 3}
        ]);
        let banked = json!([
            {"ItemID": 3, "sName": "Potion", "sType": "ServerUse", "sLink": "tonic", "iQty": 4},
            {"ItemID": 4, "sName": "Hat"}
        ]);
        let world = json!({"myAvatar": {"items": carried}, "bankinfo": {"BankArray": banked}});
        bridge.call("setWorld", vec![from_json(world)]).unwrap();
        assert_eq!(
            to_json(inventory::get_boost_candidates(&bridge).unwrap()),
            json!([{"itemId": 2.0, "name": "XP", "category": "sErVeRuSe", "link": "XPBoost::20", "quantity": 3.0}])
        );
        assert_eq!(
            to_json(bank::get_boost_candidates(&bridge).unwrap()),
            json!([{"itemId": 3.0, "name": "Potion", "category": "ServerUse", "link": "tonic", "quantity": 4.0}])
        );
    }

    #[test]
    #[ignore = "requires AS3_SDK or FLEX_HOME with bin/mxmlc"]
    fn animation_limiter_suppresses_combat_between_enter_frame_and_render() {
        let (player, bridge) = as3_fixture("as3/tests", "target/animation-limiter.swf");

        let attack = |command: &'static str| {
            bridge.call("attack", vec![command.into()]).unwrap();
            player.lock().unwrap().render();
            to_json(bridge.call("effects", vec![]).unwrap())
        };
        player.lock().unwrap().run_frame();
        assert_eq!(attack("ct"), serde_json::json!(["Idle", false, false]));
        assert_eq!(attack("cb"), serde_json::json!(["Idle", false, false]));
        bridge.call("resume", vec![]).unwrap();
        assert_eq!(attack("ct"), serde_json::json!(["Attack", true, true]));
    }

    #[test]
    fn calls_reach_loader_callbacks_and_report_their_failures() {
        let (_player, bridge) = fixture();
        assert!(bridge.loaded());
        assert_eq!(
            bridge.call("probe.echo", vec!["hello".into()]),
            Ok("hello".into())
        );
        assert_eq!(
            bridge.call("probe.throw", vec![]),
            Err(CallError::Threw {
                callback: "probe.throw",
                message: "boom".into()
            })
        );
        assert_eq!(
            bridge.call("probe.missing", vec![]),
            Err(CallError::Unavailable("probe.missing"))
        );
    }

    #[test]
    fn waiting_for_the_loader_ends_once_its_callbacks_are_registered() {
        let (player, bridge) = unloaded_fixture(&fixture_swf());
        let mut waiting = pin!(bridge.ready());
        let mut context = Context::from_waker(Waker::noop());
        assert_eq!(
            bridge.call("probe.echo", vec!["hello".into()]),
            Err(CallError::Unavailable("probe.echo"))
        );
        assert!(waiting.as_mut().poll(&mut context).is_pending());

        player.lock().unwrap().run_frame();
        assert!(waiting.poll(&mut context).is_ready());
        assert_eq!(
            bridge.call("probe.echo", vec!["hello".into()]),
            Ok("hello".into())
        );
        assert_eq!(ready(bridge.ready()), Some(()));
    }

    #[test]
    fn a_call_after_the_player_is_gone_reports_that_it_stopped() {
        let (player, bridge) = fixture();
        drop(player);
        assert_eq!(
            bridge.call("probe.echo", vec!["hello".into()]),
            Err(CallError::Stopped)
        );
    }

    #[test]
    fn events_raised_during_a_call_reach_matching_subscribers_in_order() {
        let (_player, bridge) = fixture();
        let connections = bridge.subscribe(|event| matches!(event, Event::Connection { .. }));
        let debug = bridge.subscribe(|event| matches!(event, Event::Debug { .. }));
        bridge
            .call("probe.raise", vec!["OnConnection".into()])
            .unwrap();
        bridge
            .call("probe.raise", vec!["OnConnectionLost".into()])
            .unwrap();
        assert_eq!(
            ready(connections.next()),
            Some(Ok(connection("OnConnection")))
        );
        assert_eq!(
            ready(connections.next()),
            Some(Ok(connection("OnConnectionLost")))
        );
        assert_eq!(ready(connections.next()), None);
        assert_eq!(ready(debug.next()), None);
    }

    #[test]
    fn a_move_the_game_sends_during_a_call_has_stopped_fights_when_the_call_returns() {
        let (_player, bridge) = fixture();
        let subscriber = bridge.clone();
        let mut landing = Box::pin(crate::domain::player::land_moves(
            bridge.clone(),
            move |wants| subscriber.subscribe(wants),
        ));
        assert!(
            landing
                .as_mut()
                .poll(&mut Context::from_waker(Waker::noop()))
                .is_pending()
        );
        let send = |packet: &str| {
            bridge
                .call(
                    "probe.send",
                    vec![format!("[Sending - STR]: {packet}\n").into()],
                )
                .unwrap();
        };
        send("%xt%zm%afk%1%true%");
        assert!(!bridge.moves().moving());
        send("%xt%zm%moveToCell%1%r2%Left%");
        assert!(bridge.moves().moving());
        drop(landing);
        assert!(!bridge.moves().moving());
    }

    #[test]
    fn a_subscriber_that_falls_behind_is_told_once_and_then_resumes() {
        let (_player, bridge) = fixture();
        let events = bridge.subscribe(|_| true);
        for _ in 0..=MAILBOX_CAPACITY {
            bridge.call("probe.raise", vec!["old".into()]).unwrap();
        }
        assert_eq!(ready(events.next()), Some(Err(Lagged)));
        assert_eq!(ready(events.next()), None);
        bridge.call("probe.raise", vec!["new".into()]).unwrap();
        assert_eq!(ready(events.next()), Some(Ok(connection("new"))));
    }

    #[test]
    fn draining_takes_everything_buffered_and_reports_a_fall_behind_once() {
        let (_player, bridge) = fixture();
        let events = bridge.subscribe(|_| true);
        assert_eq!(ready(events.drain()), None);
        for status in ["first", "second"] {
            bridge.call("probe.raise", vec![status.into()]).unwrap();
        }
        assert_eq!(
            ready(events.drain()),
            Some(Drained {
                events: vec![connection("first"), connection("second")],
                lagged: false
            })
        );
        for _ in 0..=MAILBOX_CAPACITY {
            bridge.call("probe.raise", vec!["old".into()]).unwrap();
        }
        bridge.call("probe.raise", vec!["new".into()]).unwrap();
        assert_eq!(
            ready(events.drain()),
            Some(Drained {
                events: vec![connection("new")],
                lagged: true
            })
        );
        assert_eq!(ready(events.drain()), None);
    }

    #[test]
    fn a_waiting_subscriber_is_woken_when_its_event_arrives() {
        struct Count(AtomicUsize);
        impl Wake for Count {
            fn wake(self: Arc<Self>) {
                self.0.fetch_add(1, Ordering::SeqCst);
            }
        }
        let (_player, bridge) = fixture();
        let events = bridge.subscribe(|event| matches!(event, Event::Connection { .. }));
        let count = Arc::new(Count(AtomicUsize::new(0)));
        let waker = Waker::from(count.clone());
        let mut next = pin!(events.next());
        assert!(
            next.as_mut()
                .poll(&mut Context::from_waker(&waker))
                .is_pending()
        );
        bridge
            .call("probe.raise", vec!["OnConnectionLost".into()])
            .unwrap();
        assert_eq!(count.0.load(Ordering::SeqCst), 1);
        assert_eq!(
            next.poll(&mut Context::from_waker(&waker)),
            Poll::Ready(Ok(connection("OnConnectionLost")))
        );
    }
}
