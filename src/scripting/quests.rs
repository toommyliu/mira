use serde::Deserialize;

use super::calls::CallResult;
use crate::{
    automation::config::present,
    bridge::{self, Event, Loader, Subscription},
    domain::{self, quests},
};

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(
    tag = "op",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub(crate) enum Request {
    Get {
        quest_id: i32,
        silent: Option<bool>,
    },
    LoadBatch {
        quest_ids: Vec<i32>,
        silent: Option<bool>,
    },
    Accepted,
    InProgress {
        quest_id: i32,
    },
    Available {
        quest_id: i32,
    },
    CanComplete {
        quest_id: i32,
    },
    MaxTurnIns {
        quest_id: i32,
    },
    Accept {
        quest_id: i32,
        silent: Option<bool>,
    },
    AcceptBatch {
        quest_ids: Vec<i32>,
        silent: Option<bool>,
    },
    Complete {
        quest_id: i32,
        #[serde(default)]
        turn_ins: quests::TurnIns,
        #[serde(default, deserialize_with = "present")]
        reward_item_id: Option<i32>,
    },
    Abandon {
        quest_id: i32,
    },
    History {
        quest_id: i32,
        silent: Option<bool>,
    },
    FakeComplete {
        quest_id: i32,
        silent: Option<bool>,
    },
}

pub(super) async fn serve(
    loader: &impl Loader,
    subscribe: impl Fn(fn(&Event) -> bool) -> Subscription,
    request: Request,
) -> CallResult {
    Ok(match request {
        Request::Get { quest_id, silent } => reply!(
            Option<quests::Quest>,
            quests::get(loader, quest_id, silent.unwrap_or(true)).await?
        ),
        Request::LoadBatch { quest_ids, silent } => reply!(
            Vec<bool>,
            quests::load_batch(loader, &quest_ids, silent.unwrap_or(false)).await?
        ),
        Request::AcceptBatch { quest_ids, silent } => reply!(
            Vec<bool>,
            quests::accept_batch(loader, subscribe, &quest_ids, silent.unwrap_or(false)).await?
        ),
        Request::Accept { quest_id, silent } => reply!(
            bool,
            quests::accept(loader, subscribe, quest_id, silent.unwrap_or(false)).await?
        ),
        Request::Complete {
            quest_id,
            turn_ins,
            reward_item_id,
        } => reply!(
            bool,
            quests::complete(loader, subscribe, quest_id, turn_ins, reward_item_id).await?
                == quests::Completion::Succeeded
        ),
        Request::History { quest_id, silent } => reply!(
            Option<quests::History>,
            quests::history(loader, quest_id, silent.unwrap_or(true)).await?
        ),
        Request::FakeComplete { quest_id, silent } => reply!(
            bool,
            quests::fake_complete(loader, quest_id, silent.unwrap_or(false)).await?
        ),
        Request::Accepted => reply!(Vec<quests::Quest>, quests::accepted(loader)?),
        Request::InProgress { quest_id } => {
            reply!(bool, bridge::quests::is_in_progress(loader, quest_id)?)
        }
        Request::Available { quest_id } => {
            reply!(bool, bridge::quests::is_available(loader, quest_id)?)
        }
        Request::CanComplete { quest_id } => {
            reply!(bool, bridge::quests::can_complete(loader, quest_id)?)
        }
        Request::MaxTurnIns { quest_id } => {
            reply!(i32, bridge::quests::get_max_turn_ins(loader, quest_id)?)
        }
        Request::Abandon { quest_id } => reply!(
            bool,
            domain::has_avatar(loader)? && bridge::quests::abandon(loader, quest_id)?
        ),
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::{
        bridge::{Events, Value},
        domain::testing::{FakeLoader, readiness, value},
    };

    #[tokio::test(start_paused = true)]
    async fn get_loads_silently_unless_the_quest_log_is_requested() {
        for (silent, expected) in [(None, true), (Some(false), false)] {
            let mut loaded = false;
            let loader = FakeLoader::new(move |callback, args| {
                Ok(match callback {
                    "player.hasAvatar" => Value::Bool(true),
                    "player.getReadiness" => readiness(true, true, true),
                    "quests.get" if loaded => value(json!({ "id": 7, "status": "available" })),
                    "quests.get" => Value::Null,
                    "quests.getPresence" => Value::List(vec![Value::Bool(loaded)]),
                    "quests.load" => {
                        assert_eq!(args, [Value::String("7".into()), Value::Bool(expected)]);
                        loaded = true;
                        Value::String("sent".into())
                    }
                    other => panic!("unexpected {other}"),
                })
            });
            let request = Request::Get {
                quest_id: 7,
                silent,
            };
            let reply = serve(&loader, |_| unreachable!(), request).await.unwrap();
            assert_eq!(reply["status"], "available");
            assert_eq!(loader.count("quests.load"), 1);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn history_loads_silently_when_a_modal_blocks_the_quest_log() {
        let mut loaded = false;
        let loader = FakeLoader::new(move |callback, args| {
            Ok(match callback {
                "player.hasAvatar" => Value::Bool(true),
                "player.getReadiness" => readiness(true, true, true),
                "quests.getHistory" if loaded => {
                    value(json!({ "completed": true, "onCooldown": true }))
                }
                "quests.getHistory" => Value::Null,
                "quests.getPresence" => Value::List(vec![Value::Bool(loaded)]),
                "quests.load" if args[1] == Value::Bool(false) => Value::String("blocked".into()),
                "quests.load" => {
                    loaded = true;
                    Value::String("sent".into())
                }
                other => panic!("unexpected {other}"),
            })
        });
        for (silent, expected) in [
            (Some(false), json!(null)),
            (None, json!({ "completed": true, "onCooldown": true })),
        ] {
            let request = Request::History {
                quest_id: 7,
                silent,
            };
            assert_eq!(
                serve(&loader, |_| unreachable!(), request).await,
                Ok(expected)
            );
        }
        assert_eq!(loader.count("quests.load"), 2);
    }

    #[test]
    fn invalid_turn_in_counts_cannot_request_the_maximum() {
        for invalid in [json!("max"), json!(null), json!(1.5)] {
            let request = json!({ "op": "complete", "questId": 7, "turnIns": invalid });
            assert!(serde_json::from_value::<Request>(request).is_err());
        }
    }

    #[tokio::test(start_paused = true)]
    async fn completion_uses_the_maximum_unless_given_an_exact_count() {
        for (request, method) in [
            (
                json!({ "op": "complete", "questId": 7, "rewardItemId": 42 }),
                "quests.completeMax",
            ),
            (
                json!({ "op": "complete", "questId": 7, "rewardItemId": 42, "turnIns": 1 }),
                "quests.complete",
            ),
        ] {
            let loader = FakeLoader::new(move |callback, actual| {
                Ok(match callback {
                    "player.getReadiness" => readiness(true, true, true),
                    "world.isActionAvailable" => Value::Bool(true),
                    "quests.complete" => {
                        assert_eq!(value(json!([7, 1, 42])), Value::List(actual.to_vec()));
                        Value::Bool(false)
                    }
                    "quests.completeMax" => {
                        assert_eq!(value(json!([7, 42])), Value::List(actual.to_vec()));
                        Value::String("ineligible".into())
                    }
                    other => panic!("unexpected {other}"),
                })
            });
            let events = Events::default();
            let request = serde_json::from_value(request).unwrap();
            assert_eq!(
                serve(&loader, |wants| events.subscribe(wants), request).await,
                Ok(json!(false))
            );
            assert_eq!(loader.count(method), 1);
        }
    }

    #[tokio::test]
    async fn out_of_game_reads_are_empty_and_actions_do_nothing() {
        let loader = FakeLoader::new(|callback, _| match callback {
            "auth.isLoggedIn" | "player.hasAvatar" => Ok(Value::Bool(false)),
            "player.getReadiness" => Ok(readiness(false, false, false)),
            "quests.getAccepted" => Ok(Value::List(vec![])),
            "quests.isAvailable" | "quests.canComplete" | "quests.isInProgress" => {
                Ok(Value::Bool(false))
            }
            "quests.getMaxTurnIns" => Ok(Value::Number(0.0)),
            other => panic!("{other} was called while out of game"),
        });
        let events = Events::default();
        for (request, expected) in [
            (
                Request::Get {
                    quest_id: 1,
                    silent: None,
                },
                json!(null),
            ),
            (
                Request::LoadBatch {
                    quest_ids: vec![1, 2],
                    silent: None,
                },
                json!([false, false]),
            ),
            (
                Request::AcceptBatch {
                    quest_ids: vec![1, 2],
                    silent: None,
                },
                json!([false, false]),
            ),
            (Request::Accepted, json!([])),
            (Request::InProgress { quest_id: 1 }, json!(false)),
            (Request::Available { quest_id: 1 }, json!(false)),
            (Request::CanComplete { quest_id: 1 }, json!(false)),
            (Request::MaxTurnIns { quest_id: 1 }, json!(0)),
            (
                Request::Accept {
                    quest_id: 1,
                    silent: Some(true),
                },
                json!(false),
            ),
            (
                Request::Complete {
                    quest_id: 1,
                    turn_ins: quests::TurnIns::Maximum,
                    reward_item_id: None,
                },
                json!(false),
            ),
            (Request::Abandon { quest_id: 1 }, json!(false)),
            (
                Request::History {
                    quest_id: 1,
                    silent: None,
                },
                json!(null),
            ),
            (
                Request::FakeComplete {
                    quest_id: 1,
                    silent: None,
                },
                json!(false),
            ),
        ] {
            assert_eq!(
                serve(&loader, |wants| events.subscribe(wants), request.clone()).await,
                Ok(expected),
                "{request:?}"
            );
        }
    }
}
