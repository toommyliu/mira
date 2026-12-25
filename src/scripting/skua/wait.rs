use std::time::Duration;

use serde::Deserialize;
use tokio::time::{Instant, timeout_at};

use crate::{
    bridge::{
        self, BridgeError, Event, Loader, UnboundedSubscription, Value, packets::disconnected,
    },
    domain::{
        drops::{DropItemPacket, GetDropPacket},
        quests::{AcceptQuestPacket, CompleteQuestPacket},
    },
};

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub(crate) enum Condition {
    MonsterDeath,
    Quest {
        quest_id: i32,
        in_progress: bool,
    },
    Drop {
        query: Option<DropQuery>,
        present: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(untagged)]
pub(crate) enum DropQuery {
    Name(String),
    ItemId {
        #[serde(rename = "itemId")]
        item_id: i32,
    },
}

fn target_changed(packet: &bridge::Response) -> bool {
    match packet.command() {
        Some(
            "mtls" | "exitArea" | "cb" | "spcs" | "moveToArea" | "gtc" | "mtcid" | "dungeonMTC",
        ) => true,
        Some("ct" | "uotls") => {
            let text = packet.text();
            text.contains("strFrame") || text.match_indices('0').any(|(i, _)| zero_stat(&text[..i]))
        }
        _ => false,
    }
}

// Both JSON and string updates can quote the zero. Check only fields preceding a zero.
fn zero_stat(before_zero: &str) -> bool {
    let value = before_zero.strip_suffix('"').unwrap_or(before_zero);
    let Some(key) = value.trim_end().strip_suffix(':') else {
        return false;
    };
    let key = key.trim_end();
    let key = key.strip_suffix('"').unwrap_or(key);
    key.ends_with("intHP") || key.ends_with("intState")
}

impl Condition {
    pub(super) fn filter(&self) -> Box<dyn Fn(&Event) -> bool> {
        let change: fn(&bridge::Response) -> bool = match self {
            Self::MonsterDeath => target_changed,
            Self::Quest { .. } => {
                |packet| packet.is::<AcceptQuestPacket>() || packet.is::<CompleteQuestPacket>()
            }
            Self::Drop { .. } => {
                |packet| packet.is::<DropItemPacket>() || packet.is::<GetDropPacket>()
            }
        };
        Box::new(move |event| {
            disconnected(event)
                || matches!(event, Event::ExtensionResponse { packet } if change(packet))
        })
    }

    fn ready(&self, loader: &impl Loader) -> Result<bool, BridgeError> {
        match self {
            Self::MonsterDeath => bridge::skua::monster_death(loader),
            Self::Quest {
                quest_id,
                in_progress,
            } => bridge::skua::quest_ready(loader, *quest_id, *in_progress),
            Self::Drop { query, present } => {
                let query = match query {
                    Some(DropQuery::Name(name)) if name.trim() == name => {
                        Value::String(name.clone())
                    }
                    Some(DropQuery::ItemId { item_id }) => Value::Number(f64::from(*item_id)),
                    _ => Value::Null,
                };
                bridge::skua::drop_ready(loader, query, *present)
            }
        }
    }

    pub(super) async fn wait(
        &self,
        loader: &impl Loader,
        events: UnboundedSubscription,
        timeout_ms: Option<u64>,
    ) -> Result<bool, BridgeError> {
        let deadline = timeout_ms.map(|ms| Instant::now() + Duration::from_millis(ms));
        while !self.ready(loader)? {
            let now = Instant::now();
            if deadline.is_some_and(|end| now >= end) {
                return Ok(false);
            }
            // Local target changes, quest abandonment and drop rejection can happen without a packet.
            let fallback = now + Duration::from_secs(1);
            let wake = deadline.map_or(fallback, |end| end.min(fallback));
            if let Ok(batch) = timeout_at(wake, events.drain()).await
                && batch.iter().any(disconnected)
            {
                return Ok(true);
            }
        }
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use tokio::{pin, time::timeout};

    use super::*;
    use crate::{bridge::Events, domain::testing::FakeLoader};

    fn packet(body: serde_json::Value) -> Event {
        let format = if body.is_array() { "str" } else { "json" };
        Event::ExtensionResponse {
            packet: json!({"type":format,"dataObj":body}).to_string().into(),
        }
    }

    #[tokio::test(start_paused = true)]
    async fn waits_recheck_the_game_after_a_batch_of_relevant_packets() {
        for (query, change, callback) in [
            (
                json!({"kind":"monsterDeath"}),
                json!({"cmd":"ct","m":{"9":{"intState":0}}}),
                "skua.monsterDeath",
            ),
            (
                json!({"kind":"quest","questId":9,"inProgress":true}),
                json!({"cmd":"acceptQuest"}),
                "skua.questReady",
            ),
            (
                json!({"kind":"quest","questId":9,"inProgress":false}),
                json!({"cmd":"ccqr"}),
                "skua.questReady",
            ),
            (
                json!({"kind":"drop","query":{"itemId":9},"present":true}),
                json!({"cmd":"dropItem"}),
                "skua.dropReady",
            ),
            (
                json!({"kind":"drop","query":"Ore","present":false}),
                json!({"cmd":"getDrop"}),
                "skua.dropReady",
            ),
        ] {
            let mut checks = 0;
            let loader = FakeLoader::new(move |name, _| {
                assert_eq!(name, callback);
                checks += 1;
                Ok(Value::Bool(checks == 3))
            });
            let condition: Condition = serde_json::from_value(query).unwrap();
            let events = Events::default();
            let wait = condition.wait(
                &loader,
                events.subscribe_unbounded(condition.filter()),
                None,
            );
            pin!(wait);
            let short = Duration::from_millis(50);
            assert!(timeout(short, &mut wait).await.is_err());
            events.publish(&packet(
                json!({"cmd":"ct","m":{"9":{"intState":2,"intHP":50}}}),
            ));
            assert!(timeout(short, &mut wait).await.is_err());
            assert_eq!(loader.total_calls(), 1);
            for _ in 0..4 {
                events.publish(&packet(change.clone()));
            }
            assert!(timeout(short, &mut wait).await.is_err());
            assert_eq!(loader.total_calls(), 2);
            events.publish(&packet(change));
            assert_eq!(timeout(short, wait).await.unwrap(), Ok(true));
            assert_eq!(loader.total_calls(), 3);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn target_loss_wakes_the_wait_before_the_fallback() {
        for body in [
            json!({"cmd":"ct","p":{"Hero":{"intState":0}}}),
            json!({"cmd":"ct","p":{"Rival":{"intState":"0"}}}),
            json!({"cmd":"ct","m":{"9":{"intState":2,"intHP":0}}}),
            json!({"cmd":"cb","p":{"Rival":{"intHP":0}}}),
            json!({"cmd":"uotls","unm":"Rival","o":{"intState":0}}),
            json!({"cmd":"uotls","unm":"Rival","o":{"strFrame":"r2"}}),
            json!(["uotls", "-1", "Rival", "intState:0"]),
            json!(["uotls", "-1", "Rival", "strFrame:r2,strPad:Left"]),
            json!(["exitArea", "-1", "4", "Rival"]),
            json!(["spcs", "-1", "9", "52"]),
            json!({"cmd":"moveToArea","areaName":"battleon-1"}),
            json!(["gtc", "-1", "r2", "Left"]),
            json!(["mtcid", "-1", "42"]),
            json!(["dungeonMTC", "-1", "true", "r2,Left"]),
            json!({"cmd":"mtls","id":9,"o":{"intHP":0}}),
            json!(["mtls", "-1", "9", "intHP:0"]),
        ] {
            let mut checked = false;
            let loader = FakeLoader::new(move |name, _| {
                assert_eq!(name, "skua.monsterDeath");
                Ok(Value::Bool(std::mem::replace(&mut checked, true)))
            });
            let events = Events::default();
            let condition = Condition::MonsterDeath;
            let wait = condition.wait(
                &loader,
                events.subscribe_unbounded(condition.filter()),
                None,
            );
            pin!(wait);
            let short = Duration::from_millis(50);
            assert!(timeout(short, &mut wait).await.is_err());
            events.publish(&packet(body.clone()));
            assert!(matches!(timeout(short, wait).await, Ok(Ok(true))), "{body}");
            assert_eq!(loader.total_calls(), 2, "{body}");
        }
    }

    #[test]
    fn target_loss_accepts_spaced_updates_and_ignores_other_zeros() {
        let wants = Condition::MonsterDeath.filter();
        for (body, expected) in [
            (r#"{"intMP":0,"intHP":100,"intState":2}"#, false),
            (r#"{"intHP" : "0"}"#, true),
            (r#"{"intState" : 0}"#, true),
        ] {
            let packet =
                format!(r#"{{"type":"json","dataObj":{{"cmd":"ct","p":{{"Hero":{body}}}}}}}"#);
            assert_eq!(
                wants(&Event::ExtensionResponse {
                    packet: packet.into()
                }),
                expected
            );
        }
    }

    #[test]
    fn quest_and_drop_waits_skip_room_combat_updates() {
        let events = Events::default();
        for condition in [
            Condition::Quest {
                quest_id: 42,
                in_progress: true,
            },
            Condition::Drop {
                query: Some(DropQuery::Name("*".into())),
                present: true,
            },
        ] {
            let subscription = events.subscribe_unbounded(condition.filter());
            events.publish(&packet(
                json!({"cmd":"ct","p":{"Rival":{"intState":2,"intHP":50}}}),
            ));
            events.publish(&packet(
                json!({"cmd":"uotls","unm":"Rival","o":{"intState":1}}),
            ));
            assert_eq!(subscription.pending(), 0);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn local_target_changes_and_timeouts_do_not_need_packets() {
        for (ms, expected, calls) in [(Some(0), false, 1), (Some(140), false, 2), (None, true, 3)] {
            let mut checks = 0;
            let loader = FakeLoader::new(move |name, _| {
                assert_eq!(name, "skua.monsterDeath");
                checks += 1;
                Ok(Value::Bool(checks == 3))
            });
            let events = Events::default();
            let condition = Condition::MonsterDeath;
            let start = Instant::now();
            let result = condition
                .wait(&loader, events.subscribe_unbounded(condition.filter()), ms)
                .await;
            assert_eq!(result, Ok(expected));
            assert_eq!(start.elapsed(), Duration::from_millis(ms.unwrap_or(2000)));
            assert_eq!(loader.total_calls(), calls);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn disconnect_ends_an_unbounded_wait_without_another_game_call() {
        let loader = FakeLoader::new(|_, _| Ok(Value::Bool(false)));
        let events = Events::default();
        let condition = Condition::MonsterDeath;
        let subscription = events.subscribe_unbounded(condition.filter());
        events.publish(&Event::Connection {
            status: "OnConnectionLost".into(),
        });
        assert_eq!(condition.wait(&loader, subscription, None).await, Ok(true));
        assert_eq!(loader.total_calls(), 1);
    }

    #[test]
    fn drop_queries_distinguish_the_wildcard_from_a_padded_name() {
        for (query, expected) in [
            (json!(" Ore "), Value::Null),
            (json!(" * "), Value::Null),
            (json!("*"), Value::String("*".into())),
            (json!("Ore"), Value::String("Ore".into())),
            (json!({"itemId":9}), Value::Number(9.0)),
        ] {
            let loader = FakeLoader::new(move |name, args| {
                assert_eq!(name, "skua.dropReady");
                assert_eq!(args, &[expected.clone(), Value::Bool(true)]);
                Ok(Value::Bool(false))
            });
            let condition: Condition =
                serde_json::from_value(json!({"kind":"drop","query":query,"present":true}))
                    .unwrap();
            assert_eq!(condition.ready(&loader), Ok(false));
            assert_eq!(loader.total_calls(), 1);
        }
    }
}
