use std::{
    fs::File,
    io::{BufRead as _, BufReader, Read as _},
    net::{TcpListener, TcpStream},
    path::PathBuf,
    sync::Arc,
    thread,
    time::Duration,
};

use flate2::write::GzDecoder;
use serde_json::{Value, json};

use super::*;
use crate::remote::{setups, tabs::exhaustive_cases};

const SNAPSHOT: &str = r#"{"api":4,"revision":1,"tabs":[]}"#;

struct Harness {
    port: u16,
    devices: Arc<Devices>,
    saved: PathBuf,
    snapshots: watch::Sender<Bytes>,
    serve: watch::Sender<Option<Serve>>,
    _server: Handle,
}

fn scratch() -> PathBuf {
    let mut random = [0; 8];
    getrandom::getrandom(&mut random).unwrap();
    let folder = std::env::temp_dir().join(format!(
        "mira-remote-server-{:x}",
        u64::from_ne_bytes(random)
    ));
    std::fs::create_dir_all(&folder).unwrap();
    folder
}

fn harness() -> Harness {
    harness_with(|request, _| answer(request))
}

fn answer(request: Request) {
    match request {
        Request::Attach(reply) => {
            let _ = reply.send(());
        }
        Request::Follow { reply, .. } => {
            let _ = reply.send(None);
        }
        Request::Read { reply, .. } => {
            let _ = reply.send(None);
        }
        Request::Command { reply, .. } => {
            let _ = reply.send(Err(Refusal::Gone));
        }
        Request::Scripts(_) => {}
        Request::Setup { reply, .. } => {
            let _ = reply.send(Err(setups::Refusal::Gone));
        }
        Request::Paired | Request::Detach | Request::Unfollow { .. } => {}
    }
}

fn revoke_everyone(devices: &Devices) {
    for device in devices.list(now()) {
        devices.revoke(&device.id);
    }
}

fn harness_with(mut gpui: impl FnMut(Request, &Devices) + Send + 'static) -> Harness {
    let folder = scratch();
    let saved = folder.join("remote-devices.json");
    let lock = File::create(folder.join("remote.lock")).unwrap();
    let devices = Arc::new(Devices::load(saved.clone(), lock, now()).unwrap());
    let shared = devices.clone();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let port = listener.local_addr().unwrap().port();
    let (requests, received) = async_channel::unbounded();
    let snapshots = watch::Sender::new(Bytes::from_static(SNAPSHOT.as_bytes()));
    let serve = watch::Sender::new(None);
    thread::spawn(move || {
        while let Ok(request) = received.recv_blocking() {
            gpui(request, &shared);
        }
    });
    let server = spawn(
        listener,
        Shared {
            devices: devices.clone(),
            requests,
            snapshots: snapshots.subscribe(),
            serve: serve.subscribe(),
            instance: "abc".into(),
        },
    )
    .unwrap();
    Harness {
        port,
        devices,
        saved,
        snapshots,
        serve,
        _server: server,
    }
}

struct Reply {
    status: u16,
    head: String,
    body: Vec<u8>,
}

impl Reply {
    fn contract(&self) -> Value {
        let mut reply = json!({ "status": self.status });
        if !self.body.is_empty() {
            reply["body"] = serde_json::from_slice(&self.body).unwrap();
        }
        reply
    }

    fn header(&self, name: &str) -> Option<&str> {
        self.head.lines().find_map(|line| {
            let (key, value) = line.split_once(':')?;
            key.eq_ignore_ascii_case(name).then(|| value.trim())
        })
    }
}

fn connect(port: u16) -> TcpStream {
    let stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    stream
}

fn send(port: u16, method: &str, path: &str, headers: &[(&str, &str)], body: &str) -> Reply {
    let mut stream = connect(port);
    let mut request = format!("{method} {path} HTTP/1.1\r\nConnection: close\r\n");
    if !headers
        .iter()
        .any(|(name, _)| name.eq_ignore_ascii_case("host"))
    {
        request.push_str(&format!("Host: {HOST}\r\n"));
    }
    for (name, value) in headers {
        request.push_str(&format!("{name}: {value}\r\n"));
    }
    request.push_str(&format!("Content-Length: {}\r\n\r\n{body}", body.len()));
    stream.write_all(request.as_bytes()).unwrap();
    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).unwrap();
    let split = raw
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .unwrap();
    let head = String::from_utf8(raw[..split].to_vec()).unwrap();
    let status = head.split(' ').nth(1).unwrap().parse().unwrap();
    Reply {
        status,
        head,
        body: raw[split + 4..].to_vec(),
    }
}

fn get(port: u16, path: &str, headers: &[(&str, &str)]) -> Reply {
    send(port, "GET", path, headers, "")
}

fn pair(harness: &Harness) -> String {
    pair_on(harness, HOST, LOOPBACK)
}

fn pair_on(harness: &Harness, host: &str, origin: &str) -> String {
    let grant = harness.devices.grant(origin, now());
    let reply = send(
        harness.port,
        "POST",
        "/api/v1/pair",
        &[
            ("Host", host),
            ("Origin", origin),
            ("Content-Type", "application/json"),
        ],
        &format!(r#"{{"grant":"{grant}"}}"#),
    );
    assert_eq!(reply.status, 200);
    let paired: serde_json::Value = serde_json::from_slice(&reply.body).unwrap();
    format!("Bearer {}", paired["token"].as_str().unwrap())
}

#[test]
fn requests_for_another_host_or_through_funnel_are_refused() {
    let harness = harness();
    assert_eq!(get(harness.port, "/", &[("Host", "evil.test")]).status, 421);
    assert_eq!(
        get(harness.port, "/", &[("Host", "localhost:47613")]).status,
        421
    );
    assert_eq!(
        get(
            harness.port,
            "/api/v1/health",
            &[("Tailscale-Funnel-Request", "?1")]
        )
        .status,
        403
    );
    assert_eq!(get(harness.port, "/api/v1/health", &[]).status, 200);
}

#[test]
fn the_tailscale_address_answers_only_health_until_verified_and_keeps_its_own_devices() {
    let harness = harness();
    let host = "studio.example.ts.net:8443";
    let origin = "https://studio.example.ts.net:8443";
    let at = |path: &str, host: &str, bearer: &str| {
        get(
            harness.port,
            path,
            &[("Host", host), ("Authorization", bearer)],
        )
        .status
    };
    assert_eq!(at("/api/v1/health", host, ""), 421);

    harness.serve.send_replace(Some(Serve {
        host: host.into(),
        origin: origin.into(),
        verified: false,
    }));
    let health = get(harness.port, "/api/v1/health", &[("Host", host)]);
    assert_eq!(health.status, 200);
    let health: serde_json::Value = serde_json::from_slice(&health.body).unwrap();
    assert_eq!(health["instance"], "abc");
    assert_eq!(at("/", host, ""), 421);
    let local = pair(&harness);
    assert_eq!(at("/api/v1/tabs", host, &local), 421);

    harness
        .serve
        .send_modify(|serve| serve.as_mut().unwrap().verified = true);
    let remote = pair_on(&harness, host, origin);
    assert_eq!(at("/api/v1/tabs", host, &remote), 200);
    assert_eq!(at("/api/v1/tabs", HOST, &remote), 401);
    assert_eq!(at("/api/v1/tabs", HOST, &local), 200);
    assert_eq!(at("/api/v1/tabs", host, &local), 401);
    assert_eq!(at("/", host, ""), 200);

    let grant = harness.devices.grant(LOOPBACK, now());
    let crossed = send(
        harness.port,
        "POST",
        "/api/v1/pair",
        &[
            ("Host", host),
            ("Origin", origin),
            ("Content-Type", "application/json"),
        ],
        &format!(r#"{{"grant":"{grant}"}}"#),
    );
    assert_eq!(crossed.status, 403);

    harness.serve.send_replace(None);
    assert_eq!(at("/api/v1/tabs", host, &remote), 421);
}

#[test]
fn the_shell_loads_without_a_token_and_the_api_does_not() {
    let harness = harness();
    let shell = get(harness.port, "/pair", &[("Accept-Encoding", "gzip, br")]);
    assert_eq!(shell.status, 200);
    assert_eq!(
        shell.header("content-type"),
        Some("text/html; charset=utf-8")
    );
    assert_eq!(shell.header("content-encoding"), Some("br"));
    assert!(
        shell
            .header("content-security-policy")
            .unwrap()
            .contains("frame-ancestors 'none'")
    );
    let etag = shell.header("etag").unwrap().to_owned();
    assert_eq!(
        get(harness.port, "/", &[("If-None-Match", &etag)]).status,
        304
    );

    assert_eq!(get(harness.port, "/api/v1/tabs", &[]).status, 401);
    assert_eq!(
        get(
            harness.port,
            "/api/v1/tabs",
            &[("Authorization", "Bearer not-a-token")]
        )
        .status,
        401
    );
    assert_eq!(get(harness.port, "/api/v1/nothing", &[]).status, 404);
}

fn command_fixture() -> Value {
    serde_json::from_str(include_str!(
        "../../../packages/web/test/fixtures/commands.json"
    ))
    .unwrap()
}

#[test]
fn a_browser_pairs_once_on_its_origin_and_reads_tabs_with_its_token() {
    let harness = harness();
    let grant = harness.devices.grant(LOOPBACK, now());
    let body = format!(r#"{{"grant":"{grant}"}}"#);
    let fixture = command_fixture();
    let json = ("Content-Type", fixture["contentType"].as_str().unwrap());
    let refused = send(
        harness.port,
        "POST",
        fixture["pair"]["path"].as_str().unwrap(),
        &[("Origin", LOOPBACK), json],
        &fixture["pair"]["body"].to_string(),
    );
    let elsewhere = send(
        harness.port,
        "POST",
        "/api/v1/pair",
        &[("Origin", "https://evil.test"), json],
        &body,
    );
    assert_eq!(elsewhere.status, 403);
    let paired = send(
        harness.port,
        "POST",
        "/api/v1/pair",
        &[("Origin", LOOPBACK), json],
        &body,
    );
    assert_eq!(paired.status, 200);
    let replayed = send(
        harness.port,
        "POST",
        "/api/v1/pair",
        &[("Origin", LOOPBACK), json],
        &body,
    );
    assert_eq!(replayed.contract(), fixture["pairReplies"]["refused"]);
    let expired = harness
        .devices
        .grant(LOOPBACK, now() - devices::GRANT_LIFETIME);
    let expired = send(
        harness.port,
        "POST",
        "/api/v1/pair",
        &[("Origin", LOOPBACK), json],
        &json!({ "grant": expired }).to_string(),
    );

    let token: serde_json::Value = serde_json::from_slice(&paired.body).unwrap();
    let bearer = format!("Bearer {}", token["token"].as_str().unwrap());
    let tabs = get(harness.port, "/api/v1/tabs", &[("Authorization", &bearer)]);
    assert_eq!(tabs.status, 200);
    assert_eq!(tabs.header("cache-control"), Some("no-store"));
    assert_eq!(tabs.body, SNAPSHOT.as_bytes());

    let large = format!(
        r#"{{"api":4,"revision":2,"tabs":[{}]}}"#,
        vec![r#"{"id":"abc-1","title":"Artix","login":"online"}"#; 40].join(",")
    );
    harness
        .snapshots
        .send_replace(Bytes::from(large.clone().into_bytes()));
    let gzipped = get(
        harness.port,
        "/api/v1/tabs",
        &[("Authorization", &bearer), ("Accept-Encoding", "gzip")],
    );
    assert_eq!(gzipped.header("content-encoding"), Some("gzip"));
    assert!(gzipped.body.len() * 4 < large.len());
    let mut decoded = GzDecoder::new(Vec::new());
    decoded.write_all(&gzipped.body).unwrap();
    assert_eq!(decoded.finish().unwrap(), large.as_bytes());

    let repair = || {
        let grant = harness.devices.grant(LOOPBACK, now());
        send(
            harness.port,
            "POST",
            "/api/v1/pair",
            &[("Origin", LOOPBACK), json, ("Authorization", &bearer)],
            &format!(r#"{{"grant":"{grant}"}}"#),
        )
    };
    let blocked = crate::data_file::block_replacement(&harness.saved);
    assert_eq!(
        json!({
            "refused": refused.contract(),
            "expired": expired.contract(),
            "failed": repair().contract(),
        }),
        fixture["pairReplies"]
    );
    let tabs = get(harness.port, "/api/v1/tabs", &[("Authorization", &bearer)]);
    assert_eq!(
        tabs.status, 200,
        "a pairing that can't be saved keeps the old token"
    );
    drop(blocked);

    assert_eq!(repair().status, 200);
    let tabs = get(harness.port, "/api/v1/tabs", &[("Authorization", &bearer)]);
    assert_eq!(
        tabs.status, 401,
        "pairing again retires the browser's old token"
    );
    assert_eq!(harness.devices.list(now()).len(), 1);
}

fn command_replies<R>(
    send: impl Fn(Option<Result<(), R>>) -> Value,
    refusals: impl IntoIterator<Item = (&'static str, R)>,
) -> Value {
    let mut replies = json!({
        "sent": send(Some(Ok(()))),
        "failed": send(None),
    });
    for (key, reason) in refusals {
        let reply = send(Some(Err(reason)));
        if let Some(previous) = replies.get(key) {
            assert_eq!(previous, &reply, "{key}");
        }
        replies[key] = reply;
    }
    replies
}

#[test]
fn dashboard_commands_and_refusals_match_the_web_contract() {
    use setups::{Conflicts, Order as SetupOrder, Refusal as SetupRefusal};

    let (tabs, tab_results) = std::sync::mpsc::channel();
    let (setups, setup_results) = std::sync::mpsc::channel();
    let harness = harness_with(move |request, _| match request {
        Request::Command { command, reply } => {
            let action = match (command.tab, command.revision, command.order) {
                (14, 18, Order::Run(id)) if id == "hunt" => "run",
                (3, 7, Order::Replace(id)) if id == "daily" => "replace",
                (3, 7, Order::Stop) => "stop",
                (4, 8, Order::Login) => "login",
                _ => panic!("unexpected tab command"),
            };
            let (expected, result) = tab_results.try_recv().unwrap();
            assert_eq!(action, expected);
            if let Some(result) = result {
                reply.send(result).unwrap();
            }
        }
        Request::Setup { command, reply } => {
            let (id, name, action) = match command.order {
                SetupOrder::Start { conflicts } => match conflicts {
                    None => (1, "Farm", "start"),
                    Some(Conflicts::Replace(confirm)) => {
                        assert_eq!(confirm, "example-confirm");
                        (1, "Farm", "replace")
                    }
                    Some(Conflicts::Enqueue) => (1, "Farm", "enqueue"),
                    Some(Conflicts::Skip) => (2, "Daily", "skip"),
                },
                SetupOrder::Stop => (1, "Farm", "stop"),
            };
            assert_eq!(command.id, SetupId::numbered(id));
            assert_eq!(command.name, name);
            let (expected, result) = setup_results.try_recv().unwrap();
            assert_eq!(action, expected);
            if let Some(result) = result {
                reply.send(result).unwrap();
            }
        }
        request => answer(request),
    });
    let controller = pair(&harness);
    let fixture = command_fixture();
    let post = |request: &Value| {
        send(
            harness.port,
            "POST",
            request["path"].as_str().unwrap(),
            &[
                ("Authorization", &controller),
                ("Origin", LOOPBACK),
                ("Content-Type", fixture["contentType"].as_str().unwrap()),
            ],
            &request["body"].to_string(),
        )
        .contract()
    };
    let tab = |action: &'static str, result| {
        tabs.send((action, result)).unwrap();
        post(&fixture["tabs"][action])
    };
    let setup = |action: &'static str, result| {
        setups.send((action, result)).unwrap();
        post(&fixture["setups"][action])
    };

    for action in ["replace", "stop", "login"] {
        assert_eq!(tab(action, Some(Ok(()))), fixture["tabReplies"]["sent"]);
    }
    let tab_refusals = exhaustive_cases!(Refusal;
        "signedOut" => Revoked,
        "gone" => Gone,
        "notNow" => NotNow,
        "stale" => Stale,
        "script" => Script,
        "broken" => Broken,
        "inputs" => Inputs,
        "dotnet" => DotnetUnavailable,
    );
    assert_eq!(
        command_replies(|result| tab("run", result), tab_refusals),
        fixture["tabReplies"]
    );

    for action in ["replace", "enqueue", "skip", "stop"] {
        assert_eq!(setup(action, Some(Ok(()))), fixture["setupReplies"]["sent"]);
    }
    let setup_refusals = exhaustive_cases!(SetupRefusal;
        "signedOut" => Revoked,
        "gone" => Gone,
        "script" => NoScript,
        "members" => NoMembers,
        "players" => PlayersFailed,
        "conflicts" => Conflicts {
            names: vec!["Main".into(), "Alt".into()],
            confirm: "example-confirm".into(),
        },
        "broken" => Broken,
        "inputs" => Inputs,
        "inputs" => InputsUnreadable,
        "dotnet" => DotnetUnavailable,
        "window" => Window,
        "accounts" => Unreadable,
    );
    assert_eq!(
        command_replies(|result| setup("start", result), setup_refusals),
        fixture["setupReplies"]
    );
}

#[test]
fn a_device_on_its_own_origin_commands_a_tab_at_the_revision_it_saw() {
    let mut revision = 5;
    let harness = harness_with(move |request, _| match request {
        Request::Command { command, reply } => {
            let _ = reply.send(match (command.tab, command.order) {
                (1, _) if command.revision != revision => Err(Refusal::Stale),
                (1, Order::Run(script)) if script == "farm.cs" => Err(Refusal::DotnetUnavailable),
                (1, Order::Run(script)) if script == "needs-inputs" => Err(Refusal::Inputs),
                (1, _) => {
                    revision += 1;
                    Ok(())
                }
                _ => Err(Refusal::Gone),
            });
        }
        Request::Scripts(reply) => {
            let _ = reply.send(Bytes::from_static(br#"{"scripts":[]}"#));
        }
        request => answer(request),
    });
    let controller = pair(&harness);
    let send_as = |path: &str, bearer: &str, origin: &str, body: &str| {
        send(
            harness.port,
            "POST",
            path,
            &[
                ("Authorization", bearer),
                ("Origin", origin),
                ("Content-Type", "application/json"),
            ],
            body,
        )
    };
    let post = |path: &str, bearer: &str, origin: &str, body: &str| {
        send_as(path, bearer, origin, body).status
    };
    let stop = "/api/v1/tabs/abc-1/stop";
    let seen = r#"{"revision":5}"#;
    assert_eq!(post(stop, &controller, "https://evil.test", seen), 403);
    assert_eq!(post(stop, "Bearer forged", LOOPBACK, seen), 401);
    assert_eq!(
        post("/api/v1/tabs/abc-1/explode", &controller, LOOPBACK, seen),
        404
    );
    assert_eq!(
        post("/api/v1/tabs/xyz-1/stop", &controller, LOOPBACK, seen),
        404
    );
    assert_eq!(post(stop, &controller, LOOPBACK, "{}"), 400);
    assert_eq!(post(stop, &controller, LOOPBACK, seen), 202);
    assert_eq!(post(stop, &controller, LOOPBACK, seen), 412);
    assert_eq!(
        post(
            "/api/v1/tabs/abc-2/stop",
            &controller,
            LOOPBACK,
            r#"{"revision":6}"#
        ),
        404
    );

    let run = "/api/v1/tabs/abc-1/run";
    assert_eq!(post(run, &controller, LOOPBACK, r#"{"revision":6}"#), 400);
    assert_eq!(
        post(
            stop,
            &controller,
            LOOPBACK,
            r#"{"revision":6,"script":"hunt"}"#
        ),
        400
    );
    let refused = send_as(
        run,
        &controller,
        LOOPBACK,
        r#"{"revision":6,"script":"needs-inputs"}"#,
    );
    assert_eq!(refused.status, 422);
    assert_eq!(refused.body, br#"{"error":"inputs"}"#);
    let refused = send_as(
        run,
        &controller,
        LOOPBACK,
        r#"{"revision":6,"script":"farm.cs"}"#,
    );
    assert_eq!(refused.status, 422);
    assert_eq!(refused.body, br#"{"error":"dotnet"}"#);
    assert_eq!(
        post(
            run,
            &controller,
            LOOPBACK,
            r#"{"revision":6,"script":"hunt"}"#
        ),
        202
    );

    let listed = |bearer: &str| {
        get(
            harness.port,
            "/api/v1/scripts",
            &[("Authorization", bearer)],
        )
    };
    assert_eq!(listed(&controller).body, br#"{"scripts":[]}"#);
}

struct Stream {
    reader: BufReader<TcpStream>,
    decoder: GzDecoder<Vec<u8>>,
    chunks: Vec<usize>,
}

impl Stream {
    fn open(port: u16, bearer: &str) -> (u16, Self) {
        Self::open_path(port, "/api/v1/events", bearer)
    }

    fn open_path(port: u16, path: &str, bearer: &str) -> (u16, Self) {
        let mut stream = connect(port);
        write!(
            stream,
            "GET {path} HTTP/1.1\r\nHost: {HOST}\r\nAuthorization: {bearer}\r\nAccept-Encoding: gzip\r\n\r\n"
        )
        .unwrap();
        let mut reader = BufReader::new(stream);
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        let status = line.split(' ').nth(1).unwrap().parse().unwrap();
        loop {
            line.clear();
            reader.read_line(&mut line).unwrap();
            if line == "\r\n" {
                break;
            }
        }
        (
            status,
            Self {
                reader,
                decoder: GzDecoder::new(Vec::new()),
                chunks: Vec::new(),
            },
        )
    }

    fn next_chunk(&mut self) -> Option<()> {
        let mut size = String::new();
        if self.reader.read_line(&mut size).unwrap() == 0 {
            return None;
        }
        let size = usize::from_str_radix(size.trim(), 16).unwrap();
        if size == 0 {
            return None;
        }
        let mut chunk = vec![0; size + 2];
        self.reader.read_exact(&mut chunk).unwrap();
        self.chunks.push(size);
        self.decoder.write_all(&chunk[..size]).unwrap();
        self.decoder.flush().unwrap();
        Some(())
    }

    fn text(&self) -> String {
        String::from_utf8(self.decoder.get_ref().clone()).unwrap()
    }

    fn until(&mut self, wanted: &str) {
        while !self.text().contains(wanted) {
            self.next_chunk()
                .unwrap_or_else(|| panic!("the stream ended before {wanted:?}"));
        }
    }
}

#[test]
fn a_device_on_its_own_origin_starts_or_stops_a_setup_and_hears_why_one_did_not_start() {
    let harness = harness_with(|request, _| match request {
        Request::Setup { command, reply } => {
            let _ = reply.send(match (command.name.as_str(), command.order) {
                ("Daily", _) if command.id == SetupId::numbered(7) => Ok(()),
                ("Farm", setups::Order::Start { conflicts: None }) => {
                    Err(setups::Refusal::Conflicts {
                        names: vec!["Main".into()],
                        confirm: "seen".into(),
                    })
                }
                ("Farm", _) => Ok(()),
                ("Empty", _) => Err(setups::Refusal::NoScript),
                ("Locked", _) => Err(setups::Refusal::Inputs),
                ("Skua", _) => Err(setups::Refusal::DotnetUnavailable),
                ("Broken", _) => Err(setups::Refusal::Broken),
                ("Offline", _) => Err(setups::Refusal::PlayersFailed),
                _ => Err(setups::Refusal::Gone),
            });
        }
        request => answer(request),
    });
    let controller = pair(&harness);
    let send_as = |path: &str, bearer: &str, origin: &str, body: &str| {
        send(
            harness.port,
            "POST",
            path,
            &[
                ("Authorization", bearer),
                ("Origin", origin),
                ("Content-Type", "application/json"),
            ],
            body,
        )
    };
    let start = |body: &str| send_as("/api/v1/setups/start", &controller, LOOPBACK, body);
    let stop = |body: &str| send_as("/api/v1/setups/stop", &controller, LOOPBACK, body);
    let named = |id: u128, name: &str| json!({ "id": SetupId::numbered(id), "name": name });
    let daily = &named(7, "Daily").to_string();

    assert_eq!(
        send_as(
            "/api/v1/setups/start",
            &controller,
            "https://evil.test",
            daily
        )
        .status,
        403
    );
    assert_eq!(
        send_as("/api/v1/setups/start", "Bearer forged", LOOPBACK, daily).status,
        401
    );
    let with = |field: &str, value: &str| {
        let mut body = named(7, "Daily");
        body[field] = value.into();
        body.to_string()
    };
    let confirmed = |conflicts: &str, confirm: &str| {
        let mut body = named(7, "Daily");
        body["conflicts"] = conflicts.into();
        body["confirm"] = confirm.into();
        body.to_string()
    };
    for malformed in [
        r#"{"name":"Daily"}"#.to_owned(),
        json!({ "id": SetupId::numbered(7) }).to_string(),
        r#"{"id":7,"name":"Daily"}"#.to_owned(),
        with("mode", "continue"),
        with("revision", "current"),
        with("conflicts", "ask"),
        with("conflicts", "replace"),
        with("confirm", "seen"),
        confirmed("replace", ""),
        confirmed("enqueue", "seen"),
        confirmed("skip", "seen"),
    ] {
        assert_eq!(start(&malformed).status, 400, "{malformed}");
        assert_eq!(stop(&malformed).status, 400, "{malformed}");
    }
    assert_eq!(stop(&with("conflicts", "skip")).status, 400);
    assert_eq!(stop(&confirmed("replace", "seen")).status, 400);
    assert_eq!(start(&confirmed("replace", "seen")).status, 202);
    assert_eq!(stop(&named(8, "Daily").to_string()).status, 404);

    assert_eq!(start(daily).status, 202);
    let farm = start(&named(8, "Farm").to_string());
    assert_eq!(farm.status, 409);
    assert_eq!(
        farm.body,
        br#"{"error":"conflicts","names":["Main"],"confirm":"seen"}"#
    );
    for conflicts in ["enqueue", "skip"] {
        let mut farm = named(8, "Farm");
        farm["conflicts"] = conflicts.into();
        assert_eq!(start(&farm.to_string()).status, 202);
    }
    let empty = start(&named(9, "Empty").to_string());
    assert_eq!(
        (empty.status, empty.body),
        (409, br#"{"error":"script"}"#.to_vec())
    );
    let locked = start(&named(10, "Locked").to_string());
    assert_eq!(
        (locked.status, locked.body),
        (422, br#"{"error":"inputs"}"#.to_vec())
    );
    let broken = start(&named(11, "Broken").to_string());
    assert_eq!(
        (broken.status, broken.body),
        (422, br#"{"error":"broken"}"#.to_vec())
    );
    let skua = start(&named(14, "Skua").to_string());
    assert_eq!(skua.status, 422);
    assert_eq!(skua.body, br#"{"error":"dotnet"}"#);
    let offline = start(&named(13, "Offline").to_string());
    assert_eq!(
        (offline.status, offline.body),
        (409, br#"{"error":"players"}"#.to_vec())
    );
    assert_eq!(start(&named(12, "Renamed").to_string()).status, 404);
    assert_eq!(stop(daily).status, 202);
}

#[test]
fn an_event_stream_sends_each_snapshot_small_and_ends_when_its_device_is_revoked() {
    let harness = harness();
    let bearer = pair(&harness);
    let (status, mut stream) = Stream::open(harness.port, &bearer);
    assert_eq!(status, 200);
    stream.until(&format!("event: tabs\ndata: {SNAPSHOT}\n\n"));

    let rows = [r#"{"id":"abc-1","title":"Artix","login":"online","area":"battleon"}"#; 10];
    let first = format!(r#"{{"api":4,"revision":2,"tabs":[{}]}}"#, rows.join(","));
    harness
        .snapshots
        .send_replace(Bytes::from(first.clone().into_bytes()));
    stream.until(&first);
    let second = first.replace(r#""revision":2"#, r#""revision":3"#);
    harness
        .snapshots
        .send_replace(Bytes::from(second.clone().into_bytes()));
    stream.until(&second);
    let repeated = *stream.chunks.last().unwrap();
    assert!(
        repeated < 64,
        "a repeated snapshot took {repeated} bytes for {} bytes of JSON",
        second.len()
    );

    let device = harness.devices.list(now()).remove(0).id;
    harness.devices.revoke(&device);
    assert!(stream.next_chunk().is_none());
}

#[test]
fn a_device_revoked_while_its_stream_attaches_receives_nothing() {
    let harness = harness_with(|request, devices| {
        if matches!(request, Request::Attach(_)) {
            revoke_everyone(devices);
        }
        answer(request);
    });
    let bearer = pair(&harness);
    let (status, mut stream) = Stream::open(harness.port, &bearer);
    assert_eq!(status, 200);
    assert!(stream.next_chunk().is_none());
    assert_eq!(stream.text(), "");
}

#[test]
fn a_device_revoked_while_a_log_page_is_read_never_receives_it() {
    let mut ticks = Vec::new();
    let harness = harness_with(move |request, devices| match request {
        Request::Follow { reply, .. } => {
            let tick = watch::Sender::new(());
            let _ = reply.send(Some(tick.subscribe()));
            ticks.push(tick);
        }
        Request::Read { reply, .. } => {
            revoke_everyone(devices);
            let _ = reply.send(Some(script_log::ScriptLogPage {
                reset: Some(0),
                gap: false,
                repeat: None,
                lines: vec![script_log::ScriptLogLine {
                    id: 1,
                    at: 0,
                    level: Level::Info,
                    text: "after the revoke".into(),
                    detail: None,
                    run: false,
                    repeats: 1,
                }],
                more: false,
                cursor: script_log::Cursor::default(),
            }));
        }
        request => answer(request),
    });
    let bearer = pair(&harness);
    let (status, mut stream) = Stream::open_path(harness.port, "/api/v1/events?log=abc-1", &bearer);
    assert_eq!(status, 200);
    while stream.next_chunk().is_some() {}
    assert!(stream.text().starts_with("event: tabs\n"));
    assert!(!stream.text().contains("after the revoke"));
}

#[test]
fn log_lines_match_the_web_contract() {
    let lines = [
        script_log::ScriptLogLine {
            id: 1,
            at: 1000,
            level: Level::Debug,
            text: "Checking".into(),
            detail: None,
            run: false,
            repeats: 2,
        },
        script_log::ScriptLogLine {
            id: 2,
            at: 2000,
            level: Level::Error,
            text: "Hunt failed".into(),
            detail: Some("Timed out".into()),
            run: true,
            repeats: 1,
        },
    ];
    let fixture: Value =
        serde_json::from_str(include_str!("../../../packages/web/test/fixtures/log.json")).unwrap();
    assert_eq!(json!(lines.each_ref().map(LineJson::of)), fixture);
}

#[test]
fn a_pairing_body_that_stops_arriving_is_cut_off() {
    let harness = harness();
    let mut stream = connect(harness.port);
    write!(
        stream,
        "POST /api/v1/pair HTTP/1.1\r\nHost: {HOST}\r\nOrigin: {LOOPBACK}\r\nContent-Type: application/json\r\nContent-Length: 100\r\n\r\n{{\"grant\""
    )
    .unwrap();
    let mut status = String::new();
    BufReader::new(stream).read_line(&mut status).unwrap();
    assert!(status.starts_with("HTTP/1.1 408"), "{status}");
}

#[tokio::test(start_paused = true)]
async fn a_socket_write_that_makes_no_progress_fails() {
    use tokio::io::AsyncWriteExt as _;
    let (near, _far) = tokio::io::duplex(8);
    let mut io = Stalls::new(near);
    io.write_all(&[0; 8]).await.unwrap();
    let stalled = io.write_all(&[0; 1]).await.unwrap_err();
    assert_eq!(stalled.kind(), io::ErrorKind::TimedOut);
}

#[test]
fn slow_unauthenticated_connections_do_not_hold_up_a_viewer() {
    let harness = harness();
    let bearer = pair(&harness);
    let idle: Vec<_> = (0..16)
        .map(|_| {
            let mut stream = connect(harness.port);
            stream.write_all(b"GET / HTTP/1.1\r\nHost: ").unwrap();
            stream
        })
        .collect();
    let tabs = get(harness.port, "/api/v1/tabs", &[("Authorization", &bearer)]);
    assert_eq!(tabs.status, 200);
    drop(idle);
}

#[test]
fn only_so_many_event_streams_stay_open_and_a_closed_one_frees_its_place() {
    let harness = harness();
    let bearer = pair(&harness);
    let open: Vec<_> = (0..MAX_STREAMS)
        .map(|_| {
            let (status, stream) = Stream::open(harness.port, &bearer);
            assert_eq!(status, 200);
            stream
        })
        .collect();
    let (status, _) = Stream::open(harness.port, &bearer);
    assert_eq!(status, 503);
    drop(open);
    let reopened = (0..50).any(|_| {
        let (status, _) = Stream::open(harness.port, &bearer);
        thread::sleep(Duration::from_millis(20));
        status == 200
    });
    assert!(reopened, "closed streams kept their places");
}
