use std::{convert::Infallible, time::Duration};

use tokio::{
    sync::watch,
    time::{Instant, sleep_until},
};

use super::{Active, subscribe_while};
use crate::{
    bridge::{self, Event, Loader, Subscription},
    domain::{
        auth::jitter_up_to,
        events::{GameEvent, GameEventKind, LoaderIdentity},
        packets,
    },
};

const BACK: &str = "%xt%zm%afk%1%false%";
const DELAY: Duration = Duration::from_millis(1000);
const JITTER: Duration = Duration::from_millis(500);

pub(crate) fn wants(event: &Event) -> bool {
    matches!(event, Event::Connection { .. }) || GameEventKind::Afk.wants(event)
}

pub(crate) fn run(
    loader: impl Loader,
    subscribe: impl Fn(fn(&Event) -> bool) -> Subscription,
    enabled: watch::Receiver<bool>,
) -> (impl Future<Output = ()>, impl Fn()) {
    subscribe_while(
        enabled,
        move || subscribe(wants),
        async move |events| clear_afk(&loader, events).await,
    )
}

async fn clear_afk(loader: &impl Loader, events: Active<Subscription>) -> Infallible {
    let check_afk = || matches!(bridge::player::is_afk(loader), Ok(true)).then(later);
    let mut due = check_afk();
    loop {
        tokio::select! {
            // A queued disconnect must win even if the timer has already expired.
            biased;
            event = events.next(Subscription::next) => match event {
                Err(_) => due = check_afk(),
                Ok(Event::Connection { .. }) => due = None,
                Ok(event) => if let Some(afk) = my_afk(loader, &event) {
                    due = afk.then(|| due.unwrap_or_else(later));
                },
            },
            () = sleep_until(due.unwrap_or_else(Instant::now)), if due.is_some() => {
                due = None;
                come_back(loader);
            }
        }
    }
}

fn later() -> Instant {
    Instant::now() + DELAY + jitter_up_to(JITTER)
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
    use tokio::time::sleep;

    use super::*;
    use crate::{
        automation::settings::Automation,
        bridge::{Events, Value},
        domain::testing::{FakeLoader, packet},
        session::tests::connection,
    };

    struct Running {
        loader: Rc<FakeLoader>,
        sent: Rc<RefCell<Vec<String>>>,
        afk: Rc<RefCell<bool>>,
        events: Rc<Events>,
        settings: Automation,
        before_dispatch: Box<dyn Fn()>,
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
        let settings = Automation::default();
        settings.update_game_settings(|s| s.anti_afk = anti_afk);
        let source = events.clone();
        let (task, before_dispatch) = run(
            loader.clone(),
            move |wants| source.subscribe(wants),
            settings.watch_anti_afk(),
        );
        tokio::task::spawn_local(task);
        Running {
            loader,
            sent,
            afk,
            events,
            settings,
            before_dispatch: Box::new(before_dispatch),
        }
    }

    fn afk_update(username: &str, afk: bool) -> Event {
        packet(json!(["uotls", "-1", username, format!("afk:{afk}")]))
    }

    async fn marked(running: &Running, username: &str, afk: bool) {
        (running.before_dispatch)();
        running.events.publish(&afk_update(username, afk));
        sleep(Duration::from_millis(10)).await;
    }

    fn overflow(running: &Running, dropped: Event) {
        let update = afk_update("player2", true);
        for _ in 0..bridge::MAILBOX_CAPACITY {
            running.events.publish(&update);
        }
        running.events.publish(&dropped);
    }

    async fn after(millis: u64) {
        sleep(Duration::from_millis(millis)).await;
    }

    #[tokio::test(flavor = "local", start_paused = true)]
    async fn going_afk_sends_you_back_after_one_to_one_and_a_half_seconds() {
        let running = start(true);
        marked(&running, "player2", true).await;
        marked(&running, "player1", false).await;
        after(2000).await;
        assert!(running.sent.borrow().is_empty());
        marked(&running, "player1", true).await;
        after(980).await;
        assert!(running.sent.borrow().is_empty());
        after(520).await;
        assert_eq!(*running.sent.borrow(), [BACK]);
    }

    #[tokio::test(flavor = "local", start_paused = true)]
    async fn coming_back_or_turning_it_off_during_the_delay_sends_nothing() {
        let running = start(true);
        marked(&running, "player1", true).await;
        after(500).await;
        marked(&running, "player1", false).await;
        after(2000).await;
        assert!(running.sent.borrow().is_empty());
        marked(&running, "player1", true).await;
        after(500).await;
        running
            .settings
            .update_game_settings(|settings| settings.anti_afk = false);
        after(2000).await;
        assert!(running.sent.borrow().is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn a_queued_reconnect_wins_over_an_expired_afk_timer() {
        let tasks = tokio::task::LocalSet::new();
        let running = {
            let _guard = tasks.enter();
            start(true)
        };
        tasks.run_until(marked(&running, "player1", true)).await;
        let calls = running.loader.total_calls();
        running.events.publish(&connection("OnConnectionLost"));
        running.events.publish(&connection("OnConnection"));
        // Keep the listener off the executor until both branches are ready.
        after(2000).await;
        tasks.run_until(after(10)).await;
        assert!(running.sent.borrow().is_empty());
        assert_eq!(running.loader.total_calls(), calls);
    }

    #[tokio::test(flavor = "local", start_paused = true)]
    async fn a_new_connection_starts_a_fresh_delay_even_if_the_disconnect_was_missed() {
        let running = start(true);
        marked(&running, "player1", true).await;
        after(800).await;
        running.events.publish(&connection("OnConnection"));
        marked(&running, "player1", true).await;
        after(800).await;
        assert!(running.sent.borrow().is_empty());
        after(700).await;
        assert_eq!(*running.sent.borrow(), [BACK]);
    }

    #[tokio::test(flavor = "local", start_paused = true)]
    async fn a_lost_afk_update_starts_one_delay_without_polling() {
        let running = start(true);
        after(10).await;
        assert_eq!(running.loader.count("player.isAfk"), 1);
        *running.afk.borrow_mut() = true;
        overflow(&running, afk_update("player1", true));
        after(990).await;
        assert!(running.sent.borrow().is_empty());
        assert_eq!(running.loader.count("player.isAfk"), 2);
        after(520).await;
        assert_eq!(*running.sent.borrow(), [BACK]);
        after(60_000).await;
        assert_eq!(running.loader.total_calls(), 4);
    }

    #[tokio::test(flavor = "local", start_paused = true)]
    async fn a_lost_return_or_disconnect_cancels_the_timer() {
        for dropped in [afk_update("player1", false), connection("OnConnectionLost")] {
            let running = start(true);
            marked(&running, "player1", true).await;
            let calls = running.loader.total_calls();
            overflow(&running, dropped);
            after(60_000).await;
            assert!(running.sent.borrow().is_empty());
            assert_eq!(running.loader.count("player.isAfk"), 2);
            assert_eq!(running.loader.total_calls(), calls + 1);
        }
    }

    #[tokio::test(flavor = "local", start_paused = true)]
    async fn each_enable_checks_afk_once_and_starts_a_fresh_delay() {
        let running = start(false);
        *running.afk.borrow_mut() = true;
        after(10).await;
        assert_eq!(running.loader.total_calls(), 0);
        running.settings.update_game_settings(|s| s.anti_afk = true);
        after(800).await;
        assert_eq!(running.loader.count("player.isAfk"), 1);
        running
            .settings
            .update_game_settings(|s| s.anti_afk = false);
        running.settings.update_game_settings(|s| s.anti_afk = true);
        after(990).await;
        assert!(running.sent.borrow().is_empty());
        running
            .settings
            .update_game_settings(|s| s.auto_zone = true);
        after(520).await;
        assert_eq!(*running.sent.borrow(), [BACK]);
        assert_eq!(running.loader.count("player.isAfk"), 2);
    }
}
