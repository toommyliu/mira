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

#[test]
fn only_overlapping_schedules_need_names_redacted() {
    use crate::schedules::{ScheduleError, ScheduleOverlap};

    for (reason, overlap) in [
        (ScheduleError::Overlap(ScheduleOverlap::sample()), true),
        (ScheduleError::Unsupported, false),
    ] {
        let message = reason.to_string();
        let (status, body) = describe(Some(Err(reason.into())));
        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(body, json!({ "error": message, "overlap": overlap }));
    }
}

fn snapshot(revision: u64, tabs: &[Value]) -> Arc<Snapshot> {
    Arc::new(Snapshot::of(revision, &json!({"api": 8, "revision": revision})).list("tabs", tabs))
}

const DIRECTORY: &str = r#"{"status":"idle","canCheck":true,"servers":[]}"#;

struct Harness {
    port: u16,
    devices: Arc<Devices>,
    saved: PathBuf,
    snapshots: watch::Sender<Arc<Snapshot>>,
    servers: watch::Sender<Bytes>,
    serve: watch::Sender<Option<Serve>>,
    _server: Handle,
}

fn harness() -> Harness {
    harness_with(|request, _| answer(request))
}

type Feeds = (watch::Sender<Arc<Snapshot>>, watch::Sender<Bytes>);

fn paired_app() -> (State, DeviceId, async_channel::Receiver<Request>, Feeds) {
    let folder = crate::test_support::scratch("remote-deadlines");
    let lock = File::create(folder.join("remote.lock")).unwrap();
    let devices = Devices::load(folder.join("remote-devices.json"), lock, now()).unwrap();
    let grant = devices.grant(LOOPBACK, now());
    let (device, _) = devices
        .redeem(&grant, LOOPBACK, "Test".into(), now())
        .unwrap();
    let (requests, received) = async_channel::unbounded();
    let snapshots = watch::Sender::new(snapshot(1, &[]));
    let servers = watch::Sender::new(Bytes::from_static(DIRECTORY.as_bytes()));
    let state = State {
        shared: Shared {
            devices: Arc::new(devices),
            requests,
            snapshots: snapshots.subscribe(),
            servers: servers.subscribe(),
            serve: watch::channel(None).1,
            instance: "abc".into(),
        },
        streams: Mutex::default(),
        asks: Semaphore::new(MAX_ASKS),
        bulk_asks: Semaphore::new(MAX_BULK_ASKS),
    };
    (state, device.id, received, (snapshots, servers))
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
        Request::Scripts(_) | Request::Inputs { .. } => {}
        Request::Paired | Request::Detach | Request::Unfollow { .. } => {}
    }
}

fn harness_with(mut gpui: impl FnMut(Request, &Devices) + Send + 'static) -> Harness {
    let folder = crate::test_support::scratch("remote-server");
    let saved = folder.join("remote-devices.json");
    let lock = File::create(folder.join("remote.lock")).unwrap();
    let devices = Arc::new(Devices::load(saved.clone(), lock, now()).unwrap());
    let shared = devices.clone();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let port = listener.local_addr().unwrap().port();
    let (requests, received) = async_channel::unbounded();
    let snapshots = watch::Sender::new(snapshot(1, &[]));
    let servers = watch::Sender::new(Bytes::from_static(DIRECTORY.as_bytes()));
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
            servers: servers.subscribe(),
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
        servers,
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
    assert_eq!(at("/api/v1/fleet", host, &local), 421);

    harness
        .serve
        .send_modify(|serve| serve.as_mut().unwrap().verified = true);
    let remote = pair_on(&harness, host, origin);
    assert_eq!(at("/api/v1/fleet", host, &remote), 200);
    assert_eq!(at("/api/v1/fleet", HOST, &remote), 401);
    assert_eq!(at("/api/v1/fleet", HOST, &local), 200);
    assert_eq!(at("/api/v1/fleet", host, &local), 401);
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
    assert_eq!(at("/api/v1/fleet", host, &remote), 421);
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
    assert!(
        shell
            .header("content-security-policy")
            .unwrap()
            .contains("manifest-src 'self'")
    );
    let etag = shell.header("etag").unwrap().to_owned();
    assert_eq!(
        get(harness.port, "/", &[("If-None-Match", &etag)]).status,
        304
    );

    assert_eq!(get(harness.port, "/api/v1/fleet", &[]).status, 401);
    assert_eq!(
        get(
            harness.port,
            "/api/v1/fleet",
            &[("Authorization", "Bearer not-a-token")]
        )
        .status,
        401
    );
    assert_eq!(get(harness.port, "/api/v1/nothing", &[]).status, 404);
}

#[test]
fn a_browser_pairs_once_on_its_origin_and_reads_tabs_with_its_token() {
    let (paired, notices) = std::sync::mpsc::channel();
    let harness = harness_with(move |request, devices| match request {
        Request::Paired => paired.send(devices.list(now()).len()).unwrap(),
        request => answer(request),
    });
    let notified = || notices.recv_timeout(Duration::from_secs(2));
    let grant = harness.devices.grant(LOOPBACK, now());
    let body = format!(r#"{{"grant":"{grant}"}}"#);
    let fixture = json!({"pairReplies":{
        "refused":{"status":403,"body":{"error":"refused"}},
        "expired":{"status":410,"body":{"error":"expired"}},
        "failed":{"status":500,"body":{"error":"storage"}}
    }});
    let json = ("Content-Type", "application/json");
    let refused = send(
        harness.port,
        "POST",
        "/api/v1/pair",
        &[("Origin", LOOPBACK), json],
        r#"{"grant":"example-grant"}"#,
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
    assert_eq!(notified(), Ok(1));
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
    assert_eq!(notified(), Ok(1), "the expired link was consumed");

    let token: serde_json::Value = serde_json::from_slice(&paired.body).unwrap();
    let bearer = format!("Bearer {}", token["token"].as_str().unwrap());
    let tabs = get(harness.port, "/api/v1/fleet", &[("Authorization", &bearer)]);
    assert_eq!(tabs.status, 200);
    assert_eq!(tabs.header("cache-control"), Some("no-store"));
    assert_eq!(tabs.body, snapshot(1, &[]).body());

    let row = json!({"id": "abc-1", "title": "Artix", "login": "online"});
    let large = snapshot(2, &vec![row; 40]);
    harness.snapshots.send_replace(large.clone());
    let gzipped = get(
        harness.port,
        "/api/v1/fleet",
        &[("Authorization", &bearer), ("Accept-Encoding", "gzip")],
    );
    assert_eq!(gzipped.header("content-encoding"), Some("gzip"));
    assert!(gzipped.body.len() * 4 < large.body().len());
    let mut decoded = GzDecoder::new(Vec::new());
    decoded.write_all(&gzipped.body).unwrap();
    assert_eq!(decoded.finish().unwrap(), large.body());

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
    let tabs = get(harness.port, "/api/v1/fleet", &[("Authorization", &bearer)]);
    assert_eq!(
        tabs.status, 200,
        "a pairing that can't be saved keeps the old token"
    );
    assert_eq!(notified(), Ok(1), "the failed pairing was rolled back");
    drop(blocked);

    assert_eq!(repair().status, 200);
    let tabs = get(harness.port, "/api/v1/fleet", &[("Authorization", &bearer)]);
    assert_eq!(
        tabs.status, 401,
        "pairing again retires the browser's old token"
    );
    assert_eq!(harness.devices.list(now()).len(), 1);
}

fn post(port: u16, path: &str, bearer: &str, body: Value) -> Reply {
    send(
        port,
        "POST",
        path,
        &[
            ("Origin", LOOPBACK),
            ("Content-Type", "application/json"),
            ("Authorization", bearer),
        ],
        &body.to_string(),
    )
}

struct Stream {
    reader: BufReader<TcpStream>,
    decoder: GzDecoder<Vec<u8>>,
    chunks: Vec<usize>,
    time: u64,
}

impl Stream {
    fn open(port: u16, bearer: &str) -> (u16, Self) {
        Self::open_with(port, bearer, "")
    }

    fn open_page(port: u16, bearer: &str, page: uuid::Uuid) -> (u16, Self) {
        Self::open_with(port, bearer, &format!("Mira-Page: {page}\r\n"))
    }

    fn open_with(port: u16, bearer: &str, headers: &str) -> (u16, Self) {
        let mut stream = connect(port);
        write!(
            stream,
            "GET /api/v1/events HTTP/1.1\r\nHost: {HOST}\r\nAuthorization: {bearer}\r\n{headers}Accept-Encoding: gzip\r\n\r\n"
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
                time: 0,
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

impl Stream {
    fn hello(&mut self) -> Value {
        self.until("event: fleet");
        let text = self.text();
        let hello: Value = serde_json::from_str(
            text.strip_prefix("event: hello\ndata: ")
                .unwrap()
                .lines()
                .next()
                .unwrap(),
        )
        .unwrap();
        assert_eq!(hello["api"], crate::remote::API);
        assert_eq!(hello["instance"], "abc");
        self.time = hello["time"].as_u64().unwrap();
        hello["streamId"].clone()
    }
}

#[test]
fn a_reconnecting_page_needs_the_current_instance_and_revision_to_resume() {
    let harness = harness();
    let bearer = pair(&harness);
    harness
        .snapshots
        .send_replace(snapshot(7, &[json!("Cysero")]));
    for (tag, expected) in [
        ("abc:7", "event: changes"),
        ("abc:6", "event: fleet"),
        ("other:7", "event: fleet"),
    ] {
        let (_, mut stream) =
            Stream::open_with(harness.port, &bearer, &format!("Mira-Fleet: {tag}\r\n"));
        stream.until("\"revision\":7");
        assert!(stream.text().contains(expected), "{tag}");
    }
}

#[test]
fn an_event_stream_sends_only_changed_rows_and_ends_when_its_device_is_revoked() {
    let harness = harness();
    let bearer = pair(&harness);
    let (status, mut stream) = Stream::open(harness.port, &bearer);
    assert_eq!(status, 200);
    let mut sends = |next: Arc<Snapshot>, event: &str| {
        harness.snapshots.send_replace(next);
        stream.until(event);
    };
    sends(
        snapshot(1, &[]),
        "event: fleet\ndata: {\"api\":8,\"revision\":1,\"tabs\":[]}\n\n",
    );
    sends(
        snapshot(2, &[json!("Artix"), json!("Cysero")]),
        "event: changes\ndata: {\"api\":8,\"revision\":2,\"tabs\":{\"from\":0,\"to\":0,\"rows\":[\"Artix\",\"Cysero\"]}}\n\n",
    );
    sends(
        snapshot(3, &[json!("Artix"), json!("Twilly")]),
        "event: changes\ndata: {\"api\":8,\"revision\":3,\"tabs\":[[1,\"Twilly\"]]}\n\n",
    );
    sends(
        snapshot(4, &[json!("Artix"), json!("Cysero")]),
        "event: changes\ndata: {\"api\":8,\"revision\":4,\"tabs\":[[1,\"Cysero\"]]}\n\n",
    );
    sends(
        snapshot(5, &[json!("Artix")]),
        "event: changes\ndata: {\"api\":8,\"revision\":5,\"tabs\":{\"from\":1,\"to\":2,\"rows\":[]}}\n\n",
    );

    assert!(
        stream
            .text()
            .contains(&format!("event: servers\ndata: {DIRECTORY}\n\n"))
    );
    let fleets = stream.text().matches("event: fleet").count();
    let checking = DIRECTORY
        .replace("idle", "running")
        .replace("true", "false");
    harness.servers.send_replace(Bytes::from(checking.clone()));
    stream.until(&format!("event: servers\ndata: {checking}\n\n"));
    assert_eq!(stream.text().matches("event: fleet").count(), fleets);

    let device = harness.devices.list(now()).remove(0).id;
    harness.devices.revoke(&device);
    assert!(stream.next_chunk().is_none());
}

#[test]
fn an_update_to_one_of_a_hundred_accounts_takes_under_300_bytes() {
    let harness = harness();
    let bearer = pair(&harness);
    let (_, mut stream) = Stream::open(harness.port, &bearer);
    let mut accounts: Vec<_> = (0..100)
        .map(|n| {
            let mut row: Value =
                serde_json::from_str(include_str!("../../../packages/web/test/fixtures/row.json"))
                    .unwrap();
            row["id"] = json!(format!("hero{n}"));
            row["name"] = json!(format!("Hero {n}"));
            row["tabId"] = json!(n);
            row["script"]["activity"] = json!(format!("Killed {n} of 200"));
            row
        })
        .collect();
    harness.snapshots.send_replace(snapshot(2, &accounts));
    stream.until("Killed 99 of 200");
    for (revision, at) in [(3, 7), (4, 61), (5, 99)] {
        let activity = format!("Killing Escherion {revision}");
        accounts[at]["script"]["activity"] = json!(activity);
        harness
            .snapshots
            .send_replace(snapshot(revision, &accounts));
        stream.until(&activity);
        let bytes = *stream.chunks.last().unwrap();
        assert!(bytes < 300, "one changed account took {bytes} bytes");
    }
}

#[tokio::test(start_paused = true)]
async fn a_quiet_stream_beats_every_five_seconds() {
    let (state, device, requests, _snapshots) = paired_app();
    let state = Arc::new(state);
    let app = async {
        while let Ok(request) = requests.recv().await {
            answer(request);
        }
    };
    let watch = async {
        let signed = Signed {
            device,
            expires: u64::MAX,
        };
        let response = events(
            state.clone(),
            signed,
            &HeaderMap::new(),
            Accepted::parse(None),
        )
        .await;
        let mut body = response.into_body();
        let mut text = String::new();
        let opened = Instant::now();
        while opened.elapsed() < Duration::from_secs(15) {
            let frame = body.frame().await.unwrap().unwrap();
            text.push_str(std::str::from_utf8(&frame.into_data().unwrap()).unwrap());
        }
        text
    };
    let text = tokio::select! {
        text = watch => text,
        () = app => panic!(),
    };
    assert_eq!(text.matches("event: beat\ndata: ").count(), 3, "{text}");
}

#[test]
fn a_device_revoked_while_its_stream_attaches_receives_nothing() {
    let harness = harness_with(|request, devices| {
        if matches!(request, Request::Attach(_)) {
            devices.revoke_all();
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
            devices.revoke_all();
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
    let (status, mut stream) = Stream::open(harness.port, &bearer);
    let id = stream.hello();
    post(
        harness.port,
        "/api/v1/events/follow",
        &bearer,
        json!({"streamId":id,"tabId":1}),
    );
    assert_eq!(status, 200);
    while stream.next_chunk().is_some() {}
    assert!(stream.text().starts_with("event: hello\n"));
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
    let tabs = get(harness.port, "/api/v1/fleet", &[("Authorization", &bearer)]);
    assert_eq!(tabs.status, 200);
    drop(idle);
}

#[test]
fn a_connection_past_the_limit_waits_for_a_place() {
    let harness = harness();
    let mut idle: Vec<_> = (0..MAX_CONNECTIONS)
        .map(|_| {
            let mut stream = connect(harness.port);
            stream.write_all(b"GET / HTTP/1.1\r\nHost: ").unwrap();
            stream
        })
        .collect();
    let mut waiting = connect(harness.port);
    write!(
        waiting,
        "GET /api/v1/health HTTP/1.1\r\nHost: {HOST}\r\n\r\n"
    )
    .unwrap();
    thread::sleep(Duration::from_millis(100));
    drop(idle.pop());
    let mut status = String::new();
    BufReader::new(waiting).read_line(&mut status).unwrap();
    assert!(status.starts_with("HTTP/1.1 200"), "{status:?}");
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

#[test]
fn a_page_that_reconnects_replaces_the_stream_it_lost() {
    let harness = harness();
    let bearer = pair(&harness);
    let page = uuid::Uuid::new_v4();
    let mut held: Vec<_> = (0..=MAX_STREAMS)
        .map(|_| {
            let (status, stream) = Stream::open_page(harness.port, &bearer, page);
            assert_eq!(status, 200);
            stream
        })
        .collect();
    while held[0].next_chunk().is_some() {}
    held.last_mut().unwrap().hello();
}

#[test]
fn one_stream_switches_logs_only_for_its_owner_and_releases_its_viewer() {
    let (events, received) = std::sync::mpsc::channel();
    let mut ticks = HashMap::new();
    let harness = harness_with(move |request, _| match request {
        Request::Follow { tab, reply } => {
            assert!(ticks.is_empty());
            let (tick, rx) = watch::channel(());
            ticks.insert(tab, tick);
            let _ = reply.send(Some(rx));
        }
        Request::Read { tab, after, reply } => {
            assert!(ticks.contains_key(&tab));
            let line = |run, text: &str| script_log::ScriptLogLine {
                id: if run { 0 } else { 1 },
                at: 123,
                level: Level::Info,
                text: text.into(),
                detail: None,
                run,
                repeats: 1,
            };
            let initial = after.is_none();
            let _ = reply.send(Some(script_log::ScriptLogPage {
                reset: initial.then_some(0),
                gap: false,
                repeat: None,
                lines: if initial {
                    vec![line(true, "Hunt started"), line(false, "Hunting")]
                } else {
                    vec![line(false, &format!("progress {tab}"))]
                },
                more: false,
                cursor: Default::default(),
            }));
            if initial {
                ticks[&tab].send_replace(());
            }
        }
        Request::Unfollow { tab } => {
            ticks.remove(&tab);
            events.send(Some(tab)).unwrap();
        }
        Request::Detach => events.send(None).unwrap(),
        request => answer(request),
    });
    let owner = pair(&harness);
    let stranger = pair(&harness);
    let (_, mut stream) = Stream::open(harness.port, &owner);
    let id = stream.hello();
    let follow = |token: &str, tab: Value| {
        post(
            harness.port,
            "/api/v1/events/follow",
            token,
            json!({"streamId":id,"tabId":tab}),
        )
        .status
    };
    assert_eq!(follow(&stranger, json!(7)), 404);
    assert_eq!(follow(&owner, json!(0)), 204);
    stream.until("progress 0");
    assert!(stream.text().contains(r#""tabId":0,"reset":0"#));
    assert!(stream.text().find("Hunt started").unwrap() < stream.text().find("Hunting").unwrap());
    assert!(stream.text().contains(r#""run":true"#));
    let event = || received.recv_timeout(Duration::from_secs(2)).unwrap();
    assert_eq!(follow(&owner, json!(0)), 204);
    assert_eq!(event(), Some(0));
    while stream.text().matches(r#""tabId":0,"reset":0"#).count() < 2 {
        stream
            .next_chunk()
            .expect("the stream ended before the replayed reset");
    }
    assert_eq!(stream.text().matches(r#""tabId":0,"reset":0"#).count(), 2);
    assert_eq!(follow(&owner, json!(7)), 204);
    stream.until("progress 7");
    assert_eq!(event(), Some(0));
    assert_eq!(follow(&owner, Value::Null), 204);
    assert_eq!(event(), Some(7));
    assert_eq!(stream.text().matches("event: hello").count(), 1);
    drop(stream);
    assert_eq!(event(), None);
    assert_eq!(follow(&owner, json!(7)), 404);
}

fn page(text: &str) -> script_log::ScriptLogPage {
    script_log::ScriptLogPage {
        reset: Some(0),
        gap: false,
        repeat: None,
        lines: vec![script_log::ScriptLogLine {
            id: 1,
            at: 0,
            level: Level::Info,
            text: text.into(),
            detail: None,
            run: false,
            repeats: 1,
        }],
        more: false,
        cursor: script_log::Cursor::default(),
    }
}

#[test]
fn only_the_first_matching_log_reset_can_reuse_the_page_a_browser_offered() {
    let (_tick, updates) = watch::channel(());
    let harness = harness_with(move |request, _| match request {
        Request::Follow { reply, .. } => {
            let _ = reply.send(Some(updates.clone()));
        }
        Request::Read { reply, .. } => {
            let _ = reply.send(Some(page("Quest complete")));
        }
        request => answer(request),
    });
    let bearer = pair(&harness);
    let held = LogEvent::of(7, &page("Quest complete")).unwrap();
    let header = format!("Mira-Log: {:x}\r\n", Sha256::digest(held));
    for tab in [7, 8] {
        let (_, mut stream) = Stream::open_with(harness.port, &bearer, &header);
        let id = stream.hello();
        let follow = || {
            post(
                harness.port,
                "/api/v1/events/follow",
                &bearer,
                json!({"streamId":id, "tabId":tab}),
            )
        };
        assert_eq!(follow().status, 204);
        stream.until("event: log");
        assert_eq!(stream.text().contains("event: log\ndata: null"), tab == 7);
        if tab == 7 {
            assert_eq!(follow().status, 204);
        }
        stream.until("Quest complete");
    }
}

#[test]
fn a_fleet_update_during_a_log_read_does_not_read_the_page_again() {
    let (reads, held) = std::sync::mpsc::channel();
    let mut ticks = Vec::new();
    let mut first = true;
    let harness = harness_with(move |request, _| match request {
        Request::Follow { reply, .. } => {
            let tick = watch::Sender::new(());
            let _ = reply.send(Some(tick.subscribe()));
            ticks.push(tick);
        }
        Request::Read { reply, .. } if mem::take(&mut first) => reads.send(reply).unwrap(),
        Request::Read { reply, .. } => {
            let _ = reply.send(Some(page("read again")));
        }
        request => answer(request),
    });
    let bearer = pair(&harness);
    let (_, mut stream) = Stream::open(harness.port, &bearer);
    let id = stream.hello();
    let followed = post(
        harness.port,
        "/api/v1/events/follow",
        &bearer,
        json!({"streamId":id,"tabId":1}),
    );
    assert_eq!(followed.status, 204);
    let reply = held.recv_timeout(Duration::from_secs(2)).unwrap();
    harness.snapshots.send_replace(snapshot(2, &[]));
    thread::sleep(Duration::from_millis(100));
    reply.send(Some(page("first read"))).unwrap();
    stream.until("event: log");
    stream.until(r#""revision":2"#);
    assert!(stream.text().contains("first read"));
    assert!(!stream.text().contains("read again"));
}

#[tokio::test(start_paused = true)]
async fn a_log_timeout_ends_a_beating_stream_without_claiming_the_tab_closed() {
    let (state, device, requests, _snapshots) = paired_app();
    for read in [false, true] {
        let (sender, body) = Channel::new(4);
        let mut writer = Writer {
            sent: None,
            log_digest: None,
            devices: state.shared.devices.clone(),
            device: device.clone(),
            sender,
            gzip: None,
            beats: time::interval_at(Instant::now() + BEAT, BEAT),
        };
        let (target, log) = watch::channel(None);
        target.send_replace(Some(7));
        let stream = feed(&state, uuid::Uuid::nil(), log, &mut writer);
        let app = async {
            let Request::Follow { mut reply, .. } = requests.recv().await.unwrap() else {
                panic!()
            };
            if read {
                time::sleep(BEAT / 2).await;
                let (_tick, changes) = watch::channel(());
                reply.send(Some(changes)).unwrap();
                let Request::Read { mut reply, .. } = requests.recv().await.unwrap() else {
                    panic!()
                };
                reply.closed().await;
            } else {
                reply.closed().await;
            }
        };
        let (ended, ()) = time::timeout(ASK_DEADLINE * 2, async { tokio::join!(stream, app) })
            .await
            .expect("a stalled log should end the stream");
        assert!(ended.is_none());
        drop(writer);
        let frames = body.collect().await.unwrap().to_bytes();
        let text = std::str::from_utf8(&frames).unwrap();
        assert!(text.contains("event: fleet"));
        assert!(!text.contains("event: log"), "{text}");
        assert_eq!(text.contains("event: beat"), read, "{text}");
        assert!(matches!(
            requests.try_recv(),
            Ok(Request::Unfollow { tab: 7 })
        ));
    }
}

#[test]
fn a_follow_the_app_refuses_releases_no_other_follower() {
    let (unfollowed, received) = std::sync::mpsc::channel();
    let mut ticks = Vec::new();
    let harness = harness_with(move |request, _| match request {
        Request::Follow { tab: 3, reply } => {
            let _ = reply.send(None);
        }
        Request::Follow { reply, .. } => {
            let tick = watch::Sender::new(());
            let _ = reply.send(Some(tick.subscribe()));
            ticks.push(tick);
        }
        Request::Read { tab, reply, .. } => {
            let _ = reply.send((tab != 4).then(|| page("following")));
        }
        Request::Unfollow { tab } => unfollowed.send(tab).unwrap(),
        request => answer(request),
    });
    let bearer = pair(&harness);
    let (_, mut stream) = Stream::open(harness.port, &bearer);
    let id = stream.hello();
    let follow = |tab: Value| {
        post(
            harness.port,
            "/api/v1/events/follow",
            &bearer,
            json!({"streamId":id,"tabId":tab}),
        )
        .status
    };
    assert_eq!(follow(json!(3)), 204);
    stream.until(r#"{"tabId":3,"closed":true}"#);
    assert_eq!(follow(json!(4)), 204);
    stream.until(r#"{"tabId":4,"closed":true}"#);
    assert_eq!(received.recv_timeout(Duration::from_secs(2)), Ok(4));
    assert_eq!(follow(json!(5)), 204);
    stream.until("following");
    assert_eq!(follow(Value::Null), 204);
    assert_eq!(received.recv_timeout(Duration::from_secs(2)), Ok(5));
}

#[tokio::test(start_paused = true)]
async fn only_accepted_script_starts_can_wait_for_queued_compiles() {
    let (state, device, requests, _snapshots) = paired_app();
    for action in ["run", "replace", "enqueue", "start_setup", "stop"] {
        let target = json!({"tabId": 7, "revision": 1});
        let mut order = match action {
            "start_setup" => {
                json!({"setupId": "00000000-0000-4000-8000-000000000001", "name": "Daily"})
            }
            "stop" => json!({"target": target}),
            _ => json!({"target": target, "scriptId": "hunt"}),
        };
        order["instance"] = json!("abc");
        order["sentAt"] = json!(now());
        order["type"] = json!(action);
        let command = serde_json::from_value(order).unwrap();
        let send = send_command(&state, device.clone(), command, None);
        let slow = async {
            let Request::Command {
                accepted, reply, ..
            } = requests.recv().await.unwrap()
            else {
                panic!()
            };
            if let Some(ack) = accepted {
                ack.send(()).unwrap();
            }
            time::sleep(SKUA_COMPILE_TIMEOUT * 2).await;
            let _ = reply.send(Ok(Value::Null));
        };
        let (response, ()) = tokio::join!(send, slow);
        assert_eq!(response.is_some(), action != "stop", "{action}");
    }
    let unclaimed = serde_json::from_value(json!({
        "type": "run", "instance": "abc", "sentAt": now(), "scriptId": "hunt",
        "target": {"tabId": 7, "revision": 1}
    }))
    .unwrap();
    assert!(
        send_command(&state, device, unclaimed, None)
            .await
            .is_none()
    );
    let Request::Command {
        accepted, reply, ..
    } = requests.recv().await.unwrap()
    else {
        panic!()
    };
    assert!(accepted.unwrap().send(()).is_err());
    assert!(reply.is_closed());
}

fn bulk_of(kind: &str, accounts: usize) -> Bulk {
    let commands: Vec<_> = (0..accounts)
        .map(|tab| {
            let mut command = json!({"type": kind, "target": {"tabId": tab, "revision": 1}});
            if kind == "run" {
                command["scriptId"] = json!("hunt");
            }
            command
        })
        .collect();
    serde_json::from_value(json!({"instance": "abc", "sentAt": now(), "commands": commands}))
        .unwrap()
}

#[tokio::test(start_paused = true)]
async fn bulk_requests_answer_in_order_and_together_leave_room_for_other_requests() {
    let (state, device, requests, _snapshots) = paired_app();
    let app = async {
        let mut busiest = 0;
        for _ in 0..60_usize.div_ceil(MAX_BULK_ASKS) {
            time::sleep(Duration::from_secs(1)).await;
            let waiting: Vec<_> = std::iter::from_fn(|| requests.try_recv().ok()).collect();
            busiest = busiest.max(waiting.len());
            for request in waiting.into_iter().rev() {
                let Request::Command { command, reply, .. } = request else {
                    panic!()
                };
                let _ = reply.send(if command.tab().is_multiple_of(2) {
                    Ok(Value::Null)
                } else {
                    Err(Refusal::Gone)
                });
            }
        }
        busiest
    };
    let (first, second, busiest) = tokio::join!(
        send_bulk(&state, &device, bulk_of("stop", 30)),
        send_bulk(&state, &device, bulk_of("stop", 30)),
        app
    );
    assert_eq!(busiest, MAX_BULK_ASKS);
    for answers in [first, second] {
        let statuses: Vec<_> = answers.iter().map(|answer| answer.status).collect();
        assert_eq!(statuses, [200, 404].repeat(15));
        assert_eq!(answers[0].body, Value::Null);
        assert_eq!(
            answers[1].body,
            json!({"error": "This tab closed. Open the account again."})
        );
    }
}

#[tokio::test(start_paused = true)]
async fn a_bulk_run_reaches_every_account_before_the_first_one_finishes() {
    const ACCOUNTS: usize = 60;
    let (state, device, requests, _snapshots) = paired_app();
    let app = async {
        let mut replies = Vec::new();
        while replies.len() < ACCOUNTS {
            let Request::Command {
                accepted, reply, ..
            } = requests.recv().await.unwrap()
            else {
                panic!()
            };
            accepted.unwrap().send(()).unwrap();
            replies.push(reply);
        }
        for reply in replies {
            let _ = reply.send(Ok(Value::Null));
        }
    };
    let bulk = send_bulk(&state, &device, bulk_of("run", ACCOUNTS));
    let (answers, ()) = time::timeout(ASK_DEADLINE, async { tokio::join!(bulk, app) })
        .await
        .expect("a run waited for another to finish");
    assert!(answers.iter().all(|answer| answer.status == 200));
}

#[test]
fn a_command_that_arrives_long_after_it_was_sent_never_runs() {
    let (ran, commands) = std::sync::mpsc::channel();
    let harness = harness_with(move |request, _| match request {
        Request::Command { reply, .. } => {
            let _ = reply.send(Ok(Value::Null));
            ran.send(()).unwrap();
        }
        request => answer(request),
    });
    let bearer = pair(&harness);
    let (_, mut stream) = Stream::open(harness.port, &bearer);
    stream.hello();
    let stop = json!({"type": "stop", "target": {"tabId": 1, "revision": 1}});
    let at = |sent_at: u64| {
        let mut single = stop.clone();
        single["instance"] = json!("abc");
        single["sentAt"] = json!(sent_at);
        let bulk = json!({"instance": "abc", "sentAt": sent_at, "commands": [stop]});
        [
            ("/api/v1/commands", single),
            ("/api/v1/commands/bulk", bulk),
        ]
        .map(|(path, body)| post(harness.port, path, &bearer, body).status)
    };
    let heard = stream.time;
    assert_eq!(at(heard), [200, 200]);
    assert_eq!(at(heard - 2 * MAX_COMMAND_AGE), [410, 410]);
    assert_eq!(at(heard + 2 * MAX_COMMAND_AGE), [410, 410]);
    assert_eq!(commands.try_iter().count(), 2);
}

#[test]
fn operational_routes_require_a_device_and_edits_require_its_origin() {
    let harness = harness_with(|request, _| match request {
        Request::Scripts(reply) => reply
            .send(Listing::new(
                Bytes::from_static(br#"{"entries":[]}"#),
                "abc:1".into(),
                Bytes::from_static(b"[]"),
            ))
            .unwrap(),
        Request::Inputs { id, reply } => reply.send(Ok(json!({"id":id}))).unwrap(),
        Request::Command {
            accepted, reply, ..
        } => {
            accepted.unwrap().send(()).unwrap();
            reply
                .send(Err(Refusal::Conflicts {
                    names: vec!["Main".into()],
                    confirm: "seen".into(),
                }))
                .unwrap();
        }
        other => answer(other),
    });
    let bearer = pair(&harness);
    for (path, body) in [
        ("scripts", json!({"entries":[]})),
        ("scripts/example/inputs", json!({"id":"example"})),
    ] {
        let path = format!("/api/v1/{path}");
        assert_eq!(get(harness.port, &path, &[]).status, 401);
        assert_eq!(
            get(harness.port, &path, &[("Authorization", &bearer)]).contract(),
            json!({"status":200,"body":body})
        );
    }
    let scripts = |tag: &str| {
        get(
            harness.port,
            "/api/v1/scripts",
            &[("Authorization", &bearer), ("If-None-Match", tag)],
        )
    };
    let sent = scripts("\"older\"");
    assert_eq!(sent.status, 200);
    assert_eq!(sent.header("mira-catalog"), Some("abc:1"));
    for (catalog, body) in [
        ("abc:1", json!([])),
        ("abc:2", json!({"entries":[]})),
        ("other:1", json!({"entries":[]})),
    ] {
        let answer = get(
            harness.port,
            "/api/v1/scripts",
            &[("Authorization", &bearer), ("Mira-Catalog", catalog)],
        );
        assert_eq!(answer.contract(), json!({"status":200,"body":body}));
    }
    let unchanged = scripts(sent.header("etag").unwrap());
    assert_eq!((unchanged.status, unchanged.body.len()), (304, 0));
    for path in [
        "/api/v1/commands",
        "/api/v1/commands/bulk",
        "/api/v1/events/follow",
    ] {
        assert_eq!(
            post(harness.port, path, "Bearer unknown", json!({})).status,
            401
        );
        assert_eq!(
            send(
                harness.port,
                "POST",
                path,
                &[("Authorization", &bearer)],
                "{}"
            )
            .status,
            403
        );
        assert_eq!(post(harness.port, path, &bearer, json!({})).status, 400);
    }
    let single = json!({
        "instance": "abc",
        "sentAt": now(),
        "type": "start_setup",
        "setupId": "00000000-0000-4000-8000-000000000001",
        "name": "Daily",
    });
    let conflict = json!({
        "status": 409,
        "body": {
            "error": "Some accounts already have scripts. Skip those accounts, add to their queues, or replace their scripts.",
            "names": ["Main"],
            "confirm": "seen",
        },
    });
    assert_eq!(
        post(harness.port, "/api/v1/commands", &bearer, single).contract(),
        conflict
    );
    let run = json!({
        "type": "run",
        "target": {"tabId": 1, "revision": 1},
        "scriptId": "hunt",
        "inputs": {"kind": "overrides", "values": {"items": "a".repeat(MAX_BODY - 512)}},
    });
    assert_eq!(
        post(
            harness.port,
            "/api/v1/commands/bulk",
            &bearer,
            json!({"instance": "abc", "sentAt": now(), "commands": vec![run; 100]})
        )
        .contract(),
        json!({"status": 200, "body": vec![conflict; 100]})
    );
    assert_eq!(get(harness.port, "/api/v1/tabs", &[]).status, 404);
}
