use std::{
    sync::{Arc, mpsc},
    time::{Duration, Instant},
};

use mira_lite::{
    Account, ApiError, Disconnect, Event as LiteEvent, Handle, HttpClient, MapCache, Options,
    Phase, Server, api,
};
use serde_json::json;

use crate::bridge::{self, Value};

const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(3);

pub(super) enum AuthState {
    LoggedOut,
    LoggingIn {
        result: mpsc::Receiver<Result<Account, ApiError>>,
    },
    Selecting(Account),
    Connected {
        account: Account,
        server: String,
        handle: Handle,
        generation: u64,
        connected_emitted: bool,
    },
}

pub(super) struct ConnectOutcome {
    pub(super) result: Value,
    pub(super) started: Option<(u64, mpsc::Receiver<LiteEvent>)>,
    pub(super) had_session: bool,
}

pub(super) struct LiteAuth {
    http: Arc<dyn HttpClient>,
    host: String,
    map_cache: MapCache,
    credentials: Option<(String, String)>,
    state: AuthState,
    generation: u64,
    kick_until: Option<Instant>,
    conn_text: Option<String>,
    conn_back_button: bool,
}

impl LiteAuth {
    pub(super) fn new(http: Arc<dyn HttpClient>, host: String, map_cache: MapCache) -> Self {
        Self {
            http,
            host,
            map_cache,
            credentials: None,
            state: AuthState::LoggedOut,
            generation: 0,
            kick_until: None,
            conn_text: None,
            conn_back_button: false,
        }
    }

    pub(super) fn credentials(&self) -> Option<(&str, &str)> {
        self.credentials
            .as_ref()
            .map(|(user, pass)| (user.as_str(), pass.as_str()))
    }

    pub(super) fn active_server(&self) -> Option<&str> {
        match &self.state {
            AuthState::Connected { server, .. } => Some(server.as_str()),
            _ => None,
        }
    }

    pub(super) fn active_generation(&self) -> Option<u64> {
        match &self.state {
            AuthState::Connected { generation, .. } => Some(*generation),
            _ => None,
        }
    }

    pub(super) fn handle(&self) -> Option<&Handle> {
        match &self.state {
            AuthState::Connected { handle, .. } => Some(handle),
            _ => None,
        }
    }

    pub(super) fn mark_connected_emitted(&mut self, generation: u64) -> bool {
        if let AuthState::Connected {
            generation: current,
            connected_emitted,
            ..
        } = &mut self.state
            && *current == generation
            && !*connected_emitted
        {
            *connected_emitted = true;
            return true;
        }
        false
    }

    pub(super) fn on_closed(&mut self, generation: u64, reason: &Disconnect) -> bool {
        let was_active = matches!(
            &self.state,
            AuthState::Connected { generation: current, .. } if *current == generation
        );
        if !was_active {
            return false;
        }
        if let Disconnect::Kicked { secs } = reason
            && *secs > 0
        {
            self.kick_until = Some(Instant::now() + Duration::from_secs(*secs));
        }
        self.conn_text = Some(reason.to_string());
        self.conn_back_button = true;
        let account = match std::mem::replace(&mut self.state, AuthState::LoggedOut) {
            AuthState::Connected { account, .. } => Some(account),
            _ => None,
        };
        if let Some(account) = account
            && !matches!(
                reason,
                Disconnect::LoggedOut | Disconnect::Rejected(_) | Disconnect::InvalidSession
            )
        {
            self.state = AuthState::Selecting(account);
        }
        true
    }

    pub(super) fn is_logged_in(&self) -> bool {
        let AuthState::Connected { handle, .. } = &self.state else {
            return false;
        };
        matches!(
            handle.snapshot().phase,
            Phase::Loading { .. } | Phase::Ready
        )
    }

    pub(super) fn is_temporarily_kicked(&mut self) -> bool {
        self.kick_remaining_secs().is_some()
    }

    pub(super) fn kick_remaining_secs(&mut self) -> Option<f64> {
        let until = self.kick_until?;
        let now = Instant::now();
        if now >= until {
            self.kick_until = None;
            return None;
        }
        Some((until - now).as_secs_f64())
    }

    pub(super) fn conn_mc_text(&self) -> Option<&str> {
        self.conn_text.as_deref()
    }

    pub(super) fn hide_conn_mc(&mut self) {
        self.conn_text = None;
        self.conn_back_button = false;
    }

    pub(super) fn conn_back_button_visible(&self) -> bool {
        self.conn_back_button
    }

    pub(super) fn poll_login(&mut self) {
        let AuthState::LoggingIn { result, .. } = &self.state else {
            return;
        };
        match result.try_recv() {
            Ok(Ok(account)) => {
                self.conn_text = None;
                self.conn_back_button = false;
                self.state = AuthState::Selecting(account);
            }
            Ok(Err(error)) => {
                if let Some(secs) = parse_kick_seconds(&error.to_string()) {
                    self.kick_until = Some(Instant::now() + Duration::from_secs(secs));
                }
                self.conn_text = Some(error.to_string());
                self.conn_back_button = true;
                self.state = AuthState::LoggedOut;
            }
            Err(mpsc::TryRecvError::Empty) => {}
            Err(mpsc::TryRecvError::Disconnected) => {
                self.conn_text = Some("login stopped before replying".into());
                self.conn_back_button = true;
                self.state = AuthState::LoggedOut;
            }
        }
    }

    pub(super) fn start_login(
        &mut self,
        username: String,
        password: String,
        wake: impl Fn() + Send + 'static,
    ) -> bool {
        let had_session = self.disconnect_current();
        self.credentials = Some((username.clone(), password.clone()));
        self.conn_text = Some("Authenticating Account Info...".into());
        self.conn_back_button = false;
        self.generation += 1;
        let (tx, rx) = mpsc::channel();
        let http = Arc::clone(&self.http);
        let host = self.host.clone();
        self.state = AuthState::LoggingIn { result: rx };
        std::thread::Builder::new()
            .name("mira-lite-login".into())
            .spawn(move || {
                let outcome = api::login(&*http, &host, &username, &password);
                let _ = tx.send(outcome);
                wake();
            })
            .ok();
        had_session
    }

    pub(super) fn logout(&mut self) -> bool {
        self.conn_text = None;
        self.conn_back_button = false;
        self.disconnect_current()
    }

    pub(super) fn shutdown(&mut self) {
        if let AuthState::Connected { handle, .. } =
            std::mem::replace(&mut self.state, AuthState::LoggedOut)
        {
            handle.logout();
            let _ = handle.wait_closed(SHUTDOWN_TIMEOUT);
        }
    }

    fn disconnect_current(&mut self) -> bool {
        let previous = std::mem::replace(&mut self.state, AuthState::LoggedOut);
        if let AuthState::Connected { handle, .. } = previous {
            handle.logout();
            return true;
        }
        false
    }

    pub(super) fn server_selection_ready(&mut self) -> bool {
        self.poll_login();
        matches!(
            self.state,
            AuthState::Selecting(_) | AuthState::Connected { .. }
        )
    }

    pub(super) fn servers(&mut self) -> Value {
        self.poll_login();
        let servers = match &self.state {
            AuthState::Selecting(account) | AuthState::Connected { account, .. } => {
                &account.servers
            }
            _ => return Value::Null,
        };
        Value::List(servers.iter().map(server_row).collect())
    }

    pub(super) fn connect_to(&mut self, server_name: &str) -> ConnectOutcome {
        self.poll_login();
        let account = match &self.state {
            AuthState::Selecting(account) | AuthState::Connected { account, .. } => account.clone(),
            _ => {
                return ConnectOutcome {
                    result: connect_result(
                        "not-ready",
                        "server selection is not ready",
                        Some(server_name),
                        None,
                    ),
                    started: None,
                    had_session: false,
                };
            }
        };
        let wanted = server_name.trim();
        let Some(server) = account
            .servers
            .iter()
            .find(|server| server.name.trim().eq_ignore_ascii_case(wanted))
            .cloned()
        else {
            return ConnectOutcome {
                result: connect_result("not-found", "server not found", Some(wanted), None),
                started: None,
                had_session: false,
            };
        };
        if let Some(refusal) = check_server_access(&account, &server) {
            return ConnectOutcome {
                result: refusal,
                started: None,
                had_session: false,
            };
        }

        let had_session = self.disconnect_current();
        self.generation += 1;
        let generation = self.generation;
        let options = Options {
            trace_packets: true,
            map_cache: Some(self.map_cache.clone()),
            ..Options::default()
        };
        match mira_lite::spawn(Arc::clone(&self.http), &account, server.clone(), options) {
            Ok((handle, events)) => {
                self.conn_text = Some(format!("Connecting to {}...", server.name));
                self.conn_back_button = false;
                self.state = AuthState::Connected {
                    account,
                    server: server.name.clone(),
                    handle,
                    generation,
                    connected_emitted: false,
                };
                ConnectOutcome {
                    result: connect_result("selected", "selected", Some(&server.name), None),
                    started: Some((generation, events)),
                    had_session,
                }
            }
            Err(error) => {
                self.state = AuthState::Selecting(account);
                ConnectOutcome {
                    result: connect_result(
                        "blocked",
                        &format!("couldn't open connection: {error}"),
                        Some(&server.name),
                        Some("other"),
                    ),
                    started: None,
                    had_session,
                }
            }
        }
    }
}

impl Drop for LiteAuth {
    fn drop(&mut self) {
        self.disconnect_current();
    }
}

fn server_row(server: &Server) -> Value {
    bridge::from_json(json!({
        "sName": server.name,
        "sIP": server.host,
        "iPort": server.port,
        "iCount": server.players,
        "iMax": server.capacity,
        "bOnline": u8::from(server.online),
        "bUpg": u8::from(server.members_only),
    }))
}

fn connect_result(
    status: &str,
    message: &str,
    server_name: Option<&str>,
    reason: Option<&str>,
) -> Value {
    let mut map = serde_json::Map::new();
    map.insert("ok".into(), json!(status == "selected"));
    map.insert("status".into(), json!(status));
    map.insert("message".into(), json!(message));
    if let Some(reason) = reason {
        map.insert("reason".into(), json!(reason));
    }
    if let Some(name) = server_name {
        map.insert("serverName".into(), json!(name));
    }
    bridge::from_json(serde_json::Value::Object(map))
}

fn check_server_access(account: &Account, server: &Server) -> Option<Value> {
    if !server.online {
        return Some(connect_result(
            "blocked",
            "server is offline",
            Some(&server.name),
            Some("offline"),
        ));
    }
    if server.full(account.member) {
        return Some(connect_result(
            "blocked",
            "server is full",
            Some(&server.name),
            Some("full"),
        ));
    }
    if server.chat > 0 && account.canned_chat {
        return Some(connect_result(
            "blocked",
            "account is restricted to canned-chat servers",
            Some(&server.name),
            Some("chat-restricted"),
        ));
    }
    if server.chat > 0 && account.age > 0 && account.age < 13 && !account.member {
        return Some(connect_result(
            "blocked",
            "account is not authorized for chat-enabled servers",
            Some(&server.name),
            Some("underage-chat"),
        ));
    }
    if server.members_only && !account.member {
        return Some(connect_result(
            "blocked",
            "account is not authorized for member-only servers",
            Some(&server.name),
            Some("member-only"),
        ));
    }
    if server.capacity % 2 == 1 {
        return Some(connect_result(
            "blocked",
            "server requires the testing game client",
            Some(&server.name),
            Some("test-client-required"),
        ));
    }
    if server.min_level > 0 && account.email_status > 0 && account.email_status <= 2 {
        return Some(connect_result(
            "blocked",
            "server requires a confirmed email address",
            Some(&server.name),
            Some("email-unconfirmed"),
        ));
    }
    None
}

fn parse_kick_seconds(message: &str) -> Option<u64> {
    let lower = message.to_ascii_lowercase();
    if !lower.contains("kicked") && !lower.contains("wait") {
        return None;
    }
    for word in lower.split_whitespace() {
        let digits = word.trim_matches(|c: char| !c.is_ascii_digit());
        if let Ok(secs) = digits.parse::<u64>()
            && (1..=300).contains(&secs)
        {
            return Some(secs);
        }
    }
    None
}
