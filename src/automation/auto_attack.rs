use std::sync::Arc;

use tokio::{
    sync::watch,
    time::{Instant, sleep_until},
};

use crate::bridge::{Event, Loader, Subscription};
use crate::domain::{
    combat::{self, TICK},
    counter_attack::CounterAttacks,
    profiles::ProfileLibrary,
    rotation::Fighter,
};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Settings {
    pub(crate) enabled: bool,
    pub(crate) profile: Option<String>,
}

pub(crate) async fn run(
    loader: impl Loader,
    mut settings: watch::Receiver<Settings>,
    counter_attacks: CounterAttacks,
    subscribe: impl Fn(fn(&Event) -> bool) -> Subscription,
    library: watch::Receiver<Arc<ProfileLibrary>>,
) {
    let mut next = Instant::now();
    let mut paused = None;
    loop {
        let profile = match settings.wait_for(|settings| settings.enabled).await {
            Ok(settings) => settings.profile.clone(),
            Err(_) => return,
        };
        let mut fighter = match paused {
            Some((previous, fighter)) if previous == profile => fighter,
            _ => Fighter::chosen(profile.as_deref(), &library),
        };
        fighter.prepare(&subscribe);
        loop {
            tokio::select! {
                biased;
                changed = settings.changed() => {
                    if changed.is_err() {
                        return;
                    }
                    break;
                }
                () = fighter.listen(&loader, &subscribe) => {}
                () = sleep_until(next) => {
                    if let Err(error) = combat::fight_any(&loader, &counter_attacks, &mut fighter) {
                        tracing::debug!(%error, "auto attack skipped a tick");
                    }
                    next = Instant::now() + TICK;
                }
            }
        }
        fighter.pause();
        paused = Some((profile, fighter));
    }
}

#[cfg(test)]
mod tests {
    use std::{cell::RefCell, collections::HashMap, rc::Rc};

    use serde_json::json;
    use tokio::{task::LocalSet, time::sleep};

    use super::*;
    use crate::{
        bridge::{Events, Value},
        domain::testing::{FakeLoader, readiness, value},
    };

    #[derive(Default)]
    struct Fight {
        in_game: bool,
        monsters: Vec<f64>,
        target: Option<f64>,
        cooling: HashMap<i32, i32>,
        targeted: Vec<f64>,
        cast: Vec<i32>,
        aura: Option<&'static str>,
    }

    struct Started {
        loader: Rc<FakeLoader>,
        counters: CounterAttacks,
        fight: Rc<RefCell<Fight>>,
        settings: watch::Sender<Settings>,
        library: watch::Sender<Arc<ProfileLibrary>>,
        events: Rc<Events>,
    }

    fn on(enabled: bool) -> Settings {
        Settings {
            enabled,
            profile: None,
        }
    }

    fn start(fight: Fight, settings: Settings, library: ProfileLibrary) -> Started {
        let fight = Rc::new(RefCell::new(fight));
        let state = fight.clone();
        let loader = Rc::new(FakeLoader::new(move |callback, args| {
            let mut fight = state.borrow_mut();
            Ok(match callback {
                "player.getReadiness" => readiness(fight.in_game, fight.in_game, fight.in_game),
                "combat.hasTarget" => Value::Bool(fight.target.is_some()),
                "player.hasAura" => {
                    assert_eq!(args, [Value::String("Sun's Heat".into())]);
                    Value::Bool(
                        fight
                            .aura
                            .is_some_and(|name| name.eq_ignore_ascii_case("Sun's Heat")),
                    )
                }
                "player.getAuras" => value(match fight.aura {
                    Some(name) => json!([{ "name": name }]),
                    None => json!([]),
                }),
                "world.getAvailableMonsterMapIds" => {
                    Value::List(fight.monsters.iter().map(|id| Value::Number(*id)).collect())
                }
                "combat.attackMonster" => {
                    let [Value::Object(selector)] = args else {
                        panic!("attackMonster needs a selector: {args:?}");
                    };
                    let Some(Value::Number(id)) = selector.get("monsterMapId") else {
                        panic!("the selector names a monster: {selector:?}");
                    };
                    fight.targeted.push(*id);
                    fight.target = Some(*id);
                    Value::Bool(true)
                }
                "combat.getSnapshot" => {
                    assert_eq!(args[0], Value::Bool(false));
                    let skills: Vec<_> = (0..6)
                        .map(|slot| {
                            json!({
                                "cooldown": fight.cooling.get(&slot).copied().unwrap_or(0),
                                "castable": fight.target.is_some(),
                            })
                        })
                        .collect();
                    value(json!({
                        "hp": 100,
                        "maxHp": 100,
                        "target": (args[1] == Value::Bool(true)).then(|| json!({"auras": [{"name": "Burn"}]})),
                        "allies": (args[2] == Value::Bool(true)).then(|| json!([{"hp": 20, "maxHp": 100}])),
                        "skills": skills,
                    }))
                }
                "combat.useSkill" => {
                    let Value::String(skill) = &args[0] else {
                        panic!("useSkill needs a skill: {args:?}");
                    };
                    fight.cast.push(skill.parse().unwrap());
                    Value::Bool(true)
                }
                other => panic!("unexpected call {other}"),
            })
        }));
        let (settings, receiver) = watch::channel(settings);
        let (library, profiles) = watch::channel(Arc::new(library));
        let events = Rc::new(Events::default());
        let counters = CounterAttacks::default();
        tokio::task::spawn_local(run(
            loader.clone(),
            receiver,
            counters.clone(),
            {
                let events = events.clone();
                move |wants| events.subscribe(wants)
            },
            profiles,
        ));
        Started {
            loader,
            counters,
            fight,
            settings,
            library,
            events,
        }
    }

    fn library(profiles: &[(&str, serde_json::Value)]) -> ProfileLibrary {
        let mut library = ProfileLibrary::default();
        for (name, profile) in profiles {
            library.put(
                None,
                (*name).to_owned(),
                serde_json::from_value(profile.clone()).unwrap(),
            );
        }
        library
    }

    async fn ticks(count: u32) {
        sleep(TICK * count + TICK / 2).await;
    }

    #[tokio::test(start_paused = true)]
    async fn it_targets_a_monster_and_rotates_through_skills_one_to_four() {
        LocalSet::new()
            .run_until(async {
                let started = start(
                    Fight {
                        in_game: true,
                        monsters: vec![7.0, 9.0],
                        ..Fight::default()
                    },
                    on(true),
                    ProfileLibrary::default(),
                );
                ticks(5).await;
                let fight = started.fight.borrow();
                assert_eq!(fight.targeted, [7.0]);
                assert_eq!(fight.cast, [1, 2, 3, 4, 1, 2]);
            })
            .await;
    }

    #[tokio::test(start_paused = true)]
    async fn skills_on_cooldown_are_skipped() {
        LocalSet::new()
            .run_until(async {
                let started = start(
                    Fight {
                        in_game: true,
                        monsters: vec![7.0],
                        cooling: HashMap::from([(2, 3000), (4, 1500)]),
                        ..Fight::default()
                    },
                    on(true),
                    ProfileLibrary::default(),
                );
                ticks(4).await;
                assert_eq!(started.fight.borrow().cast, [1, 3, 1, 3, 1]);
            })
            .await;
    }

    #[tokio::test(start_paused = true)]
    async fn a_live_target_is_kept() {
        LocalSet::new()
            .run_until(async {
                let started = start(
                    Fight {
                        in_game: true,
                        monsters: vec![7.0],
                        target: Some(3.0),
                        ..Fight::default()
                    },
                    on(true),
                    ProfileLibrary::default(),
                );
                ticks(3).await;
                assert!(started.fight.borrow().targeted.is_empty());
                assert_eq!(started.fight.borrow().cast.len(), 4);
            })
            .await;
    }

    #[tokio::test(start_paused = true)]
    async fn the_rotation_starts_over_on_a_new_target() {
        LocalSet::new()
            .run_until(async {
                let started = start(
                    Fight {
                        in_game: true,
                        monsters: vec![7.0],
                        ..Fight::default()
                    },
                    on(true),
                    ProfileLibrary::default(),
                );
                ticks(2).await;
                started.fight.borrow_mut().target = None;
                ticks(2).await;
                assert_eq!(started.fight.borrow().cast, [1, 2, 3, 1, 2]);
            })
            .await;
    }

    #[tokio::test(start_paused = true)]
    async fn it_waits_while_off_out_of_game_or_with_nothing_to_fight() {
        LocalSet::new()
            .run_until(async {
                let off = start(
                    Fight {
                        in_game: true,
                        monsters: vec![7.0],
                        ..Fight::default()
                    },
                    on(false),
                    ProfileLibrary::default(),
                );
                let loading = start(
                    Fight {
                        monsters: vec![7.0],
                        ..Fight::default()
                    },
                    on(true),
                    ProfileLibrary::default(),
                );
                let empty = start(
                    Fight {
                        in_game: true,
                        ..Fight::default()
                    },
                    on(true),
                    ProfileLibrary::default(),
                );
                ticks(5).await;
                for started in [&off, &loading, &empty] {
                    assert!(started.fight.borrow().cast.is_empty());
                }
                off.settings.send_replace(on(true));
                sleep(TICK / 2).await;
                assert_eq!(off.fight.borrow().cast, [1]);
            })
            .await;
    }

    #[tokio::test(start_paused = true)]
    async fn it_neither_attacks_nor_casts_while_the_tab_moves() {
        LocalSet::new()
            .run_until(async {
                let started = start(
                    Fight {
                        in_game: true,
                        monsters: vec![7.0],
                        ..Fight::default()
                    },
                    on(true),
                    ProfileLibrary::default(),
                );
                ticks(1).await;
                let moving = started.loader.moves().begin();
                started.fight.borrow_mut().target = None;
                ticks(5).await;
                assert_eq!(started.fight.borrow().targeted, [7.0]);
                assert_eq!(started.fight.borrow().cast, [1, 2]);

                drop(moving);
                sleep(TICK).await;
                assert_eq!(started.fight.borrow().targeted, [7.0, 7.0]);
                assert_eq!(started.fight.borrow().cast, [1, 2, 1]);
            })
            .await;
    }

    #[tokio::test(start_paused = true)]
    async fn a_chosen_profile_is_used_and_picks_up_saved_changes() {
        LocalSet::new()
            .run_until(async {
                let started = start(
                    Fight {
                        in_game: true,
                        monsters: vec![7.0],
                        ..Fight::default()
                    },
                    Settings {
                        enabled: true,
                        profile: Some("solo".into()),
                    },
                    library(&[(
                        "Solo",
                        json!({ "onCooldown": "skip", "steps": [{ "skill": 3 }] }),
                    )]),
                );
                ticks(2).await;
                started.library.send_replace(Arc::new(library(&[(
                    "Solo",
                    json!({ "onCooldown": "skip", "steps": [{ "skill": 2 }] }),
                )])));
                sleep(TICK * 2).await;
                started.settings.send_replace(Settings {
                    enabled: true,
                    profile: Some("Missing".into()),
                });
                ticks(2).await;
                assert_eq!(started.fight.borrow().cast, [3, 3, 3, 2, 2, 1, 2]);
            })
            .await;
    }

    fn boss(enabled: bool) -> Settings {
        Settings {
            enabled,
            profile: Some("Boss".into()),
        }
    }

    fn boss_library() -> ProfileLibrary {
        library(&[(
            "Boss",
            json!({
                "onCooldown": "skip",
                "triggers": [{ "includes": "prepares", "skill": 4 }],
                "steps": [{ "skill": 1 }]
            }),
        )])
    }

    fn warning() -> Event {
        Event::ExtensionResponse {
            packet: r#"{"type":"json","dataObj":{"cmd":"ct","anims":[{"msg":"The boss prepares a slam!","cInf":"m:7","tInf":"p:1"}]}}"#.into(),
        }
    }

    fn boss_fight() -> Fight {
        Fight {
            in_game: true,
            monsters: vec![7.0],
            ..Fight::default()
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_generic_tick_checks_only_for_suns_heat() {
        LocalSet::new()
            .run_until(async {
                let started = start(boss_fight(), on(true), ProfileLibrary::default());
                ticks(0).await;
                let before = started.loader.total_calls();
                sleep(TICK).await;
                assert_eq!(
                    &started.loader.calls()[before..],
                    [
                        "player.getReadiness",
                        "player.hasAura",
                        "combat.hasTarget",
                        "combat.getSnapshot",
                        "combat.useSkill",
                    ]
                );
                assert_eq!(started.loader.count("player.getAuras"), 0);
                assert_eq!(started.fight.borrow().cast, [1, 2]);
            })
            .await;
    }

    #[tokio::test(start_paused = true)]
    async fn a_generic_tick_skips_auras_with_anti_counter_off() {
        LocalSet::new()
            .run_until(async {
                let started = start(boss_fight(), on(true), ProfileLibrary::default());
                started.counters.set_enabled(false);
                ticks(0).await;
                let before = started.loader.total_calls();
                sleep(TICK).await;
                assert_eq!(started.loader.total_calls() - before, 4);
                assert_eq!(started.loader.count("player.hasAura"), 0);
                assert_eq!(started.loader.count("player.getAuras"), 0);
                assert_eq!(started.fight.borrow().cast, [1, 2]);
            })
            .await;
    }

    #[tokio::test(start_paused = true)]
    async fn a_skill_hold_stops_auto_attack_before_it_targets_a_monster() {
        LocalSet::new()
            .run_until(async {
                let started = start(
                    Fight {
                        aura: Some("Sun's Heat"),
                        ..boss_fight()
                    },
                    on(true),
                    ProfileLibrary::default(),
                );
                ticks(0).await;
                assert_eq!(
                    started.loader.calls(),
                    ["player.getReadiness", "player.hasAura"]
                );
                started.fight.borrow_mut().aura = None;
                sleep(TICK).await;
                assert_eq!(started.fight.borrow().targeted, [7.0]);
                assert_eq!(started.fight.borrow().cast, [1]);
            })
            .await;
    }

    #[tokio::test(start_paused = true)]
    async fn edited_conditions_reuse_player_auras_and_request_target_and_ally_data() {
        LocalSet::new()
            .run_until(async {
                let started = start(
                    Fight {
                        aura: Some("Focus"),
                        ..boss_fight()
                    },
                    boss(true),
                    boss_library(),
                );
                ticks(0).await;
                started.library.send_replace(Arc::new(library(&[(
                    "Boss",
                    json!({
                        "onCooldown": "skip",
                        "priority": [{"skill": 3, "when": [
                            {"type": "hp", "of": "anyAlly", "atMost": "50%"},
                            {"type": "aura", "on": "me", "name": "Focus", "atLeast": 1},
                            {"type": "aura", "on": "target", "name": "Burn", "atLeast": 1}
                        ]}],
                        "steps": [{"skill": 2}]
                    }),
                )])));
                sleep(TICK).await;
                assert_eq!(started.fight.borrow().cast, [1, 3]);
                assert_eq!(started.loader.count("player.getAuras"), 1);
                assert_eq!(started.loader.count("player.hasAura"), 1);
            })
            .await;
    }

    #[tokio::test(start_paused = true)]
    async fn enabling_ignores_messages_received_while_off() {
        LocalSet::new()
            .run_until(async {
                let started = start(boss_fight(), boss(false), boss_library());
                ticks(0).await;
                started.events.publish(&warning());
                ticks(2).await;
                started.settings.send_replace(boss(true));
                ticks(0).await;
                assert_eq!(started.fight.borrow().cast, [1]);
            })
            .await;
    }

    #[tokio::test(start_paused = true)]
    async fn resuming_on_the_same_target_keeps_the_next_skill() {
        LocalSet::new()
            .run_until(async {
                let started = start(boss_fight(), on(true), ProfileLibrary::default());
                ticks(0).await;
                started.settings.send_replace(on(false));
                ticks(1).await;
                started.settings.send_replace(on(true));
                ticks(0).await;
                assert_eq!(started.fight.borrow().cast, [1, 2]);
                assert_eq!(started.fight.borrow().targeted, [7.0]);
            })
            .await;
    }

    #[tokio::test(start_paused = true)]
    async fn disabling_drops_the_listener_and_pending_triggers() {
        LocalSet::new()
            .run_until(async {
                let started = start(boss_fight(), boss(true), boss_library());
                ticks(0).await;
                started.fight.borrow_mut().cooling.insert(4, 3000);
                started.events.publish(&warning());
                sleep(TICK).await;
                started.settings.send_replace(boss(false));
                ticks(1).await;
                assert_eq!(started.events.subscribers(), 0);
                started.fight.borrow_mut().cooling.clear();
                started.settings.send_replace(boss(true));
                ticks(0).await;
                assert_eq!(started.fight.borrow().cast, [1, 1, 1]);
                assert_eq!(started.events.subscribers(), 1);
            })
            .await;
    }

    #[tokio::test(start_paused = true)]
    async fn live_edits_listen_only_while_the_profile_has_triggers() {
        LocalSet::new()
            .run_until(async {
                let plain = || {
                    library(&[(
                        "Boss",
                        json!({ "onCooldown": "skip", "steps": [{ "skill": 2 }] }),
                    )])
                };
                let started = start(boss_fight(), boss(true), plain());
                ticks(0).await;
                assert_eq!(started.events.subscribers(), 0);
                started.library.send_replace(Arc::new(boss_library()));
                tokio::task::yield_now().await;
                assert_eq!(started.events.subscribers(), 1);
                started.events.publish(&warning());
                sleep(TICK).await;
                started.library.send_replace(Arc::new(plain()));
                tokio::task::yield_now().await;
                assert_eq!(started.events.subscribers(), 0);
                sleep(TICK).await;
                assert_eq!(started.fight.borrow().cast, [2, 4, 2]);
            })
            .await;
    }

    #[tokio::test(start_paused = true)]
    async fn a_message_fires_its_trigger() {
        LocalSet::new()
            .run_until(async {
                let started = start(boss_fight(), boss(true), boss_library());
                ticks(2).await;
                started.events.publish(&warning());
                ticks(2).await;
                assert_eq!(started.fight.borrow().cast, [1, 1, 1, 4, 1]);
            })
            .await;
    }
}
