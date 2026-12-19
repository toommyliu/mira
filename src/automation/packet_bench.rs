use std::{hint::black_box, time::Instant};

use super::{anti_afk, auto_relogin, game_settings};
use crate::{
    bridge::{Event, Events, Packets, Value},
    domain::{
        CombatCooldown, counter_attack,
        drops::{DropItemPacket, GetDropPacket},
        events::{GameEventKind, PlayerIdentity, own_state},
        inventory::AddItemsPacket,
        rotation,
        world::{self, EventPacket},
    },
};

const PLAYER: PlayerIdentity = PlayerIdentity {
    username: Some("player1"),
    user_id: Some(1),
};

pub(crate) const FIGHT: &str = r#"{"type":"json","dataObj":{"cmd":"ct","p":{"player1":{"intState":2,"intHP":4850,"intMP":76},"player2":{"intState":2,"intHP":5910,"intMP":89}},"m":{"2":{"intState":2,"intHP":7775},"3":{"intState":2,"intHP":9130}},"anims":[{"cInf":"p:1","tInf":"m:2","strAnim":"Attack1"},{"cInf":"m:2","tInf":"p:1"}],"a":[{"cmd":"aura+","tInf":"p:1","auras":[{"nam":"Focus","dur":5,"stk":1}]}],"sara":[{"actionResult":{"cInf":"p:1","tInf":"m:2","ct":0}}]}}"#;
const COUNTER: &str = r#"{"type":"json","dataObj":{"cmd":"ct","m":{"2":{"intState":2,"intHP":8000}},"anims":[{"msg":"<mon> prepares a counter attack!","cInf":"m:2","tInf":"p:1"}],"a":[{"cmd":"aura++","tInf":"m:2","auras":[{"nam":"Counter Attack","dur":5,"stk":1}]}],"sara":[{"actionResult":{"cInf":"m:2","ct":4500}}]}}"#;
const FADE: &str = r#"{"type":"json","dataObj":{"cmd":"ct","m":{"2":{"intState":0,"intHP":0}},"a":[{"cmd":"aura--","tInf":"m:2","aura":{"nam":"Counter Attack"}},{"cmd":"aura-","tInf":"p:1","aura":{"nam":"Sun's Heat"}}]}}"#;
const STREAM: [&str; 10] = [
    FIGHT, FIGHT, FIGHT, COUNTER, FIGHT, FIGHT, FIGHT, FIGHT, FIGHT, FADE,
];

pub(crate) async fn run<F: Fn() -> usize>(packet_feeds: impl Fn(&Events, u64) -> F) {
    let packets = std::env::var("MIRA_BENCH_PACKETS")
        .map(|count| count.parse::<usize>().unwrap())
        .unwrap_or(50_000);
    assert_eq!(packets % STREAM.len(), 0);

    for (name, listeners, batch) in [
        ("inactive", 0, 1),
        ("single", 1, 1),
        ("burst", 1, 100),
        ("fan-out", 8, 1),
    ] {
        let events = Events::default();
        let subscriptions: Vec<_> = (0..listeners).map(|_| events.subscribe(|_| true)).collect();
        measure(name, packets, &events, batch, listeners, || {
            subscriptions
                .iter()
                .map(|sub| {
                    let drained = sub.try_drain().unwrap();
                    assert!(!drained.lagged);
                    drained.events.len()
                })
                .sum()
        });
    }
    for (name, listeners, batch) in [
        ("raw normal", 1, 1),
        ("raw burst", 1, 100),
        ("raw fan-out", 4, 1),
        ("raw fan-out burst", 8, 100),
    ] {
        let events = Events::default();
        let drain = packet_feeds(&events, listeners as u64);
        measure(name, packets, &events, batch, listeners, drain);
    }

    let events = Events::default();
    let cooldown = events.subscribe(CombatCooldown::wants);
    let counter = game_settings::Settings::default()
        .anti_counter
        .then(|| events.subscribe(counter_attack::wants));
    let _afk = events.subscribe(anti_afk::wants);
    let _relogin = events.subscribe(auto_relogin::wants);
    let _sign_in = events.subscribe(auto_relogin::wants);
    let _zone = Packets::<EventPacket>::subscribe(|wants| events.subscribe(wants));
    let messages = events.subscribe(rotation::wants);
    let _quests = events.subscribe(|event| {
        Packets::<AddItemsPacket>::wants(event) || Packets::<GetDropPacket>::wants(event)
    });
    let _drops = Packets::<DropItemPacket>::subscribe(|wants| events.subscribe(wants));
    let _location = events.subscribe(world::moves);
    let _extras = events.subscribe(|event| *event == Event::Loaded);
    let mut read = Vec::new();

    for run in 0..8 {
        let start = Instant::now();
        let mut outputs = 0;
        for packet in STREAM.into_iter().cycle().take(packets) {
            let event = combat(packet);
            events.publish(&event);
            outputs += usize::from(
                black_box(own_state(&cooldown.next().await.unwrap(), &PLAYER)).is_some(),
            );
            GameEventKind::Message.read(&messages.next().await.unwrap(), &PLAYER, &mut read);
            outputs += black_box(&read).len();
            read.clear();
            if let Some(counter) = &counter {
                let signals = counter_attack::signals(&counter.next().await.unwrap(), &PLAYER);
                outputs += black_box(&signals).len();
            }
        }
        let elapsed = start.elapsed();
        assert_eq!(outputs, packets / STREAM.len() * 14);
        if run > 0 {
            eprintln!(
                "combat run {run} ({packets} packets, {outputs} outputs): {:.1} ns/packet",
                elapsed.as_nanos() as f64 / packets as f64
            );
        }
    }
}

fn combat(packet: &'static str) -> Event {
    Event::parse(
        "onExtensionResponse",
        &[Value::List(vec![
            "json".into(),
            "ct".into(),
            black_box(packet).into(),
        ])],
    )
    .unwrap()
    .unwrap()
}

fn measure(
    name: &str,
    packets: usize,
    events: &Events,
    batch: usize,
    listeners: usize,
    drain: impl Fn() -> usize,
) {
    for run in 0..8 {
        let start = Instant::now();
        let mut outputs = 0;
        for i in 0..packets {
            let event = match i % STREAM.len() {
                0 | 5 => Event::parse(
                    "onSmartFoxDebug",
                    &[black_box("[Sending - STR]: %xt%zm%afk%1%false%, (len: 19)").into()],
                )
                .unwrap()
                .unwrap(),
                index => combat(STREAM[index]),
            };
            events.publish(black_box(&event));
            if (i + 1) % batch == 0 || i + 1 == packets {
                outputs += drain();
            }
        }
        let elapsed = start.elapsed();
        assert_eq!(outputs, packets * listeners);
        if run > 0 {
            eprintln!(
                "{name} run {run} ({packets} packets, {outputs} outputs): {:.1} ns/packet",
                elapsed.as_nanos() as f64 / packets as f64
            );
        }
    }
}
