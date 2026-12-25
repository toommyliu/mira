use std::{
    cell::{Cell, RefCell},
    future::Future,
    pin::Pin,
    rc::Rc,
    time::Duration,
};

use futures::FutureExt;
use tokio::sync::watch;

use super::auto_relogin::{self, Countdown, Recovery, Relogin, Report};
use crate::{
    bridge::{self, Event, Lagged, Loader, Subscription},
    domain::{
        auth::{self, ConnectProgress, LoginOutcome, Logins, Request},
        player::{self, Identity},
    },
};

type DialogWatch<'a> = Pin<Box<dyn Future<Output = Result<(), watch::error::RecvError>> + 'a>>;

const RETRY: Duration = Duration::from_millis(500);

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ConnectionStatus {
    LoggedOut,
    LoggingIn {
        attempt: u32,
        of: u32,
    },
    ChooseServer,
    Joining {
        server: Option<String>,
    },
    Online {
        server: Option<String>,
        player: Identity,
    },
    Reconnecting(Recovery),
    Disconnected(Relogin),
    Failed(String),
}

pub(crate) struct ConnectionController {
    logins: Rc<Logins>,
    connections: Subscription,
    mounted: watch::Receiver<bool>,
    settings: watch::Receiver<auto_relogin::Settings>,
    status: RefCell<Option<ConnectionStatus>>,
    publish: Box<dyn Fn(ConnectionStatus)>,
    report: Box<dyn Fn(Report)>,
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

impl ConnectionController {
    pub(crate) fn new(
        logins: Rc<Logins>,
        connections: Subscription,
        mounted: watch::Receiver<bool>,
        settings: watch::Receiver<auto_relogin::Settings>,
        publish: impl Fn(ConnectionStatus) + 'static,
        report: impl Fn(Report) + 'static,
    ) -> Self {
        Self {
            logins,
            connections,
            mounted,
            settings,
            status: RefCell::default(),
            publish: Box::new(publish),
            report: Box::new(report),
        }
    }

    fn set(&self, status: ConnectionStatus) {
        if self.status.borrow().as_ref() != Some(&status) {
            self.status.replace(Some(status.clone()));
            (self.publish)(status);
        }
    }

    fn connected(&self) -> bool {
        matches!(
            *self.status.borrow(),
            Some(ConnectionStatus::Joining { .. } | ConnectionStatus::Online { .. })
        )
    }

    fn joining(&self) -> bool {
        matches!(
            *self.status.borrow(),
            Some(ConnectionStatus::Joining { .. })
        )
    }

    fn dropped(&self) -> bool {
        matches!(
            *self.status.borrow(),
            Some(ConnectionStatus::Reconnecting(_) | ConnectionStatus::Disconnected(_))
        )
    }

    fn relogin(&self) -> Relogin {
        if self.settings.borrow().enabled {
            Relogin::On
        } else {
            Relogin::Off
        }
    }

    fn refresh_relogin(&self) {
        if self.dropped() {
            self.set(ConnectionStatus::Disconnected(self.relogin()));
        }
    }

    fn disconnected(&self) {
        let status = match &*self.status.borrow() {
            None => ConnectionStatus::LoggedOut,
            Some(ConnectionStatus::LoggedOut | ConnectionStatus::Disconnected(_)) => return,
            Some(_) => ConnectionStatus::Disconnected(self.relogin()),
        };
        self.set(status);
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

    fn recovery(&self) -> Option<Attempt> {
        let settings = self.settings.borrow();
        let mut last = self.logins.last().filter(|_| settings.enabled)?;
        if let Some(server) = &settings.server {
            last.server.clone_from(server);
        }
        Some(Attempt::Reconnect(last))
    }

    fn reconnect(&self) -> Action {
        if let Some(attempt) = self.recovery() {
            return Action::Attempt(attempt);
        }
        self.disconnected();
        Action::Observe
    }

    pub(crate) async fn run(self, loader: impl Loader) {
        let mut settings = self.settings.clone();
        settings.mark_unchanged();
        let mut dialog: Option<DialogWatch<'_>> = None;
        let mut aborted_target: Option<String> = None;
        let mut resume_reconnect = false;
        let mut action = self
            .logins
            .next()
            .now_or_never()
            .and_then(|request| self.requested(&loader, request))
            .unwrap_or(Action::Observe);
        let connected = match self.connections.next().now_or_never() {
            Some(event) => is_connected(&loader, &event),
            None => bridge::auth::is_logged_in(&loader).unwrap_or(false),
        };
        if connected {
            self.join(&loader, action.desired_server());
        } else {
            self.logins.take_logout();
            if !matches!(action, Action::Attempt(Attempt::SignIn(..))) {
                self.disconnected();
            }
        }

        'outer: loop {
            match action {
                Action::Attempt(attempt) => {
                    let mut current = settings.borrow().clone();
                    let automatic = matches!(attempt, Attempt::Reconnect(_));
                    let signing_in = matches!(attempt, Attempt::SignIn(..));
                    if !matches!(attempt, Attempt::Script(_)) {
                        resume_reconnect = false;
                    }
                    if signing_in {
                        current.delay_seconds = 0;
                    }
                    let countdown =
                        Countdown::starting(Duration::from_secs(current.delay_seconds.into()));
                    let working = RefCell::new(match attempt {
                        Attempt::SignIn(..) => Some(ConnectionStatus::LoggingIn {
                            attempt: 1,
                            of: current.retries + 1,
                        }),
                        Attempt::Reconnect(_) => {
                            Some(ConnectionStatus::Reconnecting(Recovery::Waiting(countdown)))
                        }
                        Attempt::Script(_) => None,
                    });
                    match &*working.borrow() {
                        Some(status) => self.set(status.clone()),
                        None => self.refresh_relogin(),
                    }
                    let desired_server = attempt.desired_server().map(str::to_owned);
                    let progress = Cell::new(ConnectProgress::Idle);
                    let mut lost = false;
                    let result = {
                        let work = self
                            .attempt(&loader, attempt, &current, countdown, &progress, &working);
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
                                            &mut dialog,
                                            &mut lost,
                                            desired_server.as_deref(),
                                            &working,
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
                                                desired_server.clone(),
                                                progress.get().pending(),
                                            );
                                        }
                                        if is_script && (automatic || (lost && !self.connected())) {
                                            resume_reconnect = true;
                                        }
                                        action = next;
                                        continue 'outer;
                                    }
                                }
                                changed = settings.changed() => {
                                    if changed.is_err() {
                                        return;
                                    }
                                    if !automatic {
                                        self.refresh_relogin();
                                        resume_reconnect |= self.dropped();
                                        continue;
                                    }
                                    dialog = None;
                                    if progress.get().active() && desired_server.is_some() {
                                        self.drain_connections(
                                            &loader,
                                            &mut dialog,
                                            &mut lost,
                                            desired_server.as_deref(),
                                            &working,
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
                                        active_target,
                                        progress.get().pending(),
                                        &mut aborted_target,
                                    );
                                    continue 'outer;
                                }
                                event = self.connections.next() => {
                                    let opened = is_opening(&event);
                                    if opened && progress.get().pending() {
                                        progress.set(ConnectProgress::Landed);
                                    }
                                    if progress.get().active() {
                                        aborted_target = None;
                                    } else if automatic
                                        && opened
                                        && bridge::auth::is_logged_in(&loader).unwrap_or(false)
                                    {
                                        if self.reject_aborted_connection(
                                            &loader,
                                            &mut aborted_target,
                                        ) {
                                            continue;
                                        }
                                        if self.join(&loader, current.server.as_deref()) {
                                            action = Action::Observe;
                                            continue 'outer;
                                        }
                                    }
                                    lost |= self.follow(
                                        &loader,
                                        &event,
                                        desired_server.as_deref(),
                                        &working,
                                    );
                                    if !self.connected() {
                                        dialog = None;
                                    }
                                }
                                result = &mut work => break result,
                            }
                        }
                    };
                    self.drain_connections(
                        &loader,
                        &mut dialog,
                        &mut lost,
                        desired_server.as_deref(),
                        &working,
                        &progress,
                    );
                    match result {
                        Err(error) => {
                            dialog = None;
                            action = Action::Observe;
                            if self.adopt(&loader, desired_server.as_deref()) {
                                tracing::warn!(%error, "a login failed after it connected");
                                aborted_target = None;
                                continue;
                            }
                            if progress.get().active() {
                                aborted_target = self.cleanup_aborted_target(
                                    &loader,
                                    desired_server.clone(),
                                    progress.get().pending(),
                                );
                            }
                            let error = error.to_string();
                            self.set(if automatic {
                                ConnectionStatus::Disconnected(Relogin::GaveUp(error))
                            } else {
                                ConnectionStatus::Failed(error)
                            });
                        }
                        Ok(AttemptOutcome::Login(LoginOutcome::ServerSelection)) => {
                            dialog = None;
                            aborted_target = None;
                            if !self.connected() {
                                self.set(ConnectionStatus::ChooseServer);
                            }
                            action = Action::Observe;
                        }
                        Ok(AttemptOutcome::Login(LoginOutcome::InGame)) => {
                            aborted_target = None;
                            if self.adopt(&loader, desired_server.as_deref()) {
                                action = Action::Observe;
                            } else {
                                dialog = None;
                                action = self.reconnect();
                            }
                        }
                        Ok(AttemptOutcome::Script(outcome)) => {
                            if outcome.logged_out {
                                aborted_target = None;
                            }
                            let connected = self.connected();
                            if !connected {
                                dialog = None;
                                if bridge::auth::is_logged_in(&loader).unwrap_or(false) {
                                    if !self.reject_aborted_connection(&loader, &mut aborted_target)
                                    {
                                        let target = desired_server
                                            .as_deref()
                                            .filter(|_| progress.get().active());
                                        if !self.join(&loader, target) {
                                            if let Err(error) = bridge::auth::logout(&loader) {
                                                tracing::warn!(
                                                    %error,
                                                    "couldn't log out of a redirected server"
                                                );
                                            }
                                            self.discard_connections();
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
                                aborted_target = self.cleanup_aborted_target(
                                    &loader,
                                    desired_server.clone(),
                                    progress.get().pending(),
                                );
                            }
                            let should_reconnect = (connected || lost || resume_reconnect)
                                && !outcome.logged_out
                                && !self.connected();
                            resume_reconnect = false;
                            action = if should_reconnect {
                                dialog = None;
                                self.reconnect()
                            } else {
                                Action::Observe
                            };
                        }
                    }
                }
                Action::Observe => {
                    resume_reconnect = false;
                    let enabled = settings.borrow().enabled;
                    loop {
                        let watching = enabled && self.connected();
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
                                if is_opening(&event)
                                    && self.reject_aborted_connection(&loader, &mut aborted_target)
                                {
                                    continue;
                                }
                                if is_connected(&loader, &event) {
                                    self.join(&loader, None);
                                } else if self.logins.take_logout() {
                                    self.set(ConnectionStatus::LoggedOut);
                                } else if self.connected() {
                                    dialog = None;
                                    action = self.reconnect();
                                    continue 'outer;
                                } else {
                                    self.disconnected();
                                }
                            }
                            changed = settings.changed() => {
                                if changed.is_err() {
                                    return;
                                }
                                if !watching || !settings.borrow_and_update().enabled {
                                    dialog = None;
                                    action = self.reconfigure(
                                        &loader,
                                        None,
                                        false,
                                        &mut aborted_target,
                                    );
                                    continue 'outer;
                                }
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
                                action = self.reconnect();
                                continue 'outer;
                            }
                            player = online(&loader), if self.joining() => {
                                let Some(player) = player else {
                                    dialog = None;
                                    action = self.reconnect();
                                    continue 'outer;
                                };
                                self.identify(player);
                            }
                        }
                    }
                }
            }
        }
    }

    fn drain_connections(
        &self,
        loader: &impl Loader,
        dialog: &mut Option<DialogWatch<'_>>,
        lost: &mut bool,
        desired_server: Option<&str>,
        working: &RefCell<Option<ConnectionStatus>>,
        progress: &Cell<ConnectProgress>,
    ) {
        while let Some(event) = self.connections.next().now_or_never() {
            if is_opening(&event) && progress.get().pending() {
                progress.set(ConnectProgress::Landed);
            }
            *lost |= self.follow(loader, &event, desired_server, working);
            if !self.connected() {
                *dialog = None;
            }
        }
    }

    fn discard_connections(&self) {
        while self.connections.next().now_or_never().is_some() {}
        if self.connected() {
            self.disconnected();
        }
    }

    fn cleanup_aborted_target(
        &self,
        loader: &impl Loader,
        target: Option<String>,
        pending: bool,
    ) -> Option<String> {
        let target = target?;
        if bridge::auth::is_logged_in(loader).unwrap_or(false) {
            let server = auth::current_server(loader).ok().flatten();
            if (server.is_some() || !self.connected())
                && !auth::matches_server(Some(target.as_str()), server.as_deref())
            {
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
        active_target: Option<&str>,
        pending: bool,
        aborted_target: &mut Option<String>,
    ) -> Action {
        let settings = self.settings.borrow();
        let enabled = settings.enabled;
        let pinned = settings.server.clone();
        drop(settings);
        if active_target.is_some() {
            *aborted_target =
                self.cleanup_aborted_target(loader, active_target.map(str::to_owned), pending);
        }
        let connected = bridge::auth::is_logged_in(loader).unwrap_or(false);
        let expected = if enabled {
            pinned.as_deref().or(active_target)
        } else {
            active_target
        };
        let mismatched = connected
            && !self.connected()
            && !auth::matches_server(
                expected,
                auth::current_server(loader).ok().flatten().as_deref(),
            );
        let dropped = !connected && (self.connected() || self.dropped());
        if (dropped || mismatched)
            && let Some(attempt) = self.recovery()
        {
            return Action::Attempt(attempt);
        }
        if dropped {
            self.disconnected();
        } else if connected && !self.connected() && !mismatched {
            self.join(loader, None);
        }
        self.refresh_relogin();
        Action::Observe
    }

    async fn attempt(
        &self,
        loader: &impl Loader,
        attempt: Attempt,
        settings: &auto_relogin::Settings,
        countdown: Countdown,
        progress: &Cell<ConnectProgress>,
        working: &RefCell<Option<ConnectionStatus>>,
    ) -> Result<AttemptOutcome, auto_relogin::AttemptError> {
        let automatic = matches!(attempt, Attempt::Reconnect(_));
        let (credentials, server) = match attempt {
            Attempt::SignIn(credentials, server) => (credentials, server),
            Attempt::Reconnect(last) => (last.credentials, Some(last.server)),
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
            server.as_deref(),
            settings,
            countdown,
            |recovery| {
                progress.set(if matches!(recovery, Recovery::Attempt { .. }) {
                    ConnectProgress::Selected
                } else {
                    ConnectProgress::Idle
                });
                let status = match recovery {
                    recovery if automatic => ConnectionStatus::Reconnecting(recovery),
                    Recovery::Waiting(_) => return,
                    Recovery::Attempt { attempt, of } => {
                        ConnectionStatus::LoggingIn { attempt, of }
                    }
                    Recovery::Backoff { attempt, of, .. } => ConnectionStatus::LoggingIn {
                        attempt: attempt + 1,
                        of,
                    },
                };
                working.replace(Some(status.clone()));
                self.set(status);
            },
        )
        .await
        .map(AttemptOutcome::Login)
    }

    fn follow(
        &self,
        loader: &impl Loader,
        event: &Result<Event, Lagged>,
        desired_server: Option<&str>,
        working: &RefCell<Option<ConnectionStatus>>,
    ) -> bool {
        if is_connected(loader, event) {
            if !self.join(loader, desired_server)
                && let Some(status) = &*working.borrow()
            {
                self.set(status.clone());
            }
            return false;
        }
        let dropped = self.connected();
        let logged_out = self.logins.take_logout();
        match &*working.borrow() {
            Some(status) => self.set(status.clone()),
            None if logged_out => self.set(ConnectionStatus::LoggedOut),
            None => self.disconnected(),
        }
        dropped && !logged_out
    }

    fn adopt(&self, loader: &impl Loader, desired_server: Option<&str>) -> bool {
        bridge::auth::is_logged_in(loader).unwrap_or(false)
            && (self.connected() || self.join(loader, desired_server))
    }

    fn join(&self, loader: &impl Loader, desired_server: Option<&str>) -> bool {
        let server = auth::current_server(loader).ok().flatten();
        if !auth::matches_server(desired_server, server.as_deref()) {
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
        self.set(ConnectionStatus::Joining { server });
        true
    }

    fn identify(&self, player: Identity) {
        let server = match &*self.status.borrow() {
            Some(ConnectionStatus::Joining { server }) => server.clone(),
            _ => return,
        };
        self.set(ConnectionStatus::Online { server, player });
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

fn is_opening(event: &Result<Event, Lagged>) -> bool {
    matches!(event, Ok(Event::Connection { status }) if status == "OnConnection")
}

fn is_connected(loader: &impl Loader, event: &Result<Event, Lagged>) -> bool {
    match event {
        Ok(Event::Connection { .. }) => is_opening(event),
        _ => bridge::auth::is_logged_in(loader).unwrap_or(false),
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
        reports: Rc<RefCell<Vec<ConnectionStatus>>>,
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

    const DROPPED: ConnectionStatus = ConnectionStatus::Disconnected(Relogin::Off);

    fn joining(server: &str) -> ConnectionStatus {
        ConnectionStatus::Joining {
            server: Some(server.into()),
        }
    }

    fn online_on(server: &str) -> ConnectionStatus {
        ConnectionStatus::Online {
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
                        ConnectionStatus::LoggingIn { attempt: 1, of: 4 },
                        joining("Twilly"),
                        online_on("Twilly"),
                        DROPPED,
                        joining("Twilly"),
                        online_on("Twilly"),
                        ConnectionStatus::LoggedOut,
                        joining("Twilly"),
                        online_on("Twilly"),
                        DROPPED,
                        joining("Twilly"),
                        ConnectionStatus::LoggedOut,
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
                assert_eq!(
                    reports[0],
                    ConnectionStatus::LoggingIn { attempt: 1, of: 4 }
                );
                assert_eq!(
                    reports[1],
                    ConnectionStatus::LoggingIn { attempt: 2, of: 4 }
                );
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
                assert_eq!(
                    reports[1],
                    ConnectionStatus::LoggingIn { attempt: 2, of: 4 }
                );
                assert_eq!(reports.last(), Some(&ConnectionStatus::ChooseServer));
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
                assert_eq!(running.reports.borrow().last(), Some(&joining("Twilly")));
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
                    Some(&ConnectionStatus::ChooseServer)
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
                        ConnectionStatus::LoggedOut,
                        joining("Twilly"),
                        online_on("Twilly"),
                        DROPPED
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
                    Some(ConnectionStatus::Failed(_))
                ));
                running.world.connect();
                settle().await;
                running.world.lose_connection();
                settle().await;
                assert_eq!(
                    running.reports.borrow()[failed..],
                    [joining("Twilly"), online_on("Twilly"), DROPPED]
                );
            })
            .await;
    }

    #[tokio::test(start_paused = true)]
    async fn a_sign_in_that_succeeds_just_before_the_connection_drops_shows_disconnected() {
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
                        ConnectionStatus::LoggingIn { attempt: 1, of: 4 },
                        joining("Twilly"),
                        DROPPED,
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
                assert_eq!(*running.reports.borrow(), [joining("Twilly")]);
                running.world.lose_connection();
                settle().await;
                assert_eq!(*running.reports.borrow(), [joining("Twilly"), DROPPED]);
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
                assert_eq!(
                    *running.reports.borrow(),
                    [joining("Twilly"), online_on("Twilly")]
                );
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
                assert_eq!(*running.reports.borrow(), [joining("Twilly")]);
                running.world.game.borrow_mut().nameless = false;
                settle().await;
                assert_eq!(
                    *running.reports.borrow(),
                    [joining("Twilly"), online_on("Twilly")]
                );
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
                        joining("Twilly"),
                        online_on("Twilly"),
                        DROPPED,
                        joining("Yorumi"),
                        online_on("Yorumi"),
                        DROPPED,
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
