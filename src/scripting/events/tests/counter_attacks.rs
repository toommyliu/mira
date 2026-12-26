use std::time::Duration;

use tokio::{sync::watch, time::advance};

use super::*;
use crate::automation::{anti_counter, game_settings};

struct Fight {
    events: Rc<Events>,
    tab: Tab,
    feeds: Feeds,
    attacks: CounterAttacks,
    settings: watch::Sender<game_settings::Settings>,
    _task: async_task::Task<()>,
}

impl Fight {
    fn new() -> Self {
        let events = Rc::new(Events::default());
        let tab = Tab::default();
        let feeds = tab.feeds();
        let attacks = CounterAttacks::new(false, {
            let events = events.clone();
            move || events.subscribe_unbounded(counter_attack::wants)
        });
        let (settings, receiver) = watch::channel(game_settings::Settings {
            anti_counter: false,
            ..Default::default()
        });
        let (task, _) = anti_counter::run(offline(), receiver, attacks.clone());
        let task = feeds.spawn(task);
        tab.turn();
        Self {
            events,
            tab,
            feeds,
            attacks,
            settings,
            _task: task,
        }
    }

    fn listen(&self, id: u64, kind: &str) {
        let request = serde_json::from_value(json!({
            "op": "subscribe", "id": id, "filter": {
                "type": kind, "fields": [["monMapId", { "number": "2" }]]
            }
        }))
        .unwrap();
        serve(
            &offline(),
            |wants| self.events.subscribe_unbounded(wants),
            &self.attacks,
            &self.feeds,
            request,
        )
        .unwrap();
    }

    async fn close(&self, id: u64) {
        feeds::serve(&self.feeds, feeds::Request::Close { id: FeedId(id) })
            .await
            .unwrap();
    }

    fn publish(&self, data: Value) {
        self.events.publish(&Event::ExtensionResponse {
            packet: json!({ "type": "json", "dataObj": data })
                .to_string()
                .into(),
        });
    }

    fn warn(&self) {
        self.publish(json!({ "cmd": "ct", "anims": [
            { "msg": "<mon> prepares a counter attack!", "cInf": "m:2" }
        ] }));
    }

    fn counter_aura(&self) {
        self.publish(json!({ "cmd": "ct", "a": [
            { "cmd": "aura+", "tInf": "m:2,m:3", "auras": [{ "nam": "Counter Attack", "dur": 5 }] }
        ] }));
    }

    fn disconnect(&self) {
        self.events.publish(&Event::Connection {
            status: "OnConnectionLost".into(),
        });
    }
}

fn start() -> Value {
    json!({ "type": "counterAttackStart", "monMapId": 2 })
}

fn stop() -> Value {
    json!({ "type": "counterAttackStop", "monMapId": 2 })
}

#[tokio::test(start_paused = true)]
async fn only_active_counters_share_a_subscription() {
    let fight = Fight::new();
    assert_eq!(fight.events.subscribers(), 0);
    fight.listen(1, "counterAttackStart");
    assert_eq!(fight.events.subscribers(), 1);
    fight.listen(2, "counterAttackStop");
    fight.close(1).await;
    assert_eq!(fight.events.subscribers(), 1);
    fight
        .settings
        .send_modify(|settings| settings.anti_counter = true);
    fight.tab.turn();
    fight.close(2).await;
    assert_eq!(fight.events.subscribers(), 1);
    fight
        .settings
        .send_modify(|settings| settings.anti_counter = false);
    fight.tab.turn();
    assert_eq!(fight.events.subscribers(), 0);
}

#[tokio::test(start_paused = true)]
async fn counter_attack_feeds_report_transitions_even_with_anti_counter_off() {
    let fight = Fight::new();
    fight.listen(1, "counterAttackStart");
    fight.listen(2, "counterAttackStop");
    fight.warn();
    fight.counter_aura();
    fight.tab.turn();
    assert!(!fight.attacks.any());
    assert_eq!(
        next(&fight.feeds, 1).await,
        json!({ "lagged": false, "items": [start()] })
    );
    advance(Duration::from_secs(8)).await;
    fight.tab.turn();
    assert!(futures::poll!(std::pin::pin!(next(&fight.feeds, 2))).is_pending());
    advance(Duration::from_secs(5)).await;
    fight.tab.turn();
    let stopped = json!({ "lagged": false, "items": [stop()] });
    assert_eq!(next(&fight.feeds, 2).await, stopped);
    fight.publish(json!({ "cmd": "ct", "m": { "2": { "intState": 0 } } }));
    fight.warn();
    fight.publish(json!({ "cmd": "ct", "m": { "2": { "intState": 0 } }, "a": [
        { "cmd": "aura-", "tInf": "m:2", "aura": { "nam": "Counter Attack" } }
    ] }));
    fight.tab.turn();
    assert_eq!(next(&fight.feeds, 2).await, stopped);
    fight.close(1).await;
    fight.close(2).await;
    assert_eq!(fight.events.subscribers(), 0);
}

#[tokio::test(start_paused = true)]
async fn listeners_skip_queued_warnings_and_disconnects() {
    let fight = Fight::new();
    fight.listen(1, "counterAttackStart");
    fight.warn();
    fight.disconnect();
    fight.listen(2, "counterAttackStart");
    fight.listen(3, "counterAttackStop");
    fight.warn();
    fight.disconnect();
    fight.tab.turn();
    let lost = json!({ "lost": true });
    assert_eq!(
        next(&fight.feeds, 1).await,
        json!({ "lagged": false, "items": [start(), lost, start(), lost] })
    );
    assert_eq!(
        next(&fight.feeds, 2).await,
        json!({ "lagged": false, "items": [start(), lost] })
    );
    assert_eq!(
        next(&fight.feeds, 3).await,
        json!({ "lagged": false, "items": [lost, stop()] })
    );
}

#[tokio::test(start_paused = true)]
async fn a_queued_disconnect_precedes_expiry_and_neither_reaches_a_late_listener() {
    let fight = Fight::new();
    fight.listen(1, "counterAttackStop");
    fight.warn();
    fight.tab.turn();
    fight.publish(json!({ "cmd": "ct", "anims": [
        { "msg": "<mon> prepares a counter attack!", "cInf": "m:3" }
    ] }));
    fight.disconnect();
    fight.listen(2, "counterAttackStop");
    advance(Duration::from_secs(8)).await;
    let _skua = fight.attacks.observe_active(|_| {});
    fight.tab.turn();
    assert_eq!(
        next(&fight.feeds, 1).await,
        json!({ "lagged": false, "items": [{ "lost": true }, stop()] })
    );
    assert!(futures::poll!(std::pin::pin!(next(&fight.feeds, 2))).is_pending());
}

#[tokio::test(start_paused = true)]
async fn death_ends_a_counter_between_script_listeners() {
    let fight = Fight::new();
    fight.listen(1, "counterAttackStart");
    fight.warn();
    fight.tab.turn();
    fight.close(1).await;
    fight.publish(json!({ "cmd": "ct", "m": { "2": { "intState": 0 } } }));
    fight.tab.turn();
    assert_eq!(fight.events.subscribers(), 0);

    fight.listen(2, "counterAttackStart");
    fight.warn();
    fight.tab.turn();
    assert_eq!(
        next(&fight.feeds, 2).await,
        json!({ "lagged": false, "items": [start()] })
    );
}

#[tokio::test(start_paused = true)]
async fn warnings_queued_between_listeners_do_not_hide_the_next_start() {
    let fight = Fight::new();
    fight.listen(1, "counterAttackStart");
    fight.warn();
    fight.tab.turn();
    fight.close(1).await;
    fight.publish(json!({ "cmd": "ct", "m": { "2": { "intState": 0 } } }));
    fight.warn();
    fight.listen(2, "counterAttackStart");
    fight.warn();
    fight.tab.turn();
    assert_eq!(
        next(&fight.feeds, 2).await,
        json!({ "lagged": false, "items": [start()] })
    );
}

#[tokio::test(start_paused = true)]
async fn a_longer_aura_between_listeners_extends_only_the_live_counter() {
    let fight = Fight::new();
    fight.listen(1, "counterAttackStart");
    fight.warn();
    fight.tab.turn();
    fight.close(1).await;
    fight.counter_aura();
    fight.tab.turn();
    advance(Duration::from_secs(8)).await;
    fight.tab.turn();
    fight.listen(2, "counterAttackStop");
    fight
        .settings
        .send_modify(|settings| settings.anti_counter = true);
    fight.tab.turn();
    assert!(fight.attacks.countering(MonMapId(2)));
    assert!(!fight.attacks.countering(MonMapId(3)));
    advance(Duration::from_secs(5)).await;
    fight.tab.turn();
    assert_eq!(
        next(&fight.feeds, 2).await,
        json!({ "lagged": false, "items": [stop()] })
    );
}

#[tokio::test(start_paused = true)]
async fn a_queued_aura_extends_only_the_live_counter_when_a_listener_returns() {
    let fight = Fight::new();
    fight.listen(1, "counterAttackStart");
    fight.warn();
    fight.tab.turn();
    fight.close(1).await;
    fight.counter_aura();
    fight.listen(2, "counterAttackStop");
    fight.tab.turn();
    advance(Duration::from_secs(8)).await;
    fight.tab.turn();
    assert!(futures::poll!(std::pin::pin!(next(&fight.feeds, 2))).is_pending());
    fight
        .settings
        .send_modify(|settings| settings.anti_counter = true);
    fight.tab.turn();
    assert!(fight.attacks.countering(MonMapId(2)));
    assert!(!fight.attacks.countering(MonMapId(3)));
}

#[tokio::test(start_paused = true)]
async fn a_counter_survives_the_gap_between_start_and_stop_waits() {
    let fight = Fight::new();
    fight.listen(1, "counterAttackStart");
    fight.warn();
    fight.tab.turn();
    assert_eq!(
        next(&fight.feeds, 1).await,
        json!({ "lagged": false, "items": [start()] })
    );
    fight.close(1).await;
    fight.publish(json!({ "cmd": "ct", "m": { "3": { "intState": 0 } } }));
    fight.tab.turn();
    fight
        .settings
        .send_modify(|settings| settings.anti_counter = true);
    fight.tab.turn();
    assert!(fight.attacks.countering(MonMapId(2)));
    fight
        .settings
        .send_modify(|settings| settings.anti_counter = false);
    fight.tab.turn();
    assert!(!fight.attacks.countering(MonMapId(2)));
    fight.listen(2, "counterAttackStop");
    fight.publish(json!({ "cmd": "ct", "a": [
        { "cmd": "aura-", "tInf": "m:2", "aura": { "nam": "Counter Attack" } }
    ] }));
    fight.tab.turn();
    assert_eq!(
        next(&fight.feeds, 2).await,
        json!({ "lagged": false, "items": [stop()] })
    );
}

#[tokio::test(start_paused = true)]
async fn skua_observes_the_first_counter_and_the_last_fade_on_its_packet_feed() {
    use crate::scripting::skua;

    let fight = Fight::new();
    let id = FeedId(1);
    let loader = FakeLoader::new(|callback, _| {
        Ok(match callback {
            "player.hasAvatar" => Flash::Bool(true),
            "combat.cancelTarget" => Flash::Null,
            other => panic!("unexpected call {other}"),
        })
    });
    let request = async |request| {
        skua::serve(
            &loader,
            false,
            |wants| fight.events.subscribe_unbounded(wants),
            &fight.attacks,
            &fight.feeds,
            request,
        )
        .await
        .unwrap();
    };
    let watch = |version| skua::Request::Counters {
        id,
        version,
        protect: false,
    };
    let counters = async || {
        fight.tab.turn();
        let batch = next(&fight.feeds, 1).await;
        batch["items"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|row| row["event"] == "counterAttack")
            .map(|row| {
                (
                    row["version"].as_i64().unwrap(),
                    row["faded"].as_bool().unwrap(),
                )
            })
            .collect::<Vec<_>>()
    };
    request(skua::Request::Events { id }).await;
    assert_eq!(fight.events.subscribers(), 1);
    request(watch(Some(1))).await;
    assert_eq!(fight.events.subscribers(), 2);
    assert!(!fight.feeds.protects_combat());
    fight.warn();
    fight.counter_aura();
    fight.publish(json!({ "cmd": "ct", "m": { "2": { "intState": 0 } } }));
    assert_eq!(counters().await, [(1, true), (1, false)]);
    assert_eq!(loader.total_calls(), 0);
    request(skua::Request::StopForCounter).await;
    assert_eq!(loader.count("combat.cancelTarget"), 1);
    request(watch(Some(2))).await;
    assert_eq!(counters().await, [(2, false)]);
    advance(Duration::from_secs(13)).await;
    assert_eq!(counters().await, [(2, true)]);
    request(skua::Request::StopForCounter).await;
    assert_eq!(loader.total_calls(), 2);
    fight.warn();
    fight.disconnect();
    assert_eq!(counters().await, [(2, false), (2, true)]);
    request(watch(None)).await;
    assert_eq!(fight.events.subscribers(), 1);
    fight.warn();
    assert!(counters().await.is_empty());
    fight.close(1).await;
    fight.tab.turn();
    assert_eq!(fight.events.subscribers(), 0);
}

#[tokio::test(start_paused = true)]
async fn a_skua_counter_can_start_while_an_attack_and_skill_wait_for_movement() {
    use crate::{
        domain::profiles::ProfileLibrary,
        scripting::{combat, skua},
    };
    let fight = Fight::new();
    let loader = FakeLoader::new(|callback, _| match callback {
        "player.hasAvatar" => Ok(Flash::Bool(true)),
        other => panic!("unexpected call during a counter: {other}"),
    });
    let id = FeedId(1);
    let request = async |request| {
        skua::serve(
            &loader,
            false,
            |wants| fight.events.subscribe_unbounded(wants),
            &fight.attacks,
            &fight.feeds,
            request,
        )
        .await
        .unwrap();
    };
    request(skua::Request::Events { id }).await;
    request(skua::Request::Counters {
        id,
        version: Some(1),
        protect: true,
    })
    .await;
    let profiles = watch::channel(std::sync::Arc::new(ProfileLibrary::default())).1;
    let call = async |request| {
        combat::serve(
            &loader,
            |wants| fight.events.subscribe(wants),
            crate::domain::combat::AttackGuard {
                counters: &fight.attacks,
                pause_on_counter: &|| fight.feeds.protects_combat(),
            },
            &profiles,
            serde_json::from_value(request).unwrap(),
        )
        .await
        .unwrap()
    };
    let moving = loader.moves().begin();
    let attack = call(json!({"op":"attack", "query":"*"}));
    let skill = call(json!({"op":"useSkill", "skill":2}));
    let mut both = std::pin::pin!(async { tokio::join!(attack, skill) });
    assert!(futures::poll!(&mut both).is_pending());
    fight.warn();
    fight.tab.turn();
    assert!(fight.attacks.active());
    drop(moving);
    assert_eq!(both.await, (json!(false), json!(false)));
    assert_eq!(loader.total_calls(), 1);
    fight.close(1).await;
    assert!(!fight.feeds.protects_combat());
}
