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
    let failed = |_| unavailable("Couldn’t reach the game service.".into());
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
    use crate::{
        bridge::{Event, Value, paths, to_json},
        lite::{Client, GAME_VERSION, Input, JOIN_TIMEOUT, Phase, Reply},
        net::{PlayerNetwork, SocketEvent},
    };
    use mira_protocol::{model::auth::Readiness, state::GameState, wire::encode};
    use serde_json::json;
    use std::time::Duration;
    use tokio::{io::AsyncReadExt, net::TcpListener, runtime::Handle, time::timeout};

    struct Fixture {
        client: Client,
        game: GameState,
    }

    impl Fixture {
        fn selection(network: PlayerNetwork) -> Self {
            let mut client = Client::new(network.open(Handle::current()).unwrap());
            let mut game = GameState::default();
            let response = br#"{
                "login":{"bSuccess":1,"sToken":"grant"},
                "servers":[
                    {"sName":"A","sIP":"one.aq.com","iPort":5588,"bOnline":1,"iMax":1000},
                    {"sName":"B","sIP":"two.aq.com","iPort":5588,"bOnline":1,"iMax":1000}
                ]
            }"#;
            let login = parse("Hero".into(), "fixture".into(), response);
            client
                .receive(Input(client.generation, Reply::Login(login)), &mut game)
                .unwrap();
            Self { client, game }
        }

        fn connecting() -> (Self, async_channel::Receiver<Vec<u8>>) {
            let network = PlayerNetwork::offline("127.0.0.1:1".parse().unwrap());
            let mut tab = Self::selection(network);
            tab.client.phase(Phase::Connecting);
            let out = tab.client.io.open();
            (tab, out)
        }

        fn call(&mut self, name: &'static str, args: &[Value]) -> Value {
            self.client
                .call(&mut self.game, name, args)
                .unwrap()
                .unwrap()
        }

        fn select(&mut self, name: &str) -> Json {
            to_json(self.call("auth.connectTo", &[Value::String(name.into())]))
        }

        fn receive(&mut self, input: Input) {
            if let Err(error) = self.client.receive(input, &mut self.game) {
                self.client.fail(error);
            }
        }

        fn socket(&mut self, event: SocketEvent) {
            self.receive(Input(self.client.generation, Reply::Socket(event)));
        }

        fn connections(&mut self) -> Vec<String> {
            let mut statuses = Vec::new();
            loop {
                match self.client.next_event(&mut self.game) {
                    Ok(Some(Event::Connection { status })) => statuses.push(status),
                    Ok(Some(_)) => panic!("unexpected packet or debug event during handshake"),
                    Ok(None) => return statuses,
                    Err(error) => self.client.fail(error),
                }
            }
        }
    }

    fn xml(action: &str) -> SocketEvent {
        SocketEvent::Data(
            format!("<msg t='sys'><body action='{action}' r='0'/></msg>\0").into_bytes(),
        )
    }

    #[tokio::test]
    async fn a_failed_socket_allows_another_server_and_late_replies_are_ignored() {
        timeout(JOIN_TIMEOUT, try_another_server()).await.unwrap();
    }

    async fn try_another_server() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut tab = Fixture::selection(PlayerNetwork::offline(listener.local_addr().unwrap()));
        let progress = tab.client.progress();
        let open = async |tab: &mut Fixture, name: &str| {
            assert_eq!(tab.select(name)["status"], "selected");
            assert!(progress.borrow().is_ok());
            let (mut socket, _) = listener.accept().await.unwrap();
            tab.receive(tab.client.rx.recv().await.unwrap());
            let mut version = vec![0; encode::VERSION_CHECK.len() + 1];
            socket.read_exact(&mut version).await.unwrap();
            assert_eq!(version, format!("{}\0", encode::VERSION_CHECK).as_bytes());
            assert_eq!(tab.client.readiness(), Readiness::Offline);
            assert_eq!(tab.call("auth.isLoggedIn", &[]), Value::Bool(false));
            assert!(tab.connections().is_empty());
            socket
        };
        let first = open(&mut tab, "A").await;
        let old = tab.client.generation;
        assert_eq!(tab.select("B")["status"], "not-ready");
        drop(first);
        tab.receive(tab.client.rx.recv().await.unwrap());
        assert_eq!(tab.connections(), ["OnConnectionFailed"]);
        assert!(matches!(*progress.borrow(), Err(BridgeError::Native(_))));
        assert!(tab.client.server.is_none());
        assert_eq!(
            tab.call("flash.getGameObjectS", &[Value::from(paths::PASSWORD)]),
            Value::Null
        );

        let mut second = open(&mut tab, "B").await;
        for event in [SocketEvent::Connected, xml("apiOK"), SocketEvent::Closed] {
            tab.receive(Input(old, Reply::Socket(event)));
        }
        assert!(tab.connections().is_empty());
        assert_eq!(tab.client.server.as_deref(), Some("B"));
        tab.socket(xml("apiOK"));
        tab.socket(xml("apiOK"));
        assert_eq!(tab.connections(), ["OnConnection"]);
        assert_eq!(tab.client.readiness(), Readiness::Connected);
        let login = format!("{}\0", encode::login("Hero", GAME_VERSION, "grant"));
        let mut bytes = vec![0; login.len()];
        second.read_exact(&mut bytes).await.unwrap();
        assert_eq!(bytes, login.as_bytes());
        drop(second);
        tab.receive(tab.client.rx.recv().await.unwrap());
        assert_eq!(tab.connections(), ["OnConnectionLost"]);
        assert!(tab.client.credentials().is_none());
    }

    #[tokio::test(start_paused = true)]
    async fn dial_and_handshake_timeouts_leave_selection_available_until_stop() {
        for reply in [
            Reply::Socket(SocketEvent::Failed),
            Reply::Socket(SocketEvent::TimedOut),
            Reply::Tick,
        ] {
            let (mut tab, _out) = Fixture::connecting();
            if matches!(reply, Reply::Tick) {
                tokio::time::advance(Duration::from_secs(6)).await;
                tab.socket(SocketEvent::Connected);
                tokio::time::advance(Duration::from_secs(3)).await;
            }
            tab.receive(Input(tab.client.generation, reply));
            assert_eq!(tab.connections(), ["OnConnectionFailed"]);
            assert_eq!(
                tab.call("flash.isNull", &[Value::from(paths::SERVER_LIST)]),
                Value::Bool(false)
            );
            assert_eq!(tab.client.servers().len(), 2);
            assert!(tab.client.deadline().is_none());
            tab.client.stop();
            assert!(tab.client.credentials().is_none());
            assert_eq!(tab.select("B")["status"], "not-ready");
        }
    }

    #[tokio::test]
    async fn handshake_rejection_never_reports_success_or_reuses_the_token() {
        for action in ["apiKO", "logKO", "logout"] {
            let (mut tab, out) = Fixture::connecting();
            tab.socket(SocketEvent::Connected);
            tab.socket(xml(action));
            tab.socket(xml("apiOK"));
            assert_eq!(tab.connections(), ["OnConnectionFailed"]);
            assert_eq!(out.len(), 1);
            assert!(tab.client.credentials().is_none());
            assert_eq!(tab.select("B")["status"], "not-ready");
        }
    }

    #[tokio::test]
    async fn an_early_socket_close_does_not_hide_a_queued_rejection() {
        for (action, retry) in [("apiOK", true), ("apiKO", false)] {
            let (mut tab, out) = Fixture::connecting();
            let generation = tab.client.generation;
            drop(out);
            tab.socket(SocketEvent::Connected);
            tab.socket(xml(action));
            let mut statuses = tab.connections();
            tab.receive(Input(generation, Reply::Socket(SocketEvent::Closed)));
            statuses.extend(tab.connections());
            assert_eq!(statuses, ["OnConnectionFailed"]);
            assert_eq!(tab.client.credentials().is_some(), retry);
        }
    }

    #[tokio::test]
    async fn a_kick_or_invalid_login_discards_the_grant() {
        let (mut tab, _out) = Fixture::connecting();
        tab.socket(SocketEvent::Connected);
        let warning = json!(["logoutWarning", "-1", "", "0"]);
        tab.client
            .observe(&mut tab.game, "logoutWarning", &warning)
            .unwrap();
        tab.socket(SocketEvent::Closed);
        assert!(tab.client.credentials().is_none());

        let (mut tab, _out) = Fixture::connecting();
        tab.socket(SocketEvent::Connected);
        tab.socket(xml("apiOK"));
        assert_eq!(tab.connections(), ["OnConnection"]);
        let denied = json!(["loginResponse", "-1", "0", "-1", "", "Rejected."]);
        let error = tab
            .client
            .observe(&mut tab.game, "loginResponse", &denied)
            .unwrap_err();
        tab.client.fail(error);
        assert_eq!(tab.connections(), ["OnConnectionLost"]);
        assert!(tab.client.credentials().is_none());
    }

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
