use std::{rc::Rc, time::Instant};

use futures::FutureExt;

use super::{Bridge, Event, MAILBOX_CAPACITY, Packets, Value, packet_bench::FIGHT};
use crate::domain::{
    State,
    combat::CtPacket,
    events::{Kind, Me, Myself, own_state},
    inventory::AddItemsPacket,
    player::{self, MoveToAreaPacket},
    testing::FakeLoader,
    world,
};

fn receive(format: &str, command: &str, text: &str, local: bool) -> Event {
    let mut fields = Vec::from([format, command, text].map(|text| Value::String(text.to_owned())));
    if local {
        fields.push(Value::Bool(true));
    }
    Event::parse("onExtensionResponse", &[Value::List(fields)])
        .unwrap()
        .unwrap()
}

fn login(tab: &Bridge, name: &str, id: i32) {
    let line =
        format!(r#"{{"type":"str","dataObj":["loginResponse","-1","true","{id}","{name}"]}}"#);
    tab.publish(&receive("str", "loginResponse", &line, false));
}

#[test]
fn queued_responses_keep_the_player_present_at_delivery() {
    let tab = Bridge::default();
    let queue = tab.subscribe(|event| Kind::PlayerState.wants(event));
    let tick = || receive("json", "ct", FIGHT, false);
    tab.publish(&tick());
    login(&tab, "Player1", 1);
    tab.publish(&tick());
    login(&tab, "Player2", 2);
    tab.publish(&tick());
    let loader = FakeLoader::new(|callback, _| panic!("unexpected {callback}"));
    let me = Myself(&loader);
    let delivered = queue.try_drain().unwrap().events;
    assert_eq!(delivered.len(), 3);
    for (event, expected) in
        delivered
            .iter()
            .zip([None, Some(("Player1", 1)), Some(("Player2", 2))])
    {
        let Event::ExtensionResponse { packet } = event else {
            panic!()
        };
        assert_eq!(me.username(packet).zip(me.user_id(packet)), expected);
    }
    assert_eq!(player::user_id(&tab), Ok(2));
    for line in [
        receive(
            "str",
            "loginResponse",
            r#"{"dataObj":["loginResponse","-1","false","1","Player1"]}"#,
            false,
        ),
        receive(
            "str",
            "loginResponse",
            r#"{"dataObj":["loginResponse","-1","true","1","Player1"]}"#,
            true,
        ),
        receive(
            "str",
            "loginResponse",
            r#"{"dataObj":["loginResponse","-1","true"]}"#,
            false,
        ),
    ] {
        login(&tab, "Player2", 2);
        tab.publish(&line);
        assert!(player::user_id(&tab).is_err());
    }
}

#[test]
fn local_replies_cannot_confirm_or_crowd_out_a_server_reply() {
    let tab = Bridge::default();
    let counters = tab.subscribe(crate::domain::counter_attack::wants);
    tab.publish(&receive("json", "ct", FIGHT, true));
    assert!(counters.try_drain().is_none());
    tab.publish(&receive("json", "ct", FIGHT, false));
    assert_eq!(counters.try_drain().unwrap().events.len(), 1);
    let replies = Packets::<AddItemsPacket>::subscribe(|wants| tab.subscribe(wants));
    let events = tab.subscribe(|event| Kind::ItemAdded.wants(event));
    let text = r#"{"type":"json","dataObj":{"cmd":"addItems","items":{"7":{"iQty":1}}}}"#;
    for _ in 0..=MAILBOX_CAPACITY {
        tab.publish(&receive("json", "addItems", text, true));
    }
    assert!(replies.next().now_or_never().is_none());
    assert!(events.try_drain().is_none());
    tab.publish(&receive("json", "addItems", text, false));
    let added = replies.next().now_or_never().unwrap().unwrap();
    assert_eq!(added.items[0].item_id, Some(7));
    assert_eq!(events.try_drain().unwrap().events.len(), 1);
}

#[tokio::test(start_paused = true)]
async fn a_matching_reply_after_relogin_cannot_finish_an_old_action() {
    let tab = Bridge::default();
    login(&tab, "Player1", 1);
    let old = Packets::<AddItemsPacket>::subscribe(|wants| tab.subscribe(wants));
    login(&tab, "Player2", 2);
    let fresh = Packets::<AddItemsPacket>::subscribe(|wants| tab.subscribe(wants));
    tab.publish(&receive(
        "json",
        "addItems",
        r#"{"dataObj":{"cmd":"addItems","items":{"7":{"iQty":1}}}}"#,
        false,
    ));
    let id = |reply: &AddItemsPacket| reply.items.first()?.item_id;
    let wait = std::time::Duration::from_secs(5);
    assert_eq!(old.answer(wait, id).await, None);
    assert_eq!(fresh.answer(wait, id).await, Some(7));
}

#[tokio::test]
async fn flash_writes_invalidate_client_data_without_ending_a_server_wait() {
    let tab = Bridge::default();
    login(&tab, "Player1", 1);
    let replies = Packets::<CtPacket>::subscribe(|wants| tab.subscribe(wants));
    for method in [
        "flash.setGameObject",
        "flash.setGameObjectKey",
        "flash.setArrayObject",
    ] {
        tab.publish(&receive(
            "json",
            "moveToArea",
            r#"{"dataObj":{"cmd":"moveToArea","areaId":42}}"#,
            false,
        ));
        assert_eq!(world::area_id(&tab), Ok(42.0));
        tab.0.state.before_call(method);
        assert!(world::area_id(&tab).is_err());
    }
    tab.publish(&receive("json", "ct", FIGHT, false));
    assert_eq!(
        replies
            .answer(std::time::Duration::from_secs(1), |_| Some(()))
            .await,
        Some(())
    );
    assert_eq!(player::user_id(&tab), Ok(1));
}

#[test]
fn subscription_churn_during_silence_and_nested_publish_release_waiters() {
    let tab = Bridge::default();
    for _ in 0..10_000 {
        drop(tab.subscribe(|_| true));
    }
    assert!(tab.0.events.slots.borrow().len() < 10);
    let nested = tab.clone();
    let gate = tab.subscribe(move |event| {
        if matches!(event, Event::Loaded) {
            nested.publish(&Event::Progress { percent: 100 });
        }
        true
    });
    tab.publish(&Event::Loaded);
    assert_eq!(
        gate.try_drain().unwrap().events,
        [Event::Progress { percent: 100 }, Event::Loaded]
    );
    drop(gate);
    tab.publish(&Event::Loaded);
    assert!(tab.0.events.slots.borrow().is_empty());
}

#[test]
#[ignore = "accelerated 24-hour packet replay"]
fn packet_state_soak() {
    for tabs in [1, 4, 8] {
        let start = Instant::now();
        let mut samples = std::thread::scope(|scope| {
            (0..tabs)
                .map(|tab| scope.spawn(move || replay(tab)))
                .collect::<Vec<_>>()
                .into_iter()
                .flat_map(|handle| handle.join().unwrap())
                .collect::<Vec<_>>()
        });
        samples.sort_unstable();
        eprintln!(
            "{tabs} tabs, 86400 seconds/tab, {:?} elapsed, sampled p99 {:?} per cycle",
            start.elapsed(),
            samples[samples.len() * 99 / 100]
        );
    }
}

fn replay(tab_id: usize) -> Vec<std::time::Duration> {
    let tab = Bridge::default();
    let uid = tab_id as i32 + 1;
    login(&tab, "player1", uid);
    let readers: Vec<_> = (0..10)
        .map(|_| Packets::<CtPacket>::subscribe(|wants| tab.subscribe(wants)))
        .collect();
    let mut previous = std::rc::Weak::new();
    let mut samples = Vec::new();
    let mut room = 0;
    for second in 0..86_400 {
        let sample = (second % 17 == 0).then(Instant::now);
        if second == 0 || tab_id > 0 && second % 30 == 0 {
            if second > 0 && second % 600 == 0 {
                tab.publish(&Event::Connection {
                    status: "OnConnectionLost".into(),
                });
                for reader in &readers {
                    assert!(matches!(
                        reader.next().now_or_never(),
                        Some(Err(super::Interruption::Disconnected))
                    ));
                }
                assert!(world::area_id(&tab).is_err());
                login(&tab, "player1", uid);
            }
            room += 1;
            let layout = format!(
                r#"{{"dataObj":{{"cmd":"moveToArea","areaId":{room},"areaName":"lair-{room}","monmap":[{{"MonMapID":2,"strFrame":"r1"}}]}}}}"#
            );
            let transfer = receive("json", "moveToArea", &layout, false);
            tab.publish(&transfer);
            assert!(previous.upgrade().is_none());
            let Event::ExtensionResponse { packet } = transfer else {
                unreachable!()
            };
            previous = Rc::downgrade(&packet.read::<MoveToAreaPacket>().unwrap());
        }
        assert_eq!(world::area_id(&tab), Ok(f64::from(room)));
        assert_eq!(world::room_number(&tab), Ok(Some(room)));
        assert_eq!(player::user_id(&tab), Ok(uid));
        let death = tab
            .subscribe(Packets::<CtPacket>::wants)
            .first_matching(|event| {
                let Event::ExtensionResponse { packet } = event else {
                    return false;
                };
                packet
                    .read::<CtPacket>()
                    .is_some_and(|ct| ct.deaths() == [2])
            });
        for (cmd, body) in [
            ("ct", FIGHT),
            ("ct", FIGHT),
            ("cb", r#"{"dataObj":{"cmd":"cb","m":{"2":{"intHP":0}}}}"#),
            ("ct", FIGHT),
        ] {
            let event = receive("json", cmd, body, false);
            tab.publish(&event);
            if cmd == "ct" {
                assert_eq!(own_state(&event, &Myself(&tab)), Some(State::Combat));
            }
            let Event::ExtensionResponse { packet } = event else {
                unreachable!()
            };
            let decoded = packet.read::<CtPacket>().unwrap();
            for reader in &readers {
                let value = reader.next().now_or_never().unwrap().unwrap();
                assert!(Rc::ptr_eq(&decoded, &value));
            }
        }
        assert_eq!(death.try_drain().unwrap().events.len(), 1);
        tab.publish(&receive(
            "json",
            "addItems",
            r#"{"dataObj":{"cmd":"addItems","items":{"7":{"iQty":1}}}}"#,
            false,
        ));
        tab.publish(&receive(
            "str",
            "spcs",
            r#"{"dataObj":["spcs","-1","2","3"]}"#,
            false,
        ));
        assert!(tab.0.events.slots.borrow().len() <= readers.len() + 1);
        if let Some(start) = sample {
            samples.push(start.elapsed());
        }
    }
    tab.detach();
    assert!(previous.upgrade().is_none());
    samples
}
