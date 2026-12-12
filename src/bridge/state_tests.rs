use futures::FutureExt;

use super::{Bridge, Event, MAILBOX_CAPACITY, Packets, Value, packet_bench::FIGHT};
use crate::domain::{
    events::{Kind, Me, Myself},
    inventory::AddItemsPacket,
    player,
    testing::FakeLoader,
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
