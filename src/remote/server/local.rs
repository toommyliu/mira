use std::sync::{Arc, atomic::Ordering};

use http_body_util::{Either, Full, channel::Channel};
use hyper::{
    Method, Request as HttpRequest, Response, StatusCode,
    body::{Bytes, Incoming},
    header::{self, HeaderValue},
};
use serde::Serialize;

use super::{
    Auth, Body, Events, Following, Health, LOCAL_DEADLINE, LineJson, MAX_STREAMS, Slot, State,
    Writer, ask, ask_within, command, follow, json, json_bytes, setup, status, tab_number, tabs,
    text,
};
use crate::{
    remote::{API, Request, assets::Accepted, tabs::RunPage},
    ruffle_view::{LogCursor, LogPage, RunEnd},
};

const CLOSED: &[u8] = br#"{"closed":true}"#;

pub(super) async fn route(state: Arc<State>, request: HttpRequest<Incoming>) -> Response<Body> {
    let forwarded = request.headers().keys().any(|name| {
        let name = name.as_str();
        name == "forwarded" || name.starts_with("x-forwarded-") || name.starts_with("tailscale-")
    });
    if forwarded {
        return status(StatusCode::FORBIDDEN);
    }
    let accepted = Accepted::parse(text(request.headers(), header::ACCEPT_ENCODING));
    let path = request.uri().path().to_owned();
    match (request.method(), path.as_str()) {
        (&Method::GET, "/api/v1/health") => json(
            StatusCode::OK,
            &Health {
                api: API,
                instance: &state.shared.instance,
            },
            accepted,
        ),
        (&Method::GET, "/api/v1/tabs") => tabs(&state, accepted).await,
        (&Method::GET, "/api/v1/scripts") => {
            match ask_within(&state, LOCAL_DEADLINE, Request::LocalScripts).await {
                Some(json) => json_bytes(StatusCode::OK, json, accepted),
                None => status(StatusCode::SERVICE_UNAVAILABLE),
            }
        }
        (&Method::POST, "/api/v1/setups/start") => {
            setup(&state, request, Auth::Local, accepted, true).await
        }
        (&Method::POST, "/api/v1/setups/stop") => {
            setup(&state, request, Auth::Local, accepted, false).await
        }
        (&Method::GET, path) if path.starts_with("/api/v1/tabs/") => {
            let follows = request
                .uri()
                .query()
                .is_some_and(|query| query.split('&').any(|pair| pair == "follow"));
            log(state, path, follows).await
        }
        (&Method::POST, path) if path.starts_with("/api/v1/tabs/") => {
            command(&state, request, Auth::Local, accepted).await
        }
        _ => status(StatusCode::NOT_FOUND),
    }
}

async fn log(state: Arc<State>, path: &str, follows: bool) -> Response<Body> {
    let rest = path.strip_prefix("/api/v1/tabs/").unwrap_or_default();
    let Some((tab, rest)) = rest
        .split_once('/')
        .and_then(|(id, rest)| Some((tab_number(id, &state)?, rest)))
    else {
        return status(StatusCode::NOT_FOUND);
    };
    let run = match rest {
        "log" => None,
        _ => match rest.strip_prefix("runs/").and_then(|run| run.parse().ok()) {
            Some(run) => Some(run),
            None => return status(StatusCode::NOT_FOUND),
        },
    };
    if state.streams.fetch_add(1, Ordering::Relaxed) >= MAX_STREAMS {
        state.streams.fetch_sub(1, Ordering::Relaxed);
        return status(StatusCode::SERVICE_UNAVAILABLE);
    }
    let slot = Slot(state.clone());
    let following = match follow(&state, tab).await {
        Some(Some(following)) => following,
        Some(None) if run.is_some() => {
            let mut closed = Response::new(Either::Left(Full::new(Bytes::from_static(
                b"{\"closed\":true}\n",
            ))));
            closed.headers_mut().insert(
                header::CONTENT_TYPE,
                HeaderValue::from_static("application/x-ndjson"),
            );
            return closed;
        }
        Some(None) => return status(StatusCode::NOT_FOUND),
        None => return status(StatusCode::SERVICE_UNAVAILABLE),
    };
    let (sender, body) = Channel::new(4);
    let writer = Writer { sender, gzip: None };
    let producer = tokio::spawn(async move {
        let _slot = slot;
        feed(&state, following, run, follows || run.is_some(), writer).await;
    });
    let mut response = Response::new(Either::Right(Events {
        body,
        producer: producer.abort_handle(),
    }));
    let headers = response.headers_mut();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/x-ndjson"),
    );
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

async fn feed(
    state: &State,
    mut following: Following,
    run: Option<u64>,
    follows: bool,
    mut writer: Writer,
) -> Option<()> {
    loop {
        let (tab, after) = (following.tab, following.after);
        let read = match run {
            Some(run) => {
                ask(state, |reply| Request::Run {
                    tab,
                    run,
                    after,
                    reply,
                })
                .await
            }
            None => ask(state, |reply| Request::Read { tab, after, reply })
                .await
                .map(|page| page.map(|page| RunPage { page, ended: None })),
        };
        let Some(RunPage { page, ended }) = read? else {
            return writer.line(CLOSED).await;
        };
        for record in records(&page, ended.as_ref().map(|(to, _)| *to)) {
            writer.line(&record).await?;
        }
        following.after = Some(page.cursor);
        if let Some((to, end)) = &ended
            && page.cursor.reached(*to)
        {
            return writer.line(&ending(end)).await;
        }
        if page.more {
            continue;
        }
        if !follows {
            return Some(());
        }
        if following.tick.changed().await.is_err() {
            return writer.line(CLOSED).await;
        }
    }
}

fn records(page: &LogPage, to: Option<LogCursor>) -> Vec<Vec<u8>> {
    #[derive(Serialize)]
    struct Reset {
        reset: u64,
    }
    #[derive(Serialize)]
    struct Repeat<'a> {
        repeat: LineJson<'a>,
    }
    let mut records = Vec::new();
    if let Some(reset) = page.reset {
        records.push(encode(&Reset { reset }));
    }
    if page.gap {
        records.push(br#"{"gap":true}"#.to_vec());
    }
    if let Some(repeat) = &page.repeat {
        records.push(encode(&Repeat {
            repeat: LineJson::of(repeat),
        }));
    }
    records.extend(
        page.lines
            .iter()
            .filter(|line| to.is_none_or(|to| to.passed(line)))
            .map(|line| encode(&LineJson::of(line))),
    );
    records
}

fn encode(record: &impl Serialize) -> Vec<u8> {
    serde_json::to_vec(record).expect("log records serialize")
}

fn ending(end: &RunEnd) -> Vec<u8> {
    #[derive(Serialize)]
    struct End<'a> {
        end: &'static str,
        #[serde(skip_serializing_if = "Option::is_none")]
        error: Option<&'a str>,
    }
    let record = match end {
        RunEnd::Finished => End {
            end: "finished",
            error: None,
        },
        RunEnd::Stopped => End {
            end: "stopped",
            error: None,
        },
        RunEnd::Failed(error) => End {
            end: "failed",
            error: Some(error),
        },
    };
    encode(&record)
}
