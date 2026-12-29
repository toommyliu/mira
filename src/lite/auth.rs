use std::rc::Rc;

use futures::future::abortable;
use mira_protocol::{
    auth::{self, AuthError, LoginTicket, ServerInfo, ServerRefusal},
    map_cache::MapCache,
    session::SessionHandle,
};

use super::{Connection, ProtocolBackend, Result, Session, field, list, object};
use crate::{
    bridge::{AuthBackend, BridgeError, Value},
    domain::{Readiness, auth::Credentials, same_name},
};

#[derive(Default)]
pub(super) enum Login {
    #[default]
    Offline,
    Pending,
    Failed(BridgeError),
    Selecting(Rc<LoginTicket>),
    Selected(Rc<LoginTicket>),
    Kicked {
        until: i64,
    },
}

impl Session {
    fn run_login(&self, task: impl Future<Output = ()> + 'static) {
        let (task, cancel) = abortable(task);
        if let Some(previous) = self.task.replace(Some(cancel)) {
            previous.abort();
        }
        self.executor.spawn_local(async move {
            let _ = task.await;
        });
    }

    fn disconnect(self: &Rc<Self>) {
        if let Some(task) = self.task.take() {
            task.abort();
        }
        if let Some(link) = self.connection.take() {
            link.client.reset();
            link.handle.close();
            self.closing.replace(Some(link.handle.clone()));
            if link.readiness.get() != Readiness::Offline {
                let session = self.clone();
                self.executor
                    .spawn_local(async move { session.status("OnConnectionLost") });
            }
        }
    }

    async fn connect(self: &Rc<Self>, ticket: Rc<LoginTicket>, server: ServerInfo) {
        let old = self.closing.borrow().clone();
        if let Some(old) = old {
            old.close();
            old.closed().await;
            self.closing.take();
        }
        let resources = &self.resources;
        let version =
            match auth::fetch_game_version(&self.http, &resources.base_url, &resources.version)
                .await
            {
                Ok(version) => version,
                Err(e) => {
                    self.login.replace(Login::Failed(BridgeError::Threw {
                        callback: "auth.connectTo",
                        message: e.to_string(),
                    }));
                    self.status("OnConnectionFailed");
                    return;
                }
            };
        let (handle, events) = SessionHandle::connect(
            &ticket,
            &server,
            version,
            resources
                .maps
                .get_or_init(|| MapCache::new(self.http.clone(), resources.base_url.clone()))
                .clone(),
            resources.clock.clone(),
        );
        let link = Rc::new(Connection::new(handle, server.name));
        self.connection.replace(Some(link.clone()));
        self.pump(link, events).await;
    }
}

fn refusal(ticket: &LoginTicket, server: &ServerInfo) -> Option<(&'static str, &'static str)> {
    if let Some(reason) = server.refusal(ticket.member) {
        let code = match reason {
            ServerRefusal::Offline => "offline",
            ServerRefusal::MembersOnly => "member-only",
            ServerRefusal::Full => "full",
        };
        return Some((code, reason.message()));
    }
    if server.chat > 0 && ticket.canned_chat_only {
        return Some((
            "chat-restricted",
            "account is restricted to canned-chat servers",
        ));
    }
    if server.chat > 0 && !ticket.member && ticket.age.is_some_and(|age| age < 13) {
        return Some((
            "underage-chat",
            "account is not authorized for chat-enabled servers",
        ));
    }
    if !server.capacity.is_multiple_of(2) {
        return Some((
            "test-client-required",
            "server requires the testing game client",
        ));
    }
    if server.level > 0 && ticket.email_status.is_some_and(|status| status <= 2) {
        return Some((
            "email-unconfirmed",
            "server requires a confirmed email address",
        ));
    }
    None
}

impl AuthBackend for ProtocolBackend<'_> {
    fn login(&self, username: String, password: String) -> Result<()> {
        let session = self.session.clone();
        session.disconnect();
        let credentials = Credentials { username, password };
        session.credentials.replace(Some(credentials.clone()));
        session.login.replace(Login::Pending);
        self.session.run_login(async move {
            let result = auth::login(
                &session.http,
                &session.resources.base_url,
                &credentials.username,
                &credentials.password,
            )
            .await;
            session.login.replace(match result {
                Ok(ticket) => Login::Selecting(Rc::new(ticket)),
                Err(AuthError::Rejected(message)) => {
                    Login::Failed(BridgeError::LoginRejected(message))
                }
                Err(e) => Login::Failed(BridgeError::Threw {
                    callback: "auth.login",
                    message: e.to_string(),
                }),
            });
        });
        Ok(())
    }

    fn logout(&self) -> Result<()> {
        self.session.disconnect();
        if !self.is_temporarily_kicked()? {
            self.session.login.replace(Login::Offline);
        }
        Ok(())
    }

    fn is_server_selection_shown(&self) -> Result<bool> {
        let mut login = self.session.login.borrow_mut();
        match &*login {
            Login::Selecting(_) => Ok(true),
            Login::Failed(error) => {
                let error = error.clone();
                *login = Login::Offline;
                Err(error)
            }
            _ => Ok(false),
        }
    }

    fn connect_to(&self, name: String) -> Result<Value> {
        let ticket = match &*self.session.login.borrow() {
            Login::Selecting(ticket) => ticket.clone(),
            _ => {
                return Ok(object([
                    field("ok", false),
                    field("status", "not-ready"),
                    field("message", "server selection is not ready"),
                ]));
            }
        };
        let Some(server) = ticket
            .servers
            .iter()
            .find(|s| same_name(&s.name, &name))
            .cloned()
        else {
            return Ok(object([
                field("ok", false),
                field("status", "not-found"),
                field("message", "server was not found"),
            ]));
        };
        if let Some((reason, message)) = refusal(&ticket, &server) {
            return Ok(object([
                field("ok", false),
                field("status", "blocked"),
                field("reason", reason),
                field("message", message),
                field("serverName", server.name.clone()),
            ]));
        }
        let selected = object([
            field("ok", true),
            field("status", "selected"),
            field("message", "server selected"),
            field("serverName", server.name.clone()),
        ]);
        self.session.login.replace(Login::Selected(ticket.clone()));
        let session = self.session.clone();
        self.session
            .run_login(async move { session.connect(ticket, server).await });
        Ok(selected)
    }

    fn get_servers(&self) -> Result<Value> {
        let login = self.session.login.borrow();
        let (Login::Selecting(ticket) | Login::Selected(ticket)) = &*login else {
            return Ok(Value::Null);
        };
        Ok(list(ticket.servers.iter().map(|s| {
            object([
                field("sName", s.name.clone()),
                field("sIP", s.host.clone()),
                field("iPort", s.port),
                field("iCount", s.players),
                field("iMax", s.capacity),
                field("bOnline", s.online),
                field("bUpg", s.members_only),
                field("iChat", s.chat),
                field("iLevel", s.level),
            ])
        })))
    }

    fn get_connection_dialog(&self) -> Result<Option<String>> {
        Ok(None)
    }

    fn get_current_server(&self) -> Result<Option<String>> {
        Ok(self
            .session
            .connection
            .borrow()
            .as_ref()
            .map(|link| link.server.clone()))
    }

    fn get_username(&self) -> Result<Option<String>> {
        Ok(self
            .session
            .credentials
            .borrow()
            .as_ref()
            .map(|c| c.username.clone()))
    }

    fn get_password(&self) -> Result<Option<String>> {
        Ok(self
            .session
            .credentials
            .borrow()
            .as_ref()
            .map(|c| c.password.clone()))
    }

    fn is_logged_in(&self) -> Result<bool> {
        Ok(self.session.readiness() != Readiness::Offline)
    }

    fn get_kick_seconds(&self) -> Result<f64> {
        Ok(match *self.session.login.borrow() {
            Login::Kicked { until } => {
                (until.saturating_sub(self.session.now()).max(0) as f64 / 1000.).ceil()
            }
            _ => 0.,
        })
    }

    fn is_temporarily_kicked(&self) -> Result<bool> {
        Ok(self.get_kick_seconds()? > 0.)
    }
}
