use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::{
    sync::watch,
    time::{Instant, sleep, sleep_until},
};

use crate::bridge::{self, BridgeError, Loader};
use crate::domain::{
    self,
    auth::{
        self, ConnectError, Credentials, LoginError, LoginOutcome, LoginPlan, LoginStart, Logins,
        Refusal,
    },
};

const DIALOG_POLL: Duration = Duration::from_secs(1);
const STUCK_DIALOG: Duration = Duration::from_secs(30);
const LOST_DIALOG: [&str; 3] = ["has been lost", "restart", "maintenance"];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(crate) struct Settings {
    #[serde(skip)]
    pub(crate) enabled: bool,
    #[serde(skip)]
    pub(crate) server: Option<String>,
    pub(crate) delay_seconds: u32,
    pub(crate) retries: u32,
    pub(crate) backoff_seconds: u32,
    pub(crate) backoff_cap_seconds: u32,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            enabled: false,
            server: None,
            delay_seconds: 3,
            retries: 3,
            backoff_seconds: 5,
            backoff_cap_seconds: 60,
        }
    }
}

impl Settings {
    pub(crate) const DELAY_SECONDS: (u32, u32) = (0, 300);
    pub(crate) const RETRIES: (u32, u32) = (0, 10);
    pub(crate) const BACKOFF_SECONDS: (u32, u32) = (1, 600);

    pub(crate) fn backoff_caps(&self) -> (u32, u32) {
        (self.backoff_seconds, Self::BACKOFF_SECONDS.1)
    }

    pub(crate) fn normalized(mut self) -> Self {
        self.backoff_seconds = self
            .backoff_seconds
            .clamp(Self::BACKOFF_SECONDS.0, Self::BACKOFF_SECONDS.1);
        let (least_cap, most_cap) = self.backoff_caps();
        Self {
            server: self
                .server
                .map(|server| server.trim().to_owned())
                .filter(|server| !server.is_empty()),
            delay_seconds: self
                .delay_seconds
                .clamp(Self::DELAY_SECONDS.0, Self::DELAY_SECONDS.1),
            retries: self.retries.clamp(Self::RETRIES.0, Self::RETRIES.1),
            backoff_cap_seconds: self.backoff_cap_seconds.clamp(least_cap, most_cap),
            ..self
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Relogin {
    Off,
    On,
    GaveUp(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Recovery {
    Waiting(Countdown),
    Attempt {
        attempt: u32,
        of: u32,
    },
    Backoff {
        attempt: u32,
        of: u32,
        countdown: Countdown,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Countdown {
    pub(crate) from: std::time::Instant,
    pub(crate) until: std::time::Instant,
}

impl Countdown {
    pub(crate) fn starting(length: Duration) -> Self {
        let from = Instant::now().into_std();
        Self {
            from,
            until: from + length,
        }
    }

    fn extended(self, by: Duration) -> Self {
        Self {
            until: Instant::now().into_std() + by,
            ..self
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Report {
    Servers(Vec<String>),
    LoginCaptured(String),
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum AttemptError {
    #[error(transparent)]
    Login(#[from] LoginError),
    #[error(transparent)]
    Connect(#[from] ConnectError),
    #[error(transparent)]
    Call(#[from] BridgeError),
}

impl AttemptError {
    fn retryable(&self) -> bool {
        match self {
            Self::Connect(error) => error.retryable(),
            Self::Login(_) | Self::Call(_) => true,
        }
    }
}

pub(super) async fn wait_for_stuck_dialog(
    loader: &impl Loader,
    mut mounted: watch::Receiver<bool>,
) -> Result<(), watch::error::RecvError> {
    mounted.mark_unchanged();
    let mut previous = None;
    let mut since = Instant::now();
    loop {
        if let Ok(Some(text)) = auth::connection_dialog(loader) {
            if previous.as_ref() != Some(&text) {
                since = Instant::now();
            }
            let lower = text.to_lowercase();
            if LOST_DIALOG.iter().any(|phrase| lower.contains(phrase))
                || since.elapsed() >= STUCK_DIALOG
            {
                tracing::info!(dialog = %text, "auto relogin found the game stuck on a connection dialog");
                return Ok(());
            }
            previous = Some(text);
        } else {
            previous = None;
        }
        if previous.is_some() || *mounted.borrow() {
            tokio::select! {
                biased;
                changed = mounted.changed() => changed?,
                () = sleep(DIALOG_POLL) => continue,
            }
        }
        previous = None;
        mounted.wait_for(|shown| *shown).await?;
    }
}

pub(crate) async fn recover(
    loader: &impl Loader,
    logins: &Logins,
    credentials: &Credentials,
    desired_server: Option<&str>,
    settings: &Settings,
    mut countdown: Countdown,
    progress: impl Fn(Recovery),
) -> Result<LoginOutcome, AttemptError> {
    let of = settings.retries + 1;
    let cap = Duration::from_secs(settings.backoff_cap_seconds.into());
    let mut backoff = Duration::from_secs(settings.backoff_seconds.into());
    let mut attempt = 1;
    loop {
        let waiting = |countdown| match attempt {
            1 => Recovery::Waiting(countdown),
            _ => Recovery::Backoff {
                attempt: attempt - 1,
                of,
                countdown,
            },
        };
        progress(waiting(countdown));
        sleep_until(countdown.until.into()).await;
        let result = attempt_once(
            loader,
            logins,
            credentials,
            desired_server,
            |wait| progress(waiting(countdown.extended(wait))),
            || progress(Recovery::Attempt { attempt, of }),
        )
        .await;
        match result {
            Ok(outcome) => return Ok(outcome),
            Err(error) if error.retryable() && attempt < of => {
                let stage = match error {
                    AttemptError::Login(_) => "login",
                    AttemptError::Connect(_) => "connect",
                    AttemptError::Call(_) => "bridge",
                };
                tracing::warn!(attempt, stage, "auto relogin attempt failed");
                countdown = Countdown::starting(backoff);
                backoff = (backoff * 2).min(cap);
                attempt += 1;
            }
            Err(error) => return Err(error),
        }
    }
}

fn login_plan(
    loader: &impl Loader,
    credentials: &Credentials,
    desired_server: Option<&str>,
    refresh: bool,
) -> Result<LoginPlan, BridgeError> {
    let connected = bridge::auth::is_logged_in(loader)?;
    if connected && (loader.failed_map() || !auth::on_server(loader, desired_server)?) {
        return Ok(LoginPlan::LogOutFirst);
    }
    if auth::connection_dialog(loader)?.is_some() && (!connected || !auth::in_game(loader)?) {
        return Ok(LoginPlan::LogOutFirst);
    }
    if connected {
        return Ok(LoginPlan::Reuse(LoginOutcome::InGame));
    }
    if !refresh && auth::server_selection_shown(loader)? {
        if auth::username(loader)?
            .is_some_and(|name| domain::same_name(&name, &credentials.username))
        {
            return Ok(LoginPlan::Reuse(LoginOutcome::ServerSelection));
        }
        return Ok(LoginPlan::LogOutFirst);
    }
    Ok(LoginPlan::Submit)
}

async fn attempt_once(
    loader: &impl Loader,
    logins: &Logins,
    credentials: &Credentials,
    desired_server: Option<&str>,
    waiting: impl Fn(Duration),
    attempting: impl Fn(),
) -> Result<LoginOutcome, AttemptError> {
    let mut refresh = false;
    loop {
        let started = logins
            .start_login(
                loader,
                credentials,
                || login_plan(loader, credentials, desired_server, refresh),
                &waiting,
            )
            .await?;
        let reuse_list = match started {
            LoginStart::Reused(LoginOutcome::InGame) => return Ok(LoginOutcome::InGame),
            LoginStart::Reused(LoginOutcome::ServerSelection) => true,
            LoginStart::Submitted => {
                attempting();
                if auth::login_outcome(loader).await? == LoginOutcome::InGame {
                    if auth::on_server(loader, desired_server)? {
                        return Ok(LoginOutcome::InGame);
                    }
                    bridge::auth::logout(loader)?;
                    return Err(ConnectError::WrongServer.into());
                }
                false
            }
        };
        let Some(server) = desired_server else {
            return Ok(LoginOutcome::ServerSelection);
        };
        if reuse_list {
            attempting();
        }
        let error = match auth::connect(loader, server).await {
            Ok(()) => return Ok(LoginOutcome::InGame),
            Err(error) => error,
        };
        match error {
            ConnectError::Refused {
                refusal: Refusal::Full | Refusal::Offline,
                ..
            } => {
                // Lite checks population locally. Refresh a cached refusal once,
                // then keep the fresh list open so another server can be chosen.
                if loader.servers().is_none() {
                    bridge::auth::logout(loader)?;
                } else if reuse_list {
                    refresh = true;
                    continue;
                }
            }
            ConnectError::PlayerUnready => bridge::auth::logout(loader)?,
            _ => {}
        }
        return Err(error.into());
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::{cell::RefCell, collections::HashMap, rc::Rc};

    use tokio::{task::LocalSet, time::Instant};

    use super::*;
    use crate::automation::sign_in::{self, ConnectionStatus};
    use crate::bridge::{Events, Value};
    use crate::domain::testing::{FakeLoader, readiness};
    use crate::session::tests::connection;

    #[derive(Default)]
    pub(crate) struct Game {
        pub(crate) connected: bool,
        server: Option<String>,
        pub(crate) listed: bool,
        pub(crate) dialog: Option<String>,
        kicked_until: Option<Instant>,
        pub(crate) failing_logins: u32,
        pub(crate) nameless: bool,
        missing_login: bool,
        slow_login: bool,
        listing: bool,
        loading: bool,
        deferred_connect: bool,
        drop_on_ready: bool,
        unreadable: bool,
        failing_connects: u32,
        redirect: Option<String>,
        refusals: HashMap<String, Vec<(&'static str, &'static str)>>,
        pub(crate) logins: Vec<Duration>,
        pub(crate) connects: Vec<String>,
        logouts: u32,
    }

    pub(crate) struct World {
        pub(crate) game: Rc<RefCell<Game>>,
        pub(crate) events: Rc<Events>,
        pub(crate) mounted: watch::Sender<bool>,
        start: Instant,
    }

    impl World {
        pub(crate) fn new() -> (Self, FakeLoader) {
            let game = Rc::new(RefCell::new(Game::default()));
            let events = Rc::new(Events::default());
            let start = Instant::now();
            let state = game.clone();
            let publish = events.clone();
            let mounted = watch::Sender::default();
            let dialog = mounted.clone();
            let loader = FakeLoader::new(move |callback, args| {
                let mut game = state.borrow_mut();
                let text = |value: &str| Value::String(value.to_owned());
                let object = |fields: &[(&str, &str)]| {
                    Value::Object(
                        fields
                            .iter()
                            .map(|(key, value)| ((*key).to_owned(), text(value)))
                            .collect(),
                    )
                };
                Ok(match callback {
                    "auth.isLoggedIn" => Value::Bool(game.connected),
                    "player.getReadiness" if game.connected && game.unreadable => {
                        return Err(BridgeError::Threw {
                            callback: "player.getReadiness",
                            message: "the player isn't there".into(),
                        });
                    }
                    "player.getReadiness" => {
                        let in_world = !game.loading && game.dialog.is_none();
                        let reply = readiness(game.connected, in_world, in_world);
                        if game.connected && in_world && game.drop_on_ready {
                            game.drop_on_ready = false;
                            game.connected = false;
                            drop(game);
                            publish.publish(&connection("OnConnectionLost"));
                        }
                        reply
                    }
                    "auth.isTemporarilyKicked" => Value::Bool(
                        game.kicked_until
                            .is_some_and(|until| Instant::now() < until),
                    ),
                    "flash.getGameObject" if args == [text("mcLogin.warning.n")] => {
                        let remaining = game.kicked_until.unwrap() - Instant::now();
                        text(&remaining.as_secs_f64().to_string())
                    }
                    "flash.isNull" => {
                        let listed = game.listed;
                        game.listed |= std::mem::take(&mut game.listing);
                        Value::Bool(!listed)
                    }
                    "flash.getConnMcText" => text(game.dialog.as_deref().unwrap_or("null")),
                    "auth.getServers" => Value::List(vec![
                        object(&[("sName", "Twilly")]),
                        object(&[("sName", "Yorumi")]),
                    ]),
                    "flash.getGameObjectS" if game.missing_login => Value::Null,
                    "flash.getGameObjectS" if args == [text("loginInfo.strUsername")] => {
                        text(r#""player1""#)
                    }
                    "flash.getGameObjectS" if args == [text("loginInfo.strPassword")] => {
                        text(r#""hunter2""#)
                    }
                    "flash.getGameObject" if args == [text("objServerInfo.sName")] => text(
                        &serde_json::to_string(game.server.as_deref().unwrap_or("Twilly")).unwrap(),
                    ),
                    "player.getData" if game.nameless => Value::Null,
                    "player.getData" => object(&[("strUsername", "player1")]),
                    "auth.login" => {
                        game.logins.push(start.elapsed());
                        if game.failing_logins > 0 {
                            game.failing_logins -= 1;
                        } else {
                            game.listing = true;
                            game.listed = !game.slow_login;
                        }
                        Value::Undefined
                    }
                    "auth.connectTo" => {
                        let Value::String(server) = &args[0] else {
                            panic!("connectTo needs a server");
                        };
                        game.connects.push(server.clone());
                        let refusal = game
                            .refusals
                            .get_mut(server)
                            .filter(|refusals| !refusals.is_empty())
                            .map(|refusals| refusals.remove(0));
                        if let Some((reason, message)) = refusal {
                            return Ok(object(&[
                                ("status", "blocked"),
                                ("reason", reason),
                                ("message", message),
                            ]));
                        }
                        game.listed = false;
                        if game.failing_connects > 0 {
                            game.failing_connects -= 1;
                            drop(game);
                            publish.publish(&connection("OnConnectionFailed"));
                            return Ok(object(&[("status", "selected")]));
                        }
                        game.server = game.redirect.take().or_else(|| Some(server.clone()));
                        if game.deferred_connect {
                            game.deferred_connect = false;
                            return Ok(object(&[("status", "selected")]));
                        }
                        game.connected = true;
                        drop(game);
                        publish.publish(&connection("OnConnection"));
                        object(&[("status", "selected")])
                    }
                    "auth.logout" => {
                        game.logouts += 1;
                        let was_connected = std::mem::take(&mut game.connected);
                        game.listed = false;
                        game.listing = false;
                        if game.dialog.take().is_some() {
                            dialog.send_replace(false);
                        }
                        drop(game);
                        if was_connected {
                            publish.publish(&connection("OnConnectionLost"));
                        }
                        Value::Undefined
                    }
                    other => panic!("unexpected call {other}"),
                })
            });
            (
                World {
                    game,
                    events,
                    mounted,
                    start,
                },
                loader,
            )
        }

        fn refuse(&self, server: &str, refusal: (&'static str, &'static str)) {
            self.game
                .borrow_mut()
                .refusals
                .insert(server.into(), vec![refusal]);
        }

        pub(crate) fn connect(&self) {
            self.game.borrow_mut().connected = true;
            self.events.publish(&connection("OnConnection"));
        }

        pub(crate) fn lose_connection(&self) {
            self.game.borrow_mut().connected = false;
            self.events.publish(&connection("OnConnectionLost"));
        }

        fn show_dialog(&self, text: Option<&str>) {
            self.game.borrow_mut().dialog = text.map(str::to_owned);
            self.mounted.send_replace(text.is_some());
        }

        fn since_start(&self) -> Duration {
            self.start.elapsed()
        }
    }

    #[tokio::test(start_paused = true)]
    async fn only_reuses_the_server_list_for_the_requested_account() {
        for (username, logins) in [("PLAYER1", 0), ("other", 1)] {
            let (world, loader) = World::new();
            world.game.borrow_mut().listed = true;
            let credentials = Credentials {
                username: username.into(),
                password: "pw".into(),
            };
            let outcome = recover(
                &loader,
                &Logins::default(),
                &credentials,
                Some("Twilly"),
                &Settings::default(),
                Countdown::starting(Duration::ZERO),
                |_| {},
            )
            .await
            .unwrap();
            assert_eq!(outcome, LoginOutcome::InGame);
            let game = world.game.borrow();
            assert_eq!(game.logins.len(), logins);
            assert_eq!(game.connects, ["Twilly"]);
        }
    }

    fn enabled() -> Settings {
        Settings {
            enabled: true,
            ..Settings::default()
        }
    }

    pub(crate) struct Running {
        pub(crate) world: World,
        pub(crate) loader: Rc<FakeLoader>,
        pub(crate) logins: Rc<Logins>,
        pub(crate) statuses: Rc<RefCell<Vec<ConnectionStatus>>>,
        settings: watch::Sender<Settings>,
        reports: Rc<RefCell<Vec<Report>>>,
    }

    impl Running {
        fn connect_from_script(
            &self,
            server: &str,
        ) -> tokio::sync::oneshot::Receiver<Result<(), ConnectError>> {
            let (reply, result) = tokio::sync::oneshot::channel();
            self.logins
                .request(auth::Request::Script(auth::ScriptRequest::Connect {
                    server: server.into(),
                    reply,
                }));
            result
        }

        fn switch(&self, server: &str) {
            self.logins.request(auth::Request::SignIn {
                credentials: self.logins.last().unwrap().credentials,
                server: Some(server.to_owned()),
            });
        }
    }

    fn start(settings: Settings) -> Running {
        start_with(settings, Logins::default())
    }

    pub(crate) fn start_with(settings: Settings, logins: Logins) -> Running {
        let (world, loader) = World::new();
        let loader = Rc::new(loader);
        let logins = Rc::new(logins);
        let (sender, receiver) = watch::channel(settings);
        let reports = Rc::new(RefCell::new(Vec::new()));
        let seen = reports.clone();
        let report = move |report| seen.borrow_mut().push(report);
        let statuses = Rc::new(RefCell::new(Vec::new()));
        let observed = statuses.clone();
        let controller = sign_in::ConnectionController::new(
            logins.clone(),
            world.events.subscribe(sign_in::wants),
            world.mounted.subscribe(),
            receiver,
            move |status| observed.borrow_mut().push(status),
            report,
        );
        tokio::task::spawn_local(controller.run(loader.clone()));
        Running {
            world,
            loader,
            logins,
            statuses,
            settings: sender,
            reports,
        }
    }

    async fn after(seconds: u64) {
        sleep(Duration::from_secs(seconds)).await;
    }

    fn countdown_ends(running: &Running) -> Vec<Duration> {
        let start = running.world.start.into_std();
        let mut ends: Vec<Duration> = Vec::new();
        let mut last: Option<Countdown> = None;
        for status in running.statuses.borrow().iter() {
            let ConnectionStatus::Reconnecting(
                Recovery::Waiting(countdown) | Recovery::Backoff { countdown, .. },
            ) = *status
            else {
                continue;
            };
            let end = countdown.until - start;
            if last.is_some_and(|last| last.from == countdown.from) {
                *ends.last_mut().unwrap() = end;
            } else {
                ends.push(end);
            }
            last = Some(countdown);
        }
        ends
    }

    pub(crate) fn published_while_a_script_switches_servers() -> Vec<ConnectionStatus> {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .start_paused(true)
            .build()
            .unwrap();
        LocalSet::new().block_on(&runtime, async {
            let running = start(Settings::default());
            running.world.connect();
            after(1).await;
            running.statuses.borrow_mut().clear();
            running.world.game.borrow_mut().failing_logins = 1;
            let logins = running.logins.clone();
            let switching = tokio::task::spawn_local(async move {
                let (_stop, stopped) = watch::channel(false);
                logins.switch("Yorumi", &stopped).await
            });
            after(1).await;
            assert_eq!(running.world.game.borrow().logouts, 1);
            assert!(!switching.is_finished());
            running.statuses.take()
        })
    }

    fn last(running: &Running) -> Option<ConnectionStatus> {
        running.statuses.borrow().last().cloned()
    }

    fn is_joining(running: &Running) -> bool {
        matches!(last(running), Some(ConnectionStatus::Joining { .. }))
    }

    fn online_server(running: &Running) -> Option<String> {
        match last(running) {
            Some(ConnectionStatus::Online { server, .. }) => server,
            _ => None,
        }
    }

    fn is_online(running: &Running) -> bool {
        matches!(last(running), Some(ConnectionStatus::Online { .. }))
    }

    #[tokio::test(flavor = "local", start_paused = true)]
    async fn fleet_server_switch_owns_the_login_through_backoff_then_rearms_on_the_new_server() {
        let running = online_without_delay().await;
        running.world.refuse("Yorumi", ("full", "Full"));
        running.statuses.borrow_mut().clear();
        running.switch("Yorumi");
        after(1).await;
        running.world.connect();
        after(1).await;
        running.world.lose_connection();
        after(5).await;
        assert!(
            !running
                .statuses
                .borrow()
                .iter()
                .any(|status| matches!(status, ConnectionStatus::Reconnecting(_)))
        );
        let online: Vec<_> = running
            .statuses
            .borrow()
            .iter()
            .filter_map(|status| match status {
                ConnectionStatus::Online { server, .. } => server.clone(),
                _ => None,
            })
            .collect();
        assert_eq!(online, ["Yorumi"]);
        assert_eq!(running.world.game.borrow().connects, ["Yorumi", "Yorumi"]);
        assert_eq!(running.logins.last().unwrap().server, "Yorumi");
        running.world.lose_connection();
        after(1).await;
        assert_eq!(
            running.world.game.borrow().connects,
            ["Yorumi", "Yorumi", "Yorumi"]
        );
    }

    #[tokio::test(flavor = "local", start_paused = true)]
    async fn a_switch_that_connects_in_the_same_turn_as_logout_never_starts_recovery() {
        let running = start(Settings {
            server: Some("Twilly".into()),
            ..enabled()
        });
        running.world.connect();
        after(1).await;
        running.statuses.borrow_mut().clear();
        running.switch("Yorumi");
        after(30).await;
        assert_eq!(running.world.game.borrow().connects, ["Yorumi"]);
        assert!(matches!(running.statuses.borrow().as_slice(), [
                ConnectionStatus::LoggingIn { .. },
                ConnectionStatus::Joining { .. },
                ConnectionStatus::Online { server: Some(server), .. }
            ] if server == "Yorumi"));
    }

    #[tokio::test(flavor = "local", start_paused = true)]
    async fn a_pinned_reconnect_retries_a_redirect_without_announcing_the_wrong_server() {
        let running = start(Settings {
            delay_seconds: 0,
            server: Some("Yorumi".into()),
            ..enabled()
        });
        running.world.connect();
        after(1).await;
        running.statuses.borrow_mut().clear();
        running.world.game.borrow_mut().redirect = Some("Twilly".into());
        running.world.lose_connection();
        after(1).await;
        assert!(matches!(
            running.statuses.borrow().as_slice(),
            [
                ConnectionStatus::Reconnecting(Recovery::Waiting(_)),
                ConnectionStatus::Reconnecting(Recovery::Attempt { .. }),
                ConnectionStatus::Reconnecting(Recovery::Backoff { .. }),
            ]
        ));
        after(6).await;
        assert_eq!(running.world.game.borrow().connects, ["Yorumi", "Yorumi"]);
        assert_eq!(online_server(&running).as_deref(), Some("Yorumi"));
    }

    #[tokio::test(flavor = "local", start_paused = true)]
    async fn a_second_drop_during_recovery_uses_the_new_login_unless_a_server_is_pinned() {
        for preference in [None, Some("Twilly")] {
            let running = start(Settings {
                delay_seconds: 10,
                server: preference.map(str::to_owned),
                ..enabled()
            });
            running.world.connect();
            after(1).await;
            running.world.lose_connection();
            after(1).await;
            assert!(matches!(
                last(&running),
                Some(ConnectionStatus::Reconnecting(Recovery::Waiting(_)))
            ));
            running.switch("Yorumi");
            after(1).await;
            assert!(is_online(&running));
            assert_eq!(running.logins.last().unwrap().server, "Yorumi");
            running.world.lose_connection();
            after(9).await;
            assert_eq!(running.world.game.borrow().connects, ["Yorumi"]);
            after(2).await;
            assert_eq!(
                running.world.game.borrow().connects,
                ["Yorumi", preference.unwrap_or("Yorumi")]
            );
        }
    }

    #[tokio::test(flavor = "local", start_paused = true)]
    async fn switching_during_reconnect_backoff_discards_the_retry_even_with_a_pin() {
        let running = start(Settings {
            delay_seconds: 0,
            server: Some("Twilly".into()),
            ..enabled()
        });
        running.world.connect();
        after(1).await;
        running.world.refuse("Twilly", ("full", "Full"));
        running.world.lose_connection();
        after(1).await;
        assert!(matches!(
            last(&running),
            Some(ConnectionStatus::Reconnecting(Recovery::Backoff { .. }))
        ));
        running.switch("Yorumi");
        after(30).await;
        assert!(is_online(&running));
        assert_eq!(running.world.game.borrow().connects, ["Twilly", "Yorumi"]);
        assert_eq!(running.logins.last().unwrap().server, "Yorumi");
    }

    #[tokio::test(flavor = "local", start_paused = true)]
    async fn relog_supersedes_a_switch_and_a_new_switch_can_supersede_relog() {
        let running = start(enabled());
        running.world.connect();
        after(1).await;
        running.world.refuse("Yorumi", ("full", "Full"));
        running.switch("Yorumi");
        after(1).await;
        running.logins.request(auth::Request::Relog);
        after(15).await;
        assert_eq!(running.world.game.borrow().connects, ["Yorumi", "Twilly"]);
        running.world.game.borrow_mut().failing_logins = 1;
        running.logins.request(auth::Request::Relog);
        after(1).await;
        running.switch("Yorumi");
        after(60).await;
        assert_eq!(
            running.world.game.borrow().connects,
            ["Yorumi", "Twilly", "Yorumi"]
        );
        assert_eq!(running.logins.last().unwrap().server, "Yorumi");
    }

    #[tokio::test(flavor = "local", start_paused = true)]
    async fn a_lost_connection_logs_back_in_to_the_captured_server() {
        let running = start(enabled());
        after(1).await;
        running.world.connect();
        after(1).await;
        running.world.lose_connection();
        after(30).await;
        let game = running.world.game.borrow();
        assert_eq!(game.logins.len(), 1);
        assert_eq!(game.connects, ["Twilly"]);
        assert!(game.connected);
        drop(game);
        assert!(is_online(&running));
    }

    #[tokio::test(flavor = "local", start_paused = true)]
    async fn failed_attempts_back_off_exponentially_up_to_the_cap() {
        let running = start(Settings {
            delay_seconds: 0,
            retries: 4,
            backoff_seconds: 5,
            backoff_cap_seconds: 12,
            ..enabled()
        });
        running.world.connect();
        after(1).await;
        running.world.game.borrow_mut().failing_logins = 4;
        running.world.lose_connection();
        after(300).await;
        let logins = running.world.game.borrow().logins.clone();
        let gaps: Vec<_> = logins.windows(2).map(|pair| pair[1] - pair[0]).collect();
        let outcome_wait = Duration::from_secs(15);
        assert_eq!(
            gaps,
            [5, 10, 12, 12].map(|seconds| outcome_wait + Duration::from_secs(seconds))
        );
        assert_eq!(countdown_ends(&running), logins);
        assert_eq!(running.world.game.borrow().connects, ["Twilly"]);
    }

    async fn connected_tabs<const N: usize>(
        gate: &'static auth::LoginGate,
        delays: [u32; N],
    ) -> [Running; N] {
        let tabs = delays.map(|delay_seconds| {
            start_with(
                Settings {
                    delay_seconds,
                    ..enabled()
                },
                Logins::gated(gate),
            )
        });
        for tab in &tabs {
            tab.world.connect();
        }
        after(1).await;
        tabs
    }

    #[tokio::test(flavor = "local", start_paused = true)]
    async fn a_login_queued_behind_another_tab_extends_its_countdown() {
        static GATE: auth::LoginGate = auth::LoginGate::new();
        let tabs = connected_tabs(&GATE, [3, 3]).await;
        for tab in &tabs {
            tab.world.lose_connection();
        }
        after(10).await;
        let [first, second] = tabs.map(|tab| {
            let login = tab.world.game.borrow().logins[0];
            assert_eq!(countdown_ends(&tab), [login]);
            login
        });
        assert!(first.abs_diff(second) >= Duration::from_secs(1));
    }

    #[tokio::test(flavor = "local", start_paused = true)]
    async fn a_kick_ending_as_another_tab_reconnects_keeps_the_logins_a_second_apart() {
        static GATE: auth::LoginGate = auth::LoginGate::new();
        let [kicked, regular] = connected_tabs(&GATE, [0, 5]).await;
        kicked.world.game.borrow_mut().kicked_until =
            Some(Instant::now() + Duration::from_millis(3_500));
        kicked.world.lose_connection();
        regular.world.lose_connection();
        after(10).await;

        let first = kicked.world.game.borrow().logins[0];
        let second = regular.world.game.borrow().logins[0];
        assert!(first >= Duration::from_secs(6));
        assert!(
            first.abs_diff(second) >= Duration::from_secs(1),
            "{first:?}, {second:?}"
        );
        assert_eq!(countdown_ends(&kicked), [first]);
        assert_eq!(countdown_ends(&regular), [second]);
    }

    #[tokio::test(flavor = "local", start_paused = true)]
    async fn cancelling_a_kick_wait_leaves_the_next_login_slot_free() {
        static GATE: auth::LoginGate = auth::LoginGate::new();
        let [kicked, ready] = connected_tabs(&GATE, [0, 0]).await;
        kicked.world.game.borrow_mut().kicked_until = Some(Instant::now() + Duration::from_secs(4));
        kicked.world.lose_connection();
        sleep(Duration::from_millis(100)).await;
        assert_eq!(countdown_ends(&kicked), [Duration::from_secs(6)]);
        kicked.settings.send(Settings::default()).unwrap();
        let now = ready.world.since_start();
        ready.world.lose_connection();
        after(10).await;
        assert!(kicked.world.game.borrow().logins.is_empty());
        assert_eq!(ready.world.game.borrow().logins, [now]);
    }

    #[tokio::test(flavor = "local", start_paused = true)]
    async fn changing_back_before_a_queued_switch_keeps_the_original_connection() {
        static GATE: auth::LoginGate = auth::LoginGate::new();
        let [tab] = connected_tabs(&GATE, [0]).await;
        tab.logins.reserve_slot();
        tab.switch("Yorumi");
        sleep(Duration::from_millis(100)).await;
        assert!(matches!(
            last(&tab),
            Some(ConnectionStatus::LoggingIn { .. })
        ));
        tab.switch("Twilly");
        after(5).await;
        let game = tab.world.game.borrow();
        assert_eq!(online_server(&tab).as_deref(), Some("Twilly"));
        assert_eq!(game.logouts, 0);
        assert!(game.logins.is_empty());
        assert!(game.connects.is_empty());
    }

    #[tokio::test(flavor = "local", start_paused = true)]
    async fn a_queued_sign_in_reuses_a_late_server_list_or_target_connection() {
        static GATE: auth::LoginGate = auth::LoginGate::new();
        for (connected, loading) in [(false, false), (true, false), (true, true)] {
            let [tab] = connected_tabs(&GATE, [0]).await;
            tab.world.lose_connection();
            tab.logins.reserve_slot();
            tab.switch("Yorumi");
            sleep(Duration::from_millis(100)).await;
            assert!(matches!(
                last(&tab),
                Some(ConnectionStatus::LoggingIn { .. })
            ));
            if connected {
                tab.world.game.borrow_mut().server = Some("Yorumi".into());
                if loading {
                    tab.world.show_dialog(Some("Loading Map..."));
                }
                tab.world.connect();
            } else {
                tab.world.game.borrow_mut().listed = true;
            }
            after(5).await;
            if loading {
                assert!(is_joining(&tab));
                tab.world.show_dialog(None);
                after(1).await;
            }
            let game = tab.world.game.borrow();
            assert_eq!(online_server(&tab).as_deref(), Some("Yorumi"));
            assert_eq!(game.logouts, 0);
            assert!(game.logins.is_empty());
            assert_eq!(game.connects.len(), usize::from(!connected));
        }
    }

    #[tokio::test(flavor = "local", start_paused = true)]
    async fn a_connection_to_another_server_during_the_queue_is_closed_before_login() {
        static GATE: auth::LoginGate = auth::LoginGate::new();
        let [tab] = connected_tabs(&GATE, [0]).await;
        tab.world.lose_connection();
        tab.logins.reserve_slot();
        tab.switch("Yorumi");
        sleep(Duration::from_millis(100)).await;
        tab.world.connect();
        after(5).await;
        assert_eq!(online_server(&tab).as_deref(), Some("Yorumi"));
        let calls = tab.loader.calls();
        let logout = calls
            .iter()
            .position(|&name| name == "auth.logout")
            .unwrap();
        let login = calls.iter().position(|&name| name == "auth.login").unwrap();
        assert!(logout < login);
        assert_eq!(tab.world.game.borrow().connects, ["Yorumi"]);
    }

    #[tokio::test(start_paused = true)]
    async fn script_restore_and_switch_use_the_connection_or_list_present_when_the_gate_opens() {
        static GATE: auth::LoginGate = auth::LoginGate::new();
        for (switch, initially_connected, connected) in [
            (false, false, false),
            (false, false, true),
            (true, false, false),
            (true, false, true),
            (true, true, false),
            (true, true, true),
        ] {
            let (world, loader) = World::new();
            let logins = Logins::gated(&GATE);
            logins.connected(&loader);
            world.game.borrow_mut().connected = initially_connected;
            logins.reserve_slot();
            let (_stop, stopped) = watch::channel(false);
            let task = logins.drive(&loader, async {
                if switch {
                    logins.switch("Yorumi", &stopped).await.unwrap()
                } else {
                    logins
                        .script(auth::ScriptRequest::Login)
                        .await
                        .unwrap()
                        .unwrap()
                }
            });
            let change = async {
                sleep(Duration::from_millis(100)).await;
                let mut game = world.game.borrow_mut();
                assert_eq!(game.logouts, 0);
                game.connected = connected;
                game.listed = !connected;
                game.server = Some("Yorumi".into());
            };
            let (result, ()) = tokio::join!(task, change);
            assert_eq!(result, !switch || !connected);
            let game = world.game.borrow();
            assert!(game.logins.is_empty());
            assert_eq!(game.logouts, 0);
            assert_eq!(game.connects.len(), usize::from(switch && !connected));
            assert_eq!(game.connected, connected || switch);
            assert_eq!(game.listed, !connected && !switch);
        }
    }

    #[tokio::test(flavor = "local", start_paused = true)]
    async fn a_kick_that_exhausts_retries_does_not_reject_a_later_manual_connection() {
        let tab = start(Settings {
            delay_seconds: 0,
            retries: 1,
            server: Some("Yorumi".into()),
            ..enabled()
        });
        tab.world.connect();
        after(1).await;
        tab.world.game.borrow_mut().kicked_until = Some(Instant::now() + Duration::from_secs(180));
        tab.world.lose_connection();
        after(181).await;
        assert_eq!(
            last(&tab),
            Some(ConnectionStatus::Disconnected(Relogin::GaveUp(
                LoginError::StillKicked.to_string()
            )))
        );
        assert!(!tab.statuses.borrow().iter().any(|status| matches!(
            status,
            ConnectionStatus::Reconnecting(Recovery::Attempt { .. })
        )));
        tab.world.connect();
        after(1).await;
        assert_eq!(online_server(&tab).as_deref(), Some("Twilly"));
        let game = tab.world.game.borrow();
        assert_eq!(game.logouts, 0);
        assert!(game.logins.is_empty());
        assert!(game.connects.is_empty());
    }

    #[tokio::test(flavor = "local", start_paused = true)]
    async fn a_kick_that_starts_in_the_login_queue_still_delays_submission() {
        static GATE: auth::LoginGate = auth::LoginGate::new();
        let [first, queued] = connected_tabs(&GATE, [0, 0]).await;
        first.world.lose_connection();
        sleep(Duration::from_millis(100)).await;
        queued.world.lose_connection();
        sleep(Duration::from_millis(100)).await;
        queued.world.game.borrow_mut().kicked_until = Some(Instant::now() + Duration::from_secs(4));
        after(10).await;

        let login = queued.world.game.borrow().logins[0];
        assert!(login >= Duration::from_secs(6), "{login:?}");
        assert_eq!(countdown_ends(&queued), [login]);
    }

    #[tokio::test(flavor = "local", start_paused = true)]
    async fn overdue_logins_keep_their_order_and_spacing() {
        static GATE: auth::LoginGate = auth::LoginGate::new();
        let mut tabs = connected_tabs(&GATE, [0; 3]).await;
        for tab in &tabs {
            tab.world.lose_connection();
        }
        sleep(Duration::from_millis(100)).await;
        tabs.sort_by_key(|tab| countdown_ends(tab)[0]);
        tokio::time::advance(Duration::from_secs(5)).await;
        after(5).await;

        let logins = tabs.map(|tab| tab.world.game.borrow().logins[0]);
        assert!(
            logins
                .windows(2)
                .all(|pair| pair[1] >= pair[0] + Duration::from_secs(1)),
            "{logins:?}"
        );
    }

    #[tokio::test(flavor = "local", start_paused = true)]
    async fn it_stops_after_its_retries_and_reports_why() {
        let running = start(Settings {
            delay_seconds: 0,
            retries: 2,
            ..enabled()
        });
        running.world.connect();
        after(1).await;
        running.world.game.borrow_mut().failing_logins = u32::MAX;
        running.world.lose_connection();
        after(600).await;
        assert_eq!(running.world.game.borrow().logins.len(), 3);
        assert_eq!(
            last(&running),
            Some(ConnectionStatus::Disconnected(Relogin::GaveUp(
                LoginError::NoServerSelection.to_string()
            )))
        );
    }

    #[tokio::test(flavor = "local", start_paused = true)]
    async fn logging_out_after_a_world_timeout_does_not_restart_recovery() {
        let running = start(Settings {
            delay_seconds: 0,
            retries: 0,
            ..enabled()
        });
        running.world.connect();
        after(1).await;
        running.world.game.borrow_mut().loading = true;
        running.world.lose_connection();
        after(600).await;
        assert_eq!(running.world.game.borrow().connects.len(), 1);
        assert_eq!(
            last(&running),
            Some(ConnectionStatus::Disconnected(Relogin::GaveUp(
                ConnectError::PlayerUnready.to_string()
            )))
        );
        running.world.game.borrow_mut().loading = false;
        running.world.connect();
        after(1).await;
        assert!(is_online(&running));
    }

    async fn online_without_delay() -> Running {
        let running = start(Settings {
            delay_seconds: 0,
            ..enabled()
        });
        running.world.connect();
        after(1).await;
        running
    }

    async fn exhausted_relogin() -> Running {
        let running = start(Settings {
            delay_seconds: 0,
            retries: 0,
            ..enabled()
        });
        running.world.connect();
        after(1).await;
        running.world.game.borrow_mut().failing_logins = 1;
        running.world.lose_connection();
        after(30).await;
        assert!(matches!(
            last(&running),
            Some(ConnectionStatus::Disconnected(Relogin::GaveUp(_)))
        ));
        running
    }

    #[tokio::test(flavor = "local", start_paused = true)]
    async fn a_brief_reconnection_rearms_recovery_after_exhaustion() {
        let running = exhausted_relogin().await;
        running.world.connect();
        running.world.lose_connection();
        after(30).await;
        let game = running.world.game.borrow();
        assert_eq!(game.connects, ["Twilly"]);
        assert!(game.connected);
        assert!(is_online(&running));
    }

    #[tokio::test(flavor = "local", start_paused = true)]
    async fn a_quick_toggle_rearms_recovery_after_exhaustion() {
        let running = exhausted_relogin().await;
        running
            .settings
            .send_modify(|settings| settings.enabled = false);
        running
            .settings
            .send_modify(|settings| settings.enabled = true);
        after(30).await;
        let game = running.world.game.borrow();
        assert_eq!(game.logins.len(), 2);
        assert_eq!(game.connects, ["Twilly"]);
        assert!(game.connected);
        assert!(is_online(&running));
    }

    #[tokio::test(flavor = "local", start_paused = true)]
    async fn changing_settings_during_login_after_a_silent_disconnect_resumes_recovery() {
        let running = online_without_delay().await;
        running.world.game.borrow_mut().connected = false;
        running.world.game.borrow_mut().failing_logins = 1;
        running.world.show_dialog(Some("Connection has been lost"));
        after(1).await;
        assert_eq!(running.world.game.borrow().logins.len(), 1);
        assert!(running.world.game.borrow().dialog.is_none());

        running
            .settings
            .send(Settings {
                server: Some("Yorumi".into()),
                ..enabled()
            })
            .unwrap();
        after(1).await;
        running.world.game.borrow_mut().listed = true;
        after(30).await;
        let game = running.world.game.borrow();
        assert_eq!(game.logins.len(), 1);
        assert_eq!(game.connects, ["Yorumi"]);
        assert!(game.connected);
    }

    #[tokio::test(flavor = "local", start_paused = true)]
    async fn idle_online_time_needs_no_dialog_reads() {
        let running = start(enabled());
        after(1).await;
        running.world.connect();
        after(1).await;
        let initial = running.loader.count("flash.getConnMcText");
        running
            .settings
            .send_modify(|settings| settings.retries += 1);
        after(10).await;
        assert_eq!(running.loader.count("flash.getConnMcText") - initial, 0);
        assert_eq!(initial, 1);
        running.world.lose_connection();
        after(10).await;
        assert_eq!(running.world.game.borrow().connects, ["Twilly"]);
        assert_eq!(running.loader.count("flash.getConnMcText"), 3);
    }

    #[tokio::test(flavor = "local", start_paused = true)]
    async fn nothing_happens_while_it_is_off() {
        let running = start(Settings::default());
        running.world.connect();
        after(1).await;
        running.world.lose_connection();
        after(60).await;
        assert!(running.world.game.borrow().logins.is_empty());
        assert_eq!(
            last(&running),
            Some(ConnectionStatus::Disconnected(Relogin::Off))
        );
    }

    #[tokio::test(flavor = "local", start_paused = true)]
    async fn relogin_enabled_while_offline_joins_until_the_player_is_identified() {
        let running = start(Settings::default());
        running.world.connect();
        after(1).await;
        running.world.lose_connection();
        after(60).await;
        running.world.game.borrow_mut().nameless = true;
        running.settings.send(enabled()).unwrap();
        after(30).await;
        assert_eq!(running.world.game.borrow().connects, ["Twilly"]);
        assert!(is_joining(&running));
        let reads = running.loader.count("flash.getConnMcText");
        running.world.game.borrow_mut().nameless = false;
        after(1).await;
        assert!(is_online(&running));
        assert_eq!(running.loader.count("flash.getConnMcText"), reads);
    }

    #[tokio::test(flavor = "local", start_paused = true)]
    async fn another_drop_before_identification_starts_a_new_recovery() {
        let running = start(enabled());
        running.world.connect();
        after(1).await;
        running.world.game.borrow_mut().nameless = true;
        running.world.lose_connection();
        after(10).await;
        assert!(running.world.game.borrow().connected);

        running.world.lose_connection();
        running.world.game.borrow_mut().nameless = false;
        after(10).await;
        assert_eq!(running.world.game.borrow().connects, ["Twilly", "Twilly"]);
        assert!(is_online(&running));
    }

    #[tokio::test(flavor = "local", start_paused = true)]
    async fn a_settings_change_while_waiting_applies_the_new_delay() {
        let running = start(Settings {
            delay_seconds: 120,
            ..enabled()
        });
        running.world.connect();
        after(1).await;
        running.world.lose_connection();
        after(5).await;
        let changed_at = running.world.since_start();
        running
            .settings
            .send(Settings {
                delay_seconds: 2,
                ..enabled()
            })
            .unwrap();
        after(30).await;
        let login = running.world.game.borrow().logins[0];
        assert_eq!(login - changed_at, Duration::from_secs(2));
    }

    #[tokio::test(flavor = "local", start_paused = true)]
    async fn a_script_logs_back_in_to_another_server_with_the_captured_login() {
        let running = start(Settings::default());
        running.world.connect();
        after(1).await;
        running
            .logins
            .script(auth::ScriptRequest::Logout)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            running.logins.script(auth::ScriptRequest::Login).await,
            Some(Ok(true))
        );
        assert_eq!(
            running
                .logins
                .script(|reply| auth::ScriptRequest::Connect {
                    server: " Yorumi ".into(),
                    reply
                })
                .await,
            Some(Ok(()))
        );
        let game = running.world.game.borrow();
        assert_eq!(game.logins.len(), 1);
        assert_eq!(game.connects, ["Yorumi"]);
        assert!(game.connected);
    }

    const SCRIPT_LOGIN: ConnectionStatus = ConnectionStatus::LoggingIn { attempt: 1, of: 1 };

    #[tokio::test(flavor = "local", start_paused = true)]
    async fn a_script_switch_reads_as_logging_in_until_it_joins_the_new_server() {
        let running = start(Settings::default());
        running.world.connect();
        after(1).await;
        running.world.game.borrow_mut().slow_login = true;
        running.statuses.borrow_mut().clear();
        let (_stop, stopped) = watch::channel(false);
        assert_eq!(running.logins.switch("Yorumi", &stopped).await, Ok(true));
        after(1).await;
        assert_eq!(running.world.game.borrow().logouts, 1);
        assert!(
            matches!(
                running.statuses.borrow().as_slice(),
                [
                    SCRIPT_LOGIN,
                    ConnectionStatus::Joining { .. },
                    ConnectionStatus::Online { server: Some(server), .. },
                ] if server == "Yorumi"
            ),
            "{:?}",
            running.statuses.borrow()
        );
    }

    #[tokio::test(flavor = "local", start_paused = true)]
    async fn a_script_that_logs_out_reads_as_logged_out_except_while_it_logs_back_in() {
        let running = start(Settings::default());
        running.world.connect();
        after(1).await;
        running.statuses.borrow_mut().clear();
        running.logins.script(auth::ScriptRequest::Logout).await;
        after(1).await;
        assert_eq!(running.statuses.take(), [ConnectionStatus::LoggedOut]);
        running.logins.script(auth::ScriptRequest::Login).await;
        after(1).await;
        let login = [SCRIPT_LOGIN, ConnectionStatus::LoggedOut];
        assert_eq!(running.statuses.take(), login);
        running
            .connect_from_script("Yorumi")
            .await
            .unwrap()
            .unwrap();
        after(1).await;
        assert_eq!(running.statuses.borrow()[0], SCRIPT_LOGIN);
        assert_eq!(online_server(&running).as_deref(), Some("Yorumi"));
    }

    #[tokio::test(flavor = "local", start_paused = true)]
    async fn a_script_switch_that_ends_without_a_connection_reads_as_logged_out() {
        for ending in ["refused", "cancelled", "logged out"] {
            let running = start(Settings::default());
            running.world.connect();
            after(1).await;
            running.statuses.borrow_mut().clear();
            if ending == "refused" {
                running.world.refuse("Yorumi", ("full", "Full"));
            } else {
                running.world.game.borrow_mut().failing_logins = 1;
            }
            let logins = running.logins.clone();
            let switching = tokio::task::spawn_local(async move {
                let (_stop, stopped) = watch::channel(false);
                logins.switch("Yorumi", &stopped).await
            });
            after(1).await;
            match ending {
                "refused" => assert!(switching.await.unwrap().is_err()),
                "cancelled" => switching.abort(),
                _ => {
                    assert_eq!(last(&running), Some(SCRIPT_LOGIN));
                    running.logins.script(auth::ScriptRequest::Logout).await;
                }
            }
            after(1).await;
            assert_eq!(
                *running.statuses.borrow(),
                [SCRIPT_LOGIN, ConnectionStatus::LoggedOut],
                "{ending}"
            );
        }
    }

    #[tokio::test(flavor = "local", start_paused = true)]
    async fn without_a_captured_login_it_does_not_try() {
        let running = start(enabled());
        running.world.game.borrow_mut().missing_login = true;
        running.world.connect();
        after(1).await;
        running.world.lose_connection();
        after(60).await;
        assert!(running.world.game.borrow().logins.is_empty());
        assert_eq!(
            last(&running),
            Some(ConnectionStatus::Disconnected(Relogin::On))
        );
        running.settings.send(Settings::default()).unwrap();
        after(1).await;
        assert_eq!(
            last(&running),
            Some(ConnectionStatus::Disconnected(Relogin::Off))
        );
    }

    #[tokio::test(start_paused = true)]
    async fn turning_relogin_on_while_a_script_connects_reconnects_once_the_script_fails() {
        for connecting_for in [0, 1] {
            LocalSet::new()
                .run_until(async {
                    let running = start(Settings::default());
                    running.world.connect();
                    after(1).await;
                    running.world.lose_connection();
                    after(1).await;
                    running.world.game.borrow_mut().deferred_connect = true;
                    let connecting = running.connect_from_script("Twilly");
                    if connecting_for > 0 {
                        after(connecting_for).await;
                    }
                    running.settings.send(enabled()).unwrap();
                    after(1).await;
                    assert_eq!(
                        last(&running),
                        Some(ConnectionStatus::Disconnected(Relogin::On))
                    );
                    assert_eq!(connecting.await.unwrap(), Err(ConnectError::PlayerUnready));
                    after(60).await;
                    assert!(is_online(&running), "{:?}", last(&running));
                })
                .await;
        }
    }

    #[tokio::test(flavor = "local", start_paused = true)]
    async fn a_script_connect_that_times_out_stays_on_a_server_it_cannot_read() {
        let running = start(Settings::default());
        running.world.game.borrow_mut().loading = true;
        let connecting = running.connect_from_script("Twilly");
        after(1).await;
        assert!(is_joining(&running), "{:?}", last(&running));
        running.world.game.borrow_mut().server = Some(String::new());
        assert_eq!(connecting.await.unwrap(), Err(ConnectError::PlayerUnready));
        after(1).await;
        assert_eq!(running.world.game.borrow().logouts, 0);
        assert!(is_joining(&running), "{:?}", last(&running));
    }

    #[tokio::test(start_paused = true)]
    async fn a_script_redirected_while_connected_leaves_the_wrong_server() {
        for settings in [Settings::default(), enabled()] {
            LocalSet::new()
                .run_until(async {
                    let running = start(settings.clone());
                    running.world.connect();
                    after(1).await;
                    running.world.game.borrow_mut().loading = true;
                    running.world.game.borrow_mut().redirect = Some("Artix".into());
                    let connecting = running.connect_from_script("Yorumi");
                    after(5).await;
                    assert!(running.world.game.borrow().connected);
                    assert!(is_online(&running), "{:?}", last(&running));
                    assert_eq!(connecting.await.unwrap(), Err(ConnectError::PlayerUnready));
                    running.world.game.borrow_mut().loading = false;
                    after(60).await;
                    assert_eq!(running.world.game.borrow().logouts, 1);
                    assert_eq!(running.logins.last().unwrap().server, "Twilly");
                    if settings.enabled {
                        assert_eq!(running.world.game.borrow().connects, ["Yorumi", "Twilly"]);
                        assert!(is_online(&running), "{:?}", last(&running));
                    } else {
                        assert_eq!(
                            last(&running),
                            Some(ConnectionStatus::Disconnected(Relogin::Off))
                        );
                    }
                })
                .await;
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_login_that_fails_after_landing_waits_for_the_player() {
        for (relogin, retries) in [(true, 0), (true, 1), (false, 0), (false, 1)] {
            LocalSet::new()
                .run_until(async {
                    let running = start(Settings {
                        enabled: relogin,
                        delay_seconds: 0,
                        retries,
                        ..Settings::default()
                    });
                    running.world.connect();
                    after(1).await;
                    running.world.game.borrow_mut().unreadable = true;
                    running.world.lose_connection();
                    if !relogin {
                        after(1).await;
                        running.switch("Twilly");
                    }
                    after(60).await;
                    assert_eq!(running.world.game.borrow().connects, ["Twilly"]);
                    assert!(is_joining(&running), "{:?}", last(&running));
                    running.world.game.borrow_mut().unreadable = false;
                    after(1).await;
                    assert!(is_online(&running), "{:?}", last(&running));
                })
                .await;
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_login_whose_connection_dies_silently_while_loading_reports_its_failure() {
        for relogin in [true, false] {
            LocalSet::new()
                .run_until(async {
                    let running = start(Settings {
                        enabled: relogin,
                        delay_seconds: 0,
                        retries: 0,
                        ..Settings::default()
                    });
                    running.world.connect();
                    after(1).await;
                    running.world.lose_connection();
                    running.world.game.borrow_mut().loading = true;
                    if !relogin {
                        after(1).await;
                        running.switch("Twilly");
                    }
                    after(5).await;
                    assert!(is_joining(&running), "{:?}", last(&running));
                    running.world.game.borrow_mut().connected = false;
                    after(600).await;
                    let error = ConnectError::PlayerUnready.to_string();
                    assert_eq!(
                        last(&running),
                        Some(if relogin {
                            ConnectionStatus::Disconnected(Relogin::GaveUp(error))
                        } else {
                            ConnectionStatus::Failed(error)
                        })
                    );
                    assert_eq!(running.world.game.borrow().connects, ["Twilly"]);
                })
                .await;
        }
    }

    #[tokio::test(flavor = "local", start_paused = true)]
    async fn a_settings_edit_logs_in_only_after_a_dropped_connection() {
        let running = start(Settings::default());
        running.world.connect();
        after(1).await;
        running.logins.script(auth::ScriptRequest::Logout).await;
        running.settings.send(enabled()).unwrap();
        after(60).await;
        assert_eq!(last(&running), Some(ConnectionStatus::LoggedOut));
        assert!(running.world.game.borrow().logins.is_empty());

        running.logins.request(auth::Request::SignIn {
            credentials: running.logins.last().unwrap().credentials,
            server: None,
        });
        after(1).await;
        for enabled in [false, true, false] {
            running
                .settings
                .send_modify(|settings| settings.enabled = enabled);
            after(60).await;
            assert_eq!(last(&running), Some(ConnectionStatus::ChooseServer));
        }
        assert_eq!(running.world.game.borrow().logins.len(), 1);
    }

    #[tokio::test(flavor = "local", start_paused = true)]
    async fn a_settings_edit_notices_a_connection_that_dropped_silently() {
        let running = start(Settings::default());
        running.world.connect();
        after(1).await;
        running.world.game.borrow_mut().connected = false;
        running
            .settings
            .send_modify(|settings| settings.retries += 1);
        after(1).await;
        assert_eq!(
            last(&running),
            Some(ConnectionStatus::Disconnected(Relogin::Off))
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_game_joined_by_hand_reads_as_joining_until_its_player_is_identified() {
        type Join = fn(&Running);
        let ways: [(&str, Settings, Join); 3] = [
            ("while relogin is off", Settings::default(), |running| {
                running.world.connect()
            }),
            ("while relogin waits", enabled(), |running| {
                running.world.connect()
            }),
            ("seen on a settings edit", enabled(), |running| {
                running.world.game.borrow_mut().connected = true;
                running
                    .settings
                    .send_modify(|settings| settings.retries += 1);
            }),
        ];
        for (way, settings, join) in ways {
            LocalSet::new()
                .run_until(async {
                    let running = start(settings);
                    running.world.connect();
                    after(1).await;
                    running.world.lose_connection();
                    after(1).await;
                    running.world.game.borrow_mut().nameless = true;
                    join(&running);
                    after(30).await;
                    assert!(is_joining(&running), "{way}: {:?}", last(&running));
                    running.world.game.borrow_mut().nameless = false;
                    after(1).await;
                    assert!(is_online(&running), "{way}: {:?}", last(&running));
                })
                .await;
        }
    }

    struct Dice(u64);

    impl Dice {
        fn roll(&mut self, sides: u64) -> u64 {
            self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
            let mut mixed = self.0;
            mixed = (mixed ^ (mixed >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            mixed = (mixed ^ (mixed >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
            (mixed ^ (mixed >> 31)) % sides
        }

        fn pick<T: Copy>(&mut self, from: &[T]) -> T {
            from[self.roll(from.len() as u64) as usize]
        }
    }

    enum Traced {
        Did(&'static str),
        Published {
            status: ConnectionStatus,
            socket_up: bool,
            enabled: bool,
        },
    }

    impl std::fmt::Display for Traced {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            match self {
                Self::Did(did) => write!(f, "{did}"),
                Self::Published {
                    status,
                    socket_up,
                    enabled,
                } => write!(
                    f,
                    "  {status:?}, socket up: {socket_up}, relogin on: {enabled}"
                ),
            }
        }
    }

    fn fault(status: &ConnectionStatus, socket_up: bool, enabled: bool) -> Option<&'static str> {
        match status {
            ConnectionStatus::LoggedOut
            | ConnectionStatus::ChooseServer
            | ConnectionStatus::Disconnected(_)
            | ConnectionStatus::Failed(_)
                if socket_up =>
            {
                Some("reads as disconnected while the socket is up")
            }
            ConnectionStatus::Joining { .. } | ConnectionStatus::Online { .. } if !socket_up => {
                Some("reads as connected while the socket is down")
            }
            ConnectionStatus::Disconnected(relogin) if enabled == (*relogin == Relogin::Off) => {
                Some("names the wrong auto relogin setting")
            }
            _ => None,
        }
    }

    fn first_fault(trace: &[Traced], now: Option<(bool, bool)>) -> Option<&'static str> {
        let mut last = None;
        for traced in trace {
            let Traced::Published {
                status,
                socket_up,
                enabled,
            } = traced
            else {
                continue;
            };
            if last.replace(status) == Some(status) {
                return Some("published the same status twice");
            }
            if let Some(fault) = fault(status, *socket_up, *enabled) {
                return Some(fault);
            }
        }
        let (socket_up, enabled) = now?;
        fault(last?, socket_up, enabled)
    }

    async fn trace_random_connection(seed: u64) -> Vec<Traced> {
        let mut dice = Dice(seed);
        let (world, loader) = World::new();
        world.game.borrow_mut().missing_login = seed.is_multiple_of(4);
        world.game.borrow_mut().slow_login = true;
        let logins = Rc::new(Logins::default());
        let (settings, receiver) = watch::channel(Settings {
            enabled: seed.is_multiple_of(2),
            retries: 1,
            ..Settings::default()
        });
        let trace: Rc<RefCell<Vec<Traced>>> = Rc::default();
        let (published, game, setting) = (trace.clone(), world.game.clone(), receiver.clone());
        let controller = sign_in::ConnectionController::new(
            logins.clone(),
            world.events.subscribe(sign_in::wants),
            world.mounted.subscribe(),
            receiver,
            move |status| {
                published.borrow_mut().push(Traced::Published {
                    status,
                    socket_up: game.borrow().connected,
                    enabled: setting.borrow().enabled,
                });
            },
            |_| {},
        );
        let running = tokio::task::spawn_local(controller.run(Rc::new(loader)));
        let (_stop, stopped) = watch::channel(false);
        let mut script = tokio::task::spawn_local(async {});
        for _ in 0..40 {
            let connected = world.game.borrow().connected;
            let server = dice.pick(&["Twilly", "Yorumi"]);
            let did = match dice.roll(13) {
                0 | 1 if connected => "drop",
                0..=2 if !connected => "log in by hand",
                3 => "hold or release the name",
                4 => "toggle auto relogin",
                5 => "pin or unpin a server",
                6 => "change the delay",
                7 => "fail the next logins",
                8 => "sign in",
                9 => "redirect the next connect",
                10 => "switch server from a script",
                11 => "log out from a script",
                12 => "hide or show the character",
                _ => "wait",
            };
            trace.borrow_mut().push(Traced::Did(did));
            match did {
                "drop" => world.lose_connection(),
                "log in by hand" => {
                    world.game.borrow_mut().server = Some(server.into());
                    world.connect();
                }
                "hold or release the name" => world.game.borrow_mut().nameless ^= true,
                "hide or show the character" => world.game.borrow_mut().unreadable ^= true,
                "toggle auto relogin" => {
                    settings.send_modify(|settings| settings.enabled ^= true);
                }
                "pin or unpin a server" => settings.send_modify(|settings| {
                    settings.server = match settings.server {
                        Some(_) => None,
                        None => Some(server.into()),
                    };
                }),
                "change the delay" => {
                    let delay = dice.pick(&[0, 3, 30]);
                    settings.send_modify(|settings| settings.delay_seconds = delay);
                }
                "fail the next logins" => world.game.borrow_mut().failing_logins = 2,
                "sign in" => logins.request(auth::Request::SignIn {
                    credentials: Credentials {
                        username: "player1".into(),
                        password: "hunter2".into(),
                    },
                    server: dice.pick(&[Some(server), None]).map(str::to_owned),
                }),
                "redirect the next connect" => {
                    world.game.borrow_mut().redirect = Some(server.into());
                }
                "switch server from a script" => {
                    let (logins, stopped) = (logins.clone(), stopped.clone());
                    script = tokio::task::spawn_local(async move {
                        let _ = logins.switch(server, &stopped).await;
                    });
                }
                "log out from a script" => {
                    let logins = logins.clone();
                    script = tokio::task::spawn_local(async move {
                        logins.script(auth::ScriptRequest::Logout).await;
                    });
                }
                _ => {}
            }
            sleep(Duration::from_millis(dice.pick(&[1, 700, 6_000, 45_000]))).await;
            assert!(
                !running.is_finished(),
                "seed {seed}: the controller stopped"
            );
            let now = script
                .is_finished()
                .then(|| (world.game.borrow().connected, settings.borrow().enabled));
            let fault = first_fault(&trace.borrow(), now);
            if let Some(fault) = fault {
                let trail: Vec<String> = trace.borrow().iter().map(Traced::to_string).collect();
                panic!("seed {seed}: {fault}\n{}", trail.join("\n"));
            }
        }
        running.abort();
        trace.take()
    }

    fn kind(status: &ConnectionStatus) -> &'static str {
        match status {
            ConnectionStatus::LoggedOut => "logged out",
            ConnectionStatus::LoggingIn { .. } => "logging in",
            ConnectionStatus::ChooseServer => "choosing a server",
            ConnectionStatus::Joining { .. } => "joining",
            ConnectionStatus::Online { .. } => "online",
            ConnectionStatus::Reconnecting(_) => "reconnecting",
            ConnectionStatus::Disconnected(Relogin::Off) => "relogin off",
            ConnectionStatus::Disconnected(Relogin::On) => "relogin on",
            ConnectionStatus::Disconnected(Relogin::GaveUp(_)) => "gave up",
            ConnectionStatus::Failed(_) => "failed",
        }
    }

    #[tokio::test(start_paused = true)]
    async fn random_drops_logins_and_settings_never_publish_a_status_the_game_contradicts() {
        let mut reached = std::collections::BTreeSet::new();
        for seed in 0..60 {
            let tasks = LocalSet::new();
            let trace = tasks.run_until(trace_random_connection(seed)).await;
            reached.extend(trace.iter().filter_map(|traced| match traced {
                Traced::Published { status, .. } => Some(kind(status)),
                Traced::Did(_) => None,
            }));
        }
        assert_eq!(reached.len(), 10, "only reached {reached:?}");
    }

    #[test]
    fn settings_outside_their_limits_are_clamped() {
        let settings = Settings {
            enabled: true,
            server: Some("  ".into()),
            delay_seconds: 9000,
            retries: 200,
            backoff_seconds: 0,
            backoff_cap_seconds: 0,
        }
        .normalized();
        assert_eq!(
            settings,
            Settings {
                enabled: true,
                server: None,
                delay_seconds: Settings::DELAY_SECONDS.1,
                retries: Settings::RETRIES.1,
                backoff_seconds: 1,
                backoff_cap_seconds: 1,
            }
        );
    }

    #[tokio::test(flavor = "local", start_paused = true)]
    async fn a_refusal_that_retrying_cannot_fix_stops_at_once() {
        let running = start(enabled());
        running.world.connect();
        after(1).await;
        running.world.game.borrow_mut().refusals.insert(
            "Twilly".into(),
            vec![
                (
                    "member-only",
                    "account is not authorized for member-only servers"
                );
                5
            ],
        );
        running.world.lose_connection();
        after(300).await;
        assert_eq!(running.world.game.borrow().connects.len(), 1);
        assert_eq!(
            last(&running),
            Some(ConnectionStatus::Disconnected(Relogin::GaveUp(
                "account is not authorized for member-only servers".into()
            )))
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_full_or_offline_server_is_retried_with_a_fresh_list() {
        for refusal in [("full", "server is full"), ("offline", "server is offline")] {
            LocalSet::new()
                .run_until(async {
                    let running = online_without_delay().await;
                    running.world.refuse("Twilly", refusal);
                    running.world.lose_connection();
                    after(60).await;
                    let game = running.world.game.borrow();
                    assert_eq!(game.connects, ["Twilly", "Twilly"], "{refusal:?}");
                    assert_eq!(game.logins.len(), 2, "{refusal:?}");
                    assert!(game.connected, "{refusal:?}");
                })
                .await;
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_late_lite_list_refused_as_full_or_offline_is_refreshed_exactly_once() {
        struct Lite(FakeLoader);

        impl Loader for Lite {
            fn call(&self, name: &'static str, args: Vec<Value>) -> Result<Value, BridgeError> {
                self.0.call(name, args)
            }

            fn moves(&self) -> &bridge::Moves {
                self.0.moves()
            }

            fn boost_uses(&self) -> &bridge::BoostUses {
                self.0.boost_uses()
            }

            fn servers(&self) -> Option<Vec<auth::Server>> {
                Some(Vec::new())
            }
        }

        static GATE: auth::LoginGate = auth::LoginGate::new();
        for (reason, refusal) in [("full", Refusal::Full), ("offline", Refusal::Offline)] {
            let (world, loader) = World::new();
            let logins = Logins::gated(&GATE);
            logins.reserve_slot();
            world
                .game
                .borrow_mut()
                .refusals
                .insert("Twilly".into(), vec![(reason, "server refused"); 2]);
            let loader = Lite(loader);
            let credentials = auth::credentials(&loader).unwrap().unwrap();
            let settings = Settings {
                retries: 0,
                ..Settings::default()
            };
            let sign_in = recover(
                &loader,
                &logins,
                &credentials,
                Some("Twilly"),
                &settings,
                Countdown::starting(Duration::ZERO),
                |_| {},
            );
            let late_list = async {
                sleep(Duration::from_millis(100)).await;
                world.game.borrow_mut().listed = true;
            };
            let (result, ()) = tokio::join!(sign_in, late_list);
            assert!(matches!(
                result, Err(AttemptError::Connect(ConnectError::Refused { refusal: actual, .. }))
                    if actual == refusal
            ));
            let game = world.game.borrow();
            assert_eq!(game.connects, ["Twilly", "Twilly"]);
            assert_eq!(game.logins.len(), 1);
            assert_eq!(game.logouts, 0);
            assert!(game.listed);
        }
    }

    #[tokio::test(flavor = "local", start_paused = true)]
    async fn a_lost_dialog_without_credentials_waits_for_a_new_connection() {
        let running = start(enabled());
        running.world.game.borrow_mut().missing_login = true;
        running.world.connect();
        after(1).await;
        running.world.show_dialog(Some("Server restart"));
        after(10).await;
        assert_eq!(running.loader.count("flash.getConnMcText"), 2);
        assert!(running.world.game.borrow().logins.is_empty());
    }

    #[tokio::test(flavor = "local", start_paused = true)]
    async fn mounting_a_lost_dialog_triggers_relogin_without_a_disconnect() {
        let running = online_without_delay().await;
        running.world.game.borrow_mut().connected = false;
        running
            .world
            .show_dialog(Some("Connection to the server has been lost."));
        after(30).await;
        let game = running.world.game.borrow();
        assert!(game.logouts >= 1, "the dialog is cleared first");
        assert_eq!(game.logins.len(), 1);
        assert!(game.connected);
        drop(game);
        let statuses = running.statuses.borrow();
        assert!(
            matches!(
                statuses.as_slice(),
                [
                    ConnectionStatus::Joining { .. },
                    ConnectionStatus::Online { .. },
                    ConnectionStatus::Reconnecting(Recovery::Waiting(_)),
                    ConnectionStatus::Reconnecting(Recovery::Attempt { .. }),
                    ConnectionStatus::Joining { .. },
                    ConnectionStatus::Online { .. },
                ]
            ),
            "expected Online -> Reconnecting -> Online, got {statuses:?}"
        );
    }

    #[tokio::test(flavor = "local", start_paused = true)]
    async fn enabling_during_loading_detects_a_later_error_without_remounting() {
        let running = start(Settings::default());
        running.world.connect();
        after(1).await;
        running.world.show_dialog(Some("Loading"));
        after(5).await;
        assert_eq!(running.loader.count("flash.getConnMcText"), 0);
        running.settings.send(enabled()).unwrap();
        after(2).await;
        assert!(running.loader.count("flash.getConnMcText") > 0);
        running.world.game.borrow_mut().dialog = Some("Server maintenance".into());
        after(6).await;
        assert_eq!(running.world.game.borrow().logins.len(), 1);
    }

    #[tokio::test(flavor = "local", start_paused = true)]
    async fn a_dialog_stuck_on_the_same_text_triggers_relogin() {
        let running = online_without_delay().await;
        running.world.show_dialog(Some("Loading Map..."));
        after(20).await;
        running
            .settings
            .send_modify(|settings| settings.retries += 1);
        after(9).await;
        assert!(running.world.game.borrow().logins.is_empty());
        after(2).await;
        let game = running.world.game.borrow();
        assert!(game.logouts >= 1);
        assert_eq!(game.logins.len(), 1);
    }

    #[tokio::test(flavor = "local", start_paused = true)]
    async fn retrying_a_map_gets_a_fresh_timeout_even_at_the_same_percentage() {
        let running = start(enabled());
        running.world.connect();
        after(1).await;
        let progress = Some("Loading Map... 100%");
        running.world.show_dialog(progress);
        after(25).await;
        running.world.show_dialog(progress);
        after(10).await;
        assert_eq!(running.world.game.borrow().logouts, 0);
        after(21).await;
        assert!(matches!(
            last(&running),
            Some(ConnectionStatus::Reconnecting(Recovery::Waiting(_)))
        ));
        running.world.show_dialog(progress);
        after(5).await;
        assert_eq!(running.world.game.borrow().logouts, 0);
        after(30).await;
        assert_eq!(running.world.game.borrow().logins.len(), 1);
    }

    #[tokio::test(flavor = "local", start_paused = true)]
    async fn a_brief_loading_dialog_is_left_alone() {
        let running = start(enabled());
        running.world.connect();
        after(1).await;
        running.world.show_dialog(Some("Loading Map..."));
        after(5).await;
        running.world.show_dialog(None);
        let reads = running.loader.count("flash.getConnMcText");
        after(60).await;
        assert_eq!(running.loader.count("flash.getConnMcText"), reads);
        let game = running.world.game.borrow();
        assert_eq!(game.logouts, 0);
        assert!(game.logins.is_empty());
    }

    #[tokio::test(flavor = "local", start_paused = true)]
    async fn a_login_reports_its_servers_and_that_it_can_be_restored() {
        let running = start(Settings::default());
        after(1).await;
        assert!(
            !running
                .reports
                .borrow()
                .iter()
                .any(|r| matches!(r, Report::LoginCaptured(_)))
        );
        running.world.connect();
        after(1).await;
        assert_eq!(running.loader.count("flash.getGameObject"), 1);
        assert_eq!(running.world.events.subscribers(), 1);
        let reports = running.reports.borrow();
        assert!(reports.contains(&Report::Servers(vec!["Twilly".into(), "Yorumi".into()])));
        assert!(reports.contains(&Report::LoginCaptured("player1".into())));
    }

    #[tokio::test(flavor = "local", start_paused = true)]
    async fn a_failed_connection_uses_an_attempt_instead_of_restarting() {
        let running = start(Settings {
            delay_seconds: 0,
            retries: 1,
            ..enabled()
        });
        running.world.connect();
        after(1).await;
        running.world.game.borrow_mut().failing_connects = u32::MAX;
        running.world.lose_connection();
        after(300).await;
        assert_eq!(running.world.game.borrow().connects.len(), 2);
        assert!(matches!(
            last(&running),
            Some(ConnectionStatus::Disconnected(Relogin::GaveUp(_)))
        ));
    }

    #[tokio::test(flavor = "local", start_paused = true)]
    async fn auto_relogin_leaves_a_switch_alone_and_later_reconnects_to_the_server_it_reached() {
        use crate::domain::follow::tests::{Spot, at, lost, scene, settle};

        let scene = scene(at("battleon", 1, "Enter"), at("yulgar", 5, "Enter"));
        scene.logins.connected(&*scene.loader);
        scene.open_leader_tab();
        scene.world.borrow_mut().login_takes = Duration::from_secs(4);
        let (_settings, settings) = watch::channel(enabled());
        let loader = scene.loader.clone();
        let (_dialog, mounted) = watch::channel(false);
        let controller = sign_in::ConnectionController::new(
            scene.logins.clone(),
            scene.events.subscribe(sign_in::wants),
            mounted,
            settings,
            |_| {},
            |_| {},
        );
        let relogin =
            tokio::task::spawn_local(controller.run(FakeLoader::new(move |callback, args| {
                match callback {
                    "player.getData" => Ok(crate::domain::testing::value(
                        serde_json::json!({"strUsername":"Follower"}),
                    )),
                    _ => loader.call(callback, args.to_vec()),
                }
            })));
        let following = scene.follow_with_controller();
        settle().await;
        scene.moves();

        scene.leader_to(Spot {
            server: "Yorumi",
            ..at("yulgar", 7, "r3")
        });
        sleep(Duration::from_secs(90)).await;
        assert_eq!(
            scene.moves(),
            [
                "logout",
                "login",
                "connect Yorumi",
                "join yulgar-7",
                "jump r3"
            ]
        );

        scene.world.borrow_mut().online = false;
        scene.events.publish(&connection("OnConnectionLost"));
        scene.publish_me();
        sleep(Duration::from_secs(90)).await;
        assert_eq!(
            scene.moves(),
            ["login", "connect Yorumi", "join yulgar-7", "jump r3"]
        );
        assert!(lost(&following).is_empty());
        relogin.abort();
    }

    #[tokio::test(flavor = "local", start_paused = true)]
    async fn manual_login_during_reconnect_delay_cancels_timer_and_adopts_unpinned_server() {
        let running = start(Settings {
            delay_seconds: 30,
            ..enabled()
        });
        running.world.connect();
        after(1).await;
        running.world.lose_connection();
        after(1).await;
        assert!(matches!(
            last(&running),
            Some(ConnectionStatus::Reconnecting(Recovery::Waiting(_)))
        ));

        running.world.game.borrow_mut().server = Some("Yorumi".into());
        running.world.connect();
        after(1).await;
        assert_eq!(online_server(&running).as_deref(), Some("Yorumi"));
        assert_eq!(running.logins.last().unwrap().server, "Yorumi");

        after(35).await;
        assert!(running.world.game.borrow().logins.is_empty());
        assert_eq!(running.world.game.borrow().logouts, 0);
    }

    #[tokio::test(flavor = "local", start_paused = true)]
    async fn refused_or_redirected_script_connect_does_not_block_later_manual_login() {
        let running = start(Settings::default());
        running.world.connect();
        after(1).await;
        running.world.refuse("Yorumi", ("full", "Full"));
        let (_stop, stopped) = watch::channel(false);
        assert!(matches!(
            running.logins.switch("Yorumi", &stopped).await,
            Err(auth::SwitchError::Connect(ConnectError::Refused {
                refusal: Refusal::Full,
                ..
            }))
        ));
        running.world.game.borrow_mut().server = Some("Twilly".into());
        running.world.connect();
        after(1).await;
        assert_eq!(online_server(&running).as_deref(), Some("Twilly"));

        running.world.game.borrow_mut().redirect = Some("Twilly".into());
        assert_eq!(
            running.logins.switch("Yorumi", &stopped).await,
            Err(auth::SwitchError::Connect(ConnectError::WrongServer))
        );
        assert!(!running.world.game.borrow().connected);
        running.world.game.borrow_mut().server = Some("Twilly".into());
        running.world.connect();
        after(1).await;
        assert_eq!(online_server(&running).as_deref(), Some("Twilly"));
    }

    #[tokio::test(flavor = "local", start_paused = true)]
    async fn script_request_during_sign_in_backoff_is_superseded_without_stranding_status() {
        let running = start(Settings {
            delay_seconds: 0,
            backoff_seconds: 10,
            retries: 2,
            ..enabled()
        });
        running.world.connect();
        after(1).await;
        running.world.refuse("Yorumi", ("full", "Full"));
        running.switch("Yorumi");
        after(1).await;
        assert_eq!(
            running.statuses.borrow().last(),
            Some(&ConnectionStatus::LoggingIn { attempt: 2, of: 3 })
        );

        let reply = running.logins.script(auth::ScriptRequest::Logout).await;
        assert!(reply.is_none());

        after(12).await;
        assert_eq!(online_server(&running).as_deref(), Some("Yorumi"));
    }

    #[tokio::test(flavor = "local", start_paused = true)]
    async fn already_connected_script_login_preserves_stuck_dialog_watcher() {
        let running = online_without_delay().await;
        let before_idle = running.loader.count("flash.getConnMcText");
        let restored = running.logins.script(auth::ScriptRequest::Login).await;
        assert_eq!(restored, Some(Ok(true)));
        after(1).await;
        assert_eq!(
            running.loader.count("flash.getConnMcText"),
            before_idle,
            "no-op script login must not rebuild the dialog watcher"
        );

        running.world.show_dialog(Some("Loading Map..."));
        after(20).await;
        let restored = running.logins.script(auth::ScriptRequest::Login).await;
        assert_eq!(restored, Some(Ok(true)));
        after(11).await;
        assert_eq!(running.world.game.borrow().logins.len(), 1);
    }

    #[tokio::test(flavor = "local", start_paused = true)]
    async fn disconnect_as_reconnect_completes_restarts_recovery() {
        let running = online_without_delay().await;
        running.world.game.borrow_mut().drop_on_ready = true;
        running.world.lose_connection();
        after(2).await;
        assert_eq!(running.world.game.borrow().connects, ["Twilly", "Twilly"]);
        assert!(running.world.game.borrow().connected);
        assert!(is_online(&running));
    }

    #[tokio::test(flavor = "local", start_paused = true)]
    async fn queued_disconnect_and_manual_login_adopts_new_server_without_logging_out() {
        let running = start(Settings {
            delay_seconds: 30,
            ..enabled()
        });
        running.world.connect();
        after(1).await;
        running.world.lose_connection();
        running.world.game.borrow_mut().server = Some("Yorumi".into());
        running.world.connect();
        after(1).await;
        assert_eq!(online_server(&running).as_deref(), Some("Yorumi"));
        after(35).await;
        assert!(running.world.game.borrow().logins.is_empty());
        assert_eq!(running.world.game.borrow().logouts, 0);
    }

    #[tokio::test(flavor = "local", start_paused = true)]
    async fn redirected_script_connect_that_times_out_loading_never_goes_online_on_wrong_server() {
        let running = start(Settings::default());
        running.world.connect();
        after(1).await;
        running.world.game.borrow_mut().loading = true;
        running.world.game.borrow_mut().redirect = Some("Twilly".into());
        let (_stop, stopped) = watch::channel(false);
        assert_eq!(
            running.logins.switch("Yorumi", &stopped).await,
            Err(auth::SwitchError::Connect(ConnectError::PlayerUnready))
        );
        running.world.game.borrow_mut().loading = false;
        after(2).await;
        assert!(!running.world.game.borrow().connected);
        assert!(!matches!(
            running.statuses.borrow().last(),
            Some(ConnectionStatus::Online { .. })
        ));
    }

    #[tokio::test(flavor = "local", start_paused = true)]
    async fn a_drop_after_a_redirected_script_switch_times_out_still_reconnects() {
        let running = start(Settings {
            delay_seconds: 0,
            ..enabled()
        });
        running.world.connect();
        after(1).await;
        running.world.game.borrow_mut().loading = true;
        running.world.game.borrow_mut().redirect = Some("Twilly".into());
        let (_stop, stopped) = watch::channel(false);
        assert_eq!(
            running.logins.switch("Yorumi", &stopped).await,
            Err(auth::SwitchError::Connect(ConnectError::PlayerUnready))
        );
        after(2).await;
        assert!(!running.world.game.borrow().connected);
        running.world.game.borrow_mut().loading = false;
        running.world.connect();
        after(2).await;
        running.world.lose_connection();
        after(2).await;
        assert!(running.world.game.borrow().connected);
    }

    #[tokio::test(flavor = "local", start_paused = true)]
    async fn disconnect_during_script_switch_restarts_auto_relogin() {
        let running = online_without_delay().await;
        running.world.game.borrow_mut().loading = true;
        let logins = running.logins.clone();
        let switching = tokio::task::spawn_local(async move {
            let (_stop, stopped) = watch::channel(false);
            logins.switch("Yorumi", &stopped).await
        });
        after(2).await;
        running.world.lose_connection();
        running.world.game.borrow_mut().loading = false;
        assert_eq!(
            switching.await.unwrap(),
            Err(auth::SwitchError::Connect(ConnectError::PlayerUnready))
        );
        after(2).await;
        assert!(running.world.game.borrow().connected);
        assert_eq!(running.world.game.borrow().connects, ["Yorumi", "Yorumi"]);
        assert!(is_online(&running));
    }

    #[tokio::test(flavor = "local", start_paused = true)]
    async fn a_drop_during_a_switch_still_reconnects_when_the_next_script_connect_is_refused() {
        let running = start(Settings {
            delay_seconds: 0,
            ..enabled()
        });
        running.world.connect();
        after(1).await;
        running.world.game.borrow_mut().loading = true;
        let logins = running.logins.clone();
        let _switching = tokio::task::spawn_local(async move {
            let (_stop, stopped) = watch::channel(false);
            logins.switch("Yorumi", &stopped).await
        });
        after(2).await;
        running.world.lose_connection();
        running.world.game.borrow_mut().loading = false;
        running.world.refuse("Yorumi", ("full", "Full"));
        assert!(matches!(
            running.connect_from_script("Yorumi").await.unwrap(),
            Err(ConnectError::Refused { .. })
        ));
        after(60).await;
        assert!(is_online(&running), "{:?}", last(&running));
    }

    #[tokio::test(flavor = "local", start_paused = true)]
    async fn script_request_cannot_overwrite_pending_explicit_sign_in() {
        let running = start(Settings {
            delay_seconds: 0,
            backoff_seconds: 10,
            retries: 2,
            ..enabled()
        });
        running.world.connect();
        after(1).await;
        running.world.refuse("Yorumi", ("full", "Full"));
        running.switch("Yorumi");
        after(1).await;
        running.switch("Twilly");
        let (reply, result) = tokio::sync::oneshot::channel();
        running
            .logins
            .request(auth::Request::Script(auth::ScriptRequest::Logout(reply)));
        after(2).await;
        assert!(result.await.is_err());
        assert_eq!(online_server(&running).as_deref(), Some("Twilly"));
    }

    #[tokio::test(flavor = "local", start_paused = true)]
    async fn disabling_relogin_after_rejected_pinned_connection_adopts_live_server() {
        let running = start(Settings {
            delay_seconds: 30,
            server: Some("Yorumi".into()),
            ..enabled()
        });
        running.world.connect();
        after(1).await;
        running.world.lose_connection();
        after(1).await;
        running.world.game.borrow_mut().server = Some("Twilly".into());
        running.world.connect();
        after(1).await;
        assert!(matches!(
            last(&running),
            Some(ConnectionStatus::Reconnecting(Recovery::Waiting(_)))
        ));
        running.settings.send(Settings::default()).unwrap();
        after(1).await;
        assert_eq!(online_server(&running).as_deref(), Some("Twilly"));
    }

    #[tokio::test(flavor = "local", start_paused = true)]
    async fn queued_disconnect_and_script_logout_does_not_restart_relogin() {
        let running = online_without_delay().await;
        running.world.lose_connection();
        let (reply, result) = tokio::sync::oneshot::channel();
        running
            .logins
            .request(auth::Request::Script(auth::ScriptRequest::Logout(reply)));
        assert_eq!(result.await.unwrap(), Ok(()));
        after(5).await;
        assert!(running.world.game.borrow().logins.is_empty());
        assert!(!running.world.game.borrow().connected);
    }

    #[tokio::test(flavor = "local", start_paused = true)]
    async fn unstarted_script_switch_preserves_queued_manual_connection() {
        let running = start(Settings::default());
        running.world.game.borrow_mut().server = Some("Twilly".into());
        running.world.connect();
        let (_stop, stopped) = watch::channel(false);
        assert_eq!(
            running.logins.switch("Yorumi", &stopped).await,
            Err(auth::SwitchError::NoLogin)
        );
        after(1).await;
        assert!(running.world.game.borrow().connected);
        assert_eq!(running.world.game.borrow().logouts, 0);
        assert_eq!(online_server(&running).as_deref(), Some("Twilly"));
    }

    #[tokio::test(flavor = "local", start_paused = true)]
    async fn editing_settings_during_redirected_unpinned_reconnect_does_not_adopt_wrong_server() {
        let running = online_without_delay().await;
        running.world.game.borrow_mut().loading = true;
        running.world.game.borrow_mut().redirect = Some("Yorumi".into());
        running.world.lose_connection();
        after(2).await;
        running.settings.send_modify(|settings| {
            settings.delay_seconds = 30;
        });
        after(1).await;
        running.settings.send_modify(|settings| {
            settings.retries += 1;
        });
        running.world.game.borrow_mut().loading = false;
        after(1).await;
        assert!(!running.world.game.borrow().connected);
        assert_eq!(running.logins.last().unwrap().server, "Twilly");
        after(31).await;
        assert_eq!(running.logins.last().unwrap().server, "Twilly");
        assert_eq!(online_server(&running).as_deref(), Some("Twilly"));
    }

    #[tokio::test(flavor = "local", start_paused = true)]
    async fn refused_script_connect_superseding_redirected_reconnect_does_not_adopt_wrong_server() {
        let running = online_without_delay().await;
        running.world.game.borrow_mut().loading = true;
        running.world.game.borrow_mut().redirect = Some("Yorumi".into());
        running.world.lose_connection();
        after(2).await;
        running.world.refuse("Artix", ("full", "Full"));
        let reply = running
            .logins
            .script(|reply| auth::ScriptRequest::Connect {
                server: "Artix".into(),
                reply,
            })
            .await;
        assert!(matches!(
            reply,
            Some(Err(ConnectError::Refused {
                refusal: Refusal::Full,
                ..
            }))
        ));
        running.world.game.borrow_mut().loading = false;
        after(2).await;
        assert_eq!(running.logins.last().unwrap().server, "Twilly");
        assert_eq!(online_server(&running).as_deref(), Some("Twilly"));
    }

    #[tokio::test(flavor = "local", start_paused = true)]
    async fn deferred_redirect_landing_after_reconfigure_is_rejected() {
        let running = online_without_delay().await;
        running.world.game.borrow_mut().deferred_connect = true;
        running.world.game.borrow_mut().redirect = Some("Yorumi".into());
        running.world.lose_connection();
        after(1).await;
        running.settings.send_modify(|settings| {
            settings.delay_seconds = 30;
        });
        after(1).await;
        running.world.connect();
        after(1).await;
        assert!(!running.world.game.borrow().connected);
        assert_eq!(running.logins.last().unwrap().server, "Twilly");
        after(31).await;
        assert_eq!(online_server(&running).as_deref(), Some("Twilly"));
    }

    #[tokio::test(flavor = "local", start_paused = true)]
    async fn disabling_relogin_during_redirected_reconnect_does_not_adopt_wrong_server() {
        let running = online_without_delay().await;
        running.world.game.borrow_mut().loading = true;
        running.world.game.borrow_mut().redirect = Some("Yorumi".into());
        running.world.lose_connection();
        after(2).await;
        running.settings.send(Settings::default()).unwrap();
        running.world.game.borrow_mut().loading = false;
        after(2).await;
        assert!(!running.world.game.borrow().connected);
        assert_eq!(running.logins.last().unwrap().server, "Twilly");
    }

    #[tokio::test(flavor = "local", start_paused = true)]
    async fn script_logout_superseding_redirected_reconnect_reports_logged_out() {
        let running = online_without_delay().await;
        running.world.game.borrow_mut().loading = true;
        running.world.game.borrow_mut().redirect = Some("Yorumi".into());
        running.world.lose_connection();
        after(2).await;
        let reply = running.logins.script(auth::ScriptRequest::Logout).await;
        assert_eq!(reply, Some(Ok(())));
        after(2).await;
        assert!(!running.world.game.borrow().connected);
        assert_eq!(
            running.statuses.borrow().last(),
            Some(&ConnectionStatus::LoggedOut)
        );
    }

    #[tokio::test(flavor = "local", start_paused = true)]
    async fn queued_redirect_and_script_login_in_same_turn_does_not_adopt_wrong_server() {
        let running = online_without_delay().await;
        running.world.game.borrow_mut().deferred_connect = true;
        running.world.game.borrow_mut().redirect = Some("Yorumi".into());
        running.world.lose_connection();
        after(1).await;
        running.world.connect();
        let (reply, result) = tokio::sync::oneshot::channel();
        running
            .logins
            .request(auth::Request::Script(auth::ScriptRequest::Login(reply)));
        let _ = result.await;
        after(2).await;
        assert_eq!(running.logins.last().unwrap().server, "Twilly");
        assert_eq!(online_server(&running).as_deref(), Some("Twilly"));
    }

    #[tokio::test(flavor = "local", start_paused = true)]
    async fn deferred_script_connect_timeout_rejects_late_wrong_server_connection() {
        let running = start(Settings::default());
        running.world.connect();
        after(1).await;
        running.world.game.borrow_mut().deferred_connect = true;
        running.world.game.borrow_mut().redirect = Some("Twilly".into());
        let (_stop, stopped) = watch::channel(false);
        assert_eq!(
            running.logins.switch("Yorumi", &stopped).await,
            Err(auth::SwitchError::Connect(ConnectError::PlayerUnready))
        );
        running.world.connect();
        after(2).await;
        assert!(!running.world.game.borrow().connected);
        assert!(!matches!(
            running.statuses.borrow().last(),
            Some(ConnectionStatus::Online { .. })
        ));
    }

    #[tokio::test(flavor = "local", start_paused = true)]
    async fn disconnected_loading_script_connect_does_not_block_later_manual_login() {
        let running = start(Settings::default());
        running.world.connect();
        after(1).await;
        running.world.game.borrow_mut().loading = true;
        let logins = running.logins.clone();
        let switching = tokio::task::spawn_local(async move {
            let (_stop, stopped) = watch::channel(false);
            logins.switch("Yorumi", &stopped).await
        });
        after(2).await;
        running.world.lose_connection();
        running.world.game.borrow_mut().loading = false;
        assert_eq!(
            switching.await.unwrap(),
            Err(auth::SwitchError::Connect(ConnectError::PlayerUnready))
        );
        running.world.game.borrow_mut().server = Some("Twilly".into());
        running.world.connect();
        after(1).await;
        assert!(running.world.game.borrow().connected);
        assert_eq!(online_server(&running).as_deref(), Some("Twilly"));
    }
}
