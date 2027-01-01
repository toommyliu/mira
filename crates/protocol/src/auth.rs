use std::net::{Ipv4Addr, SocketAddr};
use std::time::Duration;
use std::{fmt, io};

use reqwest::header::{HeaderValue, USER_AGENT};
use reqwest::{Client, RequestBuilder, StatusCode};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::Mutex;
use url::Url;

use crate::flex;
use crate::swf_scan::{self, MAX_SWF_BYTES, SwfError};
use crate::world::BankSnapshot;

pub const DEFAULT_BASE_URL: &str = "https://game.aq.com/game/";
pub const SERVERS_PATH: &str = "api/data/servers";
pub const PLAYER_USER_AGENT: &str = "Ruffle/0.7.1 (https://ruffle.rs)";
pub(crate) const MEMBERSHIP_REQUIRED: &str = "Membership required";

#[derive(Clone)]
pub struct Token(pub(crate) String);

impl fmt::Debug for Token {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Token(<redacted>)")
    }
}

#[derive(Debug, Clone)]
pub struct LoginTicket {
    pub username: String,
    pub token: Token,
    pub member: bool,
    pub age: Option<u32>,
    pub canned_chat_only: bool,
    pub email_status: Option<i32>,
    pub servers: Vec<ServerInfo>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct ServerInfo {
    #[serde(rename = "sName")]
    pub name: String,
    #[serde(rename = "sIP")]
    pub host: String,
    #[serde(rename = "iPort", deserialize_with = "flex::int")]
    pub port: u16,
    #[serde(rename = "iCount", default, deserialize_with = "flex::int")]
    pub players: u32,
    #[serde(rename = "iMax", default, deserialize_with = "flex::int")]
    pub capacity: u32,
    #[serde(rename = "bOnline", default, deserialize_with = "flex::bool")]
    pub online: bool,
    #[serde(rename = "bUpg", default, deserialize_with = "flex::bool")]
    pub members_only: bool,
    #[serde(rename = "iChat", default, deserialize_with = "flex::int")]
    pub chat: i32,
    #[serde(rename = "iLevel", default, deserialize_with = "flex::int")]
    pub level: i32,
}

impl ServerInfo {
    pub fn full_for(&self, member: bool) -> bool {
        let limit = if member {
            self.capacity.saturating_add(1000)
        } else {
            self.capacity
        };
        self.capacity > 0 && self.players >= limit
    }

    pub fn refusal(&self, member: bool) -> Option<ServerRefusal> {
        if !self.online {
            Some(ServerRefusal::Offline)
        } else if self.members_only && !member {
            Some(ServerRefusal::MembersOnly)
        } else if self.full_for(member) {
            Some(ServerRefusal::Full)
        } else {
            None
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServerRefusal {
    Offline,
    MembersOnly,
    Full,
}

impl ServerRefusal {
    pub fn message(self) -> &'static str {
        match self {
            Self::Offline => "Server is offline",
            Self::MembersOnly => MEMBERSHIP_REQUIRED,
            Self::Full => "Server is full",
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum AuthError {
    #[error("login rejected: {0}")]
    Rejected(String),
    #[error("request failed: {0}")]
    Transport(#[from] reqwest::Error),
    #[error("HTTP {0}")]
    HttpStatus(StatusCode),
    #[error("invalid game URL: {0}")]
    Url(#[from] url::ParseError),
    #[error("{0}")]
    Invalid(&'static str),
    #[error(transparent)]
    Swf(#[from] SwfError),
}

impl AuthError {
    pub fn retryable(&self) -> bool {
        matches!(
            self,
            Self::Transport(_) | Self::HttpStatus(_) | Self::Invalid(_)
        )
    }
}

async fn download(
    request: RequestBuilder,
    limit: usize,
    seconds: u64,
) -> Result<Vec<u8>, AuthError> {
    let mut response = request
        .header(USER_AGENT, PLAYER_USER_AGENT)
        .timeout(Duration::from_secs(seconds))
        .send()
        .await?;
    if !response.status().is_success() {
        return Err(AuthError::HttpStatus(response.status()));
    }
    let size = response.content_length().unwrap_or_default();
    let too_large = || AuthError::Invalid("response exceeds size limit");
    if size > limit as u64 {
        return Err(too_large());
    }
    let mut bytes = Vec::with_capacity(size as usize);
    while let Some(chunk) = response.chunk().await? {
        if chunk.len() > limit - bytes.len() {
            return Err(too_large());
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

async fn json(request: RequestBuilder) -> Result<Value, AuthError> {
    let body = download(request, 1024 * 1024, 15).await?;
    serde_json::from_slice(&body).map_err(|_| AuthError::Invalid("invalid JSON response"))
}

pub fn decode_servers(rows: &[Value]) -> impl Iterator<Item = ServerInfo> {
    rows.iter()
        .filter_map(|row| ServerInfo::deserialize(row).ok())
        .filter(|s| s.port != 0 && !s.host.trim().is_empty() && !s.name.trim().is_empty())
}

fn nonce() -> Result<u32, AuthError> {
    let mut bytes = [0; 4];
    getrandom::getrandom(&mut bytes).map_err(|_| AuthError::Invalid("no random source"))?;
    Ok(u32::from_ne_bytes(bytes))
}

pub async fn login(
    http: &Client,
    base_url: &Url,
    username: &str,
    password: &str,
) -> Result<LoginTicket, AuthError> {
    let url = base_url.join(&format!("api/login/now?ran=0.{}", nonce()?))?;
    let request = http
        .post(url)
        .form(&[("user", username), ("pass", password), ("option", "1")]);
    let reply = match json(request).await {
        Err(AuthError::HttpStatus(status @ StatusCode::UNAUTHORIZED)) => {
            return Err(AuthError::Rejected(status.to_string()));
        }
        result => result?,
    };
    let grant = reply
        .get("login")
        .filter(|v| v.is_object())
        .unwrap_or(&reply);
    let success =
        flex::bool(&grant["bSuccess"]).map_err(|_| AuthError::Invalid("invalid login status"))?;
    if !success {
        let message = grant["sMsg"]
            .as_str()
            .or_else(|| reply["sMsg"].as_str())
            .unwrap_or("Login refused");
        return Err(AuthError::Rejected(message.into()));
    }
    let token = grant["sToken"]
        .as_str()
        .filter(|token| !token.trim().is_empty())
        .ok_or(AuthError::Invalid("missing login token"))?;
    let member = match flex::int::<_, i64>(&grant["iUpgDays"]) {
        Ok(days) => days >= 0,
        Err(_) => flex::int::<_, i64>(&grant["iUpg"]).unwrap_or_default() > 0,
    };
    Ok(LoginTicket {
        username: grant["unm"]
            .as_str()
            .filter(|name| !name.is_empty())
            .unwrap_or(username)
            .into(),
        token: Token(token.into()),
        member,
        age: flex::int(&grant["iAge"]).ok(),
        canned_chat_only: flex::bool(&grant["bCCOnly"]).unwrap_or_default(),
        email_status: flex::int(&grant["iEmailStatus"]).ok(),
        servers: reply["servers"]
            .as_array()
            .map_or_else(Vec::new, |rows| decode_servers(rows).collect()),
    })
}

pub(crate) async fn fetch_bank(
    http: &Client,
    base_url: &Url,
    char_id: i64,
    token: &Token,
) -> Result<BankSnapshot, AuthError> {
    let url = base_url.join(&format!("api/char/bank?v=0.{}", nonce()?))?;
    let mut token =
        HeaderValue::from_str(&token.0).map_err(|_| AuthError::Invalid("invalid token header"))?;
    token.set_sensitive(true);
    let request = http
        .post(url)
        .header("ccid", char_id.to_string())
        .header("token", token)
        .form(&[("layout", r#"{"cat":"all"}"#)]);
    let bytes = download(request, 8 * 1024 * 1024, 30).await?;
    tokio::task::spawn_blocking(move || serde_json::from_slice(&bytes))
        .await
        .map_err(|_| AuthError::Invalid("bank decoding failed"))?
        .map_err(|_| AuthError::Invalid("invalid bank response"))
}

pub async fn fetch_servers(http: &Client, base_url: &Url) -> Result<Vec<ServerInfo>, AuthError> {
    let reply = json(http.get(base_url.join(SERVERS_PATH)?)).await?;
    let rows = reply
        .as_array()
        .ok_or(AuthError::Invalid("invalid server list"))?;
    Ok(decode_servers(rows).collect())
}

pub async fn resolve_server_addr(host: &str, port: u16) -> io::Result<SocketAddr> {
    if let Ok(ip) = host.parse::<Ipv4Addr>() {
        return Ok(SocketAddr::from((ip, port)));
    }
    tokio::net::lookup_host((host, port))
        .await?
        .min_by_key(SocketAddr::is_ipv6)
        .ok_or_else(|| io::Error::new(io::ErrorKind::AddrNotAvailable, "no server addresses"))
}

pub(crate) async fn fetch_swf<T: Send + 'static>(
    http: &Client,
    url: Url,
    scan: fn(&[u8]) -> Result<T, SwfError>,
) -> Result<T, AuthError> {
    let bytes = download(http.get(url), MAX_SWF_BYTES, 60).await?;
    tokio::task::spawn_blocking(move || scan(&bytes))
        .await
        .map_err(|_| AuthError::Invalid("SWF scan failed"))?
        .map_err(AuthError::Swf)
}

#[derive(Default)]
pub struct VersionCache(Mutex<Option<(Url, String)>>);

pub async fn fetch_game_version(
    http: &Client,
    base_url: &Url,
    cache: &VersionCache,
) -> Result<String, AuthError> {
    let data = json(http.get(base_url.join("api/data/gameversion")?)).await?;
    let file = data["sFile"]
        .as_str()
        .filter(|s| swf_scan::valid_game_filename(s))
        .ok_or(AuthError::Invalid("invalid game filename"))?;
    let url = base_url.join(&format!("gamefiles/{file}"))?;
    let mut cached = cache.0.lock().await;
    if let Some((key, version)) = &*cached
        && *key == url
    {
        return Ok(version.clone());
    }
    let version = fetch_swf(http, url.clone(), swf_scan::extract_game_version).await?;
    *cached = Some((url, version.clone()));
    Ok(version)
}
