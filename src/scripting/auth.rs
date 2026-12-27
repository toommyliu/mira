use serde::{Deserialize, Serialize};

use super::{
    calls::{CallResult, OperationError},
    reply::Answer,
};
use crate::{
    bridge::{self, Loader},
    domain::{
        arguments::Name,
        auth::{self, ConnectError, Logins, ScriptRequest},
    },
};

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(
    tag = "op",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub(crate) enum Request {
    LoggedIn,
    Username,
    Server,
    Servers,
    Login,
    Connect { server: Name },
    Logout,
}

pub(super) async fn serve(loader: &impl Loader, logins: &Logins, request: Request) -> CallResult {
    const SUPERSEDED: OperationError =
        OperationError::Refused("another connection request took precedence");
    Ok(match request {
        Request::LoggedIn => reply!(bool, bridge::auth::is_logged_in(loader)?),
        Request::Username => reply!(Option<String>, auth::username(loader)?),
        Request::Server => reply!(
            Option<String>,
            if bridge::auth::is_logged_in(loader)? {
                auth::current_server(loader)?
            } else {
                None
            }
        ),
        Request::Servers => reply!(Vec<auth::Server>, auth::servers(loader)?),
        Request::Login => reply!(
            bool,
            logins
                .script(ScriptRequest::Login)
                .await
                .ok_or(SUPERSEDED)??
        ),
        Request::Connect { server } => reply!(
            Answer<(), ConnectReason>,
            connected(
                logins
                    .script(|reply| ScriptRequest::Connect {
                        server: server.into(),
                        reply,
                    })
                    .await
                    .ok_or(SUPERSEDED)?,
            )?
        ),
        Request::Logout => reply!(
            (),
            logins
                .script(ScriptRequest::Logout)
                .await
                .ok_or(SUPERSEDED)??
        ),
    })
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
enum ConnectReason {
    NotReady,
    TimedOut,
    #[serde(untagged)]
    Refused(auth::Refusal),
}

fn connected(
    result: Result<(), ConnectError>,
) -> Result<Answer<(), ConnectReason>, OperationError> {
    let (reason, message) = match result {
        Ok(()) => return Ok(Answer::success(())),
        Err(ConnectError::Call(bridge::BridgeError::Native(message))) => {
            (ConnectReason::Refused(auth::Refusal::Other), message)
        }
        Err(ConnectError::Call(error)) => return Err(error.into()),
        Err(ConnectError::Refused { refusal, message }) => {
            (ConnectReason::Refused(refusal), message)
        }
        Err(error @ ConnectError::SelectionNotReady) => {
            (ConnectReason::NotReady, error.to_string())
        }
        Err(error @ ConnectError::PlayerUnready) => (ConnectReason::TimedOut, error.to_string()),
        Err(error @ ConnectError::WrongServer) => (
            ConnectReason::Refused(auth::Refusal::Other),
            error.to_string(),
        ),
    };
    Ok(Answer::failure(reason, message))
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use serde_json::json;

    use super::*;
    use crate::{bridge::Value, domain::testing::FakeLoader};

    fn refusing(reason: Option<&str>, status: &str) -> FakeLoader {
        let mut fields = BTreeMap::from([
            ("status".to_owned(), Value::from(status.to_owned())),
            (
                "message".to_owned(),
                Value::from("server is full".to_owned()),
            ),
        ]);
        if let Some(reason) = reason {
            fields.insert("reason".into(), Value::from(reason.to_owned()));
        }
        FakeLoader::new(move |callback, _| {
            assert_eq!(callback, "auth.connectTo");
            Ok(Value::Object(fields.clone()))
        })
    }

    #[test]
    fn a_connected_session_has_no_failure_fields_or_payload() {
        let success = connected(Ok(())).unwrap();
        assert_eq!(
            serde_json::to_value(success).unwrap(),
            json!({ "ok": true })
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_refused_connect_names_the_reason() {
        let connect = Request::Connect {
            server: "Twilly".into(),
        };
        async fn ask(loader: FakeLoader, request: Request) -> CallResult {
            let logins = Logins::default();
            logins
                .drive(&loader, serve(&loader, &logins, request))
                .await
        }
        assert_eq!(
            ask(refusing(Some("full"), "blocked"), connect.clone()).await,
            Ok(json!({ "ok": false, "reason": "full", "message": "server is full" }))
        );
        assert_eq!(
            ask(refusing(None, "not-found"), connect.clone()).await,
            Ok(json!({ "ok": false, "reason": "notFound", "message": "server is full" }))
        );
        assert_eq!(
            ask(refusing(None, "not-ready"), connect).await,
            Ok(json!({
                "ok": false,
                "reason": "notReady",
                "message": "server selection wasn't ready"
            }))
        );
    }

    #[tokio::test]
    async fn invalid_population_counts_use_the_missing_count_default() {
        let loader = FakeLoader::new(|_, _| {
            Ok(Value::List(vec![Value::Object(BTreeMap::from([
                ("sName".into(), Value::from("Safiria".to_owned())),
                ("iCount".into(), Value::Number(f64::NAN)),
                ("iMax".into(), Value::Number(f64::INFINITY)),
            ]))]))
        });
        let servers = serve(&loader, &Logins::default(), Request::Servers)
            .await
            .unwrap();
        assert_eq!(servers[0]["players"], 0.0);
        assert_eq!(servers[0]["maxPlayers"], 0.0);
    }

    #[tokio::test]
    async fn login_state_reads_the_connection_once() {
        for connected in [false, true] {
            let loader = FakeLoader::new(move |_, _| Ok(Value::Bool(connected)));
            assert_eq!(
                serve(&loader, &Logins::default(), Request::LoggedIn).await,
                Ok(json!(connected))
            );
            assert_eq!(loader.calls(), ["auth.isLoggedIn"]);
        }
    }

    #[tokio::test]
    async fn the_current_server_is_null_while_logged_out() {
        let loader = FakeLoader::new(|callback, _| match callback {
            "auth.isLoggedIn" => Ok(Value::Bool(false)),
            other => panic!("{other} was called while logged out"),
        });
        assert_eq!(
            serve(&loader, &Logins::default(), Request::Server).await,
            Ok(serde_json::Value::Null)
        );
    }
}
