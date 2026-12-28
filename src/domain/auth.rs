use std::{
    cell::{Cell, RefCell},
    collections::BTreeMap,
    sync::{Mutex, MutexGuard},
    time::Duration,
};

pub(crate) use mira_protocol::model::auth::{Credentials, LastLogin, Refusal, Server};
use tokio::{
    sync::{Notify, oneshot, watch},
    time::{Instant, sleep, sleep_until},
};

use super::{Readiness, inventory, on_progress, same_name};
use crate::bridge::{self, BridgeError, Loader, Value, paths};

const POLL: Duration = Duration::from_millis(500);
const KICK_DEFAULT: Duration = Duration::from_secs(60);
const KICK_LIMIT: Duration = Duration::from_secs(70);
const KICK_RECHECK: Duration = Duration::from_secs(5);
const LOGIN_OUTCOME: Duration = Duration::from_secs(15);
const SELECTION_RETRY: Duration = Duration::from_secs(5);
const PLAYER_READY: Duration = Duration::from_secs(10);
pub(crate) const SWITCH_TIMEOUT: Duration = KICK_LIMIT
    .saturating_add(LOGIN_OUTCOME)
    .saturating_add(SELECTION_RETRY)
    .saturating_add(PLAYER_READY);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LoginOutcome {
    ServerSelection,
    InGame,
}

#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub(crate) enum LoginError {
    #[error("the login screen stayed locked by a temporary kick")]
    StillKicked,
    #[error("login didn't reach server selection")]
    NoServerSelection,
    #[error(transparent)]
    Call(#[from] BridgeError),
}

#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub(crate) enum ConnectError {
    #[error("{message}")]
    Refused { refusal: Refusal, message: String },
    #[error("server selection wasn't ready")]
    SelectionNotReady,
    #[error("the player didn't become ready")]
    PlayerUnready,
    #[error("the game connected to a different server")]
    WrongServer,
    #[error(transparent)]
    Call(#[from] BridgeError),
}

#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub(crate) enum SwitchError {
    #[error("this tab has no saved login")]
    NoLogin,
    #[error(transparent)]
    Login(LoginError),
    #[error(transparent)]
    Connect(ConnectError),
    #[error(transparent)]
    Call(#[from] BridgeError),
}

impl From<LoginError> for SwitchError {
    fn from(error: LoginError) -> Self {
        match error {
            LoginError::Call(error) => Self::Call(error),
            error => Self::Login(error),
        }
    }
}

impl From<ConnectError> for SwitchError {
    fn from(error: ConnectError) -> Self {
        match error {
            ConnectError::Call(error) => Self::Call(error),
            error => Self::Connect(error),
        }
    }
}

impl ConnectError {
    pub(crate) fn retryable(&self) -> bool {
        match self {
            Self::Refused { refusal, .. } => matches!(refusal, Refusal::Full | Refusal::Offline),
            Self::SelectionNotReady | Self::PlayerUnready | Self::WrongServer | Self::Call(_) => {
                true
            }
        }
    }
}

pub(crate) fn servers(loader: &impl Loader) -> Result<Vec<Server>, BridgeError> {
    if let Some(servers) = loader.servers() {
        return Ok(servers);
    }
    #[expect(
        clippy::disallowed_methods,
        reason = "server selection needs the full roster"
    )]
    let servers = bridge::auth::get_servers(loader)?;
    Ok(inventory::rows(servers, |row| {
        Server::parse(&bridge::to_json(row))
    }))
}

pub(crate) fn connection_dialog(loader: &impl Loader) -> Result<Option<String>, BridgeError> {
    Ok(bridge::flash::get_conn_mc_text(loader)?.filter(|text| text != "null"))
}

pub(crate) fn username(loader: &impl Loader) -> Result<Option<String>, BridgeError> {
    Ok(game_class_string(loader, paths::USERNAME)?
        .map(|username| username.trim().to_owned())
        .filter(|username| !username.is_empty()))
}

pub(crate) fn connected_username(loader: &impl Loader) -> Result<Option<String>, BridgeError> {
    if !bridge::auth::is_logged_in(loader)? {
        return Ok(None);
    }
    username(loader)
}

pub(crate) fn credentials(loader: &impl Loader) -> Result<Option<Credentials>, BridgeError> {
    if let Some(credentials) = loader.credentials() {
        return Ok(Some(credentials));
    }
    let Some(username) = username(loader)? else {
        return Ok(None);
    };
    let password =
        game_class_string(loader, paths::PASSWORD)?.filter(|password| !password.is_empty());
    Ok(password.map(|password| Credentials { username, password }))
}

pub(crate) fn current_server(loader: &impl Loader) -> Result<Option<String>, BridgeError> {
    let json = bridge::flash::get_game_object(loader, paths::SERVER_NAME)?;
    Ok(json_string(json).filter(|server| !server.is_empty()))
}

pub(crate) fn in_game(loader: &impl Loader) -> Result<bool, BridgeError> {
    Ok(super::readiness(loader)? >= Readiness::InWorld)
}

pub(crate) fn server_selection_shown(loader: &impl Loader) -> Result<bool, BridgeError> {
    Ok(!bridge::flash::is_null(loader, paths::SERVER_LIST)?)
}

pub(crate) enum LoginPlan {
    Reuse(LoginOutcome),
    Submit,
    LogOutFirst,
}

pub(crate) enum LoginStart {
    Reused(LoginOutcome),
    Submitted,
}

pub(crate) async fn login_outcome(loader: &impl Loader) -> Result<LoginOutcome, LoginError> {
    on_progress(loader, POLL, LOGIN_OUTCOME, || {
        if in_game(loader)? {
            return Ok(Some(LoginOutcome::InGame));
        }
        Ok(server_selection_shown(loader)?.then_some(LoginOutcome::ServerSelection))
    })
    .await?
    .ok_or(LoginError::NoServerSelection)
}

pub(crate) fn matches_server(desired: Option<&str>, actual: Option<&str>) -> bool {
    desired.is_none_or(|server| actual.is_some_and(|here| same_name(here, server)))
}

pub(crate) fn on_server(loader: &impl Loader, desired: Option<&str>) -> Result<bool, BridgeError> {
    Ok(desired.is_none() || matches_server(desired, current_server(loader)?.as_deref()))
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum ConnectProgress {
    #[default]
    Idle,
    Selected,
    Landed,
}

impl ConnectProgress {
    pub(crate) fn active(self) -> bool {
        !matches!(self, Self::Idle)
    }

    pub(crate) fn pending(self) -> bool {
        matches!(self, Self::Selected)
    }
}

pub(crate) async fn connect(loader: &impl Loader, server: &str) -> Result<(), ConnectError> {
    connect_tracked(loader, server, &Cell::default()).await
}

async fn connect_tracked(
    loader: &impl Loader,
    server: &str,
    progress: &Cell<ConnectProgress>,
) -> Result<(), ConnectError> {
    let deadline = Instant::now() + SELECTION_RETRY;
    loop {
        match Selection::parse(bridge::auth::connect_to(loader, server.trim())?) {
            Selection::Selected => {
                progress.set(ConnectProgress::Selected);
                break;
            }
            Selection::NotReady if Instant::now() < deadline => sleep(POLL).await,
            Selection::NotReady => return Err(ConnectError::SelectionNotReady),
            Selection::Refused(refusal, message) => {
                return Err(ConnectError::Refused { refusal, message });
            }
        }
    }
    player_ready(loader).await?;
    if !on_server(loader, Some(server))? {
        bridge::auth::logout(loader)?;
        progress.set(ConnectProgress::Idle);
        return Err(ConnectError::WrongServer);
    }
    progress.set(ConnectProgress::Idle);
    Ok(())
}

pub(crate) async fn player_ready(loader: &impl Loader) -> Result<(), ConnectError> {
    on_progress(loader, POLL, PLAYER_READY, || {
        Ok(in_game(loader)?.then_some(()))
    })
    .await?
    .ok_or(ConnectError::PlayerUnready)
}

pub(crate) fn random_below(limit: u64) -> u64 {
    let mut bytes = [0; 8];
    let random = match getrandom::getrandom(&mut bytes) {
        Ok(()) => u64::from_le_bytes(bytes),
        Err(_) => 0,
    };
    random % limit
}

pub(crate) fn jitter_up_to(max: Duration) -> Duration {
    let max = u64::try_from(max.as_millis()).unwrap_or(u64::MAX).max(1);
    Duration::from_millis(random_below(max))
}

const LOGIN_GAP: Duration = Duration::from_secs(1);
const LOGIN_JITTER: Duration = Duration::from_millis(500);

pub(crate) static LOGIN_GATE: LoginGate = LoginGate::new();

pub(crate) struct LoginGate(Mutex<LoginSchedule>);

struct LoginSchedule {
    earliest: Option<Instant>,
    waiting: BTreeMap<Instant, Instant>,
}

struct Reservation {
    gate: &'static LoginGate,
    booked: Instant,
    deferred: bool,
}

impl Drop for Reservation {
    fn drop(&mut self) {
        self.gate.schedule().waiting.remove(&self.booked);
    }
}

impl LoginGate {
    pub(crate) const fn new() -> Self {
        Self(Mutex::new(LoginSchedule {
            earliest: None,
            waiting: BTreeMap::new(),
        }))
    }

    fn schedule(&self) -> MutexGuard<'_, LoginSchedule> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    async fn space_out(
        &'static self,
        reservation: &mut Option<Reservation>,
        waiting: impl Fn(Duration),
    ) -> Option<MutexGuard<'static, LoginSchedule>> {
        let due = {
            let mut schedule = self.schedule();
            let now = Instant::now();
            let mut due = schedule.earliest.unwrap_or(now);
            if let Some(ticket) = reservation {
                // When several timers fire late, give earlier tabs one turn each.
                // A stalled player thread must never hold up the queue indefinitely.
                if !ticket.deferred {
                    let ahead = schedule.waiting.range(..ticket.booked).count();
                    due = due.max(now + LOGIN_GAP * ahead as u32);
                    ticket.deferred = true;
                }
            } else if let Some(&last) = schedule.waiting.values().max() {
                due = due.max(last + LOGIN_GAP + jitter_up_to(LOGIN_JITTER));
            }
            if due <= now {
                return Some(schedule);
            }
            let ticket = reservation.get_or_insert_with(|| Reservation {
                gate: self,
                booked: due,
                deferred: false,
            });
            schedule.waiting.insert(ticket.booked, due);
            due
        };
        let wait = due.saturating_duration_since(Instant::now());
        if !wait.is_zero() {
            waiting(wait);
            sleep_until(due).await;
        }
        None
    }
}

pub(crate) enum Request {
    SignIn {
        credentials: Credentials,
        server: Option<String>,
    },
    Relog,
    Script(ScriptRequest),
}

pub(crate) enum ScriptRequest {
    Login(oneshot::Sender<Result<bool, BridgeError>>),
    Logout(oneshot::Sender<Result<(), BridgeError>>),
    Connect {
        server: String,
        reply: oneshot::Sender<Result<(), ConnectError>>,
    },
    SwitchServer {
        server: String,
        stop: watch::Receiver<bool>,
        reply: oneshot::Sender<Result<bool, SwitchError>>,
    },
}

pub(crate) struct ScriptOutcome {
    pub(crate) logged_out: bool,
}

impl ScriptRequest {
    pub(crate) fn server(&self) -> Option<&str> {
        match self {
            Self::Connect { server, .. } | Self::SwitchServer { server, .. } => Some(server),
            Self::Login(_) | Self::Logout(_) => None,
        }
    }

    pub(crate) async fn run(
        self,
        loader: &impl Loader,
        logins: &Logins,
        progress: &Cell<ConnectProgress>,
    ) -> ScriptOutcome {
        async fn respond<T>(mut reply: oneshot::Sender<T>, work: impl Future<Output = T>) {
            tokio::select! {
                biased;
                _ = reply.closed() => {}
                result = work => { let _ = reply.send(result); }
            }
        }
        let mut logged_out = false;
        match self {
            Self::Login(reply) => respond(reply, logins.restore(loader)).await,
            Self::Logout(reply) => {
                respond(reply, async {
                    let result = logins.log_out_now(loader);
                    logged_out = result.is_ok();
                    result
                })
                .await;
            }
            Self::Connect { server, reply } => {
                respond(reply, connect_tracked(loader, &server, progress)).await;
            }
            Self::SwitchServer {
                server,
                mut stop,
                reply,
            } => {
                respond(
                    reply,
                    logins.switch_server(loader, &server, &mut stop, progress),
                )
                .await;
            }
        }
        ScriptOutcome { logged_out }
    }
}

#[derive(Default)]
pub(crate) struct Logins {
    explicit: Cell<Option<Request>>,
    script: Cell<Option<ScriptRequest>>,
    requested: Notify,
    last: RefCell<Option<LastLogin>>,
    gate: Option<&'static LoginGate>,
    logouts: Cell<u32>,
}

impl Logins {
    pub(crate) fn gated(gate: &'static LoginGate) -> Self {
        Self {
            gate: Some(gate),
            ..Self::default()
        }
    }

    // A mode switch or a server choice can require another HTTP login.
    // Keep the verified credentials in this session if that attempt fails.
    pub(crate) fn resume(&self, login: LastLogin) {
        self.last.replace(Some(login.clone()));
        self.request(Request::SignIn {
            credentials: login.credentials,
            server: Some(login.server),
        });
    }

    pub(crate) fn request(&self, request: Request) {
        match request {
            Request::Script(script) => self.script.set(Some(script)),
            explicit => {
                self.script.set(None);
                self.explicit.set(Some(explicit));
            }
        }
        self.requested.notify_one();
    }

    pub(crate) async fn next(&self) -> Request {
        loop {
            if let Some(request) = self
                .explicit
                .take()
                .or_else(|| self.script.take().map(Request::Script))
            {
                return request;
            }
            self.requested.notified().await;
        }
    }

    #[cfg(test)]
    pub(crate) async fn drive<T>(&self, loader: &impl Loader, task: impl Future<Output = T>) -> T {
        tokio::select! {
            result = task => result,
            () = async {
                while let Request::Script(request) = self.next().await {
                    request.run(loader, self, &Cell::default()).await;
                }
            } => unreachable!(),
        }
    }

    #[cfg(test)]
    pub(crate) fn reserve_slot(&self) -> Duration {
        self.gate.map_or(Duration::ZERO, |gate| {
            let mut schedule = gate.schedule();
            let now = Instant::now();
            let at = schedule.earliest.unwrap_or(now).max(now);
            schedule.earliest = Some(at + LOGIN_GAP);
            at - now
        })
    }

    pub(crate) async fn start_login(
        &self,
        loader: &impl Loader,
        credentials: &Credentials,
        plan: impl Fn() -> Result<LoginPlan, BridgeError>,
        waiting: impl Fn(Duration),
    ) -> Result<LoginStart, LoginError> {
        let mut reservation = None;
        loop {
            let logout = match plan()? {
                LoginPlan::Reuse(outcome) => return Ok(LoginStart::Reused(outcome)),
                LoginPlan::Submit => false,
                LoginPlan::LogOutFirst => true,
            };
            if kicked(loader) {
                reservation = None;
                wait_out_kick(loader, &waiting).await?;
                continue;
            }
            let schedule = if let Some(gate) = self.gate {
                let Some(schedule) = gate.space_out(&mut reservation, &waiting).await else {
                    continue;
                };
                Some(schedule)
            } else {
                None
            };
            if logout {
                self.log_out_now(loader)?;
                if kicked(loader) {
                    continue;
                }
            }
            bridge::auth::login(loader, &credentials.username, &credentials.password)?;
            if let Some(mut schedule) = schedule {
                schedule.earliest = Some(Instant::now() + LOGIN_GAP + jitter_up_to(LOGIN_JITTER));
            }
            return Ok(LoginStart::Submitted);
        }
    }

    #[cfg(test)]
    pub(crate) fn connected(&self, loader: &impl Loader) {
        self.capture(loader, current_server(loader).ok().flatten().as_deref());
    }

    pub(crate) fn capture(&self, loader: &impl Loader, server: Option<&str>) -> Option<String> {
        if let Some((credentials, server)) = credentials(loader).ok().flatten().zip(server) {
            self.last.replace(Some(LastLogin {
                credentials,
                server: server.to_owned(),
            }));
        }
        self.last
            .borrow()
            .as_ref()
            .map(|login| login.credentials.username.clone())
    }

    pub(crate) fn last(&self) -> Option<LastLogin> {
        self.last.borrow().clone()
    }

    pub(crate) async fn script<T>(
        &self,
        build: impl FnOnce(oneshot::Sender<T>) -> ScriptRequest,
    ) -> Option<T> {
        let (reply, result) = oneshot::channel();
        self.request(Request::Script(build(reply)));
        result.await.ok()
    }

    pub(crate) async fn switch(
        &self,
        server: &str,
        stop: &watch::Receiver<bool>,
    ) -> Result<bool, SwitchError> {
        self.script(|reply| ScriptRequest::SwitchServer {
            server: server.to_owned(),
            stop: stop.clone(),
            reply,
        })
        .await
        .unwrap_or(Ok(false))
    }

    pub(crate) fn log_out_now(&self, loader: &impl Loader) -> Result<(), BridgeError> {
        let connected = bridge::auth::is_logged_in(loader).unwrap_or(false);
        bridge::auth::logout(loader)?;
        if connected {
            self.logouts.set(self.logouts.get() + 1);
        }
        Ok(())
    }

    pub(crate) fn take_logout(&self) -> bool {
        let pending = self.logouts.get();
        self.logouts.set(pending.saturating_sub(1));
        pending > 0
    }

    async fn start_script_login(
        &self,
        loader: &impl Loader,
        server: Option<&str>,
    ) -> Result<Option<LoginStart>, LoginError> {
        let plan = || {
            if bridge::auth::is_logged_in(loader)? {
                if loader.failed_map() || !on_server(loader, server)? {
                    return Ok(LoginPlan::LogOutFirst);
                }
                return Ok(LoginPlan::Reuse(LoginOutcome::InGame));
            }
            if server_selection_shown(loader)? {
                return Ok(LoginPlan::Reuse(LoginOutcome::ServerSelection));
            }
            Ok(LoginPlan::Submit)
        };
        let Some(last) = self.last() else {
            return Ok(match plan()? {
                LoginPlan::Reuse(outcome) => Some(LoginStart::Reused(outcome)),
                _ => None,
            });
        };
        self.start_login(loader, &last.credentials, plan, |_| {})
            .await
            .map(Some)
    }

    async fn restore(&self, loader: &impl Loader) -> Result<bool, BridgeError> {
        let result = match self.start_script_login(loader, None).await {
            Ok(None) => return Ok(false),
            Ok(Some(LoginStart::Reused(_))) => return Ok(true),
            Ok(Some(LoginStart::Submitted)) => login_outcome(loader).await,
            Err(error) => Err(error),
        };
        match result {
            Ok(_) => Ok(true),
            Err(LoginError::Call(BridgeError::Native(_))) => Ok(false),
            Err(LoginError::Call(error)) => Err(error),
            Err(LoginError::StillKicked | LoginError::NoServerSelection) => Ok(false),
        }
    }

    async fn switch_server(
        &self,
        loader: &impl Loader,
        server: &str,
        stop: &mut watch::Receiver<bool>,
        progress: &Cell<ConnectProgress>,
    ) -> Result<bool, SwitchError> {
        if *stop.borrow() {
            return Ok(false);
        }
        let started = tokio::select! {
            biased;
            _ = stop.changed() => return Ok(false),
            result = self.start_script_login(loader, Some(server)) => result?,
        };
        match started.ok_or(SwitchError::NoLogin)? {
            LoginStart::Reused(LoginOutcome::InGame) => return Ok(false),
            LoginStart::Reused(LoginOutcome::ServerSelection) => {}
            LoginStart::Submitted => {
                progress.set(ConnectProgress::Selected);
                let logged_in = login_outcome(loader).await;
                progress.set(ConnectProgress::Idle);
                if logged_in? == LoginOutcome::InGame {
                    if on_server(loader, Some(server))? {
                        return Ok(true);
                    }
                    self.log_out_now(loader)?;
                    return Err(ConnectError::WrongServer.into());
                }
            }
        }
        connect_tracked(loader, server, progress).await?;
        Ok(true)
    }
}

async fn wait_out_kick(loader: &impl Loader, waiting: impl Fn(Duration)) -> Result<(), LoginError> {
    let until = Instant::now() + KICK_LIMIT;
    let remaining = match json_number(bridge::flash::get_game_object(loader, paths::KICK_SECONDS)?)
    {
        Some(seconds) if seconds.is_finite() && seconds > 0.0 => {
            Duration::from_secs_f64(seconds.ceil().min(KICK_LIMIT.as_secs_f64()))
        }
        _ if !kicked(loader) => return Ok(()),
        _ => KICK_DEFAULT,
    };
    let mut wait = (remaining + Duration::from_secs(1)).min(KICK_LIMIT);
    loop {
        waiting(wait);
        sleep(wait).await;
        if !kicked(loader) {
            return Ok(());
        }
        let now = Instant::now();
        if now >= until {
            return Err(LoginError::StillKicked);
        }
        wait = KICK_RECHECK.min(until - now);
    }
}

fn kicked(loader: &impl Loader) -> bool {
    matches!(bridge::auth::is_temporarily_kicked(loader), Ok(true))
}

fn game_class_string(loader: &impl Loader, path: &str) -> Result<Option<String>, BridgeError> {
    Ok(json_string(bridge::flash::get_game_object_s(loader, path)?))
}

fn json_string(json: Option<String>) -> Option<String> {
    serde_json::from_str::<Option<String>>(&json?)
        .ok()
        .flatten()
}

fn json_number(json: Option<String>) -> Option<f64> {
    serde_json::from_str::<f64>(&json?).ok()
}

enum Selection {
    Selected,
    NotReady,
    Refused(Refusal, String),
}

impl Selection {
    fn parse(value: Value) -> Self {
        let Value::Object(fields) = value else {
            return Self::NotReady;
        };
        let text = |key: &str| match fields.get(key) {
            Some(Value::String(text)) => Some(text.as_str()),
            _ => None,
        };
        let message = text("message")
            .unwrap_or("server selection failed")
            .to_owned();
        match text("status") {
            Some("selected") => Self::Selected,
            Some("not-ready") => Self::NotReady,
            status => Self::Refused(Refusal::parse(text("reason"), status), message),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use futures::FutureExt;
    use serde_json::json;

    use super::*;
    use crate::domain::testing::{FakeLoader, readiness, value};

    #[tokio::test(start_paused = true)]
    async fn a_tab_already_signed_in_leaves_the_next_login_slot_free() {
        static GATE: LoginGate = LoginGate::new();
        let logins = Logins::gated(&GATE);
        let loader = FakeLoader::new(|name, _| {
            assert_eq!(name, "auth.isLoggedIn");
            Ok(Value::Bool(true))
        });
        assert!(logins.restore(&loader).await.unwrap());
        assert_eq!(logins.reserve_slot(), Duration::ZERO);
    }

    #[tokio::test(start_paused = true)]
    async fn stopping_a_switch_during_a_kick_revealed_by_logout_cancels_the_login() {
        let logins = Logins::default();
        logins.last.replace(Some(LastLogin {
            credentials: credentials(),
            server: "Twilly".into(),
        }));
        let mut connected = true;
        let loader = FakeLoader::new(move |name, _| {
            Ok(match name {
                "auth.isLoggedIn" => Value::Bool(connected),
                "auth.isTemporarilyKicked" => Value::Bool(!connected),
                "flash.getGameObject" if connected => Value::from(r#""Twilly""#),
                "flash.getGameObject" => Value::from("60"),
                "flash.isNull" => Value::Bool(true),
                "auth.logout" => {
                    connected = false;
                    Value::Undefined
                }
                other => panic!("unexpected call {other}"),
            })
        });
        let (stop, mut stopped) = watch::channel(false);
        let progress = Cell::default();
        let switching = logins.switch_server(&loader, "Yorumi", &mut stopped, &progress);
        tokio::pin!(switching);
        assert!(futures::poll!(&mut switching).is_pending());
        assert_eq!(loader.count("auth.logout"), 1);
        stop.send(true).unwrap();
        assert_eq!(
            futures::poll!(&mut switching),
            std::task::Poll::Ready(Ok(false))
        );
        assert_eq!(loader.count("auth.login"), 0);
        assert_eq!(loader.count("auth.connectTo"), 0);
    }

    fn credentials() -> Credentials {
        Credentials {
            username: "player1".into(),
            password: "hunter2".into(),
        }
    }

    fn selection(status: &str, reason: Option<&str>, message: &str) -> Value {
        value(json!({ "status": status, "reason": reason, "message": message }))
    }

    struct LoginScreen {
        start: Instant,
        kicked_for: Duration,
        list_after: Option<Duration>,
        submitted_at: RefCell<Option<Duration>>,
    }

    impl LoginScreen {
        fn loader(
            kicked_for: Duration,
            list_after: Option<Duration>,
        ) -> (FakeLoader, std::rc::Rc<Self>) {
            let screen = std::rc::Rc::new(Self {
                start: Instant::now(),
                kicked_for,
                list_after,
                submitted_at: RefCell::default(),
            });
            let state = screen.clone();
            let loader = FakeLoader::new(move |callback, args| {
                let elapsed = state.start.elapsed();
                Ok(match callback {
                    "auth.isTemporarilyKicked" => Value::Bool(elapsed < state.kicked_for),
                    "flash.getGameObject" if args == ["mcLogin.warning.n".into()] => {
                        Value::from(format!("{}", state.kicked_for.as_secs()))
                    }
                    "auth.login" => {
                        assert_eq!(args, ["player1".into(), "hunter2".into()]);
                        state.submitted_at.replace(Some(elapsed));
                        Value::Undefined
                    }
                    "player.getReadiness" => readiness(false, false, false),
                    "flash.isNull" => {
                        let shown = state.submitted_at.borrow().is_some()
                            && state.list_after.is_some_and(|after| elapsed >= after);
                        Value::Bool(!shown)
                    }
                    other => panic!("unexpected call {other}"),
                })
            });
            (loader, screen)
        }
    }

    async fn login(logins: &Logins, loader: &impl Loader) -> Result<LoginOutcome, LoginError> {
        logins
            .start_login(loader, &credentials(), || Ok(LoginPlan::Submit), |_| {})
            .await?;
        login_outcome(loader).await
    }

    #[tokio::test(start_paused = true)]
    async fn a_stalled_timer_cannot_block_other_tabs_or_bunch_late_submissions() {
        static GATE: LoginGate = LoginGate::new();
        let logins = Logins::gated(&GATE);
        let (first, _) = LoginScreen::loader(Duration::ZERO, Some(Duration::ZERO));
        login(&logins, &first).await.unwrap();
        let (stalled, late) = LoginScreen::loader(Duration::ZERO, Some(Duration::ZERO));
        let waiting = login(&logins, &stalled);
        tokio::pin!(waiting);
        assert!(futures::poll!(&mut waiting).is_pending());
        tokio::time::advance(Duration::from_secs(5)).await;

        let (other, _) = LoginScreen::loader(Duration::ZERO, Some(Duration::ZERO));
        assert_eq!(
            login(&logins, &other).now_or_never(),
            Some(Ok(LoginOutcome::ServerSelection))
        );
        waiting.await.unwrap();
        let at = late.submitted_at.borrow().unwrap();
        assert!(at >= Duration::from_secs(6), "{at:?}");

        let (newcomer, screen) = LoginScreen::loader(Duration::ZERO, Some(Duration::ZERO));
        let waits = RefCell::new(Vec::new());
        logins
            .start_login(
                &newcomer,
                &credentials(),
                || Ok(LoginPlan::Submit),
                |delay| waits.borrow_mut().push(delay),
            )
            .await
            .unwrap();
        let waited = screen.submitted_at.borrow().unwrap();
        assert!(waited >= LOGIN_GAP);
        assert_eq!(*waits.borrow(), [waited]);
    }

    #[tokio::test(start_paused = true)]
    async fn a_later_reservation_waking_first_gives_the_earlier_tab_a_bounded_turn() {
        static GATE: LoginGate = LoginGate::new();
        let logins = Logins::gated(&GATE);
        logins.reserve_slot();
        let (first, _) = LoginScreen::loader(Duration::ZERO, Some(Duration::ZERO));
        let (second, screen) = LoginScreen::loader(Duration::ZERO, Some(Duration::ZERO));
        let first = login(&logins, &first);
        let second = login(&logins, &second);
        tokio::pin!(first, second);
        assert!(futures::poll!(&mut first).is_pending());
        assert!(futures::poll!(&mut second).is_pending());
        tokio::time::advance(Duration::from_secs(5)).await;
        assert!(futures::poll!(&mut second).is_pending());
        tokio::time::timeout(Duration::from_secs(2), second)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(*screen.submitted_at.borrow(), Some(Duration::from_secs(6)));
    }

    #[tokio::test(start_paused = true)]
    async fn simultaneous_player_threads_can_only_submit_one_login() {
        static GATE: LoginGate = LoginGate::new();
        let runtime = tokio::runtime::Handle::current();
        let start = std::sync::Barrier::new(2);
        let submitted = std::thread::scope(|scope| {
            let tabs = [(); 2].map(|()| {
                scope.spawn(|| {
                    let _clock = runtime.enter();
                    let (loader, _) = LoginScreen::loader(Duration::ZERO, Some(Duration::ZERO));
                    start.wait();
                    let _ = login(&Logins::gated(&GATE), &loader).now_or_never();
                    loader.count("auth.login")
                })
            });
            tabs.map(|tab| tab.join().unwrap())
        });
        assert_eq!(submitted.iter().sum::<usize>(), 1);
    }

    #[tokio::test(start_paused = true)]
    async fn a_rejected_bridge_call_does_not_delay_the_next_login() {
        static GATE: LoginGate = LoginGate::new();
        let logins = Logins::gated(&GATE);
        let rejected = FakeLoader::new(|name, _| match name {
            "auth.isTemporarilyKicked" => Ok(Value::Bool(false)),
            "auth.login" => Err(BridgeError::Stopped),
            other => panic!("unexpected call {other}"),
        });
        assert_eq!(
            login(&logins, &rejected).await,
            Err(LoginError::Call(BridgeError::Stopped))
        );
        let (loader, screen) = LoginScreen::loader(Duration::ZERO, Some(Duration::ZERO));
        login(&logins, &loader).await.unwrap();
        assert_eq!(*screen.submitted_at.borrow(), Some(Duration::ZERO));
    }

    #[tokio::test(start_paused = true)]
    async fn login_submits_and_waits_for_the_server_list() {
        let (loader, screen) = LoginScreen::loader(Duration::ZERO, Some(Duration::from_secs(3)));
        assert_eq!(
            login(&Logins::default(), &loader).await,
            Ok(LoginOutcome::ServerSelection)
        );
        assert_eq!(*screen.submitted_at.borrow(), Some(Duration::ZERO));
    }

    #[tokio::test(start_paused = true)]
    async fn login_waits_out_a_temporary_kick_before_submitting() {
        let (loader, screen) = LoginScreen::loader(Duration::from_secs(30), Some(Duration::ZERO));
        assert_eq!(
            login(&Logins::default(), &loader).await,
            Ok(LoginOutcome::ServerSelection)
        );
        let submitted = screen.submitted_at.borrow().unwrap();
        assert!(
            (Duration::from_secs(30)..Duration::from_secs(32)).contains(&submitted),
            "submitted at {submitted:?}"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn an_expired_kick_with_no_countdown_does_not_start_a_fallback_timer() {
        let mut kicked = true;
        let loader = FakeLoader::new(move |name, _| {
            Ok(match name {
                "auth.isTemporarilyKicked" => Value::Bool(std::mem::take(&mut kicked)),
                "flash.getGameObject" => Value::Null,
                "auth.login" => Value::Undefined,
                other => panic!("unexpected call {other}"),
            })
        });
        Logins::default()
            .start_login(
                &loader,
                &credentials(),
                || Ok(LoginPlan::Submit),
                |_| panic!("the kick has already ended"),
            )
            .await
            .unwrap();
        assert_eq!(loader.count("auth.login"), 1);
    }

    #[tokio::test(start_paused = true)]
    async fn login_gives_up_when_the_kick_outlasts_its_limit() {
        let (loader, screen) = LoginScreen::loader(Duration::from_secs(600), Some(Duration::ZERO));
        assert!(matches!(
            login(&Logins::default(), &loader).await,
            Err(LoginError::StillKicked)
        ));
        assert_eq!(*screen.submitted_at.borrow(), None);
    }

    #[tokio::test(start_paused = true)]
    async fn login_fails_when_server_selection_never_appears() {
        let (loader, _) = LoginScreen::loader(Duration::ZERO, None);
        let started = Instant::now();
        assert_eq!(
            login(&Logins::default(), &loader).await,
            Err(LoginError::NoServerSelection)
        );
        assert!(started.elapsed() >= LOGIN_OUTCOME);
    }

    fn server_list(mut replies: Vec<Value>, ready_after: Option<Duration>) -> FakeLoader {
        let start = Instant::now();
        FakeLoader::new(move |callback, args| {
            Ok(match callback {
                "auth.connectTo" => {
                    assert_eq!(args, ["Twilly".into()]);
                    if replies.len() > 1 {
                        replies.remove(0)
                    } else {
                        replies[0].clone()
                    }
                }
                "player.getReadiness" => {
                    let ready = ready_after.is_some_and(|after| start.elapsed() >= after);
                    readiness(ready, ready, ready)
                }
                "flash.getGameObject" => Value::from(r#"" Twilly ""#.to_owned()),
                other => panic!("unexpected call {other}"),
            })
        })
    }

    #[tokio::test(start_paused = true)]
    async fn connect_retries_until_the_list_is_ready_then_waits_for_the_world() {
        let loader = server_list(
            vec![
                selection("not-ready", None, "server selection is not ready"),
                selection("not-ready", None, "server selection is not ready"),
                selection("selected", None, "server selected"),
            ],
            Some(Duration::from_secs(4)),
        );
        assert_eq!(connect(&loader, "Twilly").await, Ok(()));
        assert_eq!(loader.count("auth.connectTo"), 3);
    }

    #[tokio::test(start_paused = true)]
    async fn connect_reports_why_a_server_refused() {
        let loader = server_list(
            vec![selection("blocked", Some("full"), "server is full")],
            None,
        );
        assert_eq!(
            connect(&loader, "Twilly").await,
            Err(ConnectError::Refused {
                refusal: Refusal::Full,
                message: "server is full".into()
            })
        );
        let loader = server_list(
            vec![selection("blocked", Some("member-only"), "member-only")],
            None,
        );
        assert_eq!(
            connect(&loader, "Twilly").await,
            Err(ConnectError::Refused {
                refusal: Refusal::MembersOnly,
                message: "member-only".into()
            })
        );
    }

    #[tokio::test(start_paused = true)]
    async fn connect_fails_when_the_player_never_becomes_ready() {
        let loader = server_list(vec![selection("selected", None, "server selected")], None);
        assert_eq!(
            connect(&loader, "Twilly").await,
            Err(ConnectError::PlayerUnready)
        );
    }

    #[test]
    fn servers_report_their_population_and_access() {
        let loader = FakeLoader::new(move |callback, _| {
            assert_eq!(callback, "auth.getServers");
            Ok(value(json!([
                { "sName": "Twilly", "iCount": 412, "iMax": 1000, "bOnline": 1, "bUpg": 0 },
                { "sName": "Yorumi", "iCount": 0, "iMax": 500, "bOnline": 0, "bUpg": 1 },
                { "sName": " " }
            ])))
        });
        assert_eq!(
            serde_json::to_value(servers(&loader).unwrap()).unwrap(),
            json!([
                { "name": "Twilly", "players": 412, "maxPlayers": 1000, "online": true, "membersOnly": false },
                { "name": "Yorumi", "players": 0, "maxPlayers": 500, "online": false, "membersOnly": true },
            ])
        );
    }

    #[test]
    fn credentials_come_from_the_game_login_record() {
        let loader = FakeLoader::new(|callback, args| {
            assert_eq!(callback, "flash.getGameObjectS");
            Ok(match args.first() {
                Some(Value::String(path)) if path == "loginInfo.strUsername" => {
                    Value::from(r#"" player1 ""#.to_owned())
                }
                Some(Value::String(path)) if path == "loginInfo.strPassword" => {
                    Value::from(r#""hunter2""#.to_owned())
                }
                _ => panic!("unexpected path {args:?}"),
            })
        });
        assert!(super::credentials(&loader) == Ok(Some(credentials())));
        let empty = FakeLoader::new(|_, _| Ok(Value::from(r#""""#.to_owned())));
        assert!(super::credentials(&empty) == Ok(None));
    }
}
