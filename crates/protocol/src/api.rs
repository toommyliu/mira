use std::{
    net::Ipv4Addr,
    num::NonZeroUsize,
    sync::{Arc, Mutex},
    time::Duration,
};

use lru::LruCache;
use reqwest::{Client, RequestBuilder, StatusCode, header};
use serde::{Deserialize, Deserializer};
use tokio::sync::OnceCell;
use url::Host;

use crate::{Credentials, MAX_MAP, MapFile, Server, flex, wire::MAX_FRAME};

pub const USER_AGENT: &str = "Ruffle/0.7.1 (https://ruffle.rs)";
pub const VERSION_CHECK: &[u8] =
    b"<msg t='sys'><body action='verChk' r='0'><ver v='157' /></body></msg>\0";

#[derive(Debug, Clone, Copy, thiserror::Error, PartialEq, Eq)]
pub enum Error {
    #[error("the server rejected the login")]
    Rejected,
    #[error("the account signed in elsewhere")]
    MultiLogin,
    #[error("the server requires a {0} second break before reconnecting")]
    Kicked(u32),
    #[error("the game version was rejected")]
    Version,
    #[error("the server is unavailable")]
    Unavailable,
    #[error("the server is full")]
    ServerFull,
    #[error("the server requires membership")]
    MembersOnly,
    #[error("the server wasn't found")]
    UnknownServer,
    #[error("the connection closed")]
    Closed,
    #[error("the request timed out")]
    Timeout,
    #[error("the server sent an invalid response")]
    Invalid,
    #[error("the game request failed")]
    Request,
    #[error("the action is unavailable")]
    Action,
    #[error("the outgoing queue is full")]
    Full,
    #[error(transparent)]
    Packet(#[from] crate::wire::Error),
}

impl Error {
    pub fn retryable(&self) -> bool {
        matches!(
            self,
            Self::Closed
                | Self::Timeout
                | Self::Request
                | Self::ServerFull
                | Self::Unavailable
                | Self::Kicked(_)
        )
    }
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

impl Server {
    pub fn full(&self) -> bool {
        self.capacity != 0 && self.players >= self.capacity
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn sample(name: &str, players: u32, capacity: u32, ping: u64) -> Self {
        Self {
            name: name.into(),
            players,
            capacity,
            online: true,
            members: false,
            ping: Some(Duration::from_millis(ping)),
            address: None,
        }
    }
}

pub fn servers<'de, D: Deserializer<'de>>(input: D) -> Result<Vec<Server>, D::Error> {
    #[derive(Deserialize)]
    struct Row {
        #[serde(rename = "sName", default, deserialize_with = "flex::text")]
        name: String,
        #[serde(rename = "sIP", default, deserialize_with = "flex::text")]
        host: String,
        #[serde(rename = "iPort", default, deserialize_with = "flex::integer")]
        port: Option<u16>,
        #[serde(rename = "iCount", default, deserialize_with = "flex::integer")]
        players: Option<u32>,
        #[serde(rename = "iMax", default, deserialize_with = "flex::integer")]
        capacity: Option<u32>,
        #[serde(rename = "bOnline", default, deserialize_with = "flex::flag")]
        online: bool,
        #[serde(rename = "bUpg", default, deserialize_with = "flex::flag")]
        members: bool,
    }
    Ok(Vec::<Row>::deserialize(input)?
        .into_iter()
        .filter_map(|row| {
            let name = row.name.trim();
            // Only a server roster from the game API may supply an IP literal.
            let host = GameHost::parse(&row.host).or_else(|| {
                row.host
                    .parse::<Ipv4Addr>()
                    .ok()
                    .map(|ip| GameHost(ip.to_string()))
            });
            (!name.is_empty()).then(|| Server {
                name: name.into(),
                players: row.players.unwrap_or_default(),
                capacity: row.capacity.unwrap_or_default(),
                online: row.online,
                members: row.members,
                ping: None,
                address: host.zip(row.port.filter(|p| *p != 0)),
            })
        })
        .collect())
}

type Maps = LruCache<String, Arc<OnceCell<Arc<MapFile>>>>;

#[derive(Clone)]
pub struct Api {
    http: Client,
    origin: String,
    maps: Arc<Mutex<Maps>>,
}

pub struct Account {
    pub username: String,
    pub servers: Vec<Server>,
    pub member: bool,
    pub(crate) token: String,
    pub(crate) api: Api,
}

impl Api {
    pub fn new(http: Client) -> Self {
        Self {
            http,
            origin: "https://game.aq.com".into(),
            maps: Arc::new(Mutex::new(LruCache::new(NonZeroUsize::new(64).unwrap()))),
        }
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn loopback(port: u16) -> Self {
        Self {
            origin: format!("http://127.0.0.1:{port}"),
            ..Self::new(Client::builder().no_proxy().build().unwrap())
        }
    }

    pub async fn login(&self, credentials: &Credentials) -> Result<Account, Error> {
        #[derive(Deserialize)]
        struct Reply {
            login: Option<Grant>,
            #[serde(default, deserialize_with = "servers")]
            servers: Vec<Server>,
        }
        #[derive(Deserialize)]
        struct Grant {
            #[serde(rename = "bSuccess", default, deserialize_with = "flex::flag")]
            success: bool,
            #[serde(rename = "sToken", default, deserialize_with = "flex::text")]
            token: String,
            #[serde(rename = "iUpgDays", default, deserialize_with = "flex::integer")]
            days: Option<i32>,
        }
        let user = credentials.username.trim();
        let request = self
            .http
            .post(format!("{}/game/api/login/now", self.origin))
            .form(&[
                ("user", user),
                ("pass", credentials.password.as_str()),
                ("option", "1"),
            ]);
        let bytes = fetch(request, MAX_FRAME).await?;
        let reply: Reply = serde_json::from_slice(&bytes).map_err(|_| Error::Invalid)?;
        let grant = reply
            .login
            .filter(|g| g.success && !g.token.is_empty())
            .ok_or(Error::Rejected)?;
        Ok(Account {
            username: user.into(),
            token: grant.token,
            member: grant.days.is_some_and(|n| n >= 0),
            servers: reply.servers,
            api: self.clone(),
        })
    }

    pub async fn map(&self, file: &str) -> Result<Arc<MapFile>, Error> {
        let file = file.trim_start_matches('/');
        if file.is_empty()
            || file.contains(['?', '#', '%', '\\'])
            || file.split('/').any(|s| matches!(s, "" | "." | ".."))
        {
            return Err(Error::Invalid);
        }
        let entry = self
            .maps
            .lock()
            .unwrap()
            .get_or_insert_ref(file, Arc::default)
            .clone();
        let map = entry
            .get_or_try_init(|| async {
                let request = self
                    .http
                    .get(format!("{}/game/gamefiles/maps/{file}", self.origin));
                let bytes = fetch(request, MAX_MAP).await?;
                tokio::task::spawn_blocking(move || MapFile::parse(&bytes))
                    .await
                    .ok()
                    .flatten()
                    .map(Arc::new)
                    .ok_or(Error::Invalid)
            })
            .await?;
        Ok(map.clone())
    }
}

impl Account {
    pub(crate) async fn bank(&self, char_id: i32) -> Result<Vec<u8>, Error> {
        let request = self
            .api
            .http
            .post(format!("{}/game/api/char/bank", self.api.origin))
            .header("ccid", char_id.to_string())
            .header("token", &self.token)
            .form(&[("layout", r#"{"cat":"all"}"#)]);
        fetch(request, MAX_FRAME).await
    }
}

async fn fetch(request: RequestBuilder, cap: usize) -> Result<Vec<u8>, Error> {
    let mut response = request
        .header(header::USER_AGENT, USER_AGENT)
        .timeout(Duration::from_secs(30))
        .send()
        .await
        .map_err(|_| Error::Request)?;
    match response.status() {
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => return Err(Error::Rejected),
        status if !status.is_success() => return Err(Error::Request),
        _ => {}
    }
    if response.content_length().is_some_and(|n| n > cap as u64) {
        return Err(Error::Invalid);
    }
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| Error::Request)? {
        if chunk.len() > cap - body.len() {
            return Err(Error::Invalid);
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}
