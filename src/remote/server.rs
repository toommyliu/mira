use std::{
    convert::Infallible,
    future::Future as _,
    io::{self, Write as _},
    mem,
    net::TcpListener as StdListener,
    pin::Pin,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    task::{Context, Poll},
    thread,
    time::Duration,
};

use flate2::{Compression, write::GzEncoder};
use http_body_util::{BodyExt as _, Either, Full, Limited, channel::Channel};
use hyper::{
    HeaderMap, Method, Request as HttpRequest, Response, StatusCode,
    body::{Bytes, Frame, Incoming},
    header::{self, HeaderValue},
    server::conn::http1,
    service::service_fn,
};
use hyper_util::rt::{TokioIo, TokioTimer};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use tokio::{
    io::{AsyncRead, AsyncWrite, ReadBuf},
    net::TcpListener,
    sync::{Semaphore, oneshot, watch},
    task::AbortHandle,
    time::{self, Instant, Sleep},
};

use super::{
    LOOPBACK, Request,
    assets::{self, Accepted},
    commands::{Action, Command, Order, Refusal},
    devices::{self, Devices, Refused, Signed, now},
    setups,
};
use crate::{accounts::setups::SetupId, scripting::Level, tabs::script_log};

const HOST: &str = "127.0.0.1:47613";
const MAX_CONNECTIONS: usize = 32;
const MAX_STREAMS: usize = 8;
const MAX_ASKS: usize = 32;
const MAX_BODY: usize = 8 << 10;
const HEADER_DEADLINE: Duration = Duration::from_secs(10);
#[cfg(not(test))]
const BODY_DEADLINE: Duration = Duration::from_secs(10);
#[cfg(test)]
const BODY_DEADLINE: Duration = Duration::from_millis(300);
const WRITE_DEADLINE: Duration = Duration::from_secs(30);
const ASK_DEADLINE: Duration = Duration::from_secs(5);
const KEEPALIVE: Duration = Duration::from_secs(20);
const GZIP_AT: usize = 512;
const SHELL_POLICY: &str = "default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self'; font-src 'self'; connect-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'";

type Body = Either<Full<Bytes>, Events>;

pub(super) struct Shared {
    pub(super) devices: Arc<Devices>,
    pub(super) requests: async_channel::Sender<Request>,
    pub(super) snapshots: watch::Receiver<Bytes>,
    pub(super) serve: watch::Receiver<Option<Serve>>,
    pub(super) instance: Arc<str>,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Serve {
    pub(super) host: String,
    pub(super) origin: String,
    pub(super) verified: bool,
}

struct State {
    shared: Shared,
    streams: AtomicUsize,
    asks: Semaphore,
}

pub(super) struct Handle {
    stop: Option<oneshot::Sender<()>>,
    thread: Option<thread::JoinHandle<()>>,
}

impl Drop for Handle {
    fn drop(&mut self) {
        drop(self.stop.take());
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

pub(super) fn spawn(listener: StdListener, shared: Shared) -> io::Result<Handle> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let (stop, stopped) = oneshot::channel();
    let state = Arc::new(State {
        shared,
        streams: AtomicUsize::new(0),
        asks: Semaphore::new(MAX_ASKS),
    });
    let thread = thread::Builder::new()
        .name("mira-remote".into())
        .spawn(move || {
            runtime.block_on(serve(listener, state, stopped));
            runtime.shutdown_background();
        })?;
    Ok(Handle {
        stop: Some(stop),
        thread: Some(thread),
    })
}

async fn serve(listener: StdListener, state: Arc<State>, mut stopped: oneshot::Receiver<()>) {
    let listener = match TcpListener::from_std(listener) {
        Ok(listener) => listener,
        Err(error) => {
            tracing::error!(%error, "couldn't use the remote access listener");
            return;
        }
    };
    let connections = Arc::new(Semaphore::new(MAX_CONNECTIONS));
    loop {
        let stream = tokio::select! {
            _ = &mut stopped => return,
            accepted = listener.accept() => match accepted {
                Ok((stream, _)) => stream,
                Err(error) => {
                    tracing::warn!(%error, "couldn't accept a remote access connection");
                    time::sleep(Duration::from_millis(100)).await;
                    continue;
                }
            },
        };
        let Ok(permit) = connections.clone().try_acquire_owned() else {
            continue;
        };
        let state = state.clone();
        tokio::spawn(async move {
            let service = service_fn(move |request| {
                let state = state.clone();
                async move { Ok::<_, Infallible>(route(state, request).await) }
            });
            let served = http1::Builder::new()
                .timer(TokioTimer::new())
                .header_read_timeout(HEADER_DEADLINE)
                .serve_connection(TokioIo::new(Stalls::new(stream)), service)
                .await;
            if let Err(error) = served {
                tracing::debug!(%error, "a remote access connection ended");
            }
            drop(permit);
        });
    }
}

async fn route(state: Arc<State>, request: HttpRequest<Incoming>) -> Response<Body> {
    let headers = request.headers();
    let serve = state.shared.serve.borrow().clone();
    let (origin, verified) = match text(headers, header::HOST) {
        Some(HOST) => (LOOPBACK.to_owned(), true),
        Some(host) => match serve {
            Some(serve) if serve.host == host => (serve.origin, serve.verified),
            _ => return status(StatusCode::MISDIRECTED_REQUEST),
        },
        None => return status(StatusCode::MISDIRECTED_REQUEST),
    };
    if headers.contains_key("tailscale-funnel-request") {
        return status(StatusCode::FORBIDDEN);
    }
    let accepted = Accepted::parse(text(headers, header::ACCEPT_ENCODING));
    let path = request.uri().path().to_owned();
    if !verified && (request.method(), path.as_str()) != (&Method::GET, "/api/v1/health") {
        return status(StatusCode::MISDIRECTED_REQUEST);
    }
    match (request.method(), path.as_str()) {
        (&Method::GET, "/api/v1/health") => json(
            StatusCode::OK,
            &Health {
                api: super::API,
                instance: &state.shared.instance,
            },
            accepted,
        ),
        (&Method::POST, "/api/v1/pair") => pair(&state, request, &origin, accepted).await,
        (&Method::GET, "/api/v1/tabs") => match sign_in(&state, request.headers(), &origin) {
            Ok(_) => tabs(&state, accepted).await,
            Err(refused) => status(refused),
        },
        (&Method::GET, "/api/v1/events") => match sign_in(&state, request.headers(), &origin) {
            Ok(signed) => {
                let log = request
                    .uri()
                    .query()
                    .and_then(|query| log_tab(query, &state));
                events(state, signed, log, accepted).await
            }
            Err(refused) => status(refused),
        },
        (&Method::GET, "/api/v1/scripts") => match sign_in(&state, request.headers(), &origin) {
            Ok(_) => scripts(&state, accepted).await,
            Err(refused) => status(refused),
        },
        (&Method::POST, path) if path.starts_with("/api/v1/tabs/") => {
            command(&state, request, &origin, accepted).await
        }
        (&Method::POST, "/api/v1/setups/start") => {
            setup(&state, request, &origin, accepted, true).await
        }
        (&Method::POST, "/api/v1/setups/stop") => {
            setup(&state, request, &origin, accepted, false).await
        }
        (_, path) if path == "/api" || path.starts_with("/api/") => status(StatusCode::NOT_FOUND),
        (&Method::GET | &Method::HEAD, path) => asset(path, request.headers(), accepted),
        _ => status(StatusCode::METHOD_NOT_ALLOWED),
    }
}

fn text(headers: &HeaderMap, name: header::HeaderName) -> Option<&str> {
    headers.get(name).and_then(|value| value.to_str().ok())
}

fn log_tab(query: &str, state: &State) -> Option<u64> {
    let id = query
        .split('&')
        .find_map(|pair| pair.strip_prefix("log="))?;
    tab_number(id, state)
}

fn tab_number(id: &str, state: &State) -> Option<u64> {
    let (instance, tab) = id.split_once('-')?;
    (instance == &*state.shared.instance)
        .then(|| tab.parse().ok())
        .flatten()
}

#[derive(Serialize)]
struct Health<'a> {
    api: u32,
    instance: &'a str,
}

#[derive(Serialize)]
struct Problem {
    error: &'static str,
}

fn status(code: StatusCode) -> Response<Body> {
    let mut response = Response::new(Either::Left(Full::new(Bytes::new())));
    *response.status_mut() = code;
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

fn json(code: StatusCode, value: &impl Serialize, accepted: Accepted) -> Response<Body> {
    json_bytes(
        code,
        Bytes::from(serde_json::to_vec(value).expect("responses serialize")),
        accepted,
    )
}

fn json_bytes(code: StatusCode, bytes: Bytes, accepted: Accepted) -> Response<Body> {
    let gzipped = (accepted.gzip && bytes.len() >= GZIP_AT).then(|| gzip(&bytes));
    let mut response = status(code);
    let headers = response.headers_mut();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    headers.insert(header::VARY, HeaderValue::from_static("Accept-Encoding"));
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    let body = match gzipped {
        Some(gzipped) => {
            headers.insert(header::CONTENT_ENCODING, HeaderValue::from_static("gzip"));
            gzipped
        }
        None => bytes,
    };
    *response.body_mut() = Either::Left(Full::new(body));
    response
}

fn gzip(bytes: &[u8]) -> Bytes {
    let mut encoder = GzEncoder::new(Vec::with_capacity(bytes.len() / 3), Compression::default());
    encoder.write_all(bytes).expect("writing to memory works");
    Bytes::from(encoder.finish().expect("writing to memory works"))
}

fn asset(path: &str, headers: &HeaderMap, accepted: Accepted) -> Response<Body> {
    let Some(asset) = assets::find(path) else {
        return status(StatusCode::NOT_FOUND);
    };
    let fresh = text(headers, header::IF_NONE_MATCH) == Some(asset.etag);
    let (encoding, bytes) = asset.body(accepted);
    let mut response = Response::new(Either::Left(Full::new(if fresh {
        Bytes::new()
    } else {
        Bytes::from_static(bytes)
    })));
    if fresh {
        *response.status_mut() = StatusCode::NOT_MODIFIED;
    }
    let headers = response.headers_mut();
    headers.insert(header::ETAG, HeaderValue::from_static(asset.etag));
    headers.insert(header::VARY, HeaderValue::from_static("Accept-Encoding"));
    headers.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static(if asset.immutable {
            "public, max-age=31536000, immutable"
        } else {
            "no-cache"
        }),
    );
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    headers.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(SHELL_POLICY),
    );
    if !fresh {
        headers.insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static(asset.content_type),
        );
        if let Some(encoding) = encoding.header() {
            headers.insert(header::CONTENT_ENCODING, HeaderValue::from_static(encoding));
        }
    }
    response
}

#[derive(Deserialize)]
struct Pairing {
    grant: String,
}

#[derive(Serialize)]
struct Paired {
    token: String,
}

async fn pair(
    state: &State,
    request: HttpRequest<Incoming>,
    origin: &str,
    accepted: Accepted,
) -> Response<Body> {
    let headers = request.headers();
    if text(headers, header::ORIGIN) != Some(origin) {
        return status(StatusCode::FORBIDDEN);
    }
    let label = devices::label(text(headers, header::USER_AGENT).unwrap_or_default());
    let previous = bearer(headers).map(str::to_owned);
    let pairing = match read_json::<Pairing>(request).await {
        Ok(pairing) => pairing,
        Err(refused) => return status(refused),
    };
    let devices = state.shared.devices.clone();
    let (device, token) = match devices.redeem(&pairing.grant, origin, label, now()) {
        Ok(paired) => paired,
        Err(Refused::Expired) => {
            return json(StatusCode::GONE, &Problem { error: "expired" }, accepted);
        }
        Err(Refused::Unknown | Refused::WrongOrigin) => {
            return json(
                StatusCode::FORBIDDEN,
                &Problem { error: "refused" },
                accepted,
            );
        }
    };
    let saved = {
        let devices = devices.clone();
        let origin = origin.to_owned();
        tokio::task::spawn_blocking(move || match previous {
            Some(previous) => devices.persist_replacing(&previous, &origin),
            None => devices.persist(),
        })
        .await
    };
    match saved {
        Ok(Ok(())) => {
            let _ = state.shared.requests.try_send(Request::Paired);
            json(StatusCode::OK, &Paired { token }, accepted)
        }
        Ok(Err(error)) => {
            tracing::error!(%error, "couldn't save a paired device");
            devices.revoke(&device.id);
            json(
                StatusCode::INTERNAL_SERVER_ERROR,
                &Problem { error: "storage" },
                accepted,
            )
        }
        Err(error) => {
            tracing::error!(%error, "saving a paired device stopped");
            devices.revoke(&device.id);
            json(
                StatusCode::INTERNAL_SERVER_ERROR,
                &Problem { error: "storage" },
                accepted,
            )
        }
    }
}

async fn read_json<T: DeserializeOwned>(request: HttpRequest<Incoming>) -> Result<T, StatusCode> {
    if !text(request.headers(), header::CONTENT_TYPE)
        .is_some_and(|kind| kind.starts_with("application/json"))
    {
        return Err(StatusCode::UNSUPPORTED_MEDIA_TYPE);
    }
    let collected = time::timeout(
        BODY_DEADLINE,
        Limited::new(request.into_body(), MAX_BODY).collect(),
    )
    .await;
    let body = match collected {
        Ok(Ok(body)) => body,
        Ok(Err(_)) => return Err(StatusCode::PAYLOAD_TOO_LARGE),
        Err(_) => return Err(StatusCode::REQUEST_TIMEOUT),
    };
    serde_json::from_slice(&body.to_bytes()).map_err(|_| StatusCode::BAD_REQUEST)
}

#[derive(Deserialize)]
struct Expected {
    revision: u64,
    script: Option<String>,
}

async fn scripts(state: &State, accepted: Accepted) -> Response<Body> {
    match ask(state, Request::Scripts).await {
        Some(json) => json_bytes(StatusCode::OK, json, accepted),
        None => status(StatusCode::SERVICE_UNAVAILABLE),
    }
}

async fn command(
    state: &State,
    request: HttpRequest<Incoming>,
    origin: &str,
    accepted: Accepted,
) -> Response<Body> {
    let target = request
        .uri()
        .path()
        .strip_prefix("/api/v1/tabs/")
        .and_then(|rest| rest.split_once('/'))
        .and_then(|(id, action)| Some((tab_number(id, state)?, Action::parse(action)?)));
    let Some((tab, action)) = target else {
        return status(StatusCode::NOT_FOUND);
    };
    let signed = match control(state, request.headers(), origin) {
        Ok(signed) => signed,
        Err(refused) => return status(refused),
    };
    let expected = match read_json::<Expected>(request).await {
        Ok(expected) => expected,
        Err(refused) => return status(refused),
    };
    let order = match (action, expected.script) {
        (Action::Run, Some(script)) => Order::Run(script),
        (Action::Replace, Some(script)) => Order::Replace(script),
        (Action::Stop, None) => Order::Stop,
        (Action::Login, None) => Order::Login,
        _ => return status(StatusCode::BAD_REQUEST),
    };
    let command = Command {
        device: signed.device,
        tab,
        revision: expected.revision,
        order,
    };
    let unprocessable = |error| {
        json(
            StatusCode::UNPROCESSABLE_ENTITY,
            &Problem { error },
            accepted,
        )
    };
    match ask(state, |reply| Request::Command { command, reply }).await {
        Some(Ok(())) => status(StatusCode::ACCEPTED),
        Some(Err(Refusal::Revoked)) => status(StatusCode::UNAUTHORIZED),
        Some(Err(Refusal::Gone)) => status(StatusCode::NOT_FOUND),
        Some(Err(Refusal::NotNow)) => status(StatusCode::CONFLICT),
        Some(Err(Refusal::Stale)) => status(StatusCode::PRECONDITION_FAILED),
        Some(Err(Refusal::Script)) => unprocessable("script"),
        Some(Err(Refusal::DotnetUnavailable)) => unprocessable("dotnet"),
        Some(Err(Refusal::Broken)) => unprocessable("broken"),
        Some(Err(Refusal::Inputs)) => unprocessable("inputs"),
        None => status(StatusCode::SERVICE_UNAVAILABLE),
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum ConflictChoice {
    Replace,
    Enqueue,
    Skip,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SetupOrder {
    id: SetupId,
    name: String,
    conflicts: Option<ConflictChoice>,
    confirm: Option<String>,
}

#[derive(Serialize)]
struct Conflicting<'a> {
    error: &'static str,
    names: &'a [String],
    confirm: &'a str,
}

async fn setup(
    state: &State,
    request: HttpRequest<Incoming>,
    origin: &str,
    accepted: Accepted,
    start: bool,
) -> Response<Body> {
    let signed = match control(state, request.headers(), origin) {
        Ok(signed) => signed,
        Err(refused) => return status(refused),
    };
    let wanted = match read_json::<SetupOrder>(request).await {
        Ok(wanted) => wanted,
        Err(refused) => return status(refused),
    };
    let order = match (start, wanted.conflicts, wanted.confirm) {
        (true, None, None) => setups::Order::Start { conflicts: None },
        (true, Some(ConflictChoice::Enqueue), None) => setups::Order::Start {
            conflicts: Some(setups::Conflicts::Enqueue),
        },
        (true, Some(ConflictChoice::Skip), None) => setups::Order::Start {
            conflicts: Some(setups::Conflicts::Skip),
        },
        (true, Some(ConflictChoice::Replace), Some(confirm)) if !confirm.is_empty() => {
            setups::Order::Start {
                conflicts: Some(setups::Conflicts::Replace(confirm)),
            }
        }
        (false, None, None) => setups::Order::Stop,
        _ => return status(StatusCode::BAD_REQUEST),
    };
    let command = setups::Command {
        device: signed.device,
        id: wanted.id,
        name: wanted.name,
        order,
    };
    let problem = |code, error| json(code, &Problem { error }, accepted);
    match ask(state, |reply| Request::Setup { command, reply }).await {
        Some(Ok(())) => status(StatusCode::ACCEPTED),
        Some(Err(setups::Refusal::Revoked)) => status(StatusCode::UNAUTHORIZED),
        Some(Err(setups::Refusal::Gone)) => status(StatusCode::NOT_FOUND),
        Some(Err(setups::Refusal::NoScript)) => problem(StatusCode::CONFLICT, "script"),
        Some(Err(setups::Refusal::NoMembers)) => problem(StatusCode::CONFLICT, "members"),
        Some(Err(setups::Refusal::PlayersFailed)) => problem(StatusCode::CONFLICT, "players"),
        Some(Err(setups::Refusal::Conflicts { names, confirm })) => json(
            StatusCode::CONFLICT,
            &Conflicting {
                error: "conflicts",
                names: &names,
                confirm: &confirm,
            },
            accepted,
        ),
        Some(Err(setups::Refusal::DotnetUnavailable)) => {
            problem(StatusCode::UNPROCESSABLE_ENTITY, "dotnet")
        }
        Some(Err(setups::Refusal::Broken)) => problem(StatusCode::UNPROCESSABLE_ENTITY, "broken"),
        Some(Err(setups::Refusal::Inputs | setups::Refusal::InputsUnreadable)) => {
            problem(StatusCode::UNPROCESSABLE_ENTITY, "inputs")
        }
        Some(Err(setups::Refusal::Window)) => problem(StatusCode::INTERNAL_SERVER_ERROR, "window"),
        Some(Err(setups::Refusal::Unreadable)) => {
            problem(StatusCode::INTERNAL_SERVER_ERROR, "accounts")
        }
        None => status(StatusCode::SERVICE_UNAVAILABLE),
    }
}

fn control(state: &State, headers: &HeaderMap, origin: &str) -> Result<Signed, StatusCode> {
    if text(headers, header::ORIGIN) != Some(origin) {
        return Err(StatusCode::FORBIDDEN);
    }
    sign_in(state, headers, origin)
}

fn bearer(headers: &HeaderMap) -> Option<&str> {
    text(headers, header::AUTHORIZATION)?.strip_prefix("Bearer ")
}

fn sign_in(state: &State, headers: &HeaderMap, origin: &str) -> Result<Signed, StatusCode> {
    let token = bearer(headers).ok_or(StatusCode::UNAUTHORIZED)?;
    let (signed, stale) = state
        .shared
        .devices
        .sign_in(token, origin, now())
        .ok_or(StatusCode::UNAUTHORIZED)?;
    if stale {
        let devices = state.shared.devices.clone();
        tokio::task::spawn_blocking(move || {
            if let Err(error) = devices.persist_last_use() {
                tracing::warn!(%error, "couldn't save when a device was last used");
            }
        });
    }
    Ok(signed)
}

struct Attached(async_channel::Sender<Request>);

impl Drop for Attached {
    fn drop(&mut self) {
        let _ = self.0.try_send(Request::Detach);
    }
}

struct Following {
    tab: u64,
    tick: watch::Receiver<()>,
    after: Option<script_log::Cursor>,
    _unfollow: Unfollow,
}

struct Unfollow(async_channel::Sender<Request>, u64);

impl Drop for Unfollow {
    fn drop(&mut self) {
        let _ = self.0.try_send(Request::Unfollow { tab: self.1 });
    }
}

async fn ask<T>(state: &State, request: impl FnOnce(oneshot::Sender<T>) -> Request) -> Option<T> {
    let _permit = time::timeout(ASK_DEADLINE, state.asks.acquire())
        .await
        .ok()?
        .ok()?;
    let (reply, replied) = oneshot::channel();
    state.shared.requests.try_send(request(reply)).ok()?;
    time::timeout(ASK_DEADLINE, replied).await.ok()?.ok()
}

async fn attach(state: &State) -> Option<Attached> {
    let attached = Attached(state.shared.requests.clone());
    ask(state, Request::Attach).await?;
    Some(attached)
}

async fn follow(state: &State, tab: u64) -> Option<Following> {
    let unfollow = Unfollow(state.shared.requests.clone(), tab);
    let tick = ask(state, |reply| Request::Follow { tab, reply })
        .await
        .flatten()?;
    Some(Following {
        tab,
        tick,
        after: None,
        _unfollow: unfollow,
    })
}

async fn tabs(state: &State, accepted: Accepted) -> Response<Body> {
    let Some(_attached) = attach(state).await else {
        return status(StatusCode::SERVICE_UNAVAILABLE);
    };
    let json = state.shared.snapshots.borrow().clone();
    json_bytes(StatusCode::OK, json, accepted)
}

struct Slot(Arc<State>);

impl Drop for Slot {
    fn drop(&mut self) {
        self.0.streams.fetch_sub(1, Ordering::Relaxed);
    }
}

async fn events(
    state: Arc<State>,
    signed: Signed,
    log: Option<u64>,
    accepted: Accepted,
) -> Response<Body> {
    if state.streams.fetch_add(1, Ordering::Relaxed) >= MAX_STREAMS {
        state.streams.fetch_sub(1, Ordering::Relaxed);
        return status(StatusCode::SERVICE_UNAVAILABLE);
    }
    let slot = Slot(state.clone());
    let Some(attached) = attach(&state).await else {
        return status(StatusCode::SERVICE_UNAVAILABLE);
    };
    let (sender, body) = Channel::new(4);
    let writer = Writer {
        sender,
        gzip: accepted
            .gzip
            .then(|| GzEncoder::new(Vec::new(), Compression::default())),
    };
    let gzipped = writer.gzip.is_some();
    let producer = tokio::spawn(async move {
        let _held = (slot, attached);
        stream(&state, signed, log, writer).await;
    });
    let mut response = Response::new(Either::Right(Events {
        body,
        producer: producer.abort_handle(),
    }));
    let headers = response.headers_mut();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/event-stream"),
    );
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(header::VARY, HeaderValue::from_static("Accept-Encoding"));
    headers.insert("x-accel-buffering", HeaderValue::from_static("no"));
    if gzipped {
        headers.insert(header::CONTENT_ENCODING, HeaderValue::from_static("gzip"));
    }
    response
}

async fn stream(state: &State, signed: Signed, log: Option<u64>, mut writer: Writer) -> Option<()> {
    let devices = &state.shared.devices;
    let mut revocations = devices.revocations();
    let revoked = async {
        while devices.holds(&signed.device, now()) {
            if revocations.changed().await.is_err() {
                std::future::pending::<()>().await;
            }
        }
    };
    let expiry = time::sleep(Duration::from_secs(signed.expires.saturating_sub(now())));
    tokio::select! {
        biased;
        () = revoked => None,
        () = expiry => None,
        sent = feed(state, log, &mut writer) => sent,
    }
}

async fn feed(state: &State, log: Option<u64>, writer: &mut Writer) -> Option<()> {
    let mut snapshots = state.shared.snapshots.clone();
    let first = snapshots.borrow_and_update().clone();
    writer.event("tabs", &first).await?;
    let mut following = match log {
        Some(tab) => {
            let following = follow(state, tab).await;
            if following.is_none() {
                writer.event("log", br#"{"closed":true}"#).await?;
            }
            following
        }
        None => None,
    };
    let mut pending = following.is_some();
    let mut keepalive = time::interval_at(Instant::now() + KEEPALIVE, KEEPALIVE);
    loop {
        if pending && let Some(follow) = following.as_mut() {
            let page = ask(state, |reply| Request::Read {
                tab: follow.tab,
                after: follow.after,
                reply,
            })
            .await
            .flatten();
            match page {
                Some(page) => {
                    follow.after = Some(page.cursor);
                    pending = page.more;
                    if let Some(event) = LogEvent::of(&page) {
                        writer.event("log", &event).await?;
                    }
                }
                None => {
                    following = None;
                    pending = false;
                    writer.event("log", br#"{"closed":true}"#).await?;
                }
            }
            continue;
        }
        tokio::select! {
            changed = snapshots.changed() => {
                changed.ok()?;
                let json = snapshots.borrow_and_update().clone();
                writer.event("tabs", &json).await?;
            }
            ticked = async { following.as_mut()?.tick.changed().await.ok() }, if following.is_some() => {
                if ticked.is_some() {
                    pending = true;
                } else {
                    following = None;
                    writer.event("log", br#"{"closed":true}"#).await?;
                }
            }
            _ = keepalive.tick() => writer.comment().await?,
        }
    }
}

struct Writer {
    sender: http_body_util::channel::Sender<Bytes>,
    gzip: Option<GzEncoder<Vec<u8>>>,
}

impl Writer {
    async fn event(&mut self, name: &str, data: &[u8]) -> Option<()> {
        let mut frame = Vec::with_capacity(name.len() + data.len() + 16);
        frame.extend_from_slice(b"event: ");
        frame.extend_from_slice(name.as_bytes());
        frame.extend_from_slice(b"\ndata: ");
        frame.extend_from_slice(data);
        frame.extend_from_slice(b"\n\n");
        self.send(frame).await
    }

    async fn comment(&mut self) -> Option<()> {
        self.send(b":\n\n".to_vec()).await
    }

    async fn send(&mut self, frame: Vec<u8>) -> Option<()> {
        let chunk = match &mut self.gzip {
            Some(encoder) => {
                encoder.write_all(&frame).ok()?;
                encoder.flush().ok()?;
                Bytes::from(mem::take(encoder.get_mut()))
            }
            None => Bytes::from(frame),
        };
        self.sender.send_data(chunk).await.ok()
    }
}

struct Events {
    body: Channel<Bytes>,
    producer: AbortHandle,
}

impl Drop for Events {
    fn drop(&mut self) {
        self.producer.abort();
    }
}

impl hyper::body::Body for Events {
    type Data = Bytes;
    type Error = Infallible;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, Infallible>>> {
        Pin::new(&mut self.body).poll_frame(cx)
    }
}

struct Stalls<T> {
    io: T,
    stalled: Option<Pin<Box<Sleep>>>,
}

impl<T> Stalls<T> {
    fn new(io: T) -> Self {
        Self { io, stalled: None }
    }

    fn deadline<R>(
        &mut self,
        cx: &mut Context<'_>,
        polled: Poll<io::Result<R>>,
    ) -> Poll<io::Result<R>> {
        if polled.is_ready() {
            self.stalled = None;
            return polled;
        }
        let stalled = self
            .stalled
            .get_or_insert_with(|| Box::pin(time::sleep(WRITE_DEADLINE)));
        match stalled.as_mut().poll(cx) {
            Poll::Ready(()) => Poll::Ready(Err(io::ErrorKind::TimedOut.into())),
            Poll::Pending => Poll::Pending,
        }
    }
}

impl<T: AsyncRead + Unpin> AsyncRead for Stalls<T> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.io).poll_read(cx, buf)
    }
}

impl<T: AsyncWrite + Unpin> AsyncWrite for Stalls<T> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        let polled = Pin::new(&mut self.io).poll_write(cx, buf);
        self.deadline(cx, polled)
    }

    fn poll_write_vectored(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bufs: &[io::IoSlice<'_>],
    ) -> Poll<io::Result<usize>> {
        let polled = Pin::new(&mut self.io).poll_write_vectored(cx, bufs);
        self.deadline(cx, polled)
    }

    fn is_write_vectored(&self) -> bool {
        self.io.is_write_vectored()
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let polled = Pin::new(&mut self.io).poll_flush(cx);
        self.deadline(cx, polled)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.io).poll_shutdown(cx)
    }
}

#[derive(Serialize)]
struct LogEvent<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    reset: Option<u64>,
    #[serde(skip_serializing_if = "is_false")]
    gap: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    repeat: Option<LineJson<'a>>,
    #[serde(skip_serializing_if = "<[_]>::is_empty")]
    lines: Vec<LineJson<'a>>,
}

impl LogEvent<'_> {
    fn of(page: &script_log::ScriptLogPage) -> Option<Vec<u8>> {
        let event = LogEvent {
            reset: page.reset,
            gap: page.gap,
            repeat: page.repeat.as_ref().map(LineJson::of),
            lines: page.lines.iter().map(LineJson::of).collect(),
        };
        let empty =
            event.reset.is_none() && !event.gap && event.repeat.is_none() && event.lines.is_empty();
        (!empty).then(|| serde_json::to_vec(&event).expect("log lines serialize"))
    }
}

#[derive(Serialize)]
struct LineJson<'a> {
    id: u64,
    at: i64,
    level: &'static str,
    text: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    detail: Option<&'a str>,
    #[serde(skip_serializing_if = "is_false")]
    run: bool,
    #[serde(skip_serializing_if = "is_one")]
    repeats: u32,
}

impl<'a> LineJson<'a> {
    fn of(line: &'a script_log::ScriptLogLine) -> Self {
        Self {
            id: line.id,
            at: line.at,
            level: match line.level {
                Level::Debug => "debug",
                Level::Info => "info",
                Level::Warn => "warn",
                Level::Error => "error",
            },
            text: &line.text,
            detail: line.detail.as_deref(),
            run: line.run,
            repeats: line.repeats,
        }
    }
}

fn is_false(value: &bool) -> bool {
    !value
}

fn is_one(value: &u32) -> bool {
    *value == 1
}

#[cfg(test)]
mod tests;
