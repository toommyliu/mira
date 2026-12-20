use tokio::sync::watch;

use super::game_settings;
use crate::{
    bridge::{self, BridgeError, Loader},
    domain::{
        combat::{self, CombatTarget},
        counter_attack::{self, CounterAttacks},
        events::{LoaderIdentity, PlayerIdentity},
        world::MonMapId,
    },
};

pub(crate) fn run(
    loader: impl Loader,
    settings: watch::Receiver<game_settings::Settings>,
    attacks: CounterAttacks,
) -> (impl Future<Output = ()>, impl Fn()) {
    let mut applied = settings.clone();
    applied.mark_changed();
    let applied = std::cell::RefCell::new(applied);
    let task = listen(loader, settings, attacks.clone());
    let before_dispatch = move || {
        let mut settings = applied.borrow_mut();
        if settings.has_changed().unwrap_or(false) {
            attacks.set_enabled(settings.borrow_and_update().anti_counter);
        }
    };
    (task, before_dispatch)
}

async fn listen(
    loader: impl Loader,
    mut settings: watch::Receiver<game_settings::Settings>,
    attacks: CounterAttacks,
) {
    let mut enabled = settings.borrow_and_update().anti_counter;
    attacks.set_enabled(enabled);
    loop {
        let event = tokio::select! {
            biased;
            changed = settings.changed() => {
                if changed.is_err() {
                    return;
                }
                enabled = settings.borrow_and_update().anti_counter;
                attacks.set_enabled(enabled);
                continue;
            }
            event = attacks.next() => event,
        };
        let signals = if enabled {
            counter_attack::signals(&event, &LoaderIdentity(&loader))
        } else {
            counter_attack::signals(&event, &PlayerIdentity::default())
        };
        for signal in signals {
            if let Some(id) = attacks.apply(signal)
                && let Err(error) = stop_attacking(&loader, id)
            {
                tracing::debug!(%error, "couldn't stop attacking a countering monster");
            }
        }
    }
}

fn stop_attacking(loader: &impl Loader, mon_map_id: MonMapId) -> Result<(), BridgeError> {
    if matches!(combat::target(loader)?, Some(CombatTarget::Monster(monster)) if monster.mon_map_id == mon_map_id)
    {
        bridge::combat::cancel_auto_attack(loader)?;
        bridge::combat::cancel_target(loader)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::{cell::RefCell, rc::Rc, time::Duration};

    use serde_json::json;
    use tokio::{task::LocalSet, time::sleep};

    use super::*;
    use crate::{
        bridge::{Event, Events, Value},
        domain::testing::FakeLoader,
    };

    struct Running {
        target: Rc<RefCell<Option<f64>>>,
        loader: Rc<FakeLoader>,
        events: Rc<Events>,
        attacks: CounterAttacks,
        settings: watch::Sender<game_settings::Settings>,
        before_dispatch: Box<dyn Fn()>,
    }

    fn start(target: Option<f64>) -> Running {
        let target = Rc::new(RefCell::new(target));
        let state = target.clone();
        let loader = Rc::new(FakeLoader::new(move |callback, _| {
            let mut target = state.borrow_mut();
            Ok(match callback {
                "combat.getTarget" => match *target {
                    Some(id) => Value::Object(
                        [
                            ("type".to_owned(), Value::String("monster".into())),
                            ("monMapId".to_owned(), Value::Number(id)),
                        ]
                        .into(),
                    ),
                    None => Value::Null,
                },
                "combat.cancelTarget" => {
                    *target = None;
                    Value::Null
                }
                "combat.cancelAutoAttack" => Value::Null,
                "player.getUserId" => Value::Number(1.0),
                other => panic!("unexpected call {other}"),
            })
        }));
        let events = Rc::new(Events::default());
        let attacks = CounterAttacks::new(true, {
            let events = events.clone();
            move || events.subscribe_unbounded(counter_attack::wants)
        });
        let (settings, receiver) = watch::channel(game_settings::Settings::default());
        let (task, before_dispatch) = run(loader.clone(), receiver, attacks.clone());
        tokio::task::spawn_local(task);
        Running {
            target,
            loader,
            events,
            attacks,
            settings,
            before_dispatch: Box::new(before_dispatch),
        }
    }

    async fn publish(events: &Events, event: Event) {
        events.publish(&event);
        sleep(Duration::from_millis(10)).await;
    }

    async fn warn(events: &Events, id: i32) {
        let packet = json!({ "type": "json", "dataObj": { "cmd": "ct", "anims": [
            { "msg": "<mon> prepares a counter attack!", "cInf": format!("m:{id}"), "tInf": "p:1" },
        ] } });
        publish(
            events,
            Event::ExtensionResponse {
                packet: packet.to_string().into(),
            },
        )
        .await;
    }

    #[tokio::test(start_paused = true)]
    async fn a_warning_from_the_target_drops_it() {
        LocalSet::new()
            .run_until(async {
                let running = start(Some(2.0));
                warn(&running.events, 3).await;
                assert_eq!(*running.target.borrow(), Some(2.0));
                assert!(running.attacks.countering(MonMapId(3)));
                warn(&running.events, 2).await;
                assert_eq!(*running.target.borrow(), None);
                assert_eq!(running.loader.count("combat.cancelAutoAttack"), 1);
                assert!(running.attacks.countering(MonMapId(2)));
            })
            .await;
    }

    #[tokio::test(start_paused = true)]
    async fn re_enabling_extends_a_queued_counter_without_dropping_the_target() {
        LocalSet::new()
            .run_until(async {
                let running = start(None);
                warn(&running.events, 2).await;
                running
                    .settings
                    .send_modify(|settings| settings.anti_counter = false);
                (running.before_dispatch)();
                *running.target.borrow_mut() = Some(2.0);
                let before = running.loader.total_calls();
                let packet = json!({ "type": "json", "dataObj": { "cmd": "ct", "a": [
                    { "cmd": "aura+", "tInf": "m:2", "auras": [{ "nam": "Counter Attack", "dur": 5 }] }
                ] } });
                running.events.publish(&Event::ExtensionResponse {
                    packet: packet.to_string().into(),
                });
                running
                    .settings
                    .send_modify(|settings| settings.anti_counter = true);
                (running.before_dispatch)();
                sleep(Duration::from_secs(8)).await;
                assert!(running.attacks.countering(MonMapId(2)));
                assert_eq!(running.loader.total_calls(), before);
                assert_eq!(*running.target.borrow(), Some(2.0));
                warn(&running.events, 2).await;
                assert_eq!(*running.target.borrow(), None);
            })
            .await;
    }

    #[tokio::test(start_paused = true)]
    async fn reconnecting_forgets_every_counter() {
        LocalSet::new()
            .run_until(async {
                let running = start(None);
                warn(&running.events, 3).await;
                publish(
                    &running.events,
                    Event::Connection {
                        status: "OnConnection".into(),
                    },
                )
                .await;
                assert!(!running.attacks.any());
            })
            .await;
    }

    #[tokio::test(start_paused = true)]
    async fn reconnecting_while_disabled_clears_the_previous_hold() {
        LocalSet::new()
            .run_until(async {
                let running = start(None);
                warn(&running.events, 2).await;
                assert!(running.attacks.countering(MonMapId(2)));
                running
                    .settings
                    .send_modify(|settings| settings.anti_counter = false);
                (running.before_dispatch)();
                publish(
                    &running.events,
                    Event::Connection {
                        status: "OnConnection".into(),
                    },
                )
                .await;
                assert_eq!(running.events.subscribers(), 0);
                running
                    .settings
                    .send_modify(|settings| settings.anti_counter = true);
                (running.before_dispatch)();
                assert!(!running.attacks.countering(MonMapId(2)));
            })
            .await;
    }

    #[tokio::test(start_paused = true)]
    async fn turning_it_off_stops_intervention_and_ignores_new_warnings() {
        LocalSet::new()
            .run_until(async {
                let running = start(Some(2.0));
                warn(&running.events, 3).await;
                running
                    .settings
                    .send_modify(|settings| settings.anti_counter = false);
                sleep(Duration::from_millis(10)).await;
                assert!(!running.attacks.any());
                assert_eq!(running.events.subscribers(), 1);
                warn(&running.events, 2).await;
                let fade = Event::ExtensionResponse {
                    packet: r#"{"type":"json","dataObj":{"cmd":"ct","a":[{"cmd":"aura-","tInf":"p:1","aura":{"nam":"Sun's Heat"}}]}}"#.into(),
                };
                publish(&running.events, fade.clone()).await;
                assert_eq!(*running.target.borrow(), Some(2.0));
                assert!(!running.attacks.any());
                assert_eq!(running.loader.count("player.getUserId"), 0);

                running
                    .settings
                    .send_modify(|settings| settings.anti_counter = true);
                (running.before_dispatch)();
                warn(&running.events, 2).await;
                assert_eq!(*running.target.borrow(), None);
                assert!(running.attacks.countering(MonMapId(2)));
                let lookups = running.loader.count("player.getUserId");
                publish(&running.events, fade).await;
                assert_eq!(running.loader.count("player.getUserId"), lookups + 1);
            })
            .await;
    }
}
