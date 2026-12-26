use std::{cell::RefCell, collections::HashMap, rc::Rc, time::Duration};

use serde::Deserialize;
use serde_json::Value;

use super::{
    calls::{CallId, CallResult, OperationError},
    loop_taunt::{self, Answered, Taunting, refuse},
};
use crate::{
    army::{Armies, ArmyInfo, Gear, Member, Offer},
    bridge::{Event, Loader, Subscription},
    domain::{
        arguments::{Millis, Name},
        auth,
    },
    ids::RunId,
};

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(
    tag = "op",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub(crate) enum Request {
    Start {
        name: Name,
        timeout_ms: Option<Millis>,
    },
    Sync {
        label: String,
        timeout_ms: Option<Millis>,
    },
    Gather {
        label: String,
        value: Value,
        timeout_ms: Option<Millis>,
    },
    Until {
        label: String,
        done: bool,
    },
    Report {
        done: bool,
    },
    Settle {
        timeout_ms: Option<Millis>,
    },
    Gear {
        name: String,
    },
    Rotate {
        label: String,
        players: Vec<usize>,
    },
    Turn {
        label: String,
        acted: Option<bool>,
    },
    Leave {
        label: String,
    },
    LoopTaunt {
        plan: Vec<Vec<loop_taunt::Target>>,
        timeout_ms: Option<Millis>,
    },
    TauntTurn {
        answered: Option<Answered>,
    },
    TauntLeave,
}

#[derive(Default)]
pub(crate) struct Membership {
    slot: RefCell<Slot>,
}

#[derive(Default)]
enum Slot {
    #[default]
    Idle,
    Starting,
    Joined(Rc<Joined>),
}

struct Joined {
    owner: CallId,
    member: Member,
    rotations: RefCell<HashMap<String, CallId>>,
    taunting: RefCell<Option<(CallId, Rc<Taunting>)>>,
}

impl Membership {
    pub(super) fn cancel(&self, id: CallId) {
        let mut slot = self.slot.borrow_mut();
        let Slot::Joined(joined) = &*slot else { return };
        if joined.owner == id {
            // A parallel step may still hold the member while it waits for the group.
            joined.member.leave();
            *slot = Slot::Idle;
            return;
        }
        joined
            .taunting
            .borrow_mut()
            .take_if(|(owner, _)| *owner == id);
        joined.rotations.borrow_mut().retain(|label, owner| {
            if *owner != id {
                return true;
            }
            joined.member.leave_rotation(label);
            false
        });
    }
}

struct Starting<'a>(&'a Membership);

impl Drop for Starting<'_> {
    fn drop(&mut self) {
        let mut slot = self.0.slot.borrow_mut();
        if matches!(*slot, Slot::Starting) {
            *slot = Slot::Idle;
        }
    }
}

pub(super) async fn serve(
    armies: &Armies,
    loader: &impl Loader,
    subscribe: impl Fn(fn(&Event) -> bool) -> Subscription,
    run: RunId,
    membership: &Membership,
    id: CallId,
    request: Request,
) -> CallResult {
    let joined = || match &*membership.slot.borrow() {
        Slot::Joined(joined) => Ok(joined.clone()),
        Slot::Idle | Slot::Starting => Err(refuse("Call Army.start before other army calls.")),
    };
    Ok(match request {
        Request::Start { name, timeout_ms } => reply!(
            Option<ArmyInfo>,
            start(
                armies,
                loader,
                run,
                membership,
                id,
                name.as_str(),
                timeout_ms.map(Into::into)
            )
            .await?
        ),
        Request::Sync { label, timeout_ms } => reply!(
            (),
            joined()?
                .member
                .sync(&label, timeout_ms.map(Into::into))
                .await?
        ),
        Request::Gather {
            label,
            value,
            timeout_ms,
        } => reply!(
            Vec<Value>,
            joined()?
                .member
                .gather(&label, value, timeout_ms.map(Into::into))
                .await?
        ),
        Request::Until { label, done } => reply!(bool, joined()?.member.until(&label, done)?),
        Request::Report { done } => reply!(bool, joined()?.member.report(done)?),
        Request::Settle { timeout_ms } => {
            reply!(
                (),
                joined()?.member.settle(timeout_ms.map(Into::into)).await?
            )
        }
        Request::Gear { name } => reply!(Gear, joined()?.member.gear(&name)?),
        Request::Rotate { label, players } => reply!(bool, {
            let joined = joined()?;
            let active = joined.member.rotate(&label, &players)?;
            if active {
                joined.rotations.borrow_mut().insert(label, id);
            }
            active
        }),
        Request::Turn { label, acted } => reply!((), joined()?.member.turn(&label, acted).await?),
        Request::Leave { label } => reply!((), {
            let joined = joined()?;
            if joined.rotations.borrow_mut().remove(&label).is_some() {
                joined.member.leave_rotation(&label);
            }
        }),
        Request::LoopTaunt { plan, timeout_ms } => reply!((), {
            let joined = joined()?;
            if joined.taunting.borrow().is_some() {
                return Err(refuse("This player is already loop taunting.").into());
            }
            let taunting = loop_taunt::join(
                &joined.member,
                loader,
                &subscribe,
                plan,
                timeout_ms.map(Into::into),
            )
            .await?;
            *joined.taunting.borrow_mut() = Some((id, Rc::new(taunting)));
        }),
        Request::TauntTurn { answered } => reply!(Option<Offer>, {
            let joined = joined()?;
            let taunting = joined.taunting.borrow().clone();
            if let Some((_, taunting)) = taunting {
                taunting.turn(loader, &subscribe, answered).await?
            } else {
                None
            }
        }),
        Request::TauntLeave => reply!((), {
            joined()?.taunting.borrow_mut().take();
        }),
    })
}

async fn start(
    armies: &Armies,
    loader: &impl Loader,
    run: RunId,
    membership: &Membership,
    id: CallId,
    name: &str,
    timeout: Option<Duration>,
) -> Result<Option<ArmyInfo>, OperationError> {
    {
        let mut slot = membership.slot.borrow_mut();
        if !matches!(*slot, Slot::Idle) {
            return Err(refuse("This script already started an army.").into());
        }
        *slot = Slot::Starting;
    }
    let starting = Starting(membership);
    let username = auth::connected_username(loader)?
        .ok_or_else(|| refuse("Log in before starting an army."))?;
    let Some(member) = armies.start(name, run, &username, timeout).await? else {
        return Ok(None);
    };
    let info = member.info();
    *starting.0.slot.borrow_mut() = Slot::Joined(Rc::new(Joined {
        owner: id,
        member,
        rotations: RefCell::default(),
        taunting: RefCell::default(),
    }));
    Ok(Some(info))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::{
        bridge::{Events, Value as LoaderValue},
        domain::testing::{FakeLoader, value},
    };

    fn logged_in(username: &'static str) -> FakeLoader {
        login(username, true)
    }

    fn login(username: &'static str, connected: bool) -> FakeLoader {
        FakeLoader::new(move |callback, _| {
            Ok(match callback {
                "flash.getGameObjectS" => LoaderValue::from(format!("\"{username}\"")),
                "auth.isLoggedIn" => LoaderValue::Bool(connected),
                _ => panic!("unexpected {callback}"),
            })
        })
    }

    fn refused(message: &str) -> CallResult {
        Err(refuse(message).into())
    }

    #[tokio::test]
    async fn army_calls_need_a_logged_in_player_and_one_started_army() {
        let mut random = [0; 8];
        getrandom::getrandom(&mut random).unwrap();
        let folder =
            std::env::temp_dir().join(format!("mira-army-calls-{:x}", u64::from_ne_bytes(random)));
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("solo.yaml"), "players: [player1]\nroom: 7\n").unwrap();
        let armies = Armies::new(folder.clone());
        let membership = Membership::default();
        let events = Events::default();
        let start = || Request::Start {
            name: " solo ".into(),
            timeout_ms: None,
        };
        let sync = Request::Sync {
            label: "ready".into(),
            timeout_ms: None,
        };

        assert_eq!(
            serve(
                &armies,
                &logged_in("player1"),
                |wants| events.subscribe(wants),
                RunId(1),
                &membership,
                CallId(1),
                sync.clone()
            )
            .await,
            refused("Call Army.start before other army calls.")
        );
        let logged_out = login("player1", false);
        assert_eq!(
            serve(
                &armies,
                &logged_out,
                |wants| events.subscribe(wants),
                RunId(1),
                &membership,
                CallId(1),
                start()
            )
            .await,
            refused("Log in before starting an army.")
        );
        assert_eq!(
            serve(
                &armies,
                &logged_in(""),
                |wants| events.subscribe(wants),
                RunId(1),
                &membership,
                CallId(1),
                start()
            )
            .await,
            refused("Log in before starting an army.")
        );
        assert_eq!(
            serve(
                &armies,
                &logged_in("player1"),
                |wants| events.subscribe(wants),
                RunId(1),
                &membership,
                CallId(1),
                start()
            )
            .await,
            Ok(json!({
                "name": "solo",
                "number": 1,
                "size": 1,
                "room": 7,
                "players": ["player1"],
            }))
        );
        assert_eq!(
            serve(
                &armies,
                &logged_in("player1"),
                |wants| events.subscribe(wants),
                RunId(1),
                &membership,
                CallId(1),
                start()
            )
            .await,
            refused("This script already started an army.")
        );
        assert_eq!(
            serve(
                &armies,
                &logged_in("player1"),
                |wants| events.subscribe(wants),
                RunId(1),
                &membership,
                CallId(1),
                Request::Gather {
                    label: "count".into(),
                    value: json!(5),
                    timeout_ms: None,
                },
            )
            .await,
            Ok(json!([5]))
        );
        let _ = std::fs::remove_dir_all(folder);
    }

    fn armies(players: &str) -> (Armies, std::path::PathBuf) {
        let mut random = [0; 8];
        getrandom::getrandom(&mut random).unwrap();
        let folder =
            std::env::temp_dir().join(format!("mira-army-taunt-{:x}", u64::from_ne_bytes(random)));
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(
            folder.join("army.yaml"),
            format!("players: [{players}]\nroom: 7\n"),
        )
        .unwrap();
        (Armies::new(folder.clone()), folder)
    }

    #[tokio::test]
    async fn a_cancelled_start_ends_the_group_even_if_a_parallel_step_holds_the_member() {
        let (armies, folder) = armies("player1, player2");
        let membership = Membership::default();
        let events = Events::default();
        let loader = logged_in("player1");
        let ask = |id, request| {
            serve(
                &armies,
                &loader,
                |wants| events.subscribe(wants),
                RunId(1),
                &membership,
                CallId(id),
                request,
            )
        };
        let start = Request::Start {
            name: "army".into(),
            timeout_ms: None,
        };
        let peer = || armies.start("army", RunId(2), "player2", None);
        let (first, second) = tokio::join!(ask(1, start.clone()), peer());
        first.unwrap();
        let second = second.unwrap().unwrap();
        let mut step = std::pin::pin!(ask(
            2,
            Request::Sync {
                label: "ready".into(),
                timeout_ms: None
            }
        ));
        assert!(futures::poll!(&mut step).is_pending());
        membership.cancel(CallId(1));
        assert!(matches!(
            futures::poll!(&mut step),
            std::task::Poll::Ready(Err(_))
        ));
        assert!(second.sync("ready", None).await.is_err());
        let (first, second) = tokio::join!(ask(3, start), peer());
        first.unwrap();
        second.unwrap().unwrap();
        let _ = std::fs::remove_dir_all(folder);
    }

    fn facing_the_boss(username: &'static str) -> FakeLoader {
        FakeLoader::new(move |callback, _| {
            Ok(match callback {
                "flash.getGameObjectS" => LoaderValue::from(format!("\"{username}\"")),
                "auth.isLoggedIn" | "player.hasAvatar" => LoaderValue::Bool(true),
                "player.getCell" => LoaderValue::String("r1".into()),
                "player.isAlive" => LoaderValue::Bool(true),
                "player.getUserId" => LoaderValue::Number(1.0),
                "world.findMonster" => value(json!({
                    "monMapId": 7, "name": "Boss", "cell": "r1", "hp": 100, "state": 1
                })),
                "combat.getConsumableSkillItem" => value(json!({ "itemId": 12917, "ready": true })),
                "combat.getSkillCooldownRemaining" => LoaderValue::Number(0.0),
                _ => LoaderValue::Null,
            })
        })
    }

    fn server(packet: serde_json::Value) -> Event {
        Event::ExtensionResponse {
            packet: json!({ "type": "json", "dataObj": packet })
                .to_string()
                .into(),
        }
    }

    fn taunt_the_boss(on: serde_json::Value, skips: bool) -> Request {
        let plan = json!([[{ "target": "Boss", "players": [1, 2], "on": on, "skips": skips }]]);
        Request::LoopTaunt {
            plan: serde_json::from_value(plan).unwrap(),
            timeout_ms: None,
        }
    }

    #[tokio::test(start_paused = true)]
    async fn loop_taunt_only_asks_players_with_skip_when_before_casting() {
        use futures::FutureExt;

        let (armies, folder) = armies("player1, player2");
        let players = ["player1", "player2"].map(|name| {
            (
                Membership::default(),
                Events::default(),
                facing_the_boss(name),
            )
        });
        let serve = |player: usize, request| {
            let (membership, events, loader) = &players[player];
            serve(
                &armies,
                loader,
                |wants| events.subscribe(wants),
                RunId(1),
                membership,
                CallId(1),
                request,
            )
        };
        let join = |player, skips| async move {
            serve(
                player,
                Request::Start {
                    name: "army".into(),
                    timeout_ms: None,
                },
            )
            .await
            .unwrap();
            serve(player, taunt_the_boss(json!({ "type": "focus" }), skips))
                .await
                .unwrap();
        };
        tokio::join!(join(0, true), join(1, false));
        let [(_, _, first), (_, _, second)] = &players;
        let setup = [
            "auth.isLoggedIn",
            "flash.getGameObjectS",
            "world.findMonster",
        ];
        assert_eq!(first.calls(), setup);
        assert_eq!(second.calls(), setup);

        let turn = |player, answered| serve(player, Request::TauntTurn { answered });
        let offer = turn(0, None).now_or_never().unwrap().unwrap();
        assert_eq!(offer["assignment"], 0);
        let pass =
            serde_json::from_value(json!({ "lease": offer["lease"], "cast": false })).unwrap();
        assert!(turn(0, Some(pass)).now_or_never().is_none());
        assert!(turn(1, None).now_or_never().is_none());
        assert_eq!(first.count("combat.castConsumableOnMonster"), 0);
        assert_eq!(second.count("combat.castConsumableOnMonster"), 1);
        assert_eq!(first.total_calls(), setup.len() + 3);
        assert_eq!(second.total_calls(), setup.len() + 3 + 3);
        let _ = std::fs::remove_dir_all(folder);
    }

    #[tokio::test]
    async fn a_player_that_changes_maps_while_deciding_to_skip_does_not_cast() {
        let (armies, folder) = armies("player1");
        let membership = Membership::default();
        let events = Events::default();
        let loader = facing_the_boss("player1");
        let serve = |request| {
            serve(
                &armies,
                &loader,
                |wants| events.subscribe(wants),
                RunId(1),
                &membership,
                CallId(1),
                request,
            )
        };
        serve(Request::Start {
            name: "army".into(),
            timeout_ms: None,
        })
        .await
        .unwrap();
        let plan = json!([[{ "target": "Boss", "players": [1], "on": { "type": "focus" }, "skips": true }]]);
        serve(Request::LoopTaunt {
            plan: serde_json::from_value(plan).unwrap(),
            timeout_ms: None,
        })
        .await
        .unwrap();
        let offer = serve(Request::TauntTurn { answered: None }).await.unwrap();
        events.publish(&server(
            json!({ "cmd": "moveToArea", "strMapName": "battleon" }),
        ));
        let answered = json!({ "lease": offer["lease"], "cast": true });
        assert_eq!(
            serve(Request::TauntTurn {
                answered: Some(serde_json::from_value(answered).unwrap()),
            })
            .await,
            Ok(Value::Null)
        );
        assert_eq!(loader.count("combat.castConsumableOnMonster"), 0);
        let _ = std::fs::remove_dir_all(folder);
    }

    #[tokio::test(start_paused = true)]
    async fn a_boss_that_respawns_before_everyone_starts_is_on_the_same_life_for_all() {
        let (armies, folder) = armies("player1, player2");
        let players = [
            (
                Membership::default(),
                Events::default(),
                facing_the_boss("player1"),
            ),
            (
                Membership::default(),
                Events::default(),
                facing_the_boss("player2"),
            ),
        ];
        let serve = |player: usize, request| {
            let (membership, events, loader) = &players[player];
            serve(
                &armies,
                loader,
                |wants| events.subscribe(wants),
                RunId(1),
                membership,
                CallId(1),
                request,
            )
        };
        let start = |player| {
            serve(
                player,
                Request::Start {
                    name: "army".into(),
                    timeout_ms: None,
                },
            )
        };
        let (first, second) = tokio::join!(start(0), start(1));
        first.unwrap();
        second.unwrap();
        let on = json!({ "type": "message", "includes": "prepares" });
        let mut early = std::pin::pin!(serve(0, taunt_the_boss(on.clone(), true)));
        assert!(
            tokio::time::timeout(Duration::ZERO, &mut early)
                .await
                .is_err()
        );
        players[0].1.publish(&server(
            json!({ "cmd": "ct", "m": { "7": { "intState": 0 } } }),
        ));
        players[0].1.publish(&Event::ExtensionResponse {
            packet: json!({ "type": "str", "dataObj": ["respawnMon", "-1", "7"] })
                .to_string()
                .into(),
        });
        let (early, late) = tokio::join!(early, serve(1, taunt_the_boss(on, true)));
        early.unwrap();
        late.unwrap();
        let waiting = Duration::from_secs(10);
        let turn = || Request::TauntTurn { answered: None };
        assert!(
            tokio::time::timeout(waiting, serve(0, turn()))
                .await
                .is_err()
        );
        serve(0, Request::TauntLeave).await.unwrap();
        let message = json!({ "cmd": "umsg", "s": "The boss prepares a heavy attack!" });
        players[1].1.publish(&server(message));
        let offer = tokio::time::timeout(waiting, serve(1, turn())).await;
        assert!(
            matches!(offer, Ok(Ok(Value::Object(_)))),
            "player 2 heard the message, so it is their turn: {offer:?}"
        );
        let _ = std::fs::remove_dir_all(folder);
    }
}
