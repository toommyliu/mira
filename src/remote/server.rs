use std::{
    collections::HashMap,
    convert::Infallible,
    future::Future as _,
    io::{self, Write as _},
    mem,
    net::TcpListener as StdListener,
    pin::{Pin, pin},
    sync::{Arc, Mutex},
    task::{Context, Poll},
    thread,
    time::Duration,
};

use flate2::{Compression, write::GzEncoder};
use futures::future::join_all;
use http_body_util::{BodyExt as _, Either, Full, Limited, channel::Channel};
use hyper::{
    HeaderMap, Method, Request as HttpRequest, Response, StatusCode,
    body::{Bytes, Frame, Incoming},
    header::{self, HeaderName, HeaderValue},
    server::conn::http1,
    service::service_fn,
};
use hyper_util::rt::{TokioIo, TokioTimer};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::json;
use sha2::{Digest as _, Sha256};
use tokio::{
    io::{AsyncRead, AsyncWrite, ReadBuf},
    net::TcpListener,
    sync::{Semaphore, SemaphorePermit, oneshot, watch},
    task::AbortHandle,
    time::{self, Instant, Interval, Sleep},
};

use super::{
    DeviceId, LOOPBACK, Request,
    assets::{self, Accepted},
    catalog::Listing,
    commands::{Bulk, Command, Refusal},
    devices::{self, Devices, Refused, Signed, now},
    snapshot::Snapshot,
};
use crate::{
    scripting::{Level, SKUA_COMPILE_TIMEOUT},
    tabs::script_log,
};

const HOST: &str = "127.0.0.1:47613";
const MAX_CONNECTIONS: usize = 32;
const MAX_STREAMS: usize = 8;
const MAX_ASKS: usize = 32;
const MAX_BULK_ASKS: usize = MAX_ASKS / 2;
const MAX_BODY: usize = 8 << 10;
const MAX_BULK_BODY: usize = 1 << 20;
const HEADER_DEADLINE: Duration = Duration::from_secs(10);
#[cfg(not(test))]
const BODY_DEADLINE: Duration = Duration::from_secs(10);
#[cfg(test)]
const BODY_DEADLINE: Duration = Duration::from_millis(300);
const WRITE_DEADLINE: Duration = Duration::from_secs(30);
const ASK_DEADLINE: Duration = Duration::from_secs(5);
const BEAT: Duration = Duration::from_secs(5);
const MAX_COMMAND_AGE: u64 = 30;
const GZIP_AT: usize = 512;
const FLEET: HeaderName = HeaderName::from_static("mira-fleet");
const LOG: HeaderName = HeaderName::from_static("mira-log");
const PAGE: HeaderName = HeaderName::from_static("mira-page");
const CATALOG: HeaderName = HeaderName::from_static("mira-catalog");
const SHELL_POLICY: &str = "default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self'; font-src 'self'; connect-src 'self'; manifest-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'";

type Body = Either<Full<Bytes>, Events>;

pub(super) struct Shared {
    pub(super) devices: Arc<Devices>,
    pub(super) requests: async_channel::Sender<Request>,
    pub(super) snapshots: watch::Receiver<Arc<Snapshot>>,
    pub(super) servers: watch::Receiver<Bytes>,
    pub(super) serve: watch::Receiver<Option<Serve>>,
    pub(super) instance: Arc<str>,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Serve {
    pub(super) host: String,
    pub(super) origin: String,
    pub(super) verified: bool,
}

struct StreamControl {
    device: DeviceId,
    page: uuid::Uuid,
    target: watch::Sender<Option<u64>>,
}

struct State {
    shared: Shared,
    streams: Mutex<HashMap<uuid::Uuid, StreamControl>>,
    asks: Semaphore,
    bulk_asks: Semaphore,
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
        streams: Mutex::default(),
        asks: Semaphore::new(MAX_ASKS),
        bulk_asks: Semaphore::new(MAX_BULK_ASKS),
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
        let next = async {
            let permit = connections.clone().acquire_owned().await;
            (permit, listener.accept().await)
        };
        let (permit, stream) = tokio::select! {
            _ = &mut stopped => return,
            (permit, accepted) = next => match accepted {
                Ok((stream, _)) => (permit, stream),
                Err(error) => {
                    tracing::warn!(%error, "couldn't accept a remote access connection");
                    time::sleep(Duration::from_millis(100)).await;
                    continue;
                }
            },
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
        (&Method::GET, "/api/v1/fleet" | "/api/v1/events" | "/api/v1/scripts") => {
            let signed = match sign_in(&state, request.headers(), &origin) {
                Ok(signed) => signed,
                Err(code) => return status(code),
            };
            match path.as_str() {
                "/api/v1/events" => events(state, signed, request.headers(), accepted).await,
                "/api/v1/fleet" => fleet(&state, accepted).await,
                _ => match ask(&state, Request::Scripts).await {
                    Some(listing) => scripts(listing, request.headers(), accepted),
                    None => refused(Refusal::Busy, accepted),
                },
            }
        }
        (&Method::GET, path) if path.starts_with("/api/v1/scripts/") => {
            if let Err(code) = sign_in(&state, request.headers(), &origin) {
                return status(code);
            }
            let Some(id) = path
                .trim_start_matches("/api/v1/scripts/")
                .strip_suffix("/inputs")
                .filter(|id| !id.is_empty() && !id.contains('/'))
            else {
                return status(StatusCode::NOT_FOUND);
            };
            result(
                ask(&state, |reply| Request::Inputs {
                    id: id.into(),
                    reply,
                })
                .await,
                accepted,
            )
        }
        (&Method::POST, "/api/v1/events/follow" | "/api/v1/commands" | "/api/v1/commands/bulk") => {
            let signed = match control(&state, request.headers(), &origin) {
                Ok(signed) => signed,
                Err(code) => return status(code),
            };
            if path.ends_with("/follow") {
                let follow = match read_json::<Follow>(request, MAX_BODY).await {
                    Ok(body) => body,
                    Err(code) => return invalid(code, accepted),
                };
                let streams = state.streams.lock().unwrap();
                let Some(stream) = streams
                    .get(&follow.stream_id)
                    .filter(|stream| stream.device == signed.device)
                else {
                    return refused(Refusal::Stream, accepted);
                };
                stream.target.send_replace(follow.tab_id);
                return status(StatusCode::NO_CONTENT);
            }
            if path.ends_with("/bulk") {
                return match read_json::<Bulk>(request, MAX_BULK_BODY).await {
                    Ok(bulk) if late(bulk.sent_at) => refused(Refusal::Late, accepted),
                    Ok(bulk) => json(
                        StatusCode::OK,
                        &send_bulk(&state, &signed.device, bulk).await,
                        accepted,
                    ),
                    Err(code) => invalid(code, accepted),
                };
            }
            let command = match read_json::<Command>(request, MAX_BODY).await {
                Ok(command) if late(command.sent_at) => {
                    return refused(Refusal::Late, accepted);
                }
                Ok(command) => Box::new(command),
                Err(code) => return invalid(code, accepted),
            };
            result(
                send_command(&state, signed.device, command, None).await,
                accepted,
            )
        }
        (_, path) if path == "/api" || path.starts_with("/api/") => status(StatusCode::NOT_FOUND),
        (&Method::GET | &Method::HEAD, path) => asset(path, request.headers(), accepted),
        _ => status(StatusCode::METHOD_NOT_ALLOWED),
    }
}

fn late(sent_at: u64) -> bool {
    sent_at.abs_diff(now()) > MAX_COMMAND_AGE
}

fn text(headers: &HeaderMap, name: HeaderName) -> Option<&str> {
    headers.get(name).and_then(|value| value.to_str().ok())
}

#[derive(Serialize)]
struct Health<'a> {
    api: u32,
    instance: &'a str,
}

#[derive(Serialize)]
struct Problem<'a> {
    error: &'a str,
}

#[derive(Serialize)]
struct ScheduleConflict<'a> {
    error: &'a str,
    overlap: bool,
}

#[derive(Serialize)]
struct Conflicting<'a> {
    error: &'a str,
    names: &'a [String],
    confirm: &'a str,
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

fn scripts(listing: Listing, headers: &HeaderMap, accepted: Accepted) -> Response<Body> {
    let Listing {
        json,
        etag,
        catalog,
        presets,
    } = listing;
    let mut response = if text(headers, header::IF_NONE_MATCH) == Some(&etag) {
        status(StatusCode::NOT_MODIFIED)
    } else if text(headers, CATALOG) == Some(&catalog) {
        json_bytes(StatusCode::OK, presets, accepted)
    } else {
        json_bytes(StatusCode::OK, json, accepted)
    };
    response.headers_mut().insert(
        CATALOG,
        HeaderValue::from_str(&catalog).expect("a catalog revision is a valid header"),
    );
    response.headers_mut().insert(
        header::VARY,
        HeaderValue::from_static("Accept-Encoding, Mira-Catalog"),
    );
    response.headers_mut().insert(
        header::ETAG,
        HeaderValue::from_str(&etag).expect("a quoted hex digest is a valid header"),
    );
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
    let pairing = match read_json::<Pairing>(request, MAX_BODY).await {
        Ok(pairing) => pairing,
        Err(refused) => return status(refused),
    };
    let devices = state.shared.devices.clone();
    let (device, token) = match devices.redeem(&pairing.grant, origin, label, now()) {
        Ok(paired) => paired,
        Err(Refused::Expired) => {
            let _ = state.shared.requests.try_send(Request::Paired);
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
        .map_err(io::Error::from)
        .flatten()
    };
    let response = match saved {
        Ok(()) => json(StatusCode::OK, &Paired { token }, accepted),
        Err(error) => {
            tracing::error!(%error, "couldn't save a paired device");
            devices.revoke(&device.id);
            json(
                StatusCode::INTERNAL_SERVER_ERROR,
                &Problem { error: "storage" },
                accepted,
            )
        }
    };
    let _ = state.shared.requests.try_send(Request::Paired);
    response
}

async fn read_json<T: DeserializeOwned>(
    request: HttpRequest<Incoming>,
    limit: usize,
) -> Result<T, StatusCode> {
    if !text(request.headers(), header::CONTENT_TYPE)
        .is_some_and(|kind| kind.starts_with("application/json"))
    {
        return Err(StatusCode::UNSUPPORTED_MEDIA_TYPE);
    }
    let collected = time::timeout(
        BODY_DEADLINE,
        Limited::new(request.into_body(), limit).collect(),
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
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Follow {
    stream_id: uuid::Uuid,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    tab_id: Option<u64>,
}

type Outcome = Option<Result<serde_json::Value, Refusal>>;

fn describe(outcome: Outcome) -> (StatusCode, serde_json::Value) {
    let reason = match outcome {
        Some(Ok(body)) => return (StatusCode::OK, body),
        Some(Err(reason)) => reason,
        None => Refusal::Busy,
    };
    let (code, error) = reason.describe();
    let body = match &reason {
        Refusal::Conflicts { names, confirm } => json!(Conflicting {
            error,
            names,
            confirm,
        }),
        Refusal::ScheduleConflict { overlap, .. } => json!(ScheduleConflict {
            error,
            overlap: *overlap,
        }),
        _ => json!(Problem { error }),
    };
    (code, body)
}

fn result(outcome: Outcome, accepted: Accepted) -> Response<Body> {
    let (code, body) = describe(outcome);
    json(code, &body, accepted)
}

fn invalid(code: StatusCode, accepted: Accepted) -> Response<Body> {
    let message = match code {
        StatusCode::PAYLOAD_TOO_LARGE => {
            "The request is too large. Send fewer accounts or shorter inputs."
        }
        StatusCode::REQUEST_TIMEOUT => "The request took too long. Try again.",
        _ => "Mira couldn't read the request. Reload the page and try again.",
    };
    json(code, &Problem { error: message }, accepted)
}

fn refused(reason: Refusal, accepted: Accepted) -> Response<Body> {
    result(Some(Err(reason)), accepted)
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
    pending: bool,
    _unfollow: Unfollow,
}

struct Unfollow(Option<async_channel::Sender<Request>>, u64);

impl Drop for Unfollow {
    fn drop(&mut self) {
        if let Some(requests) = &self.0 {
            let _ = requests.try_send(Request::Unfollow { tab: self.1 });
        }
    }
}

async fn send_command(
    state: &State,
    device: DeviceId,
    command: Box<Command>,
    turn: Option<SemaphorePermit<'_>>,
) -> Outcome {
    let reads_inputs = command.reads_script_inputs();
    let request = |reply, accepted| Request::Command {
        device,
        command,
        accepted,
        reply,
    };
    if !reads_inputs {
        return ask(state, |reply| request(reply, None)).await;
    }
    // Bound the handoff to the app. Compiles share a queue and each step
    // gets its own timeout once it starts. Dropping the reply still cancels.
    let (reply, received) = oneshot::channel();
    ask(state, |ack| request(reply, Some(ack))).await?;
    drop(turn);
    received.await.ok()
}

#[derive(Serialize)]
struct Answered {
    status: u16,
    body: serde_json::Value,
}

async fn send_bulk(state: &State, device: &DeviceId, bulk: Bulk) -> Vec<Answered> {
    join_all(bulk.into_commands().map(async |command| {
        let turn = state.bulk_asks.acquire().await.ok();
        let (code, body) =
            describe(send_command(state, device.clone(), Box::new(command), turn).await);
        Answered {
            status: code.as_u16(),
            body,
        }
    }))
    .await
}

async fn ask<T>(state: &State, request: impl FnOnce(oneshot::Sender<T>) -> Request) -> Option<T> {
    Some(subscribe(state, request, || ()).await?.0)
}

// Acquire the drop guard only after queuing the matching request. Cancellation
// while waiting for an ask permit must not detach another viewer.
async fn subscribe<T, G>(
    state: &State,
    request: impl FnOnce(oneshot::Sender<T>) -> Request,
    guard: impl FnOnce() -> G,
) -> Option<(T, G)> {
    let _permit = time::timeout(ASK_DEADLINE, state.asks.acquire())
        .await
        .ok()?
        .ok()?;
    let (reply, replied) = oneshot::channel();
    let request = request(reply);
    let deadline = match &request {
        Request::Inputs { .. } => SKUA_COMPILE_TIMEOUT + ASK_DEADLINE,
        _ => ASK_DEADLINE,
    };
    state.shared.requests.try_send(request).ok()?;
    let guard = guard();
    Some((time::timeout(deadline, replied).await.ok()?.ok()?, guard))
}

async fn attach(state: &State) -> Option<Attached> {
    Some(
        subscribe(state, Request::Attach, || {
            Attached(state.shared.requests.clone())
        })
        .await?
        .1,
    )
}

// No reply ends the stream so the dashboard reconnects. Only an explicit
// reply from the app can say the log is gone.
async fn follow(state: &State, tab: u64) -> Option<Option<Following>> {
    let (tick, mut unfollow) = subscribe(
        state,
        |reply| Request::Follow { tab, reply },
        || Unfollow(Some(state.shared.requests.clone()), tab),
    )
    .await?;
    let Some(tick) = tick else {
        unfollow.0 = None;
        return Some(None);
    };
    Some(Some(Following {
        tab,
        tick,
        after: None,
        pending: true,
        _unfollow: unfollow,
    }))
}

async fn fleet(state: &State, accepted: Accepted) -> Response<Body> {
    let Some(_attached) = attach(state).await else {
        return refused(Refusal::Busy, accepted);
    };
    let json = Bytes::copy_from_slice(state.shared.snapshots.borrow().body());
    json_bytes(StatusCode::OK, json, accepted)
}

struct Slot(Arc<State>, uuid::Uuid);

impl Drop for Slot {
    fn drop(&mut self) {
        self.0.streams.lock().unwrap().remove(&self.1);
    }
}

async fn events(
    state: Arc<State>,
    signed: Signed,
    headers: &HeaderMap,
    accepted: Accepted,
) -> Response<Body> {
    let page = text(headers, PAGE)
        .and_then(|id| id.parse().ok())
        .unwrap_or_else(uuid::Uuid::new_v4);
    let id = uuid::Uuid::new_v4();
    let (target, log) = watch::channel(None);
    {
        let mut streams = state.streams.lock().unwrap();
        streams.retain(|_, stream| stream.device != signed.device || stream.page != page);
        if streams.len() >= MAX_STREAMS {
            return refused(Refusal::Busy, accepted);
        }
        streams.insert(
            id,
            StreamControl {
                device: signed.device.clone(),
                page,
                target,
            },
        );
    }
    let slot = Slot(state.clone(), id);
    // Attaching the first viewer can publish a newer snapshot.
    let sent = text(headers, FLEET).and_then(|tag| {
        let (instance, revision) = tag.split_once(':')?;
        let current = state.shared.snapshots.borrow();
        (instance == state.shared.instance.as_ref()
            && current.revision != 0
            && current.revision == revision.parse::<u64>().ok()?)
        .then(|| current.clone())
    });
    let Some(attached) = attach(&state).await else {
        return refused(Refusal::Busy, accepted);
    };
    let (sender, body) = Channel::new(4);
    let writer = Writer {
        sent,
        log_digest: text(headers, LOG)
            .filter(|s| s.len() == 64)
            .map(str::to_owned),
        devices: state.shared.devices.clone(),
        device: signed.device.clone(),
        sender,
        gzip: accepted
            .gzip
            .then(|| GzEncoder::new(Vec::new(), Compression::default())),
        beats: time::interval_at(Instant::now() + BEAT, BEAT),
    };
    let gzipped = writer.gzip.is_some();
    let producer = tokio::spawn(async move {
        let _held = (slot, attached);
        stream(&state, signed, id, log, writer).await;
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

async fn stream(
    state: &State,
    signed: Signed,
    id: uuid::Uuid,
    log: watch::Receiver<Option<u64>>,
    mut writer: Writer,
) -> Option<()> {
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
        sent = feed(state, id, log, &mut writer) => sent,
    }
}

async fn feed(
    state: &State,
    id: uuid::Uuid,
    mut target: watch::Receiver<Option<u64>>,
    writer: &mut Writer,
) -> Option<()> {
    let hello = Hello {
        api: super::API,
        instance: &state.shared.instance,
        stream_id: id,
        time: now(),
    };
    writer
        .event(
            "hello",
            &serde_json::to_vec(&hello).expect("hello serializes"),
        )
        .await?;
    let mut servers = state.shared.servers.clone();
    let directory = servers.borrow_and_update().clone();
    writer.event("servers", &directory).await?;
    let mut snapshots = state.shared.snapshots.clone();
    let initial = snapshots.borrow_and_update().clone();
    writer.fleet(initial).await?;
    let mut following: Option<Following> = None;
    loop {
        tokio::select! {
            biased;
            changed = target.changed() => {
                changed.ok()?;
                following = None;
                let selected = *target.borrow_and_update();
                if let Some(tab) = selected {
                    following = writer.meanwhile(follow(state, tab)).await??;
                    if following.is_none() {writer.closed(tab).await?;}
                }
            }
            changed = servers.changed() => {
                changed.ok()?;
                let json = servers.borrow_and_update().clone();
                writer.event("servers", &json).await?;
            }
            changed = snapshots.changed() => {
                changed.ok()?;
                let latest = snapshots.borrow_and_update().clone();
                writer.fleet(latest).await?;
            }
            _ = writer.beats.tick() => writer.beat().await?,
            ticked = async { following.as_mut()?.tick.changed().await.ok() }, if following.as_ref().is_some_and(|follow| !follow.pending) => {
                if ticked.is_none() {
                    if let Some(follow) = following.take() {writer.closed(follow.tab).await?;}
                } else if let Some(follow) = following.as_mut() {
                    follow.pending = true;
                }
            }
            () = std::future::ready(()), if following.as_ref().is_some_and(|follow| follow.pending) => {
                let Some(follow) = following.as_mut() else {continue};
                let (tab, after) = (follow.tab, follow.after);
                let read = ask(state, |reply| Request::Read { tab, after, reply });
                let page = writer.meanwhile(read).await??;
                if target.has_changed().ok()? {continue;}
                let Some(follow) = following.as_mut() else {continue};
                if let Some(page) = page {
                    follow.after = Some(page.cursor);
                    follow.pending = page.more;
                    if let Some(event) = LogEvent::of(follow.tab, &page) {
                        let unchanged = writer.log_digest.take().is_some_and(|held| {
                            page.reset.is_some() && held == format!("{:x}", Sha256::digest(&event))
                        });
                        writer.event("log", if unchanged { b"null" } else { &event }).await?;
                    }
                } else {
                    writer.closed(follow.tab).await?;
                    following = None;
                }
            }
        }
    }
}

struct Writer {
    sent: Option<Arc<Snapshot>>,
    log_digest: Option<String>,
    devices: Arc<Devices>,
    device: DeviceId,
    sender: http_body_util::channel::Sender<Bytes>,
    gzip: Option<GzEncoder<Vec<u8>>>,
    beats: Interval,
}

impl Writer {
    async fn fleet(&mut self, latest: Arc<Snapshot>) -> Option<()> {
        match self
            .sent
            .as_ref()
            .and_then(|sent| latest.changes_since(sent))
        {
            Some(changes) => self.event("changes", &changes).await?,
            None => self.event("fleet", latest.body()).await?,
        }
        self.sent = Some(latest);
        Some(())
    }

    async fn meanwhile<T>(&mut self, work: impl Future<Output = T>) -> Option<T> {
        let mut work = pin!(work);
        loop {
            tokio::select! {
                biased;
                done = &mut work => return Some(done),
                _ = self.beats.tick() => self.beat().await?,
            }
        }
    }

    async fn beat(&mut self) -> Option<()> {
        self.event("beat", now().to_string().as_bytes()).await
    }

    async fn closed(&mut self, tab: u64) -> Option<()> {
        self.log_digest = None;
        let closed = Closed {
            tab_id: tab,
            closed: true,
        };
        self.event(
            "log",
            &serde_json::to_vec(&closed).expect("closed serializes"),
        )
        .await
    }

    async fn event(&mut self, name: &str, data: &[u8]) -> Option<()> {
        let mut frame = Vec::with_capacity(name.len() + data.len() + 16);
        frame.extend_from_slice(b"event: ");
        frame.extend_from_slice(name.as_bytes());
        frame.extend_from_slice(b"\ndata: ");
        frame.extend_from_slice(data);
        frame.extend_from_slice(b"\n\n");
        self.send(frame).await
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
        // A page read can complete in the same poll as a revocation.
        if !self.devices.holds(&self.device, now()) {
            return None;
        }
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
#[serde(rename_all = "camelCase")]
struct Hello<'a> {
    api: u32,
    instance: &'a str,
    stream_id: uuid::Uuid,
    time: u64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Closed {
    tab_id: u64,
    closed: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct LogEvent<'a> {
    tab_id: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    reset: Option<u64>,
    #[serde(skip_serializing_if = "is_false")]
    gap: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    repeat: Option<Repeat>,
    #[serde(skip_serializing_if = "<[_]>::is_empty")]
    lines: Vec<LineJson<'a>>,
}

impl LogEvent<'_> {
    fn of(tab_id: u64, page: &script_log::ScriptLogPage) -> Option<Vec<u8>> {
        let event = LogEvent {
            tab_id,
            reset: page.reset,
            gap: page.gap,
            repeat: page.repeat.as_ref().map(|line| Repeat {
                id: line.id,
                at: line.at,
                repeats: line.repeats,
            }),
            lines: page.lines.iter().map(LineJson::of).collect(),
        };
        let empty =
            event.reset.is_none() && !event.gap && event.repeat.is_none() && event.lines.is_empty();
        (!empty).then(|| serde_json::to_vec(&event).expect("log lines serialize"))
    }
}

#[derive(Serialize)]
struct Repeat {
    id: u64,
    at: i64,
    repeats: u32,
}

#[derive(Serialize)]
struct LineJson<'a> {
    id: u64,
    at: i64,
    level: Level,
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
            level: line.level,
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
