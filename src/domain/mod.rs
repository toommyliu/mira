pub(crate) mod arguments;
pub(crate) mod auras;
pub(crate) mod auth;
pub(crate) mod bank;
pub(crate) mod combat;
pub(crate) mod counter_attack;
pub(crate) mod drops;
pub(crate) mod enhancements;
pub(crate) mod events;
pub(crate) mod follow;
pub(crate) mod grabber;
pub(crate) mod house;
pub(crate) mod inventory;
pub(crate) mod items;
pub(crate) mod packets;
pub(crate) mod player;
pub(crate) mod players;
pub(crate) mod profiles;
pub(crate) mod quests;
pub(crate) mod retreat;
pub(crate) mod rooms;
pub(crate) mod roster;
pub(crate) mod rotation;
pub(crate) mod server_clock;
pub(crate) mod shops;
pub(crate) mod taunt;
#[cfg(test)]
pub(crate) mod testing;
pub(crate) mod wait;
pub(crate) mod world;

use std::{cell::Cell, rc::Rc, time::Duration};

use serde::{Deserialize, Serialize, de::IgnoredAny};
use tokio::time::{Instant, sleep, sleep_until};

use crate::bridge::{
    self, BridgeError, Event, Format, GameAction, Loader, Packet, Packets, Subscription,
};
use events::{GameEventKind, LoaderIdentity, own_state};

const POLL: Duration = Duration::from_millis(100);
const READY_TIMEOUT: Duration = Duration::from_secs(10);
const ACTION_TIMEOUT: Duration = Duration::from_millis(3_500);
const AFTER_COMBAT_RETRY: Duration = Duration::from_secs(1);
const AFTER_COMBAT_LIMIT: Duration = Duration::from_secs(10);
const AFTER_COMBAT: Duration = Duration::from_millis(1_500);

pub(crate) fn positive_id(text: &str) -> Option<i32> {
    text.trim().parse().ok().filter(|id| *id > 0)
}

pub(crate) fn same_name(a: &str, b: &str) -> bool {
    if a.is_ascii() && b.is_ascii() {
        a.trim().eq_ignore_ascii_case(b.trim())
    } else {
        name_key(a) == name_key(b)
    }
}

pub(crate) fn name_key(name: &str) -> String {
    name.trim().to_lowercase()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum State {
    Dead,
    Idle,
    Combat,
}

impl State {
    pub(crate) fn from_game(state: i32) -> Option<Self> {
        match state {
            0 => Some(State::Dead),
            1 => Some(State::Idle),
            2 => Some(State::Combat),
            _ => None,
        }
    }
}

pub(crate) fn has_avatar(loader: &impl Loader) -> Result<bool, BridgeError> {
    bridge::player::has_avatar(loader)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Readiness {
    Offline,
    Connected,
    InWorld,
    Ready,
}

impl Readiness {
    pub(crate) fn read(loader: &impl Loader) -> Result<Self, BridgeError> {
        Ok(match bridge::player::get_readiness(loader)? {
            ..=0 => Readiness::Offline,
            1 => Readiness::Connected,
            2 => Readiness::InWorld,
            3.. => Readiness::Ready,
        })
    }
}

pub(crate) fn ready(loader: &impl Loader) -> Result<bool, BridgeError> {
    Ok(Readiness::read(loader)? == Readiness::Ready)
}

pub(crate) async fn wait_until_ready(loader: &impl Loader) -> Result<bool, BridgeError> {
    let mut first = Some(Readiness::read(loader)?);
    if first == Some(Readiness::Offline) {
        return Ok(false);
    }
    Ok(poll(POLL, READY_TIMEOUT, || {
        let readiness = match first.take() {
            Some(readiness) => readiness,
            None => Readiness::read(loader)?,
        };
        Ok((readiness == Readiness::Ready).then_some(()))
    })
    .await?
    .is_some())
}

pub(crate) async fn wait_for_action(
    loader: &impl Loader,
    action: GameAction,
) -> Result<bool, BridgeError> {
    Ok(poll(POLL, ACTION_TIMEOUT, || {
        Ok(bridge::world::is_action_available(loader, action)?.then_some(()))
    })
    .await?
    .is_some())
}

#[derive(Deserialize)]
struct WarningLine {
    _cmd: IgnoredAny,
    _room: IgnoredAny,
    message: String,
}

impl Packet for WarningLine {
    const FORMAT: Format = Format::Str;
    const CMD: &'static str = "warning";
}

#[derive(Clone, Default)]
pub(crate) struct CombatCooldown(Rc<Cell<Fight>>);

#[derive(Clone, Copy, Default)]
enum Fight {
    #[default]
    Calm,
    Fighting,
    Left(Instant),
}

impl CombatCooldown {
    pub(crate) fn wants(event: &Event) -> bool {
        GameEventKind::PlayerState.wants(event)
    }

    pub(crate) async fn track(self, loader: impl Loader, events: Subscription) {
        loop {
            if let Ok(event) = events.next().await
                && let Some(state) = own_state(&event, &LoaderIdentity(&loader))
            {
                self.observe(state);
            }
        }
    }

    fn observe(&self, state: State) {
        let fight = match (self.0.get(), state) {
            (_, State::Combat) => Fight::Fighting,
            (Fight::Fighting, _) => Fight::Left(Instant::now()),
            (fight, _) => fight,
        };
        self.0.set(fight);
    }

    async fn settle(&self) {
        if let Fight::Left(at) = self.0.get() {
            sleep_until(at + AFTER_COMBAT).await;
        }
    }
}

// The server doesn't announce how long this cooldown lasts, and its warning doesn't say which
// request it refused, so `attempt` must be safe to repeat.
pub(crate) async fn retry_after_combat(
    subscribe: &impl Fn(fn(&Event) -> bool) -> Subscription,
    cooldown: &CombatCooldown,
    mut attempt: impl AsyncFnMut() -> Result<bool, BridgeError>,
) -> Result<bool, BridgeError> {
    cooldown.settle().await;
    let deadline = Instant::now() + AFTER_COMBAT_LIMIT;
    loop {
        let warnings = Packets::<WarningLine>::subscribe(subscribe);
        let refused = warnings.answer(AFTER_COMBAT_LIMIT, |warning| {
            (warning.message == "You cannot do that too soon after combat.").then_some(())
        });
        tokio::select! {
            result = attempt() => return result,
            Some(()) = refused => {}
        }
        if Instant::now() + AFTER_COMBAT_RETRY > deadline {
            return Ok(false);
        }
        sleep(AFTER_COMBAT_RETRY).await;
    }
}

pub(crate) async fn arrive(
    loader: &impl Loader,
    within: Duration,
    mut arrived: impl FnMut(Readiness) -> Result<Option<bool>, BridgeError>,
) -> Result<bool, BridgeError> {
    let ended = poll(POLL, within, || match Readiness::read(loader)? {
        Readiness::Offline => Ok(Some(false)),
        readiness => arrived(readiness),
    })
    .await?;
    Ok(ended.unwrap_or(false))
}

pub(crate) async fn poll<T>(
    every: Duration,
    within: Duration,
    mut check: impl FnMut() -> Result<Option<T>, BridgeError>,
) -> Result<Option<T>, BridgeError> {
    let deadline = Instant::now() + within;
    loop {
        if let Some(value) = check()? {
            return Ok(Some(value));
        }
        let now = Instant::now();
        if now >= deadline {
            return Ok(None);
        }
        sleep(every.min(deadline - now)).await;
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use serde_json::json;
    use tokio::task::{LocalSet, spawn_local, yield_now};

    use super::*;
    use crate::bridge::{Events, Value};
    use testing::{FakeLoader, readiness};

    #[test]
    fn names_ignore_outer_whitespace_and_case_but_preserve_accents_and_spacing() {
        for (left, right, matches) in [
            ("\tFrogzard ", " FROGZARD\n", true),
            ("", " \t", true),
            ("Frog", "Frogzard", false),
            ("Mula  Sem Cabeça", "Mula Sem Cabeça", false),
            ("\u{2003}Zhenzhu Shé", "ZHENZHU SHÉ ", true),
            ("MULA SEM CABEÇA", "Mula Sem Cabeça", true),
            ("Zhenzhu She", "Zhenzhu Shé", false),
            ("Mula Sem Cabeca", "Mula Sem Cabeça", false),
            ("King", "KING", true),
            ("İ", "i\u{307}", true),
            ("İ", "i", false),
            ("ΟΣ", "ος", true),
            ("Straße", "STRASSE", false),
        ] {
            assert_eq!(same_name(left, right), matches, "{left:?} vs {right:?}");
            assert_eq!(same_name(right, left), matches, "{right:?} vs {left:?}");
        }
    }

    fn server(packet: serde_json::Value) -> Event {
        Event::ExtensionResponse {
            packet: packet.to_string().into(),
        }
    }

    fn fight(players: serde_json::Value) -> Event {
        server(json!({ "type": "json", "dataObj": { "cmd": "ct", "p": players } }))
    }

    fn crowd(size: usize, you: &str, state: i32) -> Event {
        let mut players = serde_json::Map::new();
        for row in 1..size {
            players.insert(format!("player{row}"), json!({ "intState": 2 }));
        }
        if size > 0 {
            players.insert(you.into(), json!({ "intState": state }));
        }
        fight(players.into())
    }

    async fn settles_late(cooldown: &CombatCooldown) -> bool {
        let start = Instant::now();
        cooldown.settle().await;
        start.elapsed() >= AFTER_COMBAT
    }

    #[tokio::test(start_paused = true)]
    async fn the_cooldown_follows_only_your_state_and_reads_your_name_once_per_update() {
        LocalSet::new()
            .run_until(async {
                let username = Rc::new(RefCell::new("Hero"));
                let loader = Rc::new(FakeLoader::new({
                    let username = username.clone();
                    move |callback, args| {
                        assert_eq!(
                            (callback, args),
                            (
                                "flash.getGameObjectS",
                                &[Value::from("loginInfo.strUsername")][..]
                            )
                        );
                        Ok(Value::String(
                            serde_json::to_string(*username.borrow()).unwrap(),
                        ))
                    }
                }));
                let events = Events::default();
                let cooldown = CombatCooldown::default();
                let tracking = spawn_local(
                    cooldown
                        .clone()
                        .track(loader.clone(), events.subscribe(CombatCooldown::wants)),
                );
                let send = async |event: &Event| {
                    let before = loader.total_calls();
                    events.publish(event);
                    yield_now().await;
                    loader.total_calls() - before
                };

                for size in [0, 1, 4, 8, 12] {
                    assert_eq!(
                        send(&crowd(size, "hero", 2)).await,
                        usize::from(size > 0),
                        "{size} players"
                    );
                }
                assert_eq!(send(&crowd(1, "", 2)).await, 0);
                assert_eq!(
                    send(&server(json!({ "type": "json", "dataObj":
                        { "cmd": "uotls", "unm": "", "o": { "intState": 2 } } }))).await,
                    0
                );
                assert_eq!(
                    send(&fight(json!({ "player1": { "intHP": 5 }, "hero": null }))).await,
                    0
                );
                assert_eq!(send(&crowd(12, "HERO", 1)).await, 1);
                assert!(settles_late(&cooldown).await);

                assert_eq!(send(&crowd(12, "hero", 1)).await, 1);
                assert!(!settles_late(&cooldown).await, "others' fights don't count");

                let update = |state: i32| {
                    server(json!({ "type": "json", "dataObj": { "cmd": "uotls", "unm": "hero", "o": { "intState": state } } }))
                };
                let line = |changes: &str| {
                    server(json!({ "type": "str", "dataObj": ["uotls", "-1", "Hero", changes] }))
                };
                assert_eq!(send(&update(2)).await, 1);
                assert_eq!(send(&line("strFrame:r2,strPad:Left")).await, 0);
                assert_eq!(send(&line("intState:1")).await, 1);
                assert!(settles_late(&cooldown).await);

                assert_eq!(
                    send(&Event::Connection {
                        status: "OnConnectionLost".into()
                    })
                    .await,
                    0
                );
                *username.borrow_mut() = "Sidekick";
                assert_eq!(send(&crowd(2, "sidekick", 1)).await, 1);
                send(&crowd(2, "hero", 2)).await;
                send(&crowd(2, "hero", 1)).await;
                assert!(
                    !settles_late(&cooldown).await,
                    "the previous login's fights don't count"
                );
                send(&update(2)).await;
                send(&crowd(1, "SIDEKICK", 2)).await;
                send(&line("intState:0")).await;
                assert!(!settles_late(&cooldown).await);
                send(&crowd(1, "SIDEKICK", 0)).await;
                assert!(settles_late(&cooldown).await);

                tracking.abort();
            })
            .await;
    }

    #[derive(Clone, Copy)]
    struct Facts {
        logged_in: bool,
        world_loaded: bool,
        avatar_loaded: bool,
    }

    const LOGGED_OUT: Facts = Facts {
        logged_in: false,
        world_loaded: true,
        avatar_loaded: true,
    };
    const LOADING_AVATAR: Facts = Facts {
        logged_in: true,
        world_loaded: true,
        avatar_loaded: false,
    };
    const READY: Facts = Facts {
        logged_in: true,
        world_loaded: true,
        avatar_loaded: true,
    };

    fn game(facts: Rc<Cell<Facts>>) -> FakeLoader {
        FakeLoader::new(move |callback, _| {
            let facts = facts.get();
            match callback {
                "player.getReadiness" => Ok(readiness(
                    facts.logged_in,
                    facts.world_loaded,
                    facts.avatar_loaded,
                )),
                other => panic!("unexpected call {other}"),
            }
        })
    }

    fn change_at(facts: &Rc<Cell<Facts>>, at: Duration, to: Facts) -> impl Future<Output = ()> {
        let facts = facts.clone();
        async move {
            sleep(at).await;
            facts.set(to);
        }
    }

    #[test]
    fn in_game_needs_a_login_and_a_world_and_ready_also_needs_the_avatar() {
        for logged_in in [false, true] {
            for world_loaded in [false, true] {
                for avatar_loaded in [false, true] {
                    let loader = game(Rc::new(Cell::new(Facts {
                        logged_in,
                        world_loaded,
                        avatar_loaded,
                    })));
                    assert_eq!(
                        auth::in_game(&loader),
                        Ok(logged_in && world_loaded),
                        "{logged_in} {world_loaded} {avatar_loaded}"
                    );
                    assert_eq!(
                        ready(&loader),
                        Ok(logged_in && world_loaded && avatar_loaded),
                        "{logged_in} {world_loaded} {avatar_loaded}"
                    );
                }
            }
        }
    }

    #[tokio::test(start_paused = true)]
    async fn each_readiness_check_is_one_game_call() {
        let loader = game(Rc::new(Cell::new(LOADING_AVATAR)));
        assert_eq!(auth::in_game(&loader), Ok(true));
        assert_eq!(loader.total_calls(), 1);
        assert_eq!(ready(&loader), Ok(false));
        assert_eq!(loader.total_calls(), 2);

        let before = loader.total_calls();
        assert_eq!(wait_until_ready(&loader).await, Ok(false));
        assert_eq!(loader.total_calls() - before, 101);

        let before = loader.total_calls();
        let arrived = arrive(&loader, Duration::from_secs(1), |_| Ok(None)).await;
        assert_eq!(arrived, Ok(false));
        assert_eq!(loader.total_calls() - before, 11);
    }

    #[tokio::test(start_paused = true)]
    async fn waiting_until_ready_gives_up_at_once_while_logged_out() {
        let loader = game(Rc::new(Cell::new(LOGGED_OUT)));
        let start = Instant::now();
        assert_eq!(wait_until_ready(&loader).await, Ok(false));
        assert_eq!(start.elapsed(), Duration::ZERO);
    }

    #[tokio::test(start_paused = true)]
    async fn waiting_until_ready_ends_when_the_avatar_loads() {
        let facts = Rc::new(Cell::new(LOADING_AVATAR));
        let loader = game(facts.clone());
        let start = Instant::now();
        let (ready, ()) = tokio::join!(
            wait_until_ready(&loader),
            change_at(&facts, Duration::from_millis(2_950), READY)
        );
        assert_eq!(ready, Ok(true));
        assert_eq!(start.elapsed(), Duration::from_secs(3));
    }

    #[tokio::test(start_paused = true)]
    async fn waiting_until_ready_gives_up_after_ten_seconds_even_when_logged_out_meanwhile() {
        let facts = Rc::new(Cell::new(LOADING_AVATAR));
        let loader = game(facts.clone());
        let start = Instant::now();
        let (ready, ()) = tokio::join!(
            wait_until_ready(&loader),
            change_at(&facts, Duration::from_secs(1), LOGGED_OUT)
        );
        assert_eq!(ready, Ok(false));
        assert_eq!(start.elapsed(), READY_TIMEOUT);
    }

    #[tokio::test(start_paused = true)]
    async fn arriving_ends_when_logged_out_without_running_the_check() {
        let facts = Rc::new(Cell::new(LOGGED_OUT));
        let loader = game(facts.clone());
        let checks = Cell::new(0);
        let check = |_| {
            checks.set(checks.get() + 1);
            Ok(None)
        };
        assert_eq!(
            arrive(&loader, Duration::from_secs(5), check).await,
            Ok(false)
        );
        assert_eq!(checks.get(), 0);

        facts.set(READY);
        let start = Instant::now();
        let (arrived, ()) = tokio::join!(
            arrive(&loader, Duration::from_secs(5), check),
            change_at(&facts, Duration::from_millis(950), LOGGED_OUT)
        );
        assert_eq!(arrived, Ok(false));
        assert_eq!(start.elapsed(), Duration::from_secs(1));
        assert_eq!(checks.get(), 10);
    }

    #[tokio::test(start_paused = true)]
    async fn arriving_answers_with_the_check_or_false_once_time_runs_out() {
        let loader = game(Rc::new(Cell::new(READY)));
        assert_eq!(
            arrive(&loader, Duration::from_secs(5), |_| Ok(Some(true))).await,
            Ok(true)
        );
        assert_eq!(
            arrive(&loader, Duration::from_secs(5), |_| Ok(Some(false))).await,
            Ok(false)
        );
        let start = Instant::now();
        assert_eq!(
            arrive(&loader, Duration::from_secs(5), |_| Ok(None)).await,
            Ok(false)
        );
        assert_eq!(start.elapsed(), Duration::from_secs(5));
    }
}
