use std::{
    cell::{Cell, RefCell},
    future::Future,
    pin::Pin,
    rc::Rc,
    time::Duration,
};

use futures::FutureExt;
use tokio::sync::watch;

use super::auto_relogin::{self, ReloginPhase, Report};
use crate::{
    bridge::{self, Event, Loader, Subscription},
    domain::{
        auth::{self, ConnectProgress, LoginOutcome, Logins, Request},
        player::{self, Identity},
    },
};

type DialogWatch<'a> = Pin<Box<dyn Future<Output = Result<(), watch::error::RecvError>> + 'a>>;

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

pub(crate) struct ConnectionController {
    logins: Rc<Logins>,
    connections: Subscription,
    mounted: watch::Receiver<bool>,
    settings: watch::Receiver<auto_relogin::Settings>,
    status: Box<dyn Fn(SignInStatus)>,
    report: Box<dyn Fn(Report)>,
    phase: RefCell<Option<ReloginPhase>>,
}

enum Action {
    Observe,
    Attempt(Attempt),
}

enum Attempt {
    SignIn(auth::Credentials, Option<String>),
    Script(auth::ScriptRequest),
    Reconnect(auth::LastLogin),
}

enum AttemptOutcome {
    Login(LoginOutcome),
    Script(auth::ScriptOutcome),
}

enum Link {
    Down,
    Joining(Option<String>),
    Online,
}

impl ConnectionController {
    pub(crate) fn new(
        logins: Rc<Logins>,
        connections: Subscription,
        mounted: watch::Receiver<bool>,
        settings: watch::Receiver<auto_relogin::Settings>,
        status: impl Fn(SignInStatus) + 'static,
        report: impl Fn(Report) + 'static,
    ) -> Self {
        Self {
            logins,
            connections,
            mounted,
            settings,
            status: Box::new(changes(status)),
            report: Box::new(report),
            phase: RefCell::default(),
        }
    }

    fn phase(&self, phase: ReloginPhase) {
        if self.phase.borrow().as_ref() != Some(&phase) {
            self.phase.replace(Some(phase.clone()));
            (self.report)(Report::Phase(phase));
        }
    }

    fn idle(&self, enabled: bool) {
        self.phase(if enabled {
            ReloginPhase::Armed
        } else {
            ReloginPhase::Off
        });
    }

    fn requested(&self, loader: &impl Loader, request: Request) -> Option<Action> {
        match request {
            Request::SignIn {
                credentials,
                server,
            } => Some(Action::Attempt(Attempt::SignIn(credentials, server))),
            Request::Script(request) => Some(Action::Attempt(Attempt::Script(request))),
            Request::Relog => {
                let Some(last) = self.logins.last() else {
                    tracing::warn!("couldn't relog without a captured login");
                    return None;
                };
                if let Err(error) = self.logins.log_out_now(loader) {
                    tracing::warn!(%error, "couldn't log out to relog");
                }
                Some(Action::Attempt(Attempt::SignIn(
                    last.credentials,
                    Some(last.server),
                )))
            }
        }
    }

    fn reconnect(&self) -> Action {
        let settings = self.settings.borrow();
        if settings.enabled
            && let Some(mut last) = self.logins.last()
        {
            if let Some(server) = &settings.server {
                last.server.clone_from(server);
            }
            return Action::Attempt(Attempt::Reconnect(last));
        }
        self.idle(settings.enabled);
        Action::Observe
    }

    pub(crate) async fn run(self, loader: impl Loader) {
        let mut settings = self.settings.clone();
        let mut link = Link::Down;
        let mut dialog: Option<DialogWatch<'_>> = None;
        let mut aborted_target: Option<String> = None;
        let mut resume_reconnect = false;
        let mut action = self
            .logins
            .next()
            .now_or_never()
            .and_then(|request| self.requested(&loader, request))
            .unwrap_or(Action::Observe);
        let initial = self.connections.next().now_or_never();
        self.connection(
            &loader,
            &mut link,
            initial,
            action.desired_server(),
            matches!(action, Action::Observe),
        );
        if matches!(action, Action::Observe) {
            self.idle(settings.borrow_and_update().enabled);
        }

        'outer: loop {
            match action {
                Action::Attempt(attempt) => {
                    let mut current = settings.borrow_and_update().clone();
                    let automatic = matches!(attempt, Attempt::Reconnect(_));
                    let signing_in = matches!(attempt, Attempt::SignIn(..));
                    if !matches!(attempt, Attempt::Script(_)) {
                        resume_reconnect = false;
                    }
                    if signing_in {
                        current.delay_seconds = 0;
                        (self.status)(SignInStatus::LoggingIn {
                            attempt: 1,
                            of: current.retries + 1,
                        });
                    }
                    if !automatic {
                        self.idle(current.enabled);
                    }
                    let desired_server = attempt.desired_server().map(str::to_owned);
                    let progress = Cell::new(ConnectProgress::Idle);
                    let mut lost = false;
                    let result = {
                        let work = self.attempt(
                            &loader,
                            attempt,
                            desired_server.as_deref(),
                            &current,
                            &progress,
                        );
                        tokio::pin!(work);
                        loop {
                            tokio::select! {
                                biased;
                                request = self.logins.next() => {
                                    if signing_in && matches!(request, Request::Script(_)) {
                                        continue;
                                    }
                                    let is_script = matches!(request, Request::Script(_));
                                    let is_script_logout = matches!(
                                        request,
                                        Request::Script(auth::ScriptRequest::Logout(_))
                                    );
                                    if progress.get().active() && desired_server.is_some() {
                                        self.drain_connections(
                                            &loader,
                                            &mut link,
                                            &mut dialog,
                                            &mut lost,
                                            desired_server.as_deref(),
                                            !signing_in,
                                            &progress,
                                        );
                                    }
                                    if let Some(next) = self.requested(&loader, request) {
                                        if progress.get().active()
                                            && desired_server.is_some()
                                            && !is_script_logout
                                        {
                                            aborted_target = self.cleanup_aborted_target(
                                                &loader,
                                                &link,
                                                desired_server.clone(),
                                                progress.get().pending(),
                                            );
                                        }
                                        if automatic && is_script {
                                            resume_reconnect = true;
                                        }
                                        action = next;
                                        continue 'outer;
                                    }
                                }
                                changed = settings.changed(), if automatic => {
                                    if changed.is_err() {
                                        return;
                                    }
                                    dialog = None;
                                    if progress.get().active() && desired_server.is_some() {
                                        self.drain_connections(
                                            &loader,
                                            &mut link,
                                            &mut dialog,
                                            &mut lost,
                                            desired_server.as_deref(),
                                            true,
                                            &progress,
                                        );
                                    }
                                    let active_target = progress
                                        .get()
                                        .active()
                                        .then_some(desired_server.as_deref())
                                        .flatten();
                                    action = self.reconfigure(
                                        &loader,
                                        &mut link,
                                        active_target,
                                        progress.get().pending(),
                                        &mut aborted_target,
                                    );
                                    continue 'outer;
                                }
                                event = self.connections.next() => {
                                    if matches!(
                                        &event,
                                        Ok(Event::Connection { status }) if status == "OnConnection"
                                    ) && progress.get().pending()
                                    {
                                        progress.set(ConnectProgress::Landed);
                                    }
                                    if progress.get().active() {
                                        aborted_target = None;
                                    }
                                    let waiting_reconnect = automatic && !progress.get().active();
                                    if waiting_reconnect
                                        && matches!(
                                            &event,
                                            Ok(Event::Connection { status })
                                                if status == "OnConnection"
                                        )
                                        && bridge::auth::is_logged_in(&loader).unwrap_or(false)
                                    {
                                        if self.reject_aborted_connection(
                                            &loader,
                                            &mut aborted_target,
                                        ) {
                                            continue;
                                        }
                                        if auth::matches_server(
                                            current.server.as_deref(),
                                            auth::current_server(&loader).ok().flatten().as_deref(),
                                        ) {
                                            self.connection(&loader, &mut link, Some(event), None, true);
                                            self.idle(current.enabled);
                                            action = Action::Observe;
                                            continue 'outer;
                                        }
                                    }
                                    lost |= self.connection(
                                        &loader,
                                        &mut link,
                                        Some(event),
                                        desired_server.as_deref(),
                                        !signing_in,
                                    );
                                    if matches!(link, Link::Down) {
                                        dialog = None;
                                    }
                                }
                                result = &mut work => break result,
                            }
                        }
                    };
                    self.drain_connections(
                        &loader,
                        &mut link,
                        &mut dialog,
                        &mut lost,
                        desired_server.as_deref(),
                        !signing_in,
                        &progress,
                    );
                    if !automatic {
                        current.enabled = settings.borrow_and_update().enabled;
                        self.idle(current.enabled);
                    }
                    match result {
                        Err(error) => {
                            link = Link::Down;
                            dialog = None;
                            if progress.get().active() {
                                aborted_target = self.cleanup_aborted_target(
                                    &loader,
                                    &link,
                                    desired_server.clone(),
                                    progress.get().pending(),
                                );
                            }
                            if automatic {
                                self.phase(ReloginPhase::Failed(error.to_string()));
                            } else {
                                (self.status)(SignInStatus::Failed(error.to_string()));
                            }
                            action = Action::Observe;
                        }
                        Ok(AttemptOutcome::Login(LoginOutcome::ServerSelection)) => {
                            dialog = None;
                            aborted_target = None;
                            (self.status)(SignInStatus::ChooseServer);
                            action = Action::Observe;
                        }
                        Ok(AttemptOutcome::Login(LoginOutcome::InGame)) => {
                            aborted_target = None;
                            if !matches!(link, Link::Joining(_)) {
                                self.connection(
                                    &loader,
                                    &mut link,
                                    None,
                                    desired_server.as_deref(),
                                    true,
                                );
                            }
                            if matches!(link, Link::Down) {
                                dialog = None;
                                action = self.reconnect();
                            } else {
                                action = Action::Observe;
                            }
                        }
                        Ok(AttemptOutcome::Script(outcome)) => {
                            if outcome.logged_out {
                                aborted_target = None;
                            }
                            if matches!(link, Link::Down) {
                                dialog = None;
                                if bridge::auth::is_logged_in(&loader).unwrap_or(false) {
                                    if !self.reject_aborted_connection(&loader, &mut aborted_target)
                                    {
                                        if progress.get().active()
                                            && !auth::matches_server(
                                                desired_server.as_deref(),
                                                auth::current_server(&loader)
                                                    .ok()
                                                    .flatten()
                                                    .as_deref(),
                                            )
                                        {
                                            if let Err(error) = self.logins.log_out_now(&loader) {
                                                tracing::warn!(
                                                    %error,
                                                    "couldn't log out of a redirected server"
                                                );
                                            }
                                            self.discard_connections();
                                        } else {
                                            self.connection(&loader, &mut link, None, None, true);
                                        }
                                        if progress.get().active() {
                                            aborted_target = None;
                                        }
                                    }
                                } else if progress.get().pending()
                                    && !outcome.logged_out
                                    && desired_server.is_some()
                                {
                                    aborted_target = desired_server.clone();
                                }
                            } else if progress.get().active() {
                                aborted_target = None;
                            }
                            let should_reconnect = (lost || resume_reconnect)
                                && !outcome.logged_out
                                && matches!(link, Link::Down);
                            resume_reconnect = false;
                            action = if should_reconnect {
                                self.reconnect()
                            } else {
                                Action::Observe
                            };
                        }
                    }
                }
                Action::Observe => {
                    resume_reconnect = false;
                    let mut current = settings.borrow().clone();
                    loop {
                        let watching = current.enabled && !matches!(link, Link::Down);
                        if !watching {
                            dialog = None;
                        }
                        tokio::select! {
                            biased;
                            request = self.logins.next() => {
                                if let Some(next) = self.requested(&loader, request) {
                                    action = next;
                                    continue 'outer;
                                }
                            }
                            event = self.connections.next() => {
                                if matches!(
                                    &event,
                                    Ok(Event::Connection { status }) if status == "OnConnection"
                                ) && self.reject_aborted_connection(&loader, &mut aborted_target)
                                {
                                    continue;
                                }
                                if self.connection(&loader, &mut link, Some(event), None, true) {
                                    dialog = None;
                                    action = self.reconnect();
                                    continue 'outer;
                                }
                            }
                            changed = settings.changed() => {
                                if changed.is_err() {
                                    return;
                                }
                                let next = settings.borrow_and_update().clone();
                                if !watching || !next.enabled {
                                    dialog = None;
                                    action = self.reconfigure(
                                        &loader,
                                        &mut link,
                                        None,
                                        false,
                                        &mut aborted_target,
                                    );
                                    continue 'outer;
                                }
                                if matches!(link, Link::Online) {
                                    self.idle(true);
                                }
                                current = next;
                            }
                            result = async {
                                dialog
                                    .get_or_insert_with(|| {
                                        Box::pin(auto_relogin::wait_for_stuck_dialog(
                                            &loader,
                                            self.mounted.clone(),
                                        ))
                                    })
                                    .await
                            }, if watching => {
                                if result.is_err() {
                                    return;
                                }
                                dialog = None;
                                link = Link::Down;
                                (self.status)(SignInStatus::Offline);
                                action = self.reconnect();
                                continue 'outer;
                            }
                            player = online(&loader), if matches!(link, Link::Joining(_)) => {
                                let Some(player) = player else {
                                    dialog = None;
                                    link = Link::Down;
                                    (self.status)(SignInStatus::Offline);
                                    action = self.reconnect();
                                    continue 'outer;
                                };
                                if let Link::Joining(server) = &mut link {
                                    (self.status)(SignInStatus::Online {
                                        server: server.take(),
                                        player,
                                    });
                                    link = Link::Online;
                                    if current.enabled {
                                        self.phase(ReloginPhase::Armed);
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn drain_connections(
        &self,
        loader: &impl Loader,
        link: &mut Link,
        dialog: &mut Option<DialogWatch<'_>>,
        lost: &mut bool,
        desired_server: Option<&str>,
        report_loss: bool,
        progress: &Cell<ConnectProgress>,
    ) {
        while let Some(event) = self.connections.next().now_or_never() {
            if matches!(
                &event,
                Ok(Event::Connection { status }) if status == "OnConnection"
            ) && progress.get().pending()
            {
                progress.set(ConnectProgress::Landed);
            }
            *lost |= self.connection(loader, link, Some(event), desired_server, report_loss);
            if matches!(link, Link::Down) {
                *dialog = None;
            }
        }
    }

    fn discard_connections(&self) {
        while self.connections.next().now_or_never().is_some() {}
    }

    fn cleanup_aborted_target(
        &self,
        loader: &impl Loader,
        link: &Link,
        target: Option<String>,
        pending: bool,
    ) -> Option<String> {
        let target = target?;
        if !matches!(link, Link::Down) {
            return None;
        }
        if bridge::auth::is_logged_in(loader).unwrap_or(false) {
            if !auth::matches_server(
                Some(target.as_str()),
                auth::current_server(loader).ok().flatten().as_deref(),
            ) {
                if let Err(error) = bridge::auth::logout(loader) {
                    tracing::warn!(%error, "couldn't log out of a redirected server");
                }
                self.discard_connections();
            }
            return None;
        }
        pending.then_some(target)
    }

    fn reject_aborted_connection(
        &self,
        loader: &impl Loader,
        aborted_target: &mut Option<String>,
    ) -> bool {
        let Some(target) = aborted_target.take() else {
            return false;
        };
        if bridge::auth::is_logged_in(loader).unwrap_or(false)
            && !auth::matches_server(
                Some(target.as_str()),
                auth::current_server(loader).ok().flatten().as_deref(),
            )
        {
            if let Err(error) = bridge::auth::logout(loader) {
                tracing::warn!(%error, "couldn't log out of a redirected server");
            }
            self.discard_connections();
            return true;
        }
        false
    }

    fn reconfigure(
        &self,
        loader: &impl Loader,
        link: &mut Link,
        active_target: Option<&str>,
        pending: bool,
        aborted_target: &mut Option<String>,
    ) -> Action {
        let settings = self.settings.borrow();
        let enabled = settings.enabled;
        let pinned = settings.server.clone();
        drop(settings);
        if active_target.is_some() {
            *aborted_target = self.cleanup_aborted_target(
                loader,
                link,
                active_target.map(str::to_owned),
                pending,
            );
        }
        let connected = bridge::auth::is_logged_in(loader).unwrap_or(false);
        let expected = if enabled {
            pinned.as_deref().or(active_target)
        } else {
            active_target
        };
        let mismatched = connected
            && matches!(link, Link::Down)
            && !auth::matches_server(
                expected,
                auth::current_server(loader).ok().flatten().as_deref(),
            );
        if enabled && (!connected || mismatched) {
            self.reconnect()
        } else {
            if connected && matches!(link, Link::Down) && !mismatched {
                self.connection(loader, link, None, None, true);
            }
            self.idle(enabled);
            Action::Observe
        }
    }

    async fn attempt(
        &self,
        loader: &impl Loader,
        attempt: Attempt,
        desired_server: Option<&str>,
        settings: &auto_relogin::Settings,
        progress: &Cell<ConnectProgress>,
    ) -> Result<AttemptOutcome, auto_relogin::AttemptError> {
        let automatic = matches!(attempt, Attempt::Reconnect(_));
        let credentials = match attempt {
            Attempt::SignIn(credentials, _)
            | Attempt::Reconnect(auth::LastLogin { credentials, .. }) => credentials,
            Attempt::Script(request) => {
                return Ok(AttemptOutcome::Script(
                    request.run(loader, &self.logins, progress).await,
                ));
            }
        };
        auto_relogin::recover(
            loader,
            &self.logins,
            &credentials,
            desired_server,
            settings,
            |phase| {
                progress.set(if matches!(phase, ReloginPhase::Attempt { .. }) {
                    ConnectProgress::Selected
                } else {
                    ConnectProgress::Idle
                });
                match phase {
                    phase if automatic => self.phase(phase),
                    ReloginPhase::Attempt { attempt, of } => {
                        (self.status)(SignInStatus::LoggingIn { attempt, of })
                    }
                    ReloginPhase::Backoff { attempt, of, .. } => {
                        (self.status)(SignInStatus::Retrying { attempt, of })
                    }
                    _ => {}
                }
            },
        )
        .await
        .map(AttemptOutcome::Login)
    }

    fn connection(
        &self,
        loader: &impl Loader,
        link: &mut Link,
        event: Option<Result<Event, bridge::Lagged>>,
        desired_server: Option<&str>,
        report_loss: bool,
    ) -> bool {
        let connected = match event {
            Some(Ok(Event::Connection { status })) => status == "OnConnection",
            _ => bridge::auth::is_logged_in(loader).unwrap_or(false),
        };
        if !connected {
            let dropped = !matches!(link, Link::Down);
            *link = Link::Down;
            let logout = self.logins.take_logout();
            if report_loss {
                (self.status)(if logout {
                    SignInStatus::LoggedOut
                } else {
                    SignInStatus::Offline
                });
            }
            return dropped && !logout;
        }
        let server = auth::current_server(loader).ok().flatten();
        if !auth::matches_server(desired_server, server.as_deref()) {
            *link = Link::Down;
            return false;
        }
        if self.logins.capture(loader, server.as_deref()) {
            (self.report)(Report::LoginCaptured);
        }
        if let Ok(servers) = auth::servers(loader)
            && !servers.is_empty()
        {
            (self.report)(Report::Servers(
                servers.into_iter().map(|server| server.name).collect(),
            ));
        }
        *link = Link::Joining(server);
        false
    }
}

impl Action {
    fn desired_server(&self) -> Option<&str> {
        match self {
            Self::Observe => None,
            Self::Attempt(attempt) => attempt.desired_server(),
        }
    }
}

impl Attempt {
    fn desired_server(&self) -> Option<&str> {
        match self {
            Self::SignIn(_, server) => server.as_deref(),
            Self::Script(request) => request.server(),
            Self::Reconnect(last) => Some(&last.server),
        }
    }
}

fn changes<T: Clone + PartialEq>(report: impl Fn(T)) -> impl Fn(T) {
    let last = RefCell::new(None);
    move |next| {
        if last.borrow().as_ref() != Some(&next) {
            last.replace(Some(next.clone()));
            report(next);
        }
    }
}

pub(crate) fn wants(event: &Event) -> bool {
    matches!(event, Event::Connection { status } if matches!(status.as_str(), "OnConnection" | "OnConnectionLost"))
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
        _settings: watch::Sender<auto_relogin::Settings>,
    }

    impl Running {
        async fn log_out(&self) {
            self.logins
                .script(auth::ScriptRequest::Logout)
                .await
                .unwrap()
                .unwrap();
        }

        fn sign_in(&self, server: Option<&str>) {
            self.logins.request(Request::SignIn {
                credentials: auth::Credentials {
                    username: "player1".into(),
                    password: "hunter2".into(),
                },
                server: server.map(str::to_owned),
            });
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
        let (sender, settings) = watch::channel(auto_relogin::Settings::default());
        let controller = ConnectionController::new(
            logins.clone(),
            world.events.subscribe(wants),
            world.mounted.subscribe(),
            settings,
            move |status| seen.borrow_mut().push(status),
            |_| {},
        );
        tokio::task::spawn_local(controller.run(loader.clone()));
        Running {
            world,
            reports,
            loader,
            logins,
            _settings: sender,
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
                running.log_out().await;
                running.log_out().await;
                settle().await;
                running.world.connect();
                settle().await;
                running.world.lose_connection();
                running.log_out().await;
                settle().await;
                running.world.connect();
                running.log_out().await;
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

    #[tokio::test(start_paused = true)]
    async fn a_sign_in_that_succeeds_just_before_the_connection_drops_shows_offline() {
        LocalSet::new()
            .run_until(async {
                let running = start(Some("Twilly"));
                running.world.game.borrow_mut().nameless = true;
                settle().await;
                running.world.lose_connection();
                settle().await;
                assert_eq!(
                    *running.reports.borrow(),
                    [
                        SignInStatus::LoggingIn { attempt: 1, of: 4 },
                        SignInStatus::Offline,
                    ]
                );
            })
            .await;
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
                let (_sender, settings) = watch::channel(auto_relogin::Settings::default());
                let controller = ConnectionController::new(
                    logins.clone(),
                    world.events.subscribe(wants),
                    world.mounted.subscribe(),
                    settings,
                    move |status| seen.borrow_mut().push(status),
                    |_| {},
                );
                tokio::task::spawn_local(controller.run(loader.clone()));
                settle().await;
                logins.connected(&*loader);

                let other_tab = Logins::gated(&GATE);
                for _ in 0..3 {
                    other_tab.reserve_slot();
                }
                let switching = tokio::task::spawn_local({
                    let logins = logins.clone();
                    async move {
                        let (_stop, stopped) = tokio::sync::watch::channel(false);
                        logins.switch("Yorumi", &stopped).await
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
