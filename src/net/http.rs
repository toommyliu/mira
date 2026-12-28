use reqwest::cookie::CookieStore;
use reqwest::header::{self, HeaderMap, HeaderName, HeaderValue};

use super::*;

const DEADLINE: Duration = Duration::from_secs(300);
const REDIRECT_LIMIT: usize = 10;

fn http_url(url: &Url) -> Result<(), NetError> {
    if matches!(url.scheme(), "http" | "https") {
        Ok(())
    } else {
        Err(NetError::Http(
            "only HTTP and HTTPS URLs are allowed".into(),
        ))
    }
}

fn headers(values: Vec<(String, String)>) -> Result<HeaderMap, NetError> {
    let mut headers = HeaderMap::new();
    for (name, value) in values {
        let name =
            HeaderName::from_bytes(name.as_bytes()).map_err(|e| NetError::Http(e.to_string()))?;
        let value = HeaderValue::from_str(&value).map_err(|e| NetError::Http(e.to_string()))?;
        headers.append(name, value);
    }
    Ok(headers)
}

impl Net {
    pub(crate) fn fetch(
        &self,
        request: HttpRequest,
    ) -> impl Future<Output = Result<HttpResponse, NetError>> + 'static {
        self.fetch_with_header_timeout(request, None)
    }

    pub(crate) fn fetch_with_header_timeout(
        &self,
        request: HttpRequest,
        header_timeout: Option<Duration>,
    ) -> impl Future<Output = Result<HttpResponse, NetError>> + 'static {
        let http = self.http.clone();
        let cookies = self.cookies.clone();
        let cache = self.cache.clone();
        let deadline = tokio::time::Instant::now() + DEADLINE;
        let (mut tx, rx) = tokio::sync::oneshot::channel();
        #[cfg(test)]
        let external = self.loopback.is_some_and(|addr| {
            request.url.host_str() != Some("game.aq.com")
                || request.url.scheme() != "http"
                || request.url.port() != Some(addr.port())
        });
        self.spawn(async move {
            #[cfg(test)]
            if external {
                let _ = tx.send(Err(NetError::Http("offline test network".into())));
                return;
            }
            let load = load(&http, &cookies, cache, request, header_timeout);
            // An abandoned request must release its cache slot for other tabs.
            let source = tokio::select! {
                _ = tx.closed() => return,
                result = tokio::time::timeout_at(deadline, load) => result,
            };
            let (mut response, mut download) = match source {
                Ok(Ok(Source::Network(response, download))) => (response, download),
                Ok(Ok(Source::Cached(head))) => {
                    let _ = tx.send(Ok(head));
                    return;
                }
                Ok(Err(error)) => {
                    let _ = tx.send(Err(error));
                    return;
                }
                Err(_) => {
                    let _ = tx.send(Err(NetError::TimedOut));
                    return;
                }
            };
            let (chunks_tx, chunks_rx) = async_channel::bounded(16);
            let failure = Arc::new(OnceLock::new());
            let length = response.content_length();
            let head = HttpResponse {
                url: response.url().clone(),
                status: response.status().as_u16(),
                content_type: response
                    .headers()
                    .get(header::CONTENT_TYPE)
                    .and_then(|v| v.to_str().ok())
                    .map(str::to_owned),
                length,
                body: HttpBody {
                    chunks: chunks_rx,
                    failure: failure.clone(),
                },
            };
            if tx.send(Ok(head)).is_err() {
                return;
            }
            loop {
                let chunk = tokio::select! {
                    _ = chunks_tx.closed() => return,
                    chunk = tokio::time::timeout_at(deadline, response.chunk()) => chunk,
                };
                let chunk = match chunk {
                    Ok(Ok(Some(chunk))) => chunk.to_vec(),
                    Ok(Ok(None)) => {
                        drop(chunks_tx);
                        if let Some((slot, entry)) = download
                            && length == Some(entry.bytes.len() as u64)
                        {
                            slot.save(entry).await;
                        }
                        break;
                    }
                    Ok(Err(error)) => {
                        let _ = failure.set(error.into());
                        break;
                    }
                    Err(_) => {
                        let _ = failure.set(NetError::TimedOut);
                        break;
                    }
                };
                if let Some((_, entry)) = &mut download {
                    Arc::make_mut(&mut entry.bytes).extend_from_slice(&chunk);
                }
                match tokio::time::timeout_at(deadline, chunks_tx.send(chunk)).await {
                    Ok(Ok(())) => {}
                    Ok(_) => break,
                    Err(_) => {
                        let _ = failure.set(NetError::TimedOut);
                        break;
                    }
                }
            }
        });
        async move { rx.await.unwrap_or(Err(NetError::Shutdown)) }
    }
}

enum Source {
    Cached(HttpResponse),
    Network(reqwest::Response, Option<(cache::Slot, cache::Entry)>),
}

async fn load(
    http: &reqwest::Client,
    cookies: &reqwest::cookie::Jar,
    cache: Option<Arc<cache::Cache>>,
    request: HttpRequest,
    header_timeout: Option<Duration>,
) -> Result<Source, NetError> {
    let slot = match cache {
        Some(cache) => cache.lookup(&request).await,
        None => None,
    };
    // Another tab can be downloading the same map. Only time our own network request.
    let request_headers = async |request, etag| {
        let response = send(http, cookies, request, etag);
        match header_timeout {
            Some(limit) => tokio::time::timeout(limit, response)
                .await
                .map_err(|_| NetError::TimedOut)?,
            None => response.await,
        }
    };
    let Some((slot, previous)) = slot else {
        return Ok(Source::Network(request_headers(request, None).await?, None));
    };
    let previous = match previous {
        Some(entry) if slot.fresh(&entry) => {
            return Ok(Source::Cached(entry.into_response(request.url)));
        }
        other => other,
    };
    let url = request.url.clone();
    let etag = previous.as_ref().map(cache::Entry::etag);
    let response = request_headers(request, etag).await?;
    if response.url() == &url {
        if response.status() == 304
            && let Some(entry) = previous
        {
            if !slot.refresh(&entry, response.headers()) {
                slot.remove().await;
            }
            return Ok(Source::Cached(entry.into_response(url)));
        }
        if let Some(entry) = cache::Entry::start(&slot, &response) {
            return Ok(Source::Network(response, Some((slot, entry))));
        }
    }
    if previous.is_some() && response.status().is_success() {
        slot.remove().await;
    }
    Ok(Source::Network(response, None))
}

async fn send(
    http: &reqwest::Client,
    cookies: &reqwest::cookie::Jar,
    request: HttpRequest,
    etag: Option<&str>,
) -> Result<reqwest::Response, NetError> {
    let HttpRequest {
        mut method,
        mut url,
        headers: values,
        mut body,
    } = request;
    let mut headers = headers(values)?;
    for hop in 0..=REDIRECT_LIMIT {
        http_url(&url)?;
        let mut hop_headers = headers.clone();
        aqw::set_player_headers(&mut hop_headers);
        let game = url.host_str().and_then(GameHost::parse).is_some();
        if !game {
            hop_headers.remove(header::COOKIE);
        } else if !hop_headers.contains_key(header::COOKIE)
            && let Some(value) = cookies.cookies(&url)
        {
            hop_headers.insert(header::COOKIE, value);
        }
        let mut builder = http
            .request(method.clone(), url.clone())
            .headers(hop_headers);
        if hop == 0
            && let Some(tag) = etag
        {
            builder = builder.header(header::IF_NONE_MATCH, tag);
        }
        if method == Method::GET {
            builder = builder.header(header::CONTENT_TYPE, "");
        }
        if let Some((bytes, mime)) = &body {
            builder = builder
                .header(header::CONTENT_TYPE, mime)
                .body(bytes.clone());
        }
        let response = builder.send().await?;
        if game {
            cookies.set_cookies(
                &mut response.headers().get_all(header::SET_COOKIE).iter(),
                &url,
            );
        }
        let status = response.status().as_u16();
        if !matches!(status, 301 | 302 | 303 | 307 | 308) {
            return Ok(response);
        }
        let Some(location) = response.headers().get(header::LOCATION) else {
            return Ok(response);
        };
        if hop == REDIRECT_LIMIT {
            break;
        }
        let location = location
            .to_str()
            .map_err(|e| NetError::Http(e.to_string()))?;
        let next = url
            .join(location)
            .map_err(|e| NetError::Http(e.to_string()))?;
        if next.origin() != url.origin() {
            for name in [
                header::AUTHORIZATION,
                header::PROXY_AUTHORIZATION,
                header::COOKIE,
                header::HOST,
                header::ORIGIN,
                header::REFERER,
            ] {
                headers.remove(name);
            }
        }
        if status == 303 || (matches!(status, 301 | 302) && method == Method::POST) {
            method = Method::GET;
            body = None;
            for name in [
                header::CONTENT_TYPE,
                header::CONTENT_LENGTH,
                header::CONTENT_ENCODING,
                header::CONTENT_LANGUAGE,
                header::CONTENT_LOCATION,
                header::TRANSFER_ENCODING,
            ] {
                headers.remove(name);
            }
        }
        url = next;
    }
    Err(NetError::Http("too many HTTP redirects".into()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::origin::Origin;

    #[tokio::test]
    async fn aqw_requests_use_player_headers_and_keep_game_cookies() {
        let reply = |headers| format!("200 OK\r\n{headers}Content-Length: 0\r\n\r\n");
        let mut origin =
            Origin::new([reply("Set-Cookie: __cflb=fixture; Path=/\r\n"), reply("")]).await;
        let net = origin
            .network
            .open(tokio::runtime::Handle::current())
            .unwrap();
        for method in [Method::GET, Method::POST] {
            send(
                &net.http,
                &net.cookies,
                HttpRequest {
                    method: method.clone(),
                    url: Url::parse(&format!(
                        "http://game.aq.com:{}/game/api/test",
                        origin.address.port()
                    ))
                    .unwrap(),
                    headers: if method == Method::POST {
                        vec![
                            ("artixmode".into(), "launcher".into()),
                            ("X-Device-ID".into(), "supplied".into()),
                        ]
                    } else {
                        vec![]
                    },
                    body: (method == Method::POST).then(|| {
                        (
                            b"user=fixture&pass=fixture&option=1".to_vec(),
                            "application/x-www-form-urlencoded".into(),
                        )
                    }),
                },
                None,
            )
            .await
            .unwrap();
        }
        let requests = [(); 2].map(|()| origin.requests.try_recv().unwrap());
        for request in &requests {
            assert!(request.contains("user-agent: ruffle/0.7.1 (https://ruffle.rs)\r\n"));
            assert!(request.contains("accept: */*\r\n"));
            for absent in ["origin:", "referer:", "accept-encoding:", "x-device-id:"] {
                assert!(!request.contains(absent), "Unexpected header: {absent}");
            }
        }
        assert!(!requests[0].contains("artixmode:"));
        assert!(requests[1].contains("artixmode: launcher\r\n"));
        assert!(requests[0].contains("content-type: \r\n"));
        assert!(requests[1].contains("content-type: application/x-www-form-urlencoded\r\n"));
        assert!(requests[1].contains("cookie: __cflb=fixture\r\n"));
    }
}
