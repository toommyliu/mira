//! Login and server directory data.

use crate::flex;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::time::Duration;
use url::Host;

#[derive(Clone, PartialEq, Eq)]
pub struct Credentials {
    pub username: String,
    pub password: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[repr(u8)]
pub enum Readiness {
    Offline,
    Connected,
    InWorld,
    Ready,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GameHost(String);

impl GameHost {
    pub fn parse(host: &str) -> Option<Self> {
        let Host::Domain(host) = Host::parse(host).ok()? else {
            return None;
        };
        let host = host.strip_suffix('.').unwrap_or(&host);
        ["aq.com", "artix.com"]
            .into_iter()
            .any(|root| host == root || host.strip_suffix(root).is_some_and(|p| p.ends_with('.')))
            .then(|| Self(host.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Server {
    pub name: String,
    pub players: u32,
    #[serde(rename = "maxPlayers")]
    pub capacity: u32,
    pub online: bool,
    #[serde(rename = "membersOnly")]
    pub members: bool,
    #[serde(skip)]
    pub chat: u32,
    #[serde(skip)]
    pub language: Option<String>,
    #[serde(skip)]
    pub level: i32,
    #[serde(skip)]
    pub ping: Option<Duration>,
    #[serde(skip)]
    pub address: Option<(GameHost, u16)>,
}

impl Server {
    /// The public directory, login response and Flash use the same row shape.
    /// A server without a valid game endpoint can still be shown in the list.
    pub fn parse(row: &Value) -> Option<Self> {
        let name = row["sName"].as_str()?.trim();
        if name.is_empty() {
            return None;
        }
        let flag = |value: &Value| {
            flex::bool(value).unwrap_or_else(|_| flex::int::<_, i64>(value).is_ok_and(|n| n > 0))
        };
        let address = row["sIP"]
            .as_str()
            .and_then(GameHost::parse)
            .zip(flex::int(&row["iPort"]).ok().filter(|port| *port != 0));
        Some(Self {
            name: name.into(),
            players: flex::int(&row["iCount"]).unwrap_or_default(),
            capacity: flex::int(&row["iMax"]).unwrap_or_default(),
            online: flag(&row["bOnline"]),
            members: flag(&row["bUpg"]),
            chat: flex::int(&row["iChat"]).unwrap_or_else(|_| u32::from(flag(&row["iChat"]))),
            language: row["sLang"].as_str().map(str::to_owned),
            level: flex::int(&row["iLevel"]).unwrap_or_default(),
            address,
            ping: None,
        })
    }
}

#[derive(Clone)]
pub struct LastLogin {
    pub credentials: Credentials,
    pub server: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Refusal {
    Full,
    Offline,
    NotFound,
    MembersOnly,
    ChatRestricted,
    EmailUnconfirmed,
    TestClientOnly,
    Other,
}

impl Refusal {
    // Flash returns the reason separately from the selection status.
    const CODES: [(Self, &'static str); 7] = [
        (Self::Full, "full"),
        (Self::Offline, "offline"),
        (Self::MembersOnly, "member-only"),
        (Self::ChatRestricted, "chat-restricted"),
        (Self::ChatRestricted, "underage-chat"),
        (Self::EmailUnconfirmed, "email-unconfirmed"),
        (Self::TestClientOnly, "test-client-required"),
    ];

    pub fn parse(reason: Option<&str>, status: Option<&str>) -> Self {
        if let Some((cause, _)) = Self::CODES.iter().find(|(_, code)| Some(*code) == reason) {
            *cause
        } else if status == Some("not-found") {
            Self::NotFound
        } else {
            Self::Other
        }
    }

    pub fn code(self) -> Option<&'static str> {
        Self::CODES
            .into_iter()
            .find(|(cause, _)| *cause == self)
            .map(|(_, code)| code)
    }
}

pub enum LoginFailure {
    Unreadable,
    Invalid,
    Rejected(Option<String>),
}

#[derive(Deserialize)]
struct Grant {
    #[serde(rename = "unm")]
    name: Option<String>,
    #[serde(rename = "sMsg")]
    message: Option<String>,
    #[serde(rename = "bSuccess", default, deserialize_with = "flex::bool")]
    success: bool,
    #[serde(rename = "sToken", default)]
    token: String,
    #[serde(rename = "iUpgDays", default, deserialize_with = "flex::opt_int")]
    days: Option<i64>,
    #[serde(rename = "iUpg", default, deserialize_with = "flex::int")]
    upgrade: i64,
    #[serde(rename = "bCCOnly", default, deserialize_with = "flex::bool")]
    canned: bool,
    #[serde(rename = "iAge", default, deserialize_with = "flex::opt_int")]
    age: Option<i32>,
    #[serde(rename = "iEmailStatus", default, deserialize_with = "flex::opt_int")]
    email: Option<i32>,
}

pub struct Account {
    pub credentials: Credentials,
    grant: Grant,
    pub servers: Vec<Server>,
}

impl Account {
    pub fn character(&self) -> &str {
        self.grant
            .name
            .as_deref()
            .unwrap_or(&self.credentials.username)
    }

    pub fn token(&self) -> &str {
        &self.grant.token
    }

    pub fn host(&self, name: &str) -> Option<&str> {
        self.servers
            .iter()
            .find(|server| server.name == name)
            .and_then(|server| server.address.as_ref().map(|(host, _)| host.as_str()))
    }

    pub fn select(&self, name: &str) -> Result<&Server, (Refusal, &'static str)> {
        let Some(server) = self
            .servers
            .iter()
            .find(|s| s.name.eq_ignore_ascii_case(name.trim()))
        else {
            return Err((Refusal::NotFound, "Server not found"));
        };
        let member = self
            .grant
            .days
            .map_or(self.grant.upgrade > 0, |days| days >= 0);
        let (reason, message) = if !server.online {
            (Refusal::Offline, "Server is offline")
        } else if server.players >= server.capacity {
            (Refusal::Full, "Server is full")
        } else if server.chat > 0 && self.grant.canned {
            (
                Refusal::ChatRestricted,
                "This account requires a canned-chat server",
            )
        } else if server.chat > 0 && self.grant.age.is_some_and(|age| age < 13) && !member {
            (
                Refusal::ChatRestricted,
                "This account cannot join chat-enabled servers",
            )
        } else if server.members && !member {
            (Refusal::MembersOnly, "This server requires membership")
        } else if server.capacity % 2 == 1 {
            (
                Refusal::TestClientOnly,
                "This server requires the test client",
            )
        } else if server.level > 0 && self.grant.email.is_some_and(|status| status <= 2) {
            (
                Refusal::EmailUnconfirmed,
                "This server requires a confirmed email address",
            )
        } else {
            return Ok(server);
        };
        Err((reason, message))
    }

    pub fn from_login(credentials: Credentials, bytes: &[u8]) -> Result<Self, LoginFailure> {
        #[derive(Deserialize)]
        struct Reply {
            login: Option<Grant>,
            #[serde(rename = "sMsg")]
            message: Option<String>,
            #[serde(default)]
            servers: Vec<Value>,
        }
        let reply: Reply = serde_json::from_slice(bytes).map_err(|error| {
            tracing::debug!(
                line = error.line(),
                column = error.column(),
                bytes = bytes.len(),
                "unreadable login response"
            );
            LoginFailure::Unreadable
        })?;
        let Some(mut grant) = reply.login else {
            return Err(LoginFailure::Rejected(reply.message));
        };
        if !grant.success || grant.token.is_empty() {
            return Err(LoginFailure::Rejected(grant.message.or(reply.message)));
        }
        grant.name = grant
            .name
            .filter(|name| !name.is_empty())
            .map(|name| name.to_lowercase());
        if [
            grant.name.as_deref().unwrap_or(&credentials.username),
            &grant.token,
        ]
        .iter()
        .any(|part| part.contains("]]>") || part.contains('\0'))
        {
            return Err(LoginFailure::Invalid);
        }
        Ok(Account {
            credentials,
            grant,
            servers: reply.servers.iter().filter_map(Server::parse).collect(),
        })
    }
}
