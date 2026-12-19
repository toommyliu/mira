use std::time::Duration;

use tokio::{
    sync::watch,
    time::{Instant, sleep_until},
};

use super::game_settings;
use crate::{
    bridge::{self, Bridge, Event, Loader, Subscription},
    domain::{
        events::{GameEvent, GameEventKind, LoaderIdentity, subscribe_while},
        packets,
    },
};

const BACK: &str = "%xt%zm%afk%1%false%";
const DELAY: Duration = Duration::from_millis(1000);
const JITTER_MS: u64 = 500;

pub(crate) fn wants(event: &Event) -> bool {
    GameEventKind::Afk.wants(event)
}

pub(crate) fn run(
    bridge: Bridge,
    events: Subscription,
    settings: watch::Receiver<game_settings::Settings>,
) -> impl Future<Output = ()> {
    monitor(bridge.clone(), events, settings, move || {
        bridge.subscribe(wants)
    })
}

fn monitor(
    loader: impl Loader,
    events: Subscription,
    settings: watch::Receiver<game_settings::Settings>,
    subscribe: impl Fn() -> Subscription,
) -> impl Future<Output = ()> {
    subscribe_while(
        settings,
        |s| s.anti_afk,
        events,
        subscribe,
        async move |events| {
            clear_afk(&loader, events).await;
        },
    )
}

async fn clear_afk(loader: &impl Loader, events: Subscription) {
    let mut due = matches!(bridge::player::is_afk(loader), Ok(true)).then(later);
    loop {
        tokio::select! {
            event = events.next() => if let Ok(event) = event
                && let Some(afk) = my_afk(loader, &event)
            {
                due = afk.then(|| due.unwrap_or_else(later));
            },
            () = sleep_until(due.unwrap_or_else(Instant::now)), if due.is_some() => {
                due = None;
                come_back(loader);
            }
        }
    }
}

fn later() -> Instant {
    let mut bytes = [0; 8];
    let jitter = match getrandom::getrandom(&mut bytes) {
        Ok(()) => u64::from_ne_bytes(bytes) % (JITTER_MS + 1),
        Err(_) => 0,
    };
    Instant::now() + DELAY + Duration::from_millis(jitter)
}

fn my_afk(loader: &impl Loader, event: &Event) -> Option<bool> {
    let mut read = Vec::new();
    GameEventKind::Afk.read(event, &LoaderIdentity(loader), &mut read);
    read.into_iter().rev().find_map(|event| match event {
        GameEvent::Afk {
            is_self: true, afk, ..
        } => Some(afk),
        _ => None,
    })
}

fn come_back(loader: &impl Loader) {
    if let Err(error) = packets::send_to_server(loader, BACK) {
        tracing::debug!(%error, "couldn't clear AFK");
    }
}

#[cfg(test)]
mod tests {
    use std::{cell::RefCell, rc::Rc};

    use serde_json::json;
    use tokio::{task::LocalSet, time::sleep};

    use super::*;
    use crate::{
        bridge::{Events, Value},
        domain::testing::{FakeLoader, PacketProbe},
    };

    struct Running {
        loader: Rc<FakeLoader>,
        sent: Rc<RefCell<Vec<String>>>,
        afk: Rc<RefCell<bool>>,
        events: Rc<Events>,
        settings: watch::Sender<game_settings::Settings>,
    }

    fn start(anti_afk: bool) -> Running {
        let sent = Rc::new(RefCell::new(Vec::new()));
        let afk = Rc::new(RefCell::new(false));
        let (log, state) = (sent.clone(), afk.clone());
        let loader = Rc::new(FakeLoader::new(move |callback, args| {
            Ok(match (callback, args) {
                ("auth.isLoggedIn", _) => Value::Bool(true),
                ("player.isAfk", _) => Value::Bool(*state.borrow()),
                ("flash.getGameObjectS", _) => Value::String(r#""Player1""#.into()),
                ("flash.callGameFunction", [_, Value::String(packet)]) => {
                    log.borrow_mut().push(packet.clone());
                    Value::Null
                }
                (other, _) => panic!("unexpected call {other}"),
            })
        }));
        let events = Rc::new(Events::default());
        let (settings, receiver) = watch::channel(game_settings::Settings {
            anti_afk,
            ..game_settings::Settings::default()
        });
        let source = events.clone();
        tokio::task::spawn_local(monitor(
            loader.clone(),
            events.subscribe(wants),
            receiver,
            move || source.subscribe(wants),
        ));
        Running {
            loader,
            sent,
            afk,
            events,
            settings,
        }
    }

    fn mark(username: &str, afk: bool) -> Event {
        let packet =
            json!({ "type": "str", "dataObj": ["uotls", "-1", username, format!("afk:{afk}")] });
        Event::ExtensionResponse {
            packet: packet.to_string().into(),
        }
    }

    async fn marked(events: &Events, username: &str, afk: bool) {
        events.publish(&mark(username, afk));
        sleep(Duration::from_millis(10)).await;
    }

    async fn after(millis: u64) {
        sleep(Duration::from_millis(millis)).await;
    }

    #[tokio::test(start_paused = true)]
    async fn only_enabled_anti_afk_receives_packets_and_wakes() {
        let probe = PacketProbe::default();
        let (settings, receiver) = watch::channel(game_settings::Settings::default());
        let subscribe = || probe.subscribe(wants);
        let task = monitor(Bridge::default(), subscribe(), receiver, subscribe);
        probe.check_toggles(
            task,
            settings,
            |s, on| s.anti_afk = on,
            mark("player1", true),
        );
    }

    #[tokio::test(start_paused = true)]
    async fn going_afk_sends_you_back_after_one_to_one_and_a_half_seconds() {
        LocalSet::new()
            .run_until(async {
                let running = start(true);
                marked(&running.events, "player2", true).await;
                marked(&running.events, "player1", false).await;
                after(2000).await;
                assert!(running.sent.borrow().is_empty());
                marked(&running.events, "player1", true).await;
                after(980).await;
                assert!(running.sent.borrow().is_empty());
                after(520).await;
                assert_eq!(*running.sent.borrow(), [BACK]);
            })
            .await;
    }

    #[tokio::test(start_paused = true)]
    async fn coming_back_or_turning_it_off_during_the_delay_sends_nothing() {
        LocalSet::new()
            .run_until(async {
                let running = start(true);
                marked(&running.events, "player1", true).await;
                after(500).await;
                marked(&running.events, "player1", false).await;
                after(2000).await;
                assert!(running.sent.borrow().is_empty());
                marked(&running.events, "player1", true).await;
                after(500).await;
                running
                    .settings
                    .send_modify(|settings| settings.anti_afk = false);
                after(2000).await;
                assert!(running.sent.borrow().is_empty());
            })
            .await;
    }

    #[tokio::test(start_paused = true)]
    async fn turned_off_it_leaves_you_afk() {
        LocalSet::new()
            .run_until(async {
                let running = start(false);
                marked(&running.events, "player1", true).await;
                after(2000).await;
                assert!(running.sent.borrow().is_empty());
            })
            .await;
    }

    #[tokio::test(start_paused = true)]
    async fn each_enable_checks_afk_once_and_starts_a_fresh_delay() {
        LocalSet::new()
            .run_until(async {
                let running = start(false);
                *running.afk.borrow_mut() = true;
                after(10).await;
                assert_eq!(running.loader.total_calls(), 0);
                running.settings.send_modify(|s| s.anti_afk = true);
                after(800).await;
                assert_eq!(running.loader.count("player.isAfk"), 1);
                running.settings.send_modify(|s| s.anti_afk = false);
                after(10).await;
                running.settings.send_modify(|s| s.anti_afk = true);
                after(990).await;
                assert!(running.sent.borrow().is_empty());
                running.settings.send_modify(|s| s.auto_zone = true);
                after(520).await;
                assert_eq!(*running.sent.borrow(), [BACK]);
                assert_eq!(running.loader.count("player.isAfk"), 2);
            })
            .await;
    }
}
