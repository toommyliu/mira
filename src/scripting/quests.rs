use serde::Deserialize;
use serde_json::json;

use super::calls::Reply;
use crate::{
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

impl Request {
    fn without_avatar(&self) -> serde_json::Value {
        match self {
            Request::Accepted => json!([]),
            Request::MaxTurnIns { .. } => json!(0),
            _ => json!(false),
        }
    }
}

pub(super) async fn serve(
    loader: &impl Loader,
    subscribe: impl Fn(fn(&Event) -> bool) -> Subscription,
    request: Request,
) -> Reply {
    Ok(match request {
        Request::Get { quest_id, silent } => {
            json!(quests::get(loader, quest_id, silent.unwrap_or(true)).await?)
        }
        Request::LoadBatch { quest_ids, silent } => {
            json!(quests::load_batch(loader, &quest_ids, silent.unwrap_or(false)).await?)
        }
        Request::AcceptBatch { quest_ids, silent } => json!(
            quests::accept_batch(loader, subscribe, &quest_ids, silent.unwrap_or(false)).await?
        ),
        Request::Accept { quest_id, silent } => {
            json!(quests::accept(loader, subscribe, quest_id, silent.unwrap_or(false)).await?)
        }
        Request::Complete {
            quest_id,
            turn_ins,
            reward_item_id,
        } => json!(
            quests::complete(loader, subscribe, quest_id, turn_ins, reward_item_id).await?
                == quests::Completion::Succeeded
        ),
        Request::History { quest_id, silent } => {
            json!(quests::history(loader, quest_id, silent.unwrap_or(true)).await?)
        }
        Request::FakeComplete { quest_id, silent } => {
            json!(quests::fake_complete(loader, quest_id, silent.unwrap_or(false)).await?)
        }
        request if !domain::has_avatar(loader)? => request.without_avatar(),
        Request::Accepted => json!(quests::accepted(loader)?),
        Request::InProgress { quest_id } => {
            json!(bridge::quests::is_in_progress(loader, quest_id)?)
        }
        Request::Available { quest_id } => json!(bridge::quests::is_available(loader, quest_id)?),
        Request::CanComplete { quest_id } => json!(bridge::quests::can_complete(loader, quest_id)?),
        Request::MaxTurnIns { quest_id } => {
            json!(bridge::quests::get_max_turn_ins(loader, quest_id)?)
        }
        Request::Abandon { quest_id } => json!(bridge::quests::abandon(loader, quest_id)?),
    })
}

#[cfg(test)]
mod tests {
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

    #[tokio::test]
    #[ignore = "requires AS3_SDK or FLEX_HOME with bin/mxmlc"]
    async fn quest_window_reads_sparse_rewards_and_indexes_only_static_waiting_quests() {
        let (_player, loader) = bridge::tests::as3_fixture("as3/tests/reads", "target/quests.swf");
        let mut world = json!({
            "questTree": {
                "7": {
                    "QuestID":"7", "status":"p",
                    "turnin":[{"ItemID":"14","iQty":"3"}],
                    "oItems":{"14":{"sName":"Shard"}},
                    "reward":[{"ItemID":"8","iQty":"2","iRate":"12.5","iType":1}],
                    "oRewards":{
                        "itemsR":{"8":{"ItemID":"8","sName":"Dust","iStk":"25"}},
                        "itemsC":{"0":{"ItemID":"12","sName":"Token","iQty":1}}
                    }
                },
                "8":{"sName":"Once","bOnce":"1","iSlot":-1},
                "9":{"QuestID":9,"sField":"iw0","iIndex":0},
                "10":{"QuestID":10,"status":"p","turnin":[{"ItemID":14,"iQty":1}],"strDynamic":""},
                "11":{"QuestID":11,"status":"p","turnin":[{"ItemID":14,"iQty":1},{"ItemID":15}]},
                "12":{"QuestID":12,"status":"p","reward":[{"ItemID":"501","iType":"2","iQty":2}]}
            },
            "invTree":{}
        });
        let set = |world: &serde_json::Value| {
            loader
                .call("setQuestWorld", vec![value(world.clone())])
                .unwrap()
        };
        set(&world);
        let sparse = quests::drop_items(&loader, &[12], true, false).unwrap();
        assert_eq!(sparse.ids, [501]);
        assert!(sparse.names.is_empty());
        assert!(!sparse.unresolved);
        let get = |quest_id| {
            serve(
                &loader,
                |_| unreachable!(),
                Request::Get {
                    quest_id,
                    silent: None,
                },
            )
        };
        let quest = get(7).await.unwrap();
        assert_eq!(quest["status"], "inProgress");
        assert_eq!(
            quest["requirements"],
            json!([{"itemId":14,"name":"Shard","quantity":3}])
        );
        assert_eq!(
            quest["rewards"],
            json!([
                {"itemId":12,"name":"Token","quantity":1,"maxStack":1,"kind":"choice","dropChance":100.0},
                {"itemId":8,"name":"Dust","quantity":2,"maxStack":25,"kind":"roll","dropChance":12.5}
            ])
        );
        let once = get(8).await.unwrap();
        assert_eq!(once["id"], 8);
        assert_eq!(once["status"], "done");
        assert_eq!(get(9).await.unwrap()["status"], "waitingForReset");

        let check = |ids: &[i32]| quests::eligibility(&loader, ids).unwrap();
        use quests::Eligibility;
        assert!(matches!(check(&[7]), Eligibility::Waiting(_)));
        for id in [10, 11] {
            assert!(matches!(check(&[7, id]), Eligibility::Actions(actions) if actions.is_empty()));
        }
        assert_eq!(get(12).await.unwrap()["rewards"][0]["kind"], "choice");
        assert_eq!(
            bridge::quests::complete_max(&loader, 12, -1)
                .unwrap()
                .as_deref(),
            Some("blocked")
        );
        world["invTree"]["14"] = json!({"iQty":"3"});
        set(&world);
        assert!(matches!(
            check(&[7]),
            Eligibility::Actions(actions) if matches!(actions.as_slice(), [(7, quests::Action::Complete { needs_choice: true })])
        ));
        world["equipped"] = json!(14);
        set(&world);
        assert_eq!(
            bridge::quests::complete_max(&loader, 7, 12)
                .unwrap()
                .as_deref(),
            Some("ineligible")
        );
    }

    #[tokio::test(start_paused = true)]
    async fn local_quest_replies_cannot_confirm_actions_or_hide_the_server_answer() {
        for success in [false, true] {
            let events = std::rc::Rc::new(Events::default());
            let publisher = events.clone();
            let loader = FakeLoader::new(move |callback, _| {
                Ok(match callback {
                    "player.getReadiness" => readiness(true, true, true),
                    "world.isActionAvailable" => Value::Bool(true),
                    "quests.getPresence" => value(json!([true])),
                    "quests.isInProgress" => Value::Bool(false),
                    "quests.accept" | "quests.complete" => {
                        let cmd = if callback == "quests.accept" {
                            "acceptQuest"
                        } else {
                            "ccqr"
                        };
                        let text = |ok: bool| {
                            json!({"type":"json","dataObj":{
                                "cmd":cmd, "QuestID":"7", "bSuccess": if ok {"1"} else {"0"}
                            }})
                            .to_string()
                        };
                        let local = Event::parse(
                            "onExtensionResponse",
                            &[Value::List(vec![
                                "json".into(),
                                cmd.into(),
                                text(!success).into(),
                                Value::Bool(true),
                            ])],
                        )
                        .unwrap()
                        .unwrap();
                        publisher.publish(&local);
                        publisher.publish(&Event::ExtensionResponse {
                            packet: text(success).into(),
                        });
                        for _ in 0..=crate::bridge::MAILBOX_CAPACITY {
                            publisher.publish(&local);
                        }
                        Value::Bool(true)
                    }
                    other => panic!("unexpected {other}"),
                })
            });
            for request in [
                Request::Accept {
                    quest_id: 7,
                    silent: None,
                },
                Request::Complete {
                    quest_id: 7,
                    turn_ins: quests::TurnIns::Exact(1),
                    reward_item_id: None,
                },
            ] {
                assert_eq!(
                    serve(&loader, |wants| events.subscribe(wants), request).await,
                    Ok(json!(success))
                );
            }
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
