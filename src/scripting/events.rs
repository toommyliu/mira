use std::{
    cell::RefCell,
    rc::{Rc, Weak},
};

use serde::{Deserialize, Deserializer};
use serde_json::{Value, json};

use super::{
    calls::CallResult,
    feeds::{FeedId, Feeds, Topic},
};
use crate::{
    bridge::{Event, Loader, Queue, UnboundedSubscription, packets::disconnected},
    domain::{
        State,
        counter_attack::{CounterAttackChange, CounterAttacks, Observer},
        events::{GameEvent, GameEventKind, LoaderIdentity, TargetType},
        same_name,
    },
};

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(
    tag = "op",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub(crate) enum Request {
    Subscribe { id: FeedId, filter: Filter },
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub(crate) struct Filter {
    #[serde(rename = "type")]
    kind: GameEventKind,
    fields: Vec<(String, Field)>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(untagged)]
enum Field {
    Text(String),
    Flag(bool),
    Number {
        #[serde(deserialize_with = "decimal")]
        number: f64,
    },
    Null,
}

fn decimal<'de, D: Deserializer<'de>>(deserializer: D) -> Result<f64, D::Error> {
    String::deserialize(deserializer)?
        .parse()
        .map_err(serde::de::Error::custom)
}

impl Field {
    fn matches(&self, key: &str, event: &GameEvent) -> bool {
        use GameEvent::*;

        let text = |s: &str| matches!(self, Self::Text(wanted) if wanted == s);
        let identifier = |s: &str| matches!(self, Self::Text(wanted) if same_name(wanted, s));
        let flag = |b: bool| matches!(self, Self::Flag(wanted) if *wanted == b);
        let number = |n: f64| matches!(self, Self::Number { number } if *number == n);
        let null = matches!(self, Self::Null);
        match (key, event) {
            (
                "username",
                Afk { username, .. }
                | CellChanged { username, .. }
                | PlayerJoined { username, .. }
                | PlayerLeft { username, .. }
                | PlayerState { username, .. },
            ) => identifier(username),
            (
                "self",
                Afk { is_self, .. }
                | CellChanged { is_self, .. }
                | PlayerJoined { is_self, .. }
                | PlayerLeft { is_self, .. }
                | PlayerState { is_self, .. }
                | AuraAdded { is_self, .. }
                | AuraRemoved { is_self, .. },
            ) => flag(*is_self),
            ("state", PlayerState { state, .. }) => text(match state {
                State::Idle => "idle",
                State::Combat => "combat",
                State::Dead => "dead",
            }),
            ("afk", Afk { afk, .. }) => flag(*afk),
            ("zone", Zone { zone }) => text(zone),
            ("map", MapJoined { map }) => identifier(map),
            ("cell", CellChanged { cell, .. }) => identifier(cell),
            ("pad", CellChanged { pad, .. }) => identifier(pad),
            (
                "name",
                ItemDrop { name, .. }
                | ItemAdded { name, .. }
                | QuestCompleted { name, .. }
                | AuraAdded { name, .. }
                | AuraRemoved { name, .. },
            ) => identifier(name),
            ("itemId", ItemDrop { item_id, .. } | ItemAdded { item_id, .. }) => {
                number((*item_id).into())
            }
            ("quantity", ItemDrop { quantity, .. } | ItemAdded { quantity, .. }) => {
                number((*quantity).into())
            }
            ("temp", ItemAdded { temp, .. }) => flag(*temp),
            ("questId", QuestCompleted { quest_id, .. }) => number((*quest_id).into()),
            (
                "monMapId",
                MonsterDeath { mon_map_id }
                | MonsterRespawn { mon_map_id }
                | CounterAttackStart { mon_map_id }
                | CounterAttackStop { mon_map_id },
            ) => number(mon_map_id.0.into()),
            ("monMapId", Message { mon_map_id, .. }) => {
                mon_map_id.map_or(null, |id| number(id.0.into()))
            }
            ("text", Message { text: message, .. }) => text(message),
            ("targetType", AuraAdded { target_type, .. } | AuraRemoved { target_type, .. }) => {
                text(match target_type {
                    TargetType::Monster => "monster",
                    TargetType::Player => "player",
                })
            }
            ("targetId", AuraAdded { target_id, .. } | AuraRemoved { target_id, .. }) => {
                number((*target_id).into())
            }
            ("duration", AuraAdded { duration, .. }) => duration.map_or(null, number),
            ("icon", AuraAdded { icon, .. }) => icon.as_deref().map_or(null, text),
            _ => false,
        }
    }
}

struct Listener {
    fields: Vec<(String, Field)>,
    queue: Weak<Queue<Value>>,
    first_packet: usize,
}

impl Listener {
    fn matches(&self, row: &GameEvent) -> bool {
        self.fields
            .iter()
            .all(|(key, field)| field.matches(key, row))
    }
}

fn deliver<'a>(listeners: impl Iterator<Item = &'a Listener>, item: impl FnOnce() -> Value) {
    let mut queues = listeners.filter_map(|listener| listener.queue.upgrade());
    let Some(mut queue) = queues.next() else {
        return;
    };
    let item = item();
    for next in queues {
        queue.push(item.clone());
        queue = next;
    }
    queue.push(item);
}

pub(super) struct Group {
    source: Source,
    listeners: Rc<RefCell<Vec<Listener>>>,
}

enum Source {
    Packets {
        events: Rc<UnboundedSubscription>,
        _task: async_task::Task<()>,
    },
    Counters {
        attacks: CounterAttacks,
        _observer: Rc<Observer>,
    },
}

impl Source {
    fn next_packet(&self) -> usize {
        match self {
            Self::Packets { events, .. } => events.pending(),
            Self::Counters { attacks, .. } => attacks.next_packet(),
        }
    }
}

fn deliver_row(listeners: &[Listener], row: &GameEvent) {
    deliver(
        listeners.iter().filter(|listener| listener.matches(row)),
        || {
            #[cfg(test)]
            tests::CONVERSIONS.set(tests::CONVERSIONS.get() + 1);
            json!(row)
        },
    );
}

fn deliver_counter(
    listeners: &mut Vec<Listener>,
    kind: GameEventKind,
    packet: usize,
    change: CounterAttackChange,
) {
    listeners.retain(|listener| listener.queue.strong_count() > 0);
    let count = listeners.partition_point(|listener| listener.first_packet <= packet);
    let listeners = &listeners[..count];
    let (event_kind, row) = match change {
        CounterAttackChange::Start(mon_map_id) => (
            GameEventKind::CounterAttackStart,
            GameEvent::CounterAttackStart { mon_map_id },
        ),
        CounterAttackChange::Stop(mon_map_id) => (
            GameEventKind::CounterAttackStop,
            GameEvent::CounterAttackStop { mon_map_id },
        ),
        CounterAttackChange::Disconnected => {
            return deliver(listeners.iter(), || json!({ "lost": true }));
        }
    };
    if event_kind == kind {
        deliver_row(listeners, &row);
    }
}

async fn drain(
    events: Rc<UnboundedSubscription>,
    listeners: Rc<RefCell<Vec<Listener>>>,
    mut read: impl FnMut(&[Listener], Event),
) {
    loop {
        let batch = events.drain().await;
        let mut listeners = listeners.borrow_mut();
        listeners.retain(|listener| listener.queue.strong_count() > 0);
        for (index, event) in batch.into_iter().enumerate() {
            let count = listeners.partition_point(|listener| listener.first_packet <= index);
            if count > 0 {
                read(&listeners[..count], event);
            }
        }
        for listener in &mut *listeners {
            listener.first_packet = 0;
        }
    }
}

pub(super) fn serve(
    loader: &(impl Loader + Clone + 'static),
    subscribe: impl FnOnce(Box<dyn Fn(&Event) -> bool>) -> UnboundedSubscription,
    attacks: &CounterAttacks,
    feeds: &Feeds,
    request: Request,
) -> CallResult {
    let Request::Subscribe { id, filter } = request;
    let Filter { kind, mut fields } = filter;
    fields.retain(|(key, field)| match (key.as_str(), field) {
        ("type", Field::Text(name)) => {
            GameEventKind::deserialize(
                serde::de::value::StrDeserializer::<serde::de::value::Error>::new(name),
            )
            .ok()
                != Some(kind)
        }
        _ => true,
    });
    let group = feeds.group(Topic::Game(kind), || match kind {
        GameEventKind::CounterAttackStart | GameEventKind::CounterAttackStop => {
            let listeners = Rc::new(RefCell::new(Vec::new()));
            let observer = attacks.observe({
                let listeners = listeners.clone();
                move |packet, change| {
                    deliver_counter(&mut listeners.borrow_mut(), kind, packet, change)
                }
            });
            Group {
                listeners,
                source: Source::Counters {
                    attacks: attacks.clone(),
                    _observer: observer,
                },
            }
        }
        _ => {
            let events = subscribe(Box::new(move |event| kind.wants(event)));
            let loader = loader.clone();
            let mut rows = Vec::new();
            Group::packets(feeds, events, move |active, event| {
                if kind.needs_connection() && disconnected(&event) {
                    return deliver(active.iter(), || json!({ "lost": true }));
                }
                kind.read(&event, &LoaderIdentity(&loader), &mut rows);
                #[cfg(test)]
                tests::ROWS.set(tests::ROWS.get() + rows.len());
                for row in rows.drain(..) {
                    deliver_row(active, &row);
                }
            })
        }
    });
    let matches = group.listen(fields);
    feeds.open_events(id, group, matches);
    Ok(Value::Null)
}

pub(super) fn open_packets(
    feeds: &Feeds,
    id: FeedId,
    subscribe: impl FnOnce() -> UnboundedSubscription,
    read: fn(Event) -> Option<Value>,
) {
    let group = feeds.group(Topic::Packets, || {
        Group::packets(feeds, subscribe(), move |active, event| {
            if let Some(item) = read(event) {
                deliver(active.iter(), || item);
            }
        })
    });
    let matches = group.listen(Vec::new());
    feeds.open_events(id, group, matches);
}

impl Group {
    fn packets(
        feeds: &Feeds,
        events: UnboundedSubscription,
        read: impl FnMut(&[Listener], Event) + 'static,
    ) -> Self {
        let listeners = Rc::new(RefCell::new(Vec::new()));
        let events = Rc::new(events);
        let task = feeds.spawn(drain(events.clone(), listeners.clone(), read));
        Self {
            source: Source::Packets {
                events,
                _task: task,
            },
            listeners,
        }
    }

    fn listen(&self, fields: Vec<(String, Field)>) -> Rc<Queue<Value>> {
        let matches = Rc::new(Queue::default());
        let mut listeners = self.listeners.borrow_mut();
        if listeners.len() == listeners.capacity() {
            listeners.retain(|listener| listener.queue.strong_count() > 0);
        }
        listeners.push(Listener {
            fields,
            queue: Rc::downgrade(&matches),
            first_packet: self.source.next_packet(),
        });
        matches
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::*;
    use crate::{
        automation::packet_bench::FIGHT,
        bridge::{BridgeError, Events, Moves, Value as Flash},
        domain::{
            CombatCooldown, counter_attack, events::own_state, testing::FakeLoader, world::MonMapId,
        },
        scripting::feeds::{self, Tab},
    };

    thread_local! {
        pub(super) static ROWS: Cell<usize> = const { Cell::new(0) };
        pub(super) static CONVERSIONS: Cell<usize> = const { Cell::new(0) };
    }

    #[derive(Clone, Default)]
    struct Offline(Rc<Moves>);

    impl Loader for Offline {
        fn call(&self, callback: &'static str, _: Vec<Flash>) -> Result<Flash, BridgeError> {
            panic!("{callback} was called");
        }

        fn moves(&self) -> &Moves {
            &self.0
        }
    }

    fn subscribe(
        loader: &(impl Loader + Clone + 'static),
        events: &Events,
        feeds: &Feeds,
        id: u64,
        kind: &str,
        fields: Value,
    ) {
        let request = serde_json::from_value(json!({
            "op": "subscribe", "id": id, "filter": { "type": kind, "fields": fields }
        }))
        .unwrap();
        assert_eq!(
            serve(
                loader,
                |wants| events.subscribe_unbounded(wants),
                &CounterAttacks::default(),
                feeds,
                request,
            ),
            Ok(Value::Null)
        );
    }

    async fn next(feeds: &Feeds, id: u64) -> Value {
        tokio::time::timeout(
            std::time::Duration::from_secs(1),
            feeds::serve(feeds, feeds::Request::Next { id: FeedId(id) }),
        )
        .await
        .unwrap()
        .unwrap()
    }

    fn check_fields(kind: GameEventKind, row: &GameEvent) {
        let encoded = json!(row);
        assert_eq!(
            serde_json::from_value::<GameEventKind>(encoded["type"].clone()).unwrap(),
            kind
        );
        assert!(!Field::Null.matches("unknown", row));
        for (key, value) in encoded.as_object().unwrap() {
            if key == "type" {
                continue;
            }
            if let Some(text) = value.as_str() {
                let identifier =
                    matches!(key.as_str(), "username" | "name" | "map" | "cell" | "pad");
                for variant in [
                    text.to_lowercase(),
                    text.to_uppercase(),
                    format!(" {text} "),
                ] {
                    let expected = identifier || variant == text;
                    let field = Field::Text(variant);
                    assert_eq!(
                        field.matches(key, row),
                        expected,
                        "{kind:?}.{key} {field:?} against {value}"
                    );
                }
            }
            for candidate in [
                value.clone(),
                Value::Null,
                json!(-1),
                json!("Elan"),
                json!(true),
                json!(false),
            ] {
                let input = match &candidate {
                    Value::Number(n) => json!({ "number": n.to_string() }),
                    _ => candidate.clone(),
                };
                let field: Field = serde_json::from_value(input).unwrap();
                assert_eq!(
                    field.matches(key, row),
                    &candidate == value,
                    "{kind:?}.{key} {field:?} against {value}"
                );
            }
        }
    }

    #[test]
    fn filters_match_each_event_field_as_scripts_receive_it() {
        use GameEvent::*;

        for kind in [
            GameEventKind::MonsterDeath,
            GameEventKind::ItemDrop,
            GameEventKind::Afk,
            GameEventKind::Zone,
            GameEventKind::MapJoined,
            GameEventKind::CellChanged,
            GameEventKind::PlayerJoined,
            GameEventKind::PlayerLeft,
            GameEventKind::Logout,
            GameEventKind::PlayerState,
            GameEventKind::MonsterRespawn,
            GameEventKind::CounterAttackStart,
            GameEventKind::CounterAttackStop,
            GameEventKind::AuraAdded,
            GameEventKind::AuraRemoved,
            GameEventKind::Message,
            GameEventKind::ItemAdded,
            GameEventKind::QuestCompleted,
        ] {
            let mut row = match kind {
                GameEventKind::MonsterDeath => MonsterDeath {
                    mon_map_id: MonMapId(4),
                },
                GameEventKind::ItemDrop => ItemDrop {
                    item_id: 70,
                    name: "Zhenzhu Shé".into(),
                    quantity: 3,
                },
                GameEventKind::Afk => Afk {
                    username: "player1".into(),
                    is_self: false,
                    afk: true,
                },
                GameEventKind::Zone => Zone { zone: "A".into() },
                GameEventKind::MapJoined => MapJoined {
                    map: "battleon".into(),
                },
                GameEventKind::CellChanged => CellChanged {
                    username: "player1".into(),
                    is_self: true,
                    cell: "Enter".into(),
                    pad: "Spawn".into(),
                },
                GameEventKind::PlayerJoined => PlayerJoined {
                    username: "player2".into(),
                    is_self: false,
                },
                GameEventKind::PlayerLeft => PlayerLeft {
                    username: "player3".into(),
                    is_self: false,
                },
                GameEventKind::Logout => Logout,
                GameEventKind::PlayerState => PlayerState {
                    username: "player1".into(),
                    is_self: true,
                    state: State::Idle,
                },
                GameEventKind::MonsterRespawn => MonsterRespawn {
                    mon_map_id: MonMapId(7),
                },
                GameEventKind::CounterAttackStart => CounterAttackStart {
                    mon_map_id: MonMapId(2),
                },
                GameEventKind::CounterAttackStop => CounterAttackStop {
                    mon_map_id: MonMapId(2),
                },
                GameEventKind::AuraAdded => AuraAdded {
                    name: "Élan".into(),
                    target_type: TargetType::Monster,
                    target_id: 4,
                    is_self: false,
                    duration: Some(3.5),
                    icon: Some("buff".into()),
                },
                GameEventKind::AuraRemoved => AuraRemoved {
                    name: "Shield".into(),
                    target_type: TargetType::Player,
                    target_id: 5,
                    is_self: true,
                },
                GameEventKind::Message => Message {
                    text: "Listen.".into(),
                    mon_map_id: Some(MonMapId(2)),
                },
                GameEventKind::ItemAdded => ItemAdded {
                    item_id: 87,
                    name: "Branch".into(),
                    quantity: 2,
                    temp: true,
                },
                GameEventKind::QuestCompleted => QuestCompleted {
                    quest_id: 6552,
                    name: "Power Up".into(),
                },
            };
            check_fields(kind, &row);
            match &mut row {
                Message { mon_map_id, .. } => *mon_map_id = None,
                AuraAdded { duration, icon, .. } => {
                    *duration = None;
                    *icon = None;
                }
                _ => continue,
            }
            check_fields(kind, &row);
        }
    }

    mod counter_attacks;

    #[tokio::test]
    async fn player_state_listeners_share_rows_and_only_convert_matches() {
        for overlap in [false, true] {
            let loader = Rc::new(FakeLoader::new(|callback, _| match callback {
                "flash.getGameObjectS" => Ok(Flash::from(r#""Player1""#.to_owned())),
                _ => panic!("{callback}"),
            }));
            let events = Events::default();
            let tab = Tab::default();
            let feeds = tab.feeds();
            for id in 0..8 {
                let player = if overlap { id % 4 } else { id };
                let state = if overlap { "combat" } else { "dead" };
                subscribe(
                    &loader,
                    &events,
                    &feeds,
                    id,
                    "playerState",
                    json!([["username", format!("player{player}")], ["state", state]]),
                );
            }
            tab.turn();
            let players: serde_json::Map<_, _> = (0..12)
                .map(|id| (format!("player{id}"), json!({ "intState": 2 })))
                .collect();
            let packet =
                json!({ "type": "json", "dataObj": { "cmd": "ct", "p": players } }).to_string();
            ROWS.set(0);
            CONVERSIONS.set(0);
            events.publish(&Event::ExtensionResponse {
                packet: packet.into(),
            });
            tab.turn();
            assert_eq!(events.subscribers(), 1);
            assert_eq!(ROWS.get(), 12);
            assert_eq!(CONVERSIONS.get(), if overlap { 4 } else { 0 });
            assert_eq!(loader.total_calls(), 1);
            for id in 0..8 {
                if overlap {
                    let player = id % 4;
                    let reply = next(&feeds, id).await;
                    assert_eq!(
                        reply,
                        json!({
                            "lagged": false, "items": [{
                                "type": "playerState", "username": format!("player{player}"),
                                "self": player == 1, "state": "combat"
                            }]
                        })
                    );
                } else {
                    assert!(futures::poll!(std::pin::pin!(next(&feeds, id))).is_pending());
                }
                feeds::serve(&feeds, feeds::Request::Close { id: FeedId(id) })
                    .await
                    .unwrap();
            }
            tab.turn();
            assert_eq!(events.subscribers(), 0);
            events.publish(&Event::ExtensionResponse {
                packet: FIGHT.into(),
            });
            tab.turn();
            assert_eq!(loader.total_calls(), 1);
            assert_eq!(ROWS.get(), 12);
        }
    }

    #[tokio::test]
    async fn item_listeners_share_short_row_lookups_before_filtering() {
        let loader = Rc::new(FakeLoader::new(|callback, args| {
            let [Flash::Object(selector)] = args else {
                panic!("missing selector")
            };
            let id = &selector["itemId"];
            Ok(match (callback, id) {
                ("tempInventory.getItem", Flash::Number(7.0)) => {
                    crate::domain::testing::value(json!({
                        "itemId": 7, "name": "Frog Tooth", "quantity": 9
                    }))
                }
                ("inventory.getItem", Flash::Number(8.0)) => crate::domain::testing::value(json!({
                    "itemId": 8, "name": "Blade"
                })),
                ("inventory.getItem", Flash::Number(9.0)) => Flash::Null,
                _ => panic!("unexpected {callback} {args:?}"),
            })
        }));
        let events = Events::default();
        let tab = Tab::default();
        let feeds = tab.feeds();
        subscribe(&loader, &events, &feeds, 1, "itemAdded", json!([]));
        subscribe(
            &loader,
            &events,
            &feeds,
            2,
            "itemAdded",
            json!([["temp", true]]),
        );
        for (id, row) in [
            ("7", json!({"ItemID": 7, "sName": "Frog Tooth", "bTemp": 1})),
            ("7", json!({"iQty": 2})),
            ("7", json!({"ItemID": "7", "iQty": 6})),
            ("8", json!({"bTemp": 0})),
            ("9", json!({"bBank": 1, "sName": "Banked"})),
            (
                "10",
                json!({"bBank": 1, "sType": "Class", "sName": "Mage", "bTemp": 0}),
            ),
        ] {
            events.publish(&Event::ExtensionResponse {
                packet: json!({"type":"json","dataObj":{"cmd":"addItems", "items":{id:row}}})
                    .to_string()
                    .into(),
            });
        }
        tab.turn();
        let tooth = |quantity| json!({"type":"itemAdded", "itemId":7, "name":"Frog Tooth", "quantity":quantity, "temp":true});
        let temp = [tooth(1), tooth(2), tooth(6)];
        assert_eq!(next(&feeds, 2).await["items"], json!(temp));
        assert_eq!(
            next(&feeds, 1).await["items"],
            json!([
                temp[0], temp[1], temp[2],
                {"type":"itemAdded","itemId":8,"name":"Blade","quantity":1,"temp":false},
                {"type":"itemAdded","itemId":10,"name":"Mage","quantity":1,"temp":false}
            ])
        );
        assert_eq!(loader.total_calls(), 4);
    }

    #[tokio::test]
    async fn listeners_only_receive_packets_published_after_they_join() {
        let events = Events::default();
        let tab = Tab::default();
        let feeds = tab.feeds();
        let listen = |id| {
            subscribe(
                &Offline::default(),
                &events,
                &feeds,
                id,
                "monsterDeath",
                json!([]),
            )
        };
        let death = |id: i32| events.publish(&ct(json!({ id.to_string(): { "intState": 0 } })));
        listen(1);
        death(1);
        listen(2);
        death(2);
        listen(3);
        death(3);
        tab.turn();
        death(4);
        tab.turn();
        for id in 1..=3 {
            let items: Vec<_> = (id..=4)
                .map(|mon| json!({ "type": "monsterDeath", "monMapId": mon }))
                .collect();
            assert_eq!(
                next(&feeds, id).await,
                json!({ "items": items, "lagged": false })
            );
        }
    }

    #[tokio::test(start_paused = true)]
    async fn fight_subscribers_share_identity_reads() {
        for pairs in 0..=2 {
            let loader = Rc::new(FakeLoader::new(|callback, _| match callback {
                "flash.getGameObjectS" => Ok(Flash::from(r#""Player1""#.to_owned())),
                "player.getUserId" => Ok(Flash::Number(1.0)),
                _ => panic!("{callback}"),
            }));
            let events = Events::default();
            let cooldown = events.subscribe(CombatCooldown::wants);
            let counter = events.subscribe(counter_attack::wants);
            let tab = Tab::default();
            let feeds = tab.feeds();
            for pair in 0..pairs {
                for (id, kind, fields) in [
                    (
                        2 * pair,
                        "playerState",
                        json!([["self", true], ["state", "dead"]]),
                    ),
                    (2 * pair + 1, "auraAdded", json!([["self", true]])),
                ] {
                    subscribe(&loader, &events, &feeds, id, kind, fields);
                }
            }
            tab.turn();
            events.publish(&Event::ExtensionResponse {
                packet: FIGHT.into(),
            });
            assert_eq!(loader.total_calls(), 0);
            assert_eq!(
                own_state(&cooldown.next().await.unwrap(), &LoaderIdentity(&loader)),
                Some(State::Combat)
            );
            assert!(
                counter_attack::signals(&counter.next().await.unwrap(), &LoaderIdentity(&loader))
                    .is_empty()
            );
            tab.turn();
            assert_eq!(loader.count("flash.getGameObjectS"), 1);
            assert_eq!(loader.count("player.getUserId"), usize::from(pairs > 0));

            events.publish(&Event::ExtensionResponse {
                packet: r#"{"type":"json","dataObj":{"cmd":"ct","p":{"player1":{"intState":0}}}}"#
                    .into(),
            });
            tab.turn();
            for pair in 0..pairs {
                assert_eq!(
                    next(&feeds, 2 * pair).await,
                    json!({
                        "lagged": false, "items": [{
                            "type": "playerState", "username": "player1", "self": true, "state": "dead"
                        }]
                    })
                );
                assert_eq!(
                    next(&feeds, 2 * pair + 1).await,
                    json!({
                        "lagged": false, "items": [{
                            "type": "auraAdded", "name": "Focus", "targetType": "player",
                            "targetId": 1, "self": true, "duration": 5.0, "icon": null
                        }]
                    })
                );
            }
            assert_eq!(loader.total_calls(), if pairs > 0 { 3 } else { 1 });
        }
    }

    #[tokio::test]
    async fn a_filtered_aura_feed_batches_exact_matches_in_packet_order() {
        let events = Events::default();
        let tab = Tab::default();
        let feeds = tab.feeds();
        subscribe(
            &Offline::default(),
            &events,
            &feeds,
            1,
            "auraAdded",
            json!([["targetType", "monster"], ["self", false],
                ["duration", { "number": "3.9999999999999996" }], ["icon", null]]),
        );
        tab.turn();
        events.publish(&Event::ExtensionResponse {
            packet: json!({ "type": "json", "dataObj": { "cmd": "ct", "a": [{
                "cmd": "aura+", "tInf": "m:4", "auras": [
                    { "nam": "First", "dur": "3.9999999999999996" },
                    { "nam": "Wrong duration", "dur": 4 },
                    { "nam": "Wrong icon", "dur": "3.9999999999999996", "icon": "buff" },
                    { "nam": "Last", "dur": "3.9999999999999996" },
                ]
            }] } })
            .to_string()
            .into(),
        });
        tab.turn();
        let aura = |name| {
            json!({
                "type": "auraAdded", "name": name, "targetType": "monster", "targetId": 4,
                "self": false, "duration": 3.9999999999999996, "icon": null
            })
        };
        assert_eq!(
            next(&feeds, 1).await,
            json!({ "lagged": false, "items": [aura("First"), aura("Last")] })
        );
    }

    fn ct(monsters: Value) -> Event {
        Event::ExtensionResponse {
            packet: json!({ "type": "json", "dataObj": { "cmd": "ct", "m": monsters } })
                .to_string()
                .into(),
        }
    }

    #[tokio::test]
    async fn a_match_survives_unrelated_packets_that_arrive_before_the_script_pulls() {
        let events = Events::default();
        let tab = Tab::default();
        let feeds = tab.feeds();
        subscribe(
            &Offline::default(),
            &events,
            &feeds,
            1,
            "monsterDeath",
            json!([["monMapId", { "number": "4" }]]),
        );
        tab.turn();
        events.publish(&ct(json!({ "4": { "intState": 0, "intHP": 0 } })));
        for _ in 0..256 {
            events.publish(&ct(json!({ "2": { "intState": 2, "intHP": 500 } })));
        }
        tab.turn();
        assert_eq!(
            next(&feeds, 1).await,
            json!({ "lagged": false, "items": [{ "type": "monsterDeath", "monMapId": 4 }] })
        );
    }

    #[tokio::test]
    async fn only_the_listener_with_too_many_matches_reports_lag() {
        let events = Events::default();
        let tab = Tab::default();
        let feeds = tab.feeds();
        subscribe(
            &Offline::default(),
            &events,
            &feeds,
            1,
            "monsterDeath",
            json!([]),
        );
        subscribe(
            &Offline::default(),
            &events,
            &feeds,
            2,
            "monsterDeath",
            json!([["monMapId", { "number": "4" }]]),
        );
        tab.turn();
        for id in 0..=256 {
            events.publish(&ct(json!({ id.to_string(): { "intState": 0 } })));
        }
        events.publish(&ct(json!({ "9999": { "intState": 0 } })));
        tab.turn();
        assert_eq!(
            next(&feeds, 1).await,
            json!({ "lagged": true, "items": [{ "type": "monsterDeath", "monMapId": 9999 }] })
        );
        assert_eq!(
            next(&feeds, 2).await,
            json!({ "lagged": false, "items": [{ "type": "monsterDeath", "monMapId": 4 }] })
        );
    }

    #[tokio::test]
    async fn losing_the_connection_is_the_logout_event_and_ends_every_other_kind() {
        let events = Events::default();
        let tab = Tab::default();
        let feeds = tab.feeds();
        let loader = Offline::default();
        subscribe(&loader, &events, &feeds, 1, "logout", json!([]));
        subscribe(
            &loader,
            &events,
            &feeds,
            2,
            "zone",
            json!([["zone", "left"]]),
        );
        subscribe(&loader, &events, &feeds, 3, "zone", json!([]));
        subscribe(
            &loader,
            &events,
            &feeds,
            4,
            "logout",
            json!([["type", "logout"]]),
        );
        subscribe(
            &loader,
            &events,
            &feeds,
            5,
            "logout",
            json!([["type", "zone"]]),
        );
        tab.turn();
        events.publish(&Event::Connection {
            status: "OnConnectionLost".into(),
        });
        tab.turn();
        for id in [1, 4] {
            assert_eq!(
                next(&feeds, id).await,
                json!({ "lagged": false, "items": [{ "type": "logout" }] })
            );
        }
        assert!(futures::poll!(std::pin::pin!(next(&feeds, 5))).is_pending());
        for id in [2, 3] {
            assert_eq!(
                next(&feeds, id).await,
                json!({ "lagged": false, "items": [{ "lost": true }] })
            );
        }
    }
}
