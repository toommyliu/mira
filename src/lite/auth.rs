use mira_protocol::model::auth::{Account, Credentials, LoginFailure};
use reqwest::RequestBuilder;
use serde_json::Value as Json;

use crate::bridge::BridgeError;
use crate::net::Net;

fn api(net: &Net, path: &str, key: &str) -> RequestBuilder {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .subsec_nanos();
    net.game_post(path).query(&[(key, format!("0.{nanos:09}"))])
}

async fn response(
    request: RequestBuilder,
    limit: usize,
    unavailable: fn(String) -> BridgeError,
) -> Result<Vec<u8>, BridgeError> {
    let failed = |error: reqwest::Error| {
        let message = "Couldn’t reach the game service.".into();
        if error.is_connect() || error.is_timeout() {
            unavailable(message)
        } else {
            BridgeError::Native(message)
        }
    };
    let mut reply = request.send().await.map_err(failed)?;
    if !reply.status().is_success() {
        let status = reply.status().as_u16();
        let message = format!("Game service returned HTTP {status}.");
        return Err(match status {
            408 | 429 | 500 | 502..=504 => unavailable(message),
            _ => BridgeError::Native(message),
        });
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = reply.chunk().await.map_err(failed)? {
        if bytes.len() + chunk.len() > limit {
            return Err(BridgeError::Native("Game response was too large.".into()));
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

pub(super) fn login(
    net: &Net,
    username: String,
    password: String,
) -> impl Future<Output = Result<Account, BridgeError>> + Send + 'static {
    let request = api(net, "login/now", "ran").form(&[
        ("user", username.as_str()),
        ("pass", password.as_str()),
        ("option", "1"),
    ]);
    async move {
        let bytes = response(request, 1024 * 1024, BridgeError::Native).await?;
        parse(username, password, &bytes)
    }
}

pub(super) fn bank(
    net: &Net,
    account: &Account,
    id: i64,
) -> impl Future<Output = Result<Vec<Json>, BridgeError>> + Send + 'static {
    let request = api(net, "char/bank", "v")
        .header("ccid", id.to_string())
        .header("token", account.token())
        .form(&[("layout", r#"{"cat":"all"}"#)]);
    async move {
        let bytes = response(
            request,
            mira_protocol::wire::MAX_MESSAGE_BYTES,
            BridgeError::BankUnavailable,
        )
        .await?;
        serde_json::from_slice(&bytes).map_err(|error| {
            tracing::debug!(
                line = error.line(),
                column = error.column(),
                bytes = bytes.len(),
                "unreadable bank response"
            );
            BridgeError::Native("Couldn’t read the bank response.".into())
        })
    }
}

pub(super) fn rejection(message: Option<&str>, fallback: &str) -> BridgeError {
    let reason = message
        .map(str::trim)
        .filter(|s| !s.is_empty() && s.len() <= 512 && !s.contains(char::is_control));
    BridgeError::Native(reason.unwrap_or(fallback).to_owned())
}

fn parse(username: String, password: String, bytes: &[u8]) -> Result<Account, BridgeError> {
    Account::from_login(Credentials { username, password }, bytes).map_err(|error| match error {
        LoginFailure::Unreadable => BridgeError::Native("Couldn’t read the login response.".into()),
        LoginFailure::Invalid => BridgeError::Native("Invalid game login data.".into()),
        LoginFailure::Rejected(message) => {
            rejection(message.as_deref(), "The game rejected the login.")
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn login_rejections_preserve_the_server_reason_in_both_reply_shapes() {
        for body in [
            json!({"sMsg":"Wrong password."}),
            json!({"login":{"bSuccess":0,"sMsg":"Wrong password."}}),
        ] {
            let reply = parse("Hero".into(), "fixture".into(), body.to_string().as_bytes());
            assert_eq!(
                reply.err(),
                Some(BridgeError::Native("Wrong password.".into()))
            );
        }
    }

    #[test]
    fn selection_enforces_the_login_roster_and_account_restrictions() {
        let input = json!({
            "login":{"bSuccess":1,"sToken":"private","iUpgDays":"-1","iAge":18},
            "servers":[
                {"sName":"Twilly","sIP":"one.aq.com","iPort":"5588","bOnline":true,"iMax":1000,"iCount":12},
                {"sName":"Twig","sIP":"two.aq.com","iPort":5588,"bOnline":"1","bUpg":1,"iMax":1000}
            ]
        });
        let account = parse(
            "Hero".into(),
            "password".into(),
            input.to_string().as_bytes(),
        )
        .unwrap();
        assert_eq!(
            account
                .select("twilly")
                .unwrap()
                .address
                .as_ref()
                .unwrap()
                .1,
            5588
        );
        assert_eq!(
            account.select("Twig").unwrap_err().0,
            mira_protocol::model::auth::Refusal::MembersOnly
        );
        assert!(account.select("unknown").is_err());
        let roster = serde_json::to_string(&account.servers).unwrap();
        assert!(
            !roster.contains("private")
                && !roster.contains("password")
                && !roster.contains("one.aq.com")
        );
    }
}
