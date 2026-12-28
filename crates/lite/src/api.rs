use std::fmt;
use std::time::{SystemTime, UNIX_EPOCH};

use mira_protocol::flex;
use serde::Deserialize;
use serde_json::Value;

pub const DEFAULT_HOST: &str = "https://game.aq.com";
const MEMBER_CAPACITY_BONUS: u32 = 1000;

#[derive(Debug, Clone, Deserialize)]
pub struct Server {
    #[serde(rename = "sName")]
    pub name: String,
    #[serde(rename = "sIP")]
    pub host: String,
    #[serde(rename = "iPort", deserialize_with = "flex::int")]
    pub port: u16,
    #[serde(rename = "iCount", deserialize_with = "flex::int", default)]
    pub players: u32,
    #[serde(rename = "iMax", deserialize_with = "flex::int", default)]
    pub capacity: u32,
    #[serde(rename = "bOnline", deserialize_with = "flex::bool", default)]
    pub online: bool,
    #[serde(rename = "bUpg", deserialize_with = "flex::bool", default)]
    pub members_only: bool,
    #[serde(rename = "iChat", deserialize_with = "flex::int", default)]
    pub chat: u8,
    #[serde(rename = "iLevel", deserialize_with = "flex::int", default)]
    pub min_level: u32,
}

impl Server {
    pub fn full(&self, member: bool) -> bool {
        if self.capacity == 0 {
            return false;
        }
        let cap = if member {
            self.capacity.saturating_add(MEMBER_CAPACITY_BONUS)
        } else {
            self.capacity
        };
        self.players >= cap
    }

    pub fn refusal(&self, member: bool) -> Option<&'static str> {
        if self.members_only && !member {
            Some("is for members only")
        } else if !self.online {
            Some("is offline")
        } else if self.full(member) {
            Some("is full")
        } else {
            None
        }
    }
}

#[derive(Clone)]
pub struct Token(String);

impl Token {
    pub fn new(token: String) -> Token {
        Token(token)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Token {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Token(<redacted>)")
    }
}

#[derive(Debug, Clone)]
pub struct Account {
    pub username: String,
    pub token: Token,
    pub member: bool,
    pub canned_chat: bool,
    pub age: u32,
    pub email_status: u32,
    pub servers: Vec<Server>,
    pub api: String,
}

#[derive(Debug, thiserror::Error)]
pub enum ApiError {
    #[error("{0}")]
    Http(String),
    #[error("{0}")]
    Parse(String),
    #[error("login rejected: {0}")]
    Rejected(String),
    #[error("{0}")]
    NoServer(String),
}

pub trait HttpClient: Send + Sync {
    fn get_bytes(&self, url: &str) -> Result<Vec<u8>, ApiError>;

    fn post_form(
        &self,
        url: &str,
        headers: &[(&str, &str)],
        form: &[(&str, &str)],
    ) -> Result<String, ApiError>;

    fn get_text(&self, url: &str) -> Result<String, ApiError> {
        let bytes = self.get_bytes(url)?;
        String::from_utf8(bytes)
            .map_err(|e| ApiError::Parse(format!("response was not valid UTF-8: {e}")))
    }
}

pub fn api_base(host: &str) -> String {
    format!("{}/game/api", host.trim_end_matches('/'))
}

pub fn servers(http: &dyn HttpClient, host: &str) -> Result<Vec<Server>, ApiError> {
    let url = format!("{}/data/servers", api_base(host));
    let body = http.get_text(&url)?;
    parse_servers(&body)
}

pub fn login(
    http: &dyn HttpClient,
    host: &str,
    username: &str,
    password: &str,
) -> Result<Account, ApiError> {
    login_at(http, &api_base(host), username, password)
}

pub fn login_at(
    http: &dyn HttpClient,
    base: &str,
    username: &str,
    password: &str,
) -> Result<Account, ApiError> {
    let base = base.trim_end_matches('/');
    let url = format!("{base}/login/now?ran={}", cache_buster());
    let body = http.post_form(
        &url,
        &[("artixmode", "launcher")],
        &[("user", username), ("pass", password), ("option", "1")],
    )?;
    parse_login(base, username, &body)
}

pub fn map_file(http: &dyn HttpClient, account: &Account, file: &str) -> Result<Vec<u8>, ApiError> {
    let url = map_file_url(&account.api, file)?;
    http.get_bytes(&url)
}

pub fn map_file_url(api: &str, file: &str) -> Result<String, ApiError> {
    let relative = file.trim_start_matches('/');
    if relative.is_empty() || relative.split('/').any(|seg| seg.is_empty() || seg == "..") {
        return Err(ApiError::Parse(format!("invalid map file path: {file:?}")));
    }
    Ok(format!(
        "{}/gamefiles/maps/{relative}",
        api.trim_end_matches("/api")
    ))
}

pub fn bank(
    http: &dyn HttpClient,
    account: &Account,
    char_id: i64,
) -> Result<Vec<Value>, ApiError> {
    let url = format!("{}/char/bank?v={}", account.api, cache_buster());
    let ccid = char_id.to_string();
    let body = http.post_form(
        &url,
        &[("ccid", &ccid), ("token", account.token.as_str())],
        &[("layout", r#"{"cat":"all"}"#)],
    )?;
    parse_bank(&body)
}

pub fn parse_servers(body: &str) -> Result<Vec<Server>, ApiError> {
    serde_json::from_str(body).map_err(|e| ApiError::Parse(format!("unreadable server list: {e}")))
}

pub fn parse_bank(body: &str) -> Result<Vec<Value>, ApiError> {
    serde_json::from_str(body).map_err(|e| ApiError::Parse(format!("unreadable bank: {e}")))
}

pub fn parse_login(base: &str, username: &str, body: &str) -> Result<Account, ApiError> {
    #[derive(Deserialize)]
    struct Reply {
        login: Option<Grant>,
        #[serde(default)]
        servers: Vec<Server>,
        #[serde(rename = "sMsg")]
        message: Option<String>,
    }
    #[derive(Deserialize)]
    struct Grant {
        #[serde(rename = "bSuccess", deserialize_with = "flex::bool", default)]
        ok: bool,
        #[serde(rename = "sToken", default)]
        token: String,
        #[serde(rename = "iUpgDays", deserialize_with = "flex::opt_int", default)]
        member_days: Option<i64>,
        #[serde(rename = "bCCOnly", deserialize_with = "flex::bool", default)]
        canned_chat: bool,
        #[serde(rename = "iAge", deserialize_with = "flex::int", default)]
        age: u32,
        #[serde(rename = "iEmailStatus", deserialize_with = "flex::int", default)]
        email_status: u32,
        #[serde(rename = "sMsg")]
        message: Option<String>,
    }
    let reply: Reply = serde_json::from_str(body)
        .map_err(|e| ApiError::Parse(format!("unreadable login reply: {e}")))?;
    match reply.login {
        Some(grant) if grant.ok && !grant.token.is_empty() => Ok(Account {
            username: username.to_owned(),
            token: Token(grant.token),
            member: grant.member_days.is_some_and(|days| days >= 0),
            canned_chat: grant.canned_chat,
            age: grant.age,
            email_status: grant.email_status,
            servers: reply.servers,
            api: base.to_owned(),
        }),
        grant => Err(ApiError::Rejected(
            grant
                .and_then(|g| g.message)
                .or(reply.message)
                .unwrap_or_else(|| "no token in the reply".into()),
        )),
    }
}

fn cache_buster() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.subsec_nanos());
    format!("0.{nanos:09}")
}

impl Account {
    pub fn pick_server(&self, name: &str) -> Result<&Server, ApiError> {
        let Some(server) = self
            .servers
            .iter()
            .find(|s| s.name.eq_ignore_ascii_case(name))
        else {
            let names: Vec<&str> = self.servers.iter().map(|s| s.name.as_str()).collect();
            return Err(ApiError::NoServer(format!(
                "no server named {name}; the servers are {}",
                names.join(", ")
            )));
        };
        match server.refusal(self.member) {
            Some(refusal) => Err(ApiError::NoServer(format!("{} {refusal}", server.name))),
            None => Ok(server),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const REPLY: &str = r#"{"login":{"bSuccess":1,"sToken":"tok","iUpgDays":-1},
        "servers":[{"sName":"Twilly","sIP":"10.0.0.1","iPort":5588,"iCount":900,"iMax":1000,"bOnline":1,"bUpg":0},
                   {"sName":"Gravelyn","sIP":"10.0.0.2","iPort":"5589","iCount":1000,"iMax":1000,"bOnline":1,"bUpg":0},
                   {"sName":"Sir Ver","sIP":"10.0.0.3","iPort":5590,"iCount":10,"iMax":1000,"bOnline":1,"bUpg":1},
                   {"sName":"Uncapped","sIP":"10.0.0.4","iPort":5591,"iCount":50,"iMax":0,"bOnline":1,"bUpg":0}]}"#;

    #[test]
    fn login_reply_reads_membership_from_upgrade_days_and_gives_member_bonus_slots() {
        let free = parse_login(&api_base(DEFAULT_HOST), "player1", REPLY).unwrap();
        assert_eq!(free.token.as_str(), "tok");
        assert!(!free.member);
        assert!(free.servers[1].full(false));
        assert!(!free.servers[1].full(true));
        assert!(!free.servers[3].full(false));

        let member = parse_login(
            &api_base(DEFAULT_HOST),
            "player1",
            r#"{"login":{"bSuccess":1,"sToken":"tok","iUpgDays":0},"servers":[{"sName":"Gravelyn","sIP":"10.0.0.2","iPort":5589,"iCount":1500,"iMax":1000,"bOnline":1,"bUpg":0}]}"#,
        )
        .unwrap();
        assert!(member.member);
        assert_eq!(member.pick_server("Gravelyn").unwrap().name, "Gravelyn");
    }

    #[test]
    fn rejected_login_reports_the_servers_reason() {
        let base = api_base(DEFAULT_HOST);
        let err = parse_login(
            &base,
            "player1",
            r#"{"login":{"bSuccess":0,"sMsg":"Invalid password"}}"#,
        )
        .unwrap_err();
        assert!(matches!(err, ApiError::Rejected(m) if m == "Invalid password"));
        let err =
            parse_login(&base, "player1", r#"{"login":{"bSuccess":1,"sToken":""}}"#).unwrap_err();
        assert!(matches!(err, ApiError::Rejected(_)));
    }

    #[test]
    fn pick_server_refuses_full_and_member_servers() {
        let account = parse_login(&api_base(DEFAULT_HOST), "player1", REPLY).unwrap();
        assert_eq!(account.pick_server("twilly").unwrap().name, "Twilly");
        let refusal = |name| account.pick_server(name).unwrap_err().to_string();
        assert_eq!(refusal("Gravelyn"), "Gravelyn is full");
        assert_eq!(refusal("sir ver"), "Sir Ver is for members only");
        assert_eq!(
            refusal("Yokai"),
            "no server named Yokai; the servers are Twilly, Gravelyn, Sir Ver, Uncapped"
        );
    }

    #[test]
    fn map_file_url_builds_paths_and_rejects_empty_or_parent_segments() {
        let base = api_base(DEFAULT_HOST);
        assert_eq!(
            map_file_url(&base, "town-Battleon.swf").unwrap(),
            "https://game.aq.com/game/gamefiles/maps/town-Battleon.swf"
        );
        assert!(map_file_url(&base, "").is_err());
        assert!(map_file_url(&base, "../secret.swf").is_err());
    }

    #[test]
    fn token_debug_hides_the_value() {
        assert!(!format!("{:?}", Token::new("secret".into())).contains("secret"));
    }
}
