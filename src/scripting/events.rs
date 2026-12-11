use serde::{Deserialize, Deserializer};
use serde_json::{Value, json};

use super::{
    calls::Reply,
    feeds::{Feed, FeedId, Feeds},
};
use crate::{
    bridge::{Event, Loader, UnboundedSubscription, packets::disconnected},
    domain::events::{Kind, Myself},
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
    kind: Kind,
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
    fn matches(&self, value: &Value) -> bool {
        match (self, value) {
            (Self::Text(wanted), Value::String(value)) => wanted == value,
            (Self::Flag(wanted), Value::Bool(value)) => wanted == value,
            (Self::Number { number }, Value::Number(value)) => value.as_f64() == Some(*number),
            (Self::Null, Value::Null) => true,
            _ => false,
        }
    }
}

pub(super) fn serve(
    loader: &(impl Loader + Clone + 'static),
    subscribe: impl FnOnce(Box<dyn Fn(&Event) -> bool>) -> UnboundedSubscription,
    feeds: &Feeds,
    request: Request,
) -> Reply {
    let Request::Subscribe { id, filter } = request;
    let Filter { kind, fields } = filter;
    let events = subscribe(Box::new(move |event| kind.wants(event)));
    let loader = loader.clone();
    feeds.open(
        id,
        Feed::new(events, move |event, items| {
            if kind.needs_connection() && disconnected(&event) {
                items.push(json!({ "lost": true }));
                return;
            }
            let mut read = Vec::new();
            kind.read(&event, &Myself(&loader), &mut read);
            items.extend(read.into_iter().map(|event| json!(event)).filter(|event| {
                fields
                    .iter()
                    .all(|(key, field)| event.get(key).is_some_and(|value| field.matches(value)))
            }));
        }),
    );
    Ok(Value::Null)
}

#[cfg(test)]
mod tests {
    use std::rc::Rc;

    use super::*;
    use crate::{
        bridge::{CallError, Events, Moves, Value as Flash, packet_bench::FIGHT},
        domain::{CombatCooldown, State, counter_attack, events::own_state, testing::FakeLoader},
        scripting::feeds::{self, Tab},
    };

    #[derive(Clone, Default)]
    struct Offline(Rc<Moves>);

    impl Loader for Offline {
        fn call(&self, callback: &'static str, _: Vec<Flash>) -> Result<Flash, CallError> {
            panic!("{callback} was called");
        }

        fn moves(&self) -> &Moves {
            &self.0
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
                    let request = serde_json::from_value(json!({
                        "op": "subscribe", "id": id, "filter": { "type": kind, "fields": fields }
                    }))
                    .unwrap();
                    serve(
                        &loader,
                        |wants| events.subscribe_unbounded(wants),
                        &feeds,
                        request,
                    )
                    .unwrap();
                }
            }
            tab.turn();
            events.publish(&Event::ExtensionResponse {
                packet: FIGHT.into(),
            });
            assert_eq!(loader.total_calls(), 0);
            assert_eq!(
                own_state(&cooldown.next().await.unwrap(), &Myself(&loader)),
                Some(State::Combat)
            );
            assert!(
                counter_attack::signals(&counter.next().await.unwrap(), &Myself(&loader))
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
            let next = |id| {
                tokio::time::timeout(
                    std::time::Duration::from_secs(1),
                    feeds::serve(&feeds, feeds::Request::Next { id: FeedId(id) }),
                )
            };
            for pair in 0..pairs {
                assert_eq!(
                    next(2 * pair).await.unwrap().unwrap(),
                    json!({
                        "lagged": false, "items": [{
                            "type": "playerState", "username": "player1", "self": true, "state": "dead"
                        }]
                    })
                );
                assert_eq!(
                    next(2 * pair + 1).await.unwrap().unwrap(),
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
        let request = serde_json::from_value(json!({
            "op": "subscribe", "id": 1, "filter": {
                "type": "auraAdded",
                "fields": [["targetType", "monster"], ["self", false],
                    ["duration", { "number": "3.9999999999999996" }], ["icon", null]],
            }
        }))
        .unwrap();
        assert_eq!(
            serve(
                &Offline::default(),
                |wants| events.subscribe_unbounded(wants),
                &feeds,
                request
            ),
            Ok(Value::Null)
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
        let request = feeds::Request::Next { id: FeedId(1) };
        let reply = tokio::time::timeout(
            std::time::Duration::from_secs(1),
            feeds::serve(&feeds, request),
        )
        .await
        .unwrap()
        .unwrap();
        let aura = |name| {
            json!({
                "type": "auraAdded", "name": name, "targetType": "monster", "targetId": 4,
                "self": false, "duration": 3.9999999999999996, "icon": null
            })
        };
        assert_eq!(
            reply,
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

    fn watch_deaths(events: &Events, tab: &Tab, feeds: &Feeds, fields: Value) {
        let request = serde_json::from_value(json!({
            "op": "subscribe", "id": 1, "filter": { "type": "monsterDeath", "fields": fields }
        }))
        .unwrap();
        assert_eq!(
            serve(
                &Offline::default(),
                |wants| events.subscribe_unbounded(wants),
                feeds,
                request
            ),
            Ok(Value::Null)
        );
        tab.turn();
    }

    #[tokio::test]
    async fn a_match_survives_unrelated_packets_that_arrive_before_the_script_pulls() {
        let events = Events::default();
        let tab = Tab::default();
        let feeds = tab.feeds();
        watch_deaths(
            &events,
            &tab,
            &feeds,
            json!([["monMapId", { "number": "4" }]]),
        );
        events.publish(&ct(json!({ "4": { "intState": 0, "intHP": 0 } })));
        for _ in 0..256 {
            events.publish(&ct(json!({ "2": { "intState": 2, "intHP": 500 } })));
        }
        tab.turn();
        let request = feeds::Request::Next { id: FeedId(1) };
        assert_eq!(
            feeds::serve(&feeds, request).await,
            Ok(json!({ "lagged": false, "items": [{ "type": "monsterDeath", "monMapId": 4 }] }))
        );
    }

    #[tokio::test]
    async fn matches_that_pile_up_past_the_limit_report_that_the_feed_fell_behind() {
        let events = Events::default();
        let tab = Tab::default();
        let feeds = tab.feeds();
        watch_deaths(&events, &tab, &feeds, json!([]));
        for id in 0..=256 {
            events.publish(&ct(json!({ id.to_string(): { "intState": 0 } })));
        }
        events.publish(&ct(json!({ "9999": { "intState": 0 } })));
        tab.turn();
        let request = feeds::Request::Next { id: FeedId(1) };
        assert_eq!(
            feeds::serve(&feeds, request).await,
            Ok(json!({ "lagged": true, "items": [{ "type": "monsterDeath", "monMapId": 9999 }] }))
        );
    }

    #[tokio::test]
    async fn losing_the_connection_is_the_logout_event_and_ends_every_other_kind() {
        let events = Events::default();
        let tab = Tab::default();
        let feeds = tab.feeds();
        for (id, filter) in [
            (1, json!({ "type": "logout", "fields": [] })),
            (2, json!({ "type": "zone", "fields": [["zone", "left"]] })),
        ] {
            let request =
                serde_json::from_value(json!({ "op": "subscribe", "id": id, "filter": filter }))
                    .unwrap();
            assert_eq!(
                serve(
                    &Offline::default(),
                    |wants| events.subscribe_unbounded(wants),
                    &feeds,
                    request
                ),
                Ok(Value::Null)
            );
        }
        tab.turn();
        events.publish(&Event::Connection {
            status: "OnConnectionLost".into(),
        });
        tab.turn();
        let next = |id: u64| {
            let request = serde_json::from_value(json!({ "op": "next", "id": id })).unwrap();
            feeds::serve(&feeds, request)
        };
        assert_eq!(
            next(1).await,
            Ok(json!({ "lagged": false, "items": [{ "type": "logout" }] }))
        );
        assert_eq!(
            next(2).await,
            Ok(json!({ "lagged": false, "items": [{ "lost": true }] }))
        );
    }
}
