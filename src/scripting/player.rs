use serde::Deserialize;

use super::calls::CallResult;
use crate::{
    automation::config::present,
    bridge::{self, BridgeError, Event, Loader, Packets, Subscription},
    domain::{
        self,
        arguments::{Millis, Name},
        auras, auth,
        follow::{self, FollowStep, Here},
        player::{Boost, FactionQuery},
        players::Position,
        rooms::Rooms,
        roster::Viewer,
        world,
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
    Ready,
    Map,
    Cell,
    Pad,
    Hp,
    MaxHp,
    Mp,
    MaxMp,
    Level,
    Gold,
    Acs,
    State,
    WaitForCombatExit {
        timeout_ms: Option<Millis>,
    },
    Alive,
    Position,
    ClassName,
    UserId,
    CharId,
    Member,
    Afk,
    Factions,
    Faction {
        query: FactionQuery,
    },
    FactionRank {
        query: FactionQuery,
    },
    FactionRep {
        query: FactionQuery,
    },
    HasBoost {
        kind: Boost,
    },
    JoinMap {
        map: Name,
        cell: Option<Name>,
        pad: Option<Name>,
        #[serde(default)]
        rooms: Option<Rooms>,
    },
    JumpToCell {
        cell: Name,
        pad: Option<Name>,
    },
    GoToPlayer {
        username: Name,
    },
    WalkTo {
        x: f64,
        y: f64,
        #[serde(default, deserialize_with = "present")]
        speed: Option<f64>,
    },
    Rest {
        until_full: Option<bool>,
    },
    Outfits,
    Auras,
    Aura {
        name: Name,
    },
    HasAura {
        name: Name,
    },
    EquipOutfit {
        name: String,
        keep_colors: Option<bool>,
    },
    WearOutfit {
        name: String,
        keep_colors: Option<bool>,
    },
}

fn here(loader: &impl Loader) -> Result<Here, BridgeError> {
    Ok(Here {
        server: auth::current_server(loader)?.unwrap_or_default(),
        map: bridge::player::get_map(loader)?.unwrap_or_default(),
        room: world::room_number(loader)?,
        cell: bridge::player::get_cell(loader)?.unwrap_or_default(),
    })
}

pub(super) async fn serve(
    loader: &impl Loader,
    subscribe: impl Fn(fn(&Event) -> bool) -> Subscription,
    rooms: Rooms,
    roster: &Viewer,
    request: Request,
) -> CallResult {
    use bridge::player;
    Ok(match request {
        Request::Ready => reply!(bool, domain::ready(loader)?),
        Request::WaitForCombatExit { timeout_ms } => reply!(
            bool,
            domain::player::wait_for_combat_exit(loader, subscribe, timeout_ms.map(Into::into))
                .await?
        ),
        Request::JoinMap {
            map,
            cell,
            pad,
            rooms: chosen,
        } => reply!(
            bool,
            domain::player::join(
                loader,
                &subscribe,
                map.as_str(),
                chosen.unwrap_or(rooms),
                cell.as_ref().map(Name::as_str),
                pad.as_ref().map(Name::as_str)
            )
            .await?
        ),
        Request::JumpToCell { cell, pad } => reply!(
            bool,
            domain::player::jump(loader, cell.as_str(), pad.as_ref().map(Name::as_str), true)
                .await?
        ),
        Request::GoToPlayer { username } => reply!(bool, {
            let username = username.as_str();
            if username.is_empty()
                || !domain::wait_until_ready(loader).await?
                || !domain::player::respawned(loader, &subscribe).await?
            {
                false
            } else {
                let step = follow::step(&follow::sight(loader, roster, username)?, &here(loader)?);
                let joining = matches!(step, FollowStep::Join(_));
                let mut lost = follow::reach(loader, &subscribe, username, step).await?;
                if joining && lost.is_some() {
                    lost = follow::reach(loader, &subscribe, username, FollowStep::Goto).await?;
                }
                lost.is_none()
            }
        }),
        Request::WalkTo { x, y, speed } => reply!(
            bool,
            domain::player::walk_and_arrive(loader, x as i32, y as i32, speed).await?
        ),
        Request::Rest { until_full } => reply!(
            bool,
            domain::player::rest(loader, &subscribe, until_full.unwrap_or(false)).await?
        ),
        Request::EquipOutfit { name, keep_colors } => reply!(
            bool,
            domain::player::equip_outfit(loader, &subscribe, &name, keep_colors).await?
        ),
        Request::WearOutfit { name, keep_colors } => reply!(
            bool,
            domain::player::wear_outfit(loader, Packets::subscribe(&subscribe), &name, keep_colors)
                .await?
        ),
        Request::Factions => reply!(
            Vec<domain::player::Faction>,
            domain::player::factions(loader)?
        ),
        Request::Faction { query } => reply!(
            Option<domain::player::Faction>,
            domain::player::faction(loader, query)?
        ),
        Request::FactionRank { query } => {
            reply!(i32, player::get_faction_rank(loader, query.selector())?)
        }
        Request::FactionRep { query } => {
            reply!(i32, player::get_faction_rep(loader, query.selector())?)
        }
        Request::Map => reply!(Option<String>, player::get_map(loader)?),
        Request::Cell => reply!(Option<String>, player::get_cell(loader)?),
        Request::Pad => reply!(Option<String>, player::get_pad(loader)?),
        Request::Hp => reply!(i32, player::get_hp(loader)?),
        Request::MaxHp => reply!(i32, player::get_max_hp(loader)?),
        Request::Mp => reply!(i32, player::get_mp(loader)?),
        Request::MaxMp => reply!(i32, player::get_max_mp(loader)?),
        Request::Level => reply!(i32, player::get_level(loader)?),
        Request::Gold => reply!(i32, player::get_gold(loader)?),
        Request::Acs => reply!(i32, player::get_acs(loader)?),
        Request::State => reply!(Option<domain::State>, domain::player::state(loader)?),
        Request::Alive => reply!(bool, bridge::player::is_alive(loader)?),
        Request::Position => reply!(
            Option<Position>,
            domain::player::position(loader)?.map(|(x, y)| Position { x, y })
        ),
        Request::ClassName => reply!(Option<String>, player::get_class_name(loader)?),
        Request::UserId => reply!(i32, player::get_user_id(loader)?),
        Request::CharId => reply!(i32, player::get_char_id(loader)?),
        Request::Member => reply!(bool, player::is_member(loader)?),
        Request::Afk => reply!(bool, player::is_afk(loader)?),
        Request::HasBoost { kind } => reply!(bool, domain::player::has_boost(loader, kind)?),
        Request::Outfits => reply!(Vec<String>, domain::player::outfit_names(loader)?),
        Request::Auras => reply!(Vec<auras::Aura>, auras::player(loader)?),
        Request::Aura { name } => reply!(Option<auras::Aura>, auras::named(loader, name.as_str())?),
        Request::HasAura { name } => reply!(bool, bridge::player::has_aura(loader, name.as_str())?),
    })
}

#[cfg(test)]
mod tests {
    use std::{
        cell::{Cell, RefCell},
        rc::Rc,
        time::Duration,
    };

    use serde_json::json;

    use super::*;
    use crate::bridge::{Events, Value};
    use crate::domain::{
        roster::{PlayerPlace, PlayerPresence, Roster},
        testing::{FakeLoader, readiness},
    };

    async fn ask(loader: &FakeLoader, request: Request) -> CallResult {
        let events = Events::default();
        serve(
            loader,
            |wants| events.subscribe(wants),
            Rooms::Public,
            &Roster::default().seat().viewer(),
            request,
        )
        .await
    }

    async fn wait_for_exit(loader: &FakeLoader, events: &Events) -> CallResult {
        serve(
            loader,
            |wants| events.subscribe(wants),
            Rooms::Public,
            &Roster::default().seat().viewer(),
            Request::WaitForCombatExit { timeout_ms: None },
        )
        .await
    }

    fn update(name: &str, state: i32) -> Event {
        Event::ExtensionResponse {
            packet: json!({"type": "json", "dataObj": {"cmd": "uotls", "unm": name, "o": {"intState": state}}})
                .to_string().into(),
        }
    }

    fn fighter(state: &Rc<Cell<i32>>) -> FakeLoader {
        let state = state.clone();
        FakeLoader::new(move |callback, _| {
            Ok(match callback {
                "player.getAvatarState" => Value::Number(f64::from(state.get())),
                "flash.getGameObjectS" => Value::String(r#""Hero""#.into()),
                other => panic!("unexpected call {other}"),
            })
        })
    }

    #[tokio::test]
    async fn a_non_finite_coordinate_means_the_position_is_unavailable() {
        for (x, y) in [(f64::NAN, 2.0), (1.0, f64::INFINITY)] {
            let loader = FakeLoader::new(move |_, _| {
                Ok(Value::List(vec![Value::Number(x), Value::Number(y)]))
            });
            assert_eq!(ask(&loader, Request::Position).await, Ok(json!(null)));
        }
    }

    #[tokio::test]
    async fn names_reach_the_game_without_outer_space() {
        for (request, callback) in [
            (json!({"op": "aura", "name": " Focus\t"}), "player.getAura"),
            (
                json!({"op": "hasAura", "name": " Focus\t"}),
                "player.hasAura",
            ),
        ] {
            let loader = FakeLoader::new(move |name, args| {
                assert_eq!(name, callback);
                assert_eq!(args, [Value::String("Focus".into())]);
                Ok(Value::Null)
            });
            let _ = ask(&loader, serde_json::from_value(request).unwrap()).await;
            assert_eq!(loader.total_calls(), 1);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn combat_exit_reads_once_at_start_and_once_at_timeout() {
        let loader = fighter(&Rc::new(Cell::new(2)));
        let start = tokio::time::Instant::now();
        let request =
            serde_json::from_value(json!({"op": "waitForCombatExit", "timeoutMs": 100})).unwrap();
        let mut wait = std::pin::pin!(ask(&loader, request));
        for _ in 0..5 {
            assert!(futures::poll!(&mut wait).is_pending());
            assert_eq!(loader.total_calls(), 1);
            tokio::time::advance(Duration::from_millis(20)).await;
        }
        assert_eq!(wait.await, Ok(json!(false)));
        assert_eq!(start.elapsed(), Duration::from_millis(100));
        assert_eq!(loader.count("player.getAvatarState"), 2);
        assert_eq!(loader.total_calls(), 2);
    }

    #[tokio::test(start_paused = true)]
    async fn combat_exit_sees_a_change_during_the_initial_read() {
        let events = Rc::new(Events::default());
        let publisher = events.clone();
        let mut fighting = true;
        let loader = FakeLoader::new(move |callback, _| {
            Ok(match callback {
                "player.getAvatarState" if fighting => {
                    publisher.publish(&update("HERO", 1));
                    fighting = false;
                    Value::Number(2.0)
                }
                "player.getAvatarState" => Value::Number(1.0),
                "flash.getGameObjectS" => Value::String(r#""Hero""#.into()),
                other => panic!("unexpected call {other}"),
            })
        });
        let now = tokio::time::Instant::now();
        let result = wait_for_exit(&loader, &events).await;
        assert_eq!(result, Ok(json!(true)));
        assert_eq!(now.elapsed(), Duration::ZERO);
        assert_eq!(loader.count("player.getAvatarState"), 2);
        assert_eq!(events.subscribers(), 0);
    }

    #[tokio::test(start_paused = true)]
    async fn combat_exit_checks_only_our_exit_and_verifies_it_against_the_avatar() {
        let events = Events::default();
        let state = Rc::new(Cell::new(2));
        let loader = Rc::new(fighter(&state));
        let mut cooldown = std::pin::pin!(domain::CombatCooldown::default().track(
            loader.clone(),
            events.subscribe(domain::CombatCooldown::wants),
        ));
        let mut wait = std::pin::pin!(wait_for_exit(&loader, &events));
        assert!(futures::poll!(&mut wait).is_pending());
        for _ in 0..=bridge::MAILBOX_CAPACITY {
            events.publish(&Event::ExtensionResponse {
                packet: r#"{"type":"json","dataObj":{"cmd":"loadBank"}}"#.into(),
            });
        }
        assert!(futures::poll!(&mut wait).is_pending());
        assert_eq!(loader.total_calls(), 1);
        events.publish(&update("Other", 1));
        events.publish(&update("hero", 2));
        assert!(futures::poll!(&mut cooldown).is_pending());
        assert_eq!(loader.count("flash.getGameObjectS"), 2);
        assert!(futures::poll!(&mut wait).is_pending());
        assert_eq!(loader.total_calls(), 3);
        for _ in 0..100 {
            events.publish(&update("hero", 1));
        }
        assert!(futures::poll!(&mut wait).is_pending());
        assert_eq!(loader.count("player.getAvatarState"), 2);
        state.set(0);
        events.publish(&Event::ExtensionResponse {
            packet: r#"{"type":"json","dataObj":{"cmd":"cb","p":{"hero":{"intState":0}}}}"#.into(),
        });
        assert_eq!(
            futures::poll!(wait),
            std::task::Poll::Ready(Ok(json!(true)))
        );
        assert_eq!(loader.count("player.getAvatarState"), 3);
    }

    #[tokio::test(start_paused = true)]
    async fn combat_exit_recovers_from_lag_disconnect_and_silent_state_changes() {
        let events = Events::default();
        let state = Rc::new(Cell::new(2));
        let loader = fighter(&state);
        let wait = || wait_for_exit(&loader, &events);
        {
            let mut lost = std::pin::pin!(wait());
            assert!(futures::poll!(&mut lost).is_pending());
            events.publish(&Event::Connection {
                status: "OnConnectionLost".into(),
            });
            assert_eq!(
                futures::poll!(lost),
                std::task::Poll::Ready(Ok(json!(true)))
            );
            assert_eq!(loader.total_calls(), 1);
        }
        {
            let mut lagged = std::pin::pin!(wait());
            assert!(futures::poll!(&mut lagged).is_pending());
            state.set(1);
            let packet = update("Other", 2);
            for _ in 0..=bridge::MAILBOX_CAPACITY {
                events.publish(&packet);
            }
            assert_eq!(
                futures::poll!(lagged),
                std::task::Poll::Ready(Ok(json!(true)))
            );
            assert_eq!(loader.total_calls(), 3);
        }
        state.set(2);
        let mut silent = std::pin::pin!(wait());
        assert!(futures::poll!(&mut silent).is_pending());
        state.set(1);
        tokio::time::advance(Duration::from_secs(1)).await;
        assert_eq!(
            futures::poll!(silent),
            std::task::Poll::Ready(Ok(json!(true)))
        );
        assert_eq!(loader.total_calls(), 5);
    }

    #[tokio::test(start_paused = true)]
    async fn cancelling_combat_exit_removes_the_listener_and_timer() {
        let events = Events::default();
        let loader = fighter(&Rc::new(Cell::new(2)));
        {
            let wait = wait_for_exit(&loader, &events);
            tokio::pin!(wait);
            assert!(futures::poll!(wait).is_pending());
            assert_eq!(events.subscribers(), 1);
        }
        assert_eq!(events.subscribers(), 0);
        events.publish(&update("hero", 1));
        tokio::time::advance(Duration::from_secs(10)).await;
        assert_eq!(loader.total_calls(), 1);
    }

    fn object(fields: &[(&str, Value)]) -> Value {
        Value::Object(
            fields
                .iter()
                .map(|(key, value)| ((*key).to_owned(), value.clone()))
                .collect(),
        )
    }

    #[tokio::test(start_paused = true)]
    async fn going_to_a_player_in_this_room_or_open_in_another_tab_moves_without_goto() {
        let roster = Roster::default();
        let mut leader = roster.seat();
        let mut follower = roster.seat();
        let at = |username: &str, server: &str| PlayerPresence {
            username: username.into(),
            place: Some(PlayerPlace {
                server: server.into(),
                map: "battleon".into(),
                room: Some(1234),
                house: None,
                cell: "r2".into(),
                pad: "Left".into(),
            }),
            script: None,
        };
        let calls = Rc::new(RefCell::new(Vec::new()));
        let seen = calls.clone();
        let dead = Rc::new(Cell::new(false));
        let lying = dead.clone();
        let jumps = Rc::new(RefCell::new(Vec::new()));
        let landed = jumps.clone();
        let loader = FakeLoader::new(move |callback, args| {
            seen.borrow_mut().push(callback.to_owned());
            assert!(
                !(lying.get() && callback == "player.jump"),
                "jumped while dead"
            );
            if callback == "player.jump" {
                landed.borrow_mut().push(args[0].clone());
            }
            Ok(match callback {
                "player.getReadiness" => readiness(true, true, true),
                "player.hasAvatar" => Value::Bool(true),
                "flash.getGameObject" if args == [Value::String("objServerInfo.sName".into())] => {
                    Value::String(r#""Twilly""#.into())
                }
                "world.getAreaName" => Value::String("battleon-1234".into()),
                "player.getMap" => Value::String("battleon".into()),
                "player.getCell" => Value::String("Enter".into()),
                "players.get" if args == [Value::String("Roomie".into())] => object(&[
                    ("username", Value::String("roomie".into())),
                    ("userId", Value::Number(9.0)),
                    ("cell", Value::String("r3".into())),
                    ("pad", Value::String("Right".into())),
                ]),
                "players.get" => Value::Null,
                "world.getCells" => {
                    Value::List(vec![Value::String("r2".into()), Value::String("r3".into())])
                }
                "player.jump" | "world.isCellReady" | "world.isActionAvailable" => {
                    Value::Bool(true)
                }
                "flash.isNull" => Value::Bool(false),
                "player.isAlive" => Value::Bool(!lying.get()),
                "player.getAvatarState" => Value::Number(1.0),
                "player.goToPlayer" => {
                    return Err(BridgeError::Threw {
                        callback: "player.goToPlayer",
                        message: "sent /goto".into(),
                    });
                }
                other => panic!("unexpected call {other} {args:?}"),
            })
        });
        let events = Events::default();
        let viewer = follower.viewer();
        let go_to = async |username: &str| {
            calls.borrow_mut().clear();
            let reply = serve(
                &loader,
                |wants| events.subscribe(wants),
                Rooms::Public,
                &viewer,
                Request::GoToPlayer {
                    username: username.into(),
                },
            )
            .await;
            let jumped = calls.borrow().contains(&"player.jump".into());
            let sent_goto = calls.borrow().contains(&"player.goToPlayer".into());
            (reply == Ok(json!(true)), jumped, sent_goto)
        };

        leader.publish(Some(at("Leader", "Twilly")));
        follower.publish(Some(at("Follower", "Twilly")));
        assert_eq!(go_to("leader").await, (true, true, false));

        dead.set(true);
        let asked = tokio::time::Instant::now();
        assert_eq!(go_to(" ").await, (false, false, false));
        assert_eq!(asked.elapsed(), Duration::ZERO);
        let (went, ()) = tokio::join!(go_to("leader"), async {
            tokio::time::sleep(Duration::from_secs(1)).await;
            leader.publish(Some(PlayerPresence {
                place: Some(PlayerPlace {
                    cell: "r3".into(),
                    ..at("Leader", "Twilly").place.unwrap()
                }),
                ..at("Leader", "Twilly")
            }));
            tokio::time::sleep(Duration::from_secs(1)).await;
            dead.set(false);
        });
        assert_eq!(went, (true, true, false));
        assert_eq!(jumps.borrow().last(), Some(&Value::String("r3".into())));

        for place in [
            PlayerPlace {
                map: "house".into(),
                house: None,
                ..at("Leader", "Twilly").place.unwrap()
            },
            PlayerPlace {
                room: None,
                ..at("Leader", "Twilly").place.unwrap()
            },
        ] {
            leader.publish(Some(PlayerPresence {
                place: Some(place),
                ..at("Leader", "Twilly")
            }));
            assert_eq!(go_to("Leader").await, (false, false, true));
        }

        leader.publish(Some(at("Leader", "Yorumi")));
        assert_eq!(go_to("Leader").await, (false, false, true));

        assert_eq!(go_to("Follower").await, (false, false, true));
        assert_eq!(go_to("Stranger").await, (false, false, true));

        jumps.borrow_mut().clear();
        assert_eq!(go_to("Roomie").await, (true, true, false));
        assert_eq!(*jumps.borrow(), [Value::String("r3".into())]);
    }

    #[tokio::test]
    async fn out_of_game_reads_are_empty_and_actions_do_nothing() {
        let loader = FakeLoader::new(|callback, _| match callback {
            "auth.isLoggedIn" | "player.hasAvatar" => Ok(Value::Bool(false)),
            "player.getReadiness" => Ok(readiness(false, false, false)),
            "player.getFactions" | "player.getAura" | "player.getMap" => Ok(Value::Null),
            "player.getAuras" | "outfits.getAll" => Ok(Value::List(vec![])),
            "player.hasAura" | "player.isAlive" => Ok(Value::Bool(false)),
            "player.getHp" | "player.getAcs" => Ok(Value::Number(0.0)),
            "player.getAvatarState" => Ok(Value::Null),
            other => panic!("{other} was called while out of game"),
        });
        for (request, expected) in [
            (Request::Ready, json!(false)),
            (Request::Hp, json!(0)),
            (Request::Acs, json!(0)),
            (Request::Map, json!(null)),
            (Request::State, json!(null)),
            (Request::WaitForCombatExit { timeout_ms: None }, json!(true)),
            (Request::Factions, json!([])),
            (Request::Outfits, json!([])),
            (Request::Auras, json!([])),
            (
                Request::Aura {
                    name: "Spirit Power".into(),
                },
                json!(null),
            ),
            (
                Request::HasAura {
                    name: "Spirit Power".into(),
                },
                json!(false),
            ),
            (
                Request::JoinMap {
                    map: "battleon".into(),
                    cell: None,
                    pad: None,
                    rooms: None,
                },
                json!(false),
            ),
            (
                Request::GoToPlayer {
                    username: "player2".into(),
                },
                json!(false),
            ),
            (Request::Alive, json!(false)),
            (Request::Rest { until_full: None }, json!(false)),
        ] {
            assert_eq!(
                ask(&loader, request.clone()).await,
                Ok(expected),
                "{request:?}"
            );
        }
    }

    #[tokio::test]
    async fn player_reads_cross_the_loader_once_and_decode_only_the_requested_aura() {
        let loader = FakeLoader::new(|callback, args| {
            Ok(match callback {
                "player.getAvatarState" => Value::Number(0.0),
                "player.getHp" => Value::Number(50.0),
                "player.isAlive" => Value::Bool(false),
                "player.hasAura" | "player.getAura" => {
                    assert_eq!(args, [Value::String("ÉLAN".into())]);
                    if callback == "player.hasAura" {
                        Value::Bool(true)
                    } else {
                        crate::bridge::from_json(
                            json!({"name":"Élan","seq":7,"stack":0,"value":"on"}),
                        )
                    }
                }
                other => panic!("unexpected call {other}"),
            })
        });
        assert_eq!(ask(&loader, Request::State).await, Ok(json!("dead")));
        assert_eq!(ask(&loader, Request::Hp).await, Ok(json!(50)));
        assert_eq!(ask(&loader, Request::Alive).await, Ok(json!(false)));
        assert_eq!(
            ask(
                &loader,
                Request::HasAura {
                    name: "ÉLAN".into()
                }
            )
            .await,
            Ok(json!(true))
        );
        assert_eq!(
            ask(
                &loader,
                Request::Aura {
                    name: "ÉLAN".into()
                }
            )
            .await,
            Ok(json!({
                "name":"Élan", "value":"on", "stack":1, "category":null, "icon":null,
                "persistent":false, "duration":0.0, "expiresAt":null
            }))
        );
        assert_eq!(loader.total_calls(), 5);
    }

    #[tokio::test]
    async fn ready_means_the_avatar_has_loaded() {
        for (avatar_loaded, expected) in [(false, false), (true, true)] {
            let loader = FakeLoader::new(move |callback, _| {
                Ok(match callback {
                    "player.hasAvatar" => Value::Bool(true),
                    "player.getReadiness" => readiness(true, true, avatar_loaded),
                    other => panic!("unexpected call {other}"),
                })
            });
            assert_eq!(ask(&loader, Request::Ready).await, Ok(json!(expected)));
        }
    }

    #[tokio::test]
    async fn reads_translate_the_loader_values() {
        let boosts = Rc::new(RefCell::new(Vec::new()));
        let asked = boosts.clone();
        let loader = FakeLoader::new(move |callback, args| {
            Ok(match callback {
                "player.getReadiness" => readiness(true, true, true),
                "player.getAvatarState" => Value::Number(2.0),
                "player.getAcs" => Value::Number(1250.0),
                "player.getPosition" => Value::List(vec![Value::Number(10.5), Value::Number(20.0)]),
                "player.getFactions" => Value::List(vec![
                    object(&[
                        ("FactionID", Value::Number(8.0)),
                        ("sName", Value::String("Good".into())),
                        ("iRank", Value::Number(10.0)),
                        ("iRep", Value::Number(302500.0)),
                    ]),
                    object(&[
                        ("FactionID", Value::Number(9.0)),
                        ("sName", Value::String("Evil".into())),
                    ]),
                ]),
                "player.hasActiveBoost" => {
                    asked.borrow_mut().push(args[0].clone());
                    Value::Bool(true)
                }
                "outfits.getAll" => Value::List(vec![
                    object(&[("name", Value::String("Farming".into()))]),
                    object(&[("name", Value::String("Boss".into()))]),
                ]),
                other => panic!("unexpected call {other}"),
            })
        });
        assert_eq!(ask(&loader, Request::State).await, Ok(json!("combat")));
        assert_eq!(loader.total_calls(), 1);
        assert_eq!(ask(&loader, Request::Acs).await, Ok(json!(1250)));
        assert_eq!(
            ask(&loader, Request::Position).await,
            Ok(json!({ "x": 10.5, "y": 20.0 }))
        );
        assert_eq!(
            ask(&loader, Request::Factions).await,
            Ok(json!([
                { "factionId": 8, "name": "Good", "rank": 10, "rep": 302500 },
                { "factionId": 9, "name": "Evil", "rank": 0, "rep": 0 },
            ]))
        );
        assert_eq!(
            ask(
                &loader,
                Request::HasBoost {
                    kind: Boost::ClassPoints
                }
            )
            .await,
            Ok(json!(true))
        );
        assert_eq!(*boosts.borrow(), [Value::String("class".into())]);
        assert_eq!(
            ask(&loader, Request::Outfits).await,
            Ok(json!(["Farming", "Boss"]))
        );
    }

    fn walker(x_at: impl Fn(Duration) -> f64 + 'static) -> FakeLoader {
        let mut started = None;
        FakeLoader::new(move |callback, args| {
            Ok(match callback {
                "player.getReadiness" => readiness(true, true, true),
                "player.getHp" => Value::Number(500.0),
                "player.walkTo" => {
                    assert_eq!(&args[..2], [Value::Number(900.0), Value::Number(400.0)]);
                    started = Some(tokio::time::Instant::now());
                    Value::Bool(true)
                }
                "player.getPosition" => {
                    let x = x_at(started.unwrap().elapsed());
                    Value::List(vec![Value::Number(x), Value::Number(400.0)])
                }
                other => panic!("unexpected call {other}"),
            })
        })
    }

    fn walk() -> Request {
        Request::WalkTo {
            x: 900.9,
            y: 400.0,
            speed: None,
        }
    }

    #[tokio::test(start_paused = true)]
    async fn walking_waits_until_the_player_arrives() {
        let loader = walker(|t| (812.0 + 176.0 * t.as_secs_f64()).min(900.0));
        assert_eq!(ask(&loader, walk()).await, Ok(json!(true)));
        assert_eq!(loader.count("player.getPosition"), 6);
        assert_eq!(loader.total_calls(), 3 + 6);

        let long = walker(|t| (20.0 + 176.0 * t.as_secs_f64()).min(900.0));
        assert_eq!(ask(&long, walk()).await, Ok(json!(true)));
        assert_eq!(long.count("player.walkTo"), 1);
        assert_eq!(long.total_calls(), 3 + 51);
    }

    #[tokio::test(start_paused = true)]
    async fn walking_times_out_three_seconds_after_the_last_progress() {
        let blocked = walker(|_| 20.0);
        let started = tokio::time::Instant::now();
        assert_eq!(ask(&blocked, walk()).await, Ok(json!(false)));
        assert_eq!(started.elapsed(), Duration::from_secs(3));

        let backtracking = walker(|t| match t.as_secs() {
            1 | 3 => 196.0,
            _ => 20.0,
        });
        let started = tokio::time::Instant::now();
        assert_eq!(ask(&backtracking, walk()).await, Ok(json!(false)));
        assert_eq!(started.elapsed(), Duration::from_secs(4));
    }

    struct Resting {
        allowed_after: u32,
        idle: bool,
        hp: i32,
        rests: u32,
    }

    fn rester(allowed_after: u32, hp: i32) -> (FakeLoader, Rc<RefCell<Resting>>) {
        let state = Rc::new(RefCell::new(Resting {
            allowed_after,
            idle: true,
            hp,
            rests: 0,
        }));
        let seen = state.clone();
        let loader = FakeLoader::new(move |callback, _| {
            let mut rest = seen.borrow_mut();
            Ok(match callback {
                "player.getReadiness" => readiness(true, true, true),
                "world.isActionAvailable" => {
                    rest.allowed_after = rest.allowed_after.saturating_sub(1);
                    Value::Bool(rest.allowed_after == 0)
                }
                "player.rest" if !rest.idle => Value::Bool(false),
                "player.rest" => {
                    rest.rests += 1;
                    Value::Bool(true)
                }
                "player.isFullyRested" => {
                    if rest.rests > 0 {
                        rest.hp = (rest.hp + 100).min(1000);
                    }
                    Value::Bool(rest.hp == 1000)
                }
                other => panic!("unexpected call {other}"),
            })
        });
        (loader, state)
    }

    #[tokio::test(start_paused = true)]
    async fn resting_waits_for_the_game_to_allow_it() {
        let rest = Request::Rest { until_full: None };
        let (loader, state) = rester(3, 500);
        assert_eq!(ask(&loader, rest.clone()).await, Ok(json!(true)));
        assert_eq!(state.borrow().rests, 1);
        let (loader, state) = rester(u32::MAX, 500);
        assert_eq!(ask(&loader, rest).await, Ok(json!(false)));
        assert_eq!(state.borrow().rests, 0);
    }

    #[tokio::test(start_paused = true)]
    async fn refused_rest_returns_false_without_waiting_for_recovery() {
        for (until_full, recovery_reads) in [(None, 0), (Some(true), 1)] {
            let (loader, state) = rester(1, 500);
            state.borrow_mut().idle = false;
            let rest = Request::Rest { until_full };
            assert_eq!(ask(&loader, rest).await, Ok(json!(false)));
            assert_eq!(loader.count("player.isFullyRested"), recovery_reads);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn resting_until_full_waits_for_full_health() {
        let rest = Request::Rest {
            until_full: Some(true),
        };
        let (loader, state) = rester(1, 500);
        assert_eq!(ask(&loader, rest.clone()).await, Ok(json!(true)));
        assert_eq!(state.borrow().hp, 1000);
        assert_eq!(loader.count("player.isFullyRested"), 6);
        let (loader, state) = rester(1, 1000);
        assert_eq!(ask(&loader, rest).await, Ok(json!(true)));
        assert_eq!(state.borrow().rests, 0);
    }

    #[tokio::test(start_paused = true)]
    async fn disconnect_during_rest_is_not_full_recovery() {
        let mut connected = true;
        let loader = FakeLoader::new(move |callback, _| {
            Ok(match callback {
                "player.getReadiness" => readiness(connected, connected, connected),
                "world.isActionAvailable" => Value::Bool(true),
                "player.rest" => {
                    connected = false;
                    Value::Bool(true)
                }
                "player.isFullyRested" if connected => Value::Bool(false),
                "player.isFullyRested" => Value::Null,
                other => panic!("unexpected call {other}"),
            })
        });
        let rest = Request::Rest {
            until_full: Some(true),
        };
        assert_eq!(ask(&loader, rest).await, Ok(json!(false)));
        assert_eq!(loader.count("player.rest"), 1);
        assert_eq!(loader.count("player.isFullyRested"), 2);
    }

    struct Wardrobe {
        equipped: Vec<f64>,
        sent: Vec<(&'static str, Vec<Value>)>,
        away: Vec<f64>,
        bank: Vec<f64>,
        withdrawn: Vec<f64>,
    }

    fn dresser(
        outfit: Value,
        auto_equip: bool,
        away: &[f64],
        bank: &[f64],
    ) -> (FakeLoader, Rc<RefCell<Wardrobe>>, Rc<Events>) {
        let events = Rc::new(Events::default());
        let state = Rc::new(RefCell::new(Wardrobe {
            equipped: vec![50741.0],
            sent: Vec::new(),
            away: away.to_vec(),
            bank: bank.to_vec(),
            withdrawn: Vec::new(),
        }));
        let seen = state.clone();
        let publisher = events.clone();
        let loader = FakeLoader::new(move |callback, args| {
            let mut wardrobe = seen.borrow_mut();
            let id = |args: &[Value]| {
                let Value::Object(selector) = &args[0] else {
                    panic!("{callback} needs a selector: {args:?}");
                };
                let Some(Value::Number(id)) = selector.get("itemId") else {
                    panic!("the selector names an item: {selector:?}");
                };
                *id
            };
            Ok(match callback {
                "player.getReadiness" => readiness(true, true, true),
                "player.hasAvatar" | "world.isActionAvailable" | "bank.isLoaded" => {
                    Value::Bool(true)
                }
                "outfits.get" => outfit.clone(),
                "outfits.equip" => {
                    wardrobe.sent.push(("equip", args.to_vec()));
                    if auto_equip {
                        let withdrawn = wardrobe.withdrawn.clone();
                        wardrobe.equipped.extend([7.0, 12.0, 20.0]);
                        wardrobe.equipped.extend(withdrawn);
                    }
                    Value::Bool(true)
                }
                "outfits.wear" => {
                    wardrobe.sent.push(("wear", args.to_vec()));
                    publisher.publish(&Event::ExtensionResponse {
                        packet: json!({ "type": "json", "dataObj": {
                            "cmd": "wearLoadout", "uid": 1, "success": true, "msg": ""
                        }})
                        .to_string()
                        .into(),
                    });
                    Value::Bool(true)
                }
                "player.getUserId" => Value::Number(1.0),
                "bank.getItem" => {
                    let id = id(args);
                    if wardrobe.bank.contains(&id) {
                        object(&[
                            ("itemId", Value::Number(id)),
                            ("name", Value::String("Banked".into())),
                        ])
                    } else {
                        Value::Null
                    }
                }
                "bank.withdraw" => {
                    let id = id(args);
                    wardrobe.bank.retain(|banked| *banked != id);
                    wardrobe.away.retain(|away| *away != id);
                    wardrobe.withdrawn.push(id);
                    publisher.publish(&Event::ExtensionResponse {
                        packet: json!({ "type": "json", "dataObj": { "cmd": "bankToInv", "ItemID": id } })
                            .to_string()
                            .into(),
                    });
                    Value::Bool(true)
                }
                "inventory.hasItem" => Value::Bool(!wardrobe.away.contains(&id(args))),
                "outfits.isEquipped" => {
                    let [Value::List(ids)] = args else {
                        panic!("missing outfit ids")
                    };
                    Value::Bool(ids.iter().all(
                        |id| matches!(id, Value::Number(id) if wardrobe.equipped.contains(id)),
                    ))
                }
                other => panic!("unexpected call {other}"),
            })
        });
        (loader, state, events)
    }

    async fn dress(loader: &FakeLoader, events: &Events) -> CallResult {
        serve(
            loader,
            |wants| events.subscribe(wants),
            Rooms::Public,
            &Roster::default().seat().viewer(),
            Request::EquipOutfit {
                name: "Farming".into(),
                keep_colors: Some(true),
            },
        )
        .await
    }

    fn farming_outfit() -> Value {
        object(&[
            ("name", Value::String("Farming".into())),
            ("ar", Value::Number(50741.0)),
            ("co", Value::Number(7.0)),
            ("Weapon", Value::Number(12.0)),
            ("he", Value::Number(0.0)),
            ("None", Value::Number(20.0)),
        ])
    }

    #[tokio::test(start_paused = true)]
    async fn equipping_an_outfit_equips_its_items_then_shows_its_look() {
        let (loader, wardrobe, events) = dresser(farming_outfit(), false, &[], &[]);
        let mut pending = std::pin::pin!(dress(&loader, &events));
        let short = Duration::from_millis(50);
        assert!(tokio::time::timeout(short, &mut pending).await.is_err());
        assert_eq!(loader.count("outfits.isEquipped"), 1);
        let equip = |id: i32| {
            wardrobe.borrow_mut().equipped.push(f64::from(id));
            events.publish(&Event::ExtensionResponse {
                packet: json!({"type":"json","dataObj":{"cmd":"equipItem","uid":1,"ItemID":id}})
                    .to_string()
                    .into(),
            });
        };
        equip(7);
        equip(12);
        assert!(tokio::time::timeout(short, &mut pending).await.is_err());
        assert_eq!(loader.count("outfits.isEquipped"), 2);
        equip(20);
        assert_eq!(
            tokio::time::timeout(short, pending).await.unwrap(),
            Ok(json!(true))
        );
        assert_eq!(loader.count("outfits.isEquipped"), 3);
        assert_eq!(loader.count("inventory.getItem"), 0);
        let farming = vec![Value::String("Farming".into()), Value::Bool(true)];
        assert_eq!(
            wardrobe.borrow().sent,
            [("equip", farming.clone()), ("wear", farming)]
        );
        assert!(wardrobe.borrow().equipped.contains(&20.0));

        let (loader, _, events) = dresser(farming_outfit(), false, &[], &[]);
        assert_eq!(dress(&loader, &events).await, Ok(json!(false)));
        assert_eq!(loader.count("outfits.wear"), 0);
        assert_eq!(loader.count("outfits.isEquipped"), 6);
        assert_eq!(loader.count("inventory.getItem"), 0);

        let (loader, wardrobe, events) = dresser(Value::Null, false, &[], &[]);
        assert_eq!(dress(&loader, &events).await, Ok(json!(false)));
        assert!(wardrobe.borrow().sent.is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn equipping_an_outfit_takes_its_items_out_of_the_bank() {
        let necklace = || {
            let Value::Object(mut outfit) = farming_outfit() else {
                unreachable!();
            };
            outfit.insert("am".into(), Value::Number(30.0));
            Value::Object(outfit)
        };

        let (loader, wardrobe, events) = dresser(necklace(), true, &[30.0], &[30.0]);
        assert_eq!(dress(&loader, &events).await, Ok(json!(true)));
        assert_eq!(wardrobe.borrow().withdrawn, [30.0]);
        assert!(wardrobe.borrow().equipped.contains(&30.0));
        assert_eq!(loader.count("outfits.equip"), 1);

        let (loader, wardrobe, events) = dresser(necklace(), true, &[30.0], &[]);
        assert_eq!(dress(&loader, &events).await, Ok(json!(false)));
        assert!(wardrobe.borrow().sent.is_empty());
    }

    fn tailor(events: Rc<Events>, replies: Vec<(i32, bool)>) -> FakeLoader {
        let mut sent = false;
        FakeLoader::new(move |callback, args| {
            Ok(match callback {
                "player.getReadiness" => readiness(true, true, true),
                "player.hasAvatar" | "world.isActionAvailable" => Value::Bool(true),
                "outfits.wear" => {
                    assert_eq!(args[0], Value::String("Test".into()));
                    sent = true;
                    Value::Bool(true)
                }
                "player.getUserId" => {
                    assert!(sent, "the reply is matched after wearing");
                    let events = events.clone();
                    let replies = replies.clone();
                    tokio::task::spawn_local(async move {
                        for (uid, success) in replies {
                            tokio::time::sleep(Duration::from_millis(300)).await;
                            events.publish(&Event::ExtensionResponse {
                                packet: json!({ "type": "json", "dataObj": {
                                    "cmd": "wearLoadout", "uid": uid, "success": success, "msg": ""
                                }})
                                .to_string()
                                .into(),
                            });
                        }
                    });
                    Value::Number(1.0)
                }
                other => panic!("unexpected call {other}"),
            })
        })
    }

    #[tokio::test(start_paused = true)]
    async fn wearing_an_outfit_returns_the_servers_answer() {
        let wear = || Request::WearOutfit {
            name: "Test".into(),
            keep_colors: None,
        };
        tokio::task::LocalSet::new()
            .run_until(async {
                for (stale, replies, expected) in [
                    (false, vec![(2, false), (1, true)], true),
                    (false, vec![(1, false)], false),
                    (false, vec![(2, true)], false),
                    (true, vec![(1, false)], false),
                ] {
                    let events = Rc::new(Events::default());
                    let loader = tailor(events.clone(), replies.clone());
                    let subscribe = |wants| {
                        let replies = events.subscribe(wants);
                        if stale {
                            events.publish(&Event::ExtensionResponse {
                                packet: json!({ "type": "json", "dataObj": {
                                    "cmd": "wearLoadout", "uid": 1, "success": true
                                }})
                                .to_string()
                                .into(),
                            });
                        }
                        replies
                    };
                    let answer = serve(
                        &loader,
                        subscribe,
                        Rooms::Public,
                        &Roster::default().seat().viewer(),
                        wear(),
                    )
                    .await;
                    assert_eq!(answer, Ok(json!(expected)), "{stale} {replies:?}");
                }
            })
            .await;
    }

    #[test]
    fn a_skua_join_names_the_rooms_it_wants() {
        let request: Request = serde_json::from_value(json!({
            "op": "joinMap",
            "map": "yulgar",
            "cell": "Enter",
            "pad": "Spawn",
            "rooms": { "kind": "public" },
        }))
        .unwrap();
        assert!(matches!(
            request,
            Request::JoinMap {
                rooms: Some(Rooms::Public),
                ..
            }
        ));
    }
}
