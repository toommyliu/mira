use std::{cell::RefCell, rc::Rc, time::Duration};

use futures::FutureExt;
use tokio::sync::watch;

use super::auto_relogin::{self, ReloginPhase};
use crate::{
    bridge::{self, Event, Loader, Subscription},
    domain::{
        auth::{self, Credentials, Logins},
        player::{self, Identity},
    },
};

const RETRY: Duration = Duration::from_millis(500);

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum SignInStatus {
    LoggingIn {
        attempt: u32,
        of: u32,
    },
    Retrying {
        attempt: u32,
        of: u32,
    },
    ChooseServer,
    Online {
        server: Option<String>,
        player: Identity,
    },
    Offline,
    LoggedOut,
    Failed(String),
}

#[derive(Clone, Copy, Default)]
pub(crate) struct Connection {
    stage: ConnectionStage,
    pub(super) generation: u64,
}

#[derive(Clone, Copy, Default)]
enum ConnectionStage {
    #[default]
    Disconnected,
    Joining,
    Online,
}

impl Connection {
    pub(super) fn connected(self) -> bool {
        !matches!(self.stage, ConnectionStage::Disconnected)
    }

    pub(super) fn online(self) -> bool {
        matches!(self.stage, ConnectionStage::Online)
    }
}

pub(crate) struct Statuses {
    state: RefCell<SignInState>,
    connections: watch::Sender<Connection>,
    report: Box<dyn Fn(SignInStatus)>,
}

#[derive(Default)]
struct SignInState {
    connection: Option<SignInStatus>,
    attempt: SignInAttempt,
    reported: Option<SignInStatus>,
}

#[derive(Default)]
enum SignInAttempt {
    #[default]
    Idle,
    Running(Option<SignInStatus>),
    Joining(Option<SignInStatus>),
    Ended(SignInStatus),
}

impl SignInState {
    fn online(&self) -> bool {
        matches!(self.connection, Some(SignInStatus::Online { .. }))
    }

    fn current(&self) -> Option<&SignInStatus> {
        if self.online() {
            return self.connection.as_ref();
        }
        match &self.attempt {
            SignInAttempt::Idle => self.connection.as_ref(),
            SignInAttempt::Running(progress) | SignInAttempt::Joining(progress) => {
                progress.as_ref()
            }
            SignInAttempt::Ended(outcome) => Some(outcome),
        }
    }
}

impl Statuses {
    pub(crate) fn new(report: impl Fn(SignInStatus) + 'static) -> Self {
        Self {
            state: RefCell::default(),
            connections: watch::Sender::default(),
            report: Box::new(report),
        }
    }

    pub(crate) fn watch_connection(&self) -> watch::Receiver<Connection> {
        self.connections.subscribe()
    }

    fn begin(&self) {
        self.update(|state| {
            state.attempt = SignInAttempt::Running(None);
            state.reported = None;
        });
    }

    fn progress(&self, status: SignInStatus) {
        self.update(|state| state.attempt = SignInAttempt::Running(Some(status)));
    }

    fn end(&self, outcome: Option<SignInStatus>) {
        self.update(|state| {
            state.attempt = match (outcome, std::mem::take(&mut state.attempt)) {
                _ if state.online() => SignInAttempt::Idle,
                (Some(outcome), _) => SignInAttempt::Ended(outcome),
                (None, SignInAttempt::Running(progress)) => SignInAttempt::Joining(progress),
                (None, attempt) => attempt,
            }
        });
    }

    fn connection(&self, status: SignInStatus) {
        self.update(|state| {
            if matches!(status, SignInStatus::Online { .. })
                || matches!(state.attempt, SignInAttempt::Joining(_))
            {
                state.attempt = SignInAttempt::Idle;
            }
            state.connection = Some(status);
        });
    }

    fn update(&self, change: impl FnOnce(&mut SignInState)) {
        let changed = {
            let mut state = self.state.borrow_mut();
            change(&mut state);
            let current = state.current().cloned();
            match current {
                Some(current) if state.reported.as_ref() != Some(&current) => {
                    state.reported = Some(current.clone());
                    Some(current)
                }
                _ => None,
            }
        };
        if let Some(status) = changed {
            (self.report)(status);
        }
    }
}

pub(crate) fn run(
    loader: impl Loader,
    logins: Rc<Logins>,
    credentials: Credentials,
    server: Option<String>,
    settings: auto_relogin::Settings,
    statuses: Rc<Statuses>,
) -> impl Future<Output = ()> {
    statuses.begin();
    async move {
        let settings = auto_relogin::Settings {
            delay_seconds: 0,
            ..settings
        };
        let signed_in = auto_relogin::recover(
            &loader,
            &logins,
            &credentials,
            auto_relogin::Target::SignIn(server.as_deref()),
            &settings,
            |phase| match phase {
                ReloginPhase::Attempt { attempt, of } => {
                    statuses.progress(SignInStatus::LoggingIn { attempt, of })
                }
                ReloginPhase::Backoff { attempt, of, .. } => {
                    statuses.progress(SignInStatus::Retrying { attempt, of })
                }
                ReloginPhase::Off
                | ReloginPhase::Armed
                | ReloginPhase::Waiting(_)
                | ReloginPhase::Failed(_) => {}
            },
        )
        .await;
        statuses.end(match signed_in {
            Ok(()) if auth::in_game(&loader).unwrap_or(false) => None,
            Ok(()) => Some(SignInStatus::ChooseServer),
            Err(error) => Some(SignInStatus::Failed(error.to_string())),
        });
    }
}

pub(crate) fn wants(event: &Event) -> bool {
    matches!(event, Event::Connection { status } if matches!(status.as_str(), "OnConnection" | "OnConnectionLost"))
}

pub(crate) async fn watch(
    loader: impl Loader,
    logins: Rc<Logins>,
    connections: Subscription,
    statuses: Rc<Statuses>,
    report: impl Fn(auto_relogin::Report),
) {
    let mut event = connections.next().now_or_never();
    loop {
        let connected = match event {
            Some(Ok(Event::Connection { status })) => status == "OnConnection",
            _ => bridge::auth::is_logged_in(&loader).unwrap_or(false),
        };
        statuses.connections.send_modify(|connection| {
            connection.stage = if connected {
                connection.generation += 1;
                ConnectionStage::Joining
            } else {
                ConnectionStage::Disconnected
            };
        });
        if connected {
            let server = logins.connected(&loader);
            if logins.last().is_some() {
                report(auto_relogin::Report::LoginCaptured);
            }
            if let Ok(servers) = auth::servers(&loader)
                && !servers.is_empty()
            {
                report(auto_relogin::Report::Servers(
                    servers.into_iter().map(|server| server.name).collect(),
                ));
            }
            tokio::select! {
                biased;
                next = connections.next() => {
                    event = Some(next);
                    continue;
                }
                player = online(&loader) => {
                    if let Some(player) = player {
                        statuses.connection(SignInStatus::Online { server, player });
                        statuses.connections.send_modify(|connection| connection.stage = ConnectionStage::Online);
                    }
                }
            }
        } else {
            statuses.connection(offline(&logins));
        }
        event = Some(connections.next().await);
    }
}

fn offline(logins: &Logins) -> SignInStatus {
    if logins.take_logout() {
        SignInStatus::LoggedOut
    } else {
        SignInStatus::Offline
    }
}

async fn online(loader: &impl Loader) -> Option<Identity> {
    while bridge::auth::is_logged_in(loader).unwrap_or(false) {
        if auth::player_ready(loader).await.is_ok() {
            match player::identity(loader) {
                Ok(Some(player)) => return Some(player),
                Ok(None) => {}
                Err(error) => tracing::debug!(%error, "couldn't read the player's name"),
            }
        }
        tokio::time::sleep(RETRY).await;
    }
    None
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use tokio::task::LocalSet;

    use super::*;
    use crate::{
        automation::auto_relogin::tests::World,
        bridge::{BridgeError, Value},
        domain::testing::FakeLoader,
    };

    struct Running {
        world: World,
        reports: Rc<RefCell<Vec<SignInStatus>>>,
        loader: Rc<FakeLoader>,
        logins: Rc<Logins>,
        statuses: Rc<Statuses>,
    }

    impl Running {
        fn sign_in(&self, server: Option<&str>) {
            tokio::task::spawn_local(run(
                self.loader.clone(),
                self.logins.clone(),
                Credentials {
                    username: "player1".into(),
                    password: "hunter2".into(),
                },
                server.map(str::to_owned),
                auto_relogin::Settings::default(),
                self.statuses.clone(),
            ));
        }
    }

    fn start(server: Option<&str>) -> Running {
        let running = watching(false, None);
        running.sign_in(server);
        running
    }

    fn watching(connected: bool, dialog: Option<&str>) -> Running {
        let (world, loader) = World::new();
        world.game.borrow_mut().connected = connected;
        world.game.borrow_mut().dialog = dialog.map(str::to_owned);
        let loader = Rc::new(loader);
        let logins = Rc::new(Logins::default());
        let reports = Rc::new(RefCell::new(Vec::new()));
        let seen = reports.clone();
        let statuses = Rc::new(Statuses::new(move |status| seen.borrow_mut().push(status)));
        tokio::task::spawn_local(watch(
            loader.clone(),
            logins.clone(),
            world.events.subscribe(wants),
            statuses.clone(),
            |_| {},
        ));
        Running {
            world,
            reports,
            loader,
            logins,
            statuses,
        }
    }

    async fn settle() {
        tokio::time::sleep(Duration::from_secs(1)).await;
    }

    fn online_on(server: &str) -> SignInStatus {
        SignInStatus::Online {
            server: Some(server.into()),
            player: Identity {
                name: "player1".into(),
                guild: None,
                level: None,
                class: None,
            },
        }
    }

    #[tokio::test(start_paused = true)]
    async fn an_account_with_a_server_logs_in_joins_it_and_tells_its_own_logouts_from_drops() {
        LocalSet::new()
            .run_until(async {
                let running = start(Some("Twilly"));
                settle().await;
                assert_eq!(running.world.game.borrow().connects, ["Twilly"]);
                running.world.lose_connection();
                settle().await;
                running.world.connect();
                settle().await;
                running.logins.log_out(&running.loader).await.unwrap();
                running.logins.log_out(&running.loader).await.unwrap();
                settle().await;
                running.world.connect();
                settle().await;
                running.world.lose_connection();
                running.logins.log_out(&running.loader).await.unwrap();
                settle().await;
                running.world.connect();
                running.logins.log_out(&running.loader).await.unwrap();
                settle().await;
                assert_eq!(
                    *running.reports.borrow(),
                    [
                        SignInStatus::LoggingIn { attempt: 1, of: 4 },
                        online_on("Twilly"),
                        SignInStatus::Offline,
                        online_on("Twilly"),
                        SignInStatus::LoggedOut,
                        online_on("Twilly"),
                        SignInStatus::Offline,
                        SignInStatus::LoggedOut,
                    ]
                );
            })
            .await;
    }

    #[tokio::test(start_paused = true)]
    async fn a_failed_attempt_is_retried_before_the_account_goes_online() {
        LocalSet::new()
            .run_until(async {
                let running = start(Some("Twilly"));
                running.world.game.borrow_mut().failing_logins = 1;
                tokio::time::sleep(Duration::from_secs(60)).await;
                let reports = running.reports.borrow();
                assert_eq!(reports[0], SignInStatus::LoggingIn { attempt: 1, of: 4 });
                assert_eq!(reports[1], SignInStatus::Retrying { attempt: 1, of: 4 });
                assert_eq!(reports[2], SignInStatus::LoggingIn { attempt: 2, of: 4 });
                assert_eq!(reports.last(), Some(&online_on("Twilly")));
            })
            .await;
    }

    #[tokio::test(start_paused = true)]
    async fn without_a_server_a_failed_login_is_retried_before_server_selection() {
        LocalSet::new()
            .run_until(async {
                let running = start(None);
                running.world.game.borrow_mut().failing_logins = 1;
                tokio::time::sleep(Duration::from_secs(60)).await;
                let reports = running.reports.borrow();
                assert_eq!(reports[1], SignInStatus::Retrying { attempt: 1, of: 4 });
                assert_eq!(reports.last(), Some(&SignInStatus::ChooseServer));
            })
            .await;
    }

    #[tokio::test(start_paused = true)]
    async fn a_world_that_loads_slowly_after_choosing_a_server_still_comes_online() {
        LocalSet::new()
            .run_until(async {
                let running = start(None);
                settle().await;
                running.world.game.borrow_mut().dialog = Some("Loading".into());
                running.world.connect();
                tokio::time::sleep(Duration::from_secs(30)).await;
                assert_eq!(
                    running.reports.borrow().last(),
                    Some(&SignInStatus::ChooseServer)
                );
                running.world.game.borrow_mut().dialog = None;
                settle().await;
                assert_eq!(running.reports.borrow().last(), Some(&online_on("Twilly")));
            })
            .await;
    }

    #[tokio::test(start_paused = true)]
    async fn without_a_server_the_account_waits_for_the_player_to_choose_one() {
        LocalSet::new()
            .run_until(async {
                let running = start(None);
                settle().await;
                assert_eq!(
                    running.reports.borrow().last(),
                    Some(&SignInStatus::ChooseServer)
                );
                assert!(running.world.game.borrow().connects.is_empty());
                running.world.connect();
                settle().await;
                assert_eq!(running.reports.borrow().last(), Some(&online_on("Twilly")));
            })
            .await;
    }

    #[tokio::test(start_paused = true)]
    async fn a_player_who_logs_in_by_hand_is_followed_without_logging_in_again() {
        LocalSet::new()
            .run_until(async {
                let running = watching(false, None);
                settle().await;
                running.world.connect();
                settle().await;
                running.world.lose_connection();
                settle().await;
                assert!(running.world.game.borrow().logins.is_empty());
                assert_eq!(
                    *running.reports.borrow(),
                    [
                        SignInStatus::Offline,
                        online_on("Twilly"),
                        SignInStatus::Offline
                    ]
                );
            })
            .await;
    }

    #[tokio::test(start_paused = true)]
    async fn a_player_who_logs_in_by_hand_after_a_failed_login_is_followed() {
        LocalSet::new()
            .run_until(async {
                let running = start(Some("Twilly"));
                running.world.game.borrow_mut().failing_logins = u32::MAX;
                tokio::time::sleep(Duration::from_secs(600)).await;
                let failed = running.reports.borrow().len();
                assert!(matches!(
                    running.reports.borrow().last(),
                    Some(SignInStatus::Failed(_))
                ));
                running.world.connect();
                settle().await;
                running.world.lose_connection();
                settle().await;
                assert_eq!(
                    running.reports.borrow()[failed..],
                    [online_on("Twilly"), SignInStatus::Offline]
                );
            })
            .await;
    }

    #[test]
    fn a_sign_in_that_succeeds_just_before_the_connection_drops_shows_offline() {
        let reports = Rc::new(RefCell::new(Vec::new()));
        let seen = reports.clone();
        let statuses = Statuses::new(move |status| seen.borrow_mut().push(status));
        statuses.connection(SignInStatus::Offline);
        statuses.begin();
        statuses.progress(SignInStatus::LoggingIn { attempt: 1, of: 4 });
        statuses.end(None);
        statuses.connection(SignInStatus::Offline);
        assert_eq!(
            *reports.borrow(),
            [
                SignInStatus::Offline,
                SignInStatus::LoggingIn { attempt: 1, of: 4 },
                SignInStatus::Offline,
            ]
        );
    }

    #[tokio::test(start_paused = true)]
    async fn disconnect_interrupts_the_wait_for_the_world() {
        LocalSet::new()
            .run_until(async {
                let running = watching(true, Some("Loading"));
                settle().await;
                assert!(running.reports.borrow().is_empty());
                running.world.lose_connection();
                settle().await;
                assert_eq!(*running.reports.borrow(), [SignInStatus::Offline]);
                let calls = running.loader.total_calls();
                settle().await;
                assert_eq!(running.loader.total_calls(), calls);
            })
            .await;
    }

    #[tokio::test(start_paused = true)]
    async fn a_player_watched_mid_room_load_comes_online_once_it_loads() {
        LocalSet::new()
            .run_until(async {
                let running = watching(true, Some("Loading"));
                settle().await;
                running.world.game.borrow_mut().dialog = None;
                settle().await;
                assert_eq!(*running.reports.borrow(), [online_on("Twilly")]);
            })
            .await;
    }

    #[tokio::test(start_paused = true)]
    async fn a_player_whose_name_cannot_be_read_yet_comes_online_once_it_can() {
        LocalSet::new()
            .run_until(async {
                let running = watching(true, None);
                running.world.game.borrow_mut().nameless = true;
                tokio::time::sleep(Duration::from_secs(30)).await;
                assert!(running.reports.borrow().is_empty());
                running.world.game.borrow_mut().nameless = false;
                settle().await;
                assert_eq!(*running.reports.borrow(), [online_on("Twilly")]);
            })
            .await;
    }

    #[tokio::test(start_paused = true)]
    async fn a_drop_while_a_switch_waits_for_its_login_slot_is_still_reported_as_a_drop() {
        static GATE: auth::LoginGate = auth::LoginGate::new();
        LocalSet::new()
            .run_until(async {
                let (world, loader) = World::new();
                world.game.borrow_mut().connected = true;
                let loader = Rc::new(loader);
                let logins = Rc::new(Logins::gated(&GATE));
                let reports = Rc::new(RefCell::new(Vec::new()));
                let seen = reports.clone();
                let statuses = Rc::new(Statuses::new(move |status| seen.borrow_mut().push(status)));
                tokio::task::spawn_local(watch(
                    loader.clone(),
                    logins.clone(),
                    world.events.subscribe(wants),
                    statuses,
                    |_| {},
                ));
                settle().await;
                logins.connected(&*loader);

                let other_tab = Logins::gated(&GATE);
                for _ in 0..3 {
                    other_tab.reserve_slot();
                }
                let switching = tokio::task::spawn_local({
                    let (loader, logins) = (loader.clone(), logins.clone());
                    async move {
                        let (_stop, mut stopped) = tokio::sync::watch::channel(false);
                        logins.switch(&*loader, "Yorumi", &mut stopped).await
                    }
                });
                settle().await;
                world.lose_connection();
                tokio::time::sleep(Duration::from_secs(20)).await;
                assert_eq!(switching.await.unwrap(), Ok(true));

                world.lose_connection();
                settle().await;
                assert_eq!(
                    *reports.borrow(),
                    [
                        online_on("Twilly"),
                        SignInStatus::Offline,
                        online_on("Yorumi"),
                        SignInStatus::Offline,
                    ]
                );
            })
            .await;
    }

    #[tokio::test(start_paused = true)]
    async fn a_ready_check_that_keeps_failing_is_retried_at_a_pace() {
        let mut asked = 0;
        let loader = FakeLoader::new(move |callback, _| match callback {
            "auth.isLoggedIn" => {
                asked += 1;
                Ok(Value::Bool(asked < 1000))
            }
            callback => Err(BridgeError::Threw {
                callback,
                message: "the game isn't ready".into(),
            }),
        });
        let waited = tokio::time::timeout(Duration::from_secs(30), online(&loader)).await;
        assert!(waited.is_err(), "{waited:?}");
    }
}
