use std::time::Duration;
use std::{borrow::Cow, cell::RefCell, rc::Rc};

use async_channel::{Receiver, Sender};
use reqwest::Method;
use ruffle_core::backend::navigator::{
    ErrorResponse, NavigationMethod, NavigatorBackend, OwnedFuture, Request, SuccessResponse,
    get_encoding,
};
use ruffle_core::indexmap::IndexMap;
use ruffle_core::loader::Error;
use ruffle_core::socket::{ConnectionState, SocketAction, SocketHandle};
use url::{ParseError, Url};

use crate::net::{HttpBody, HttpRequest, HttpResponse, Net, SocketEvent};
use crate::ruffle::executor::Executor;
use crate::ruffle::{Msg, Output};
use crate::session::{BankRequest, Session};

pub(crate) struct Navigator {
    session: Session,
    net: Net,
    executor: Executor,
    outputs: async_channel::Sender<Output>,
}

impl Navigator {
    pub(crate) fn new(
        session: Session,
        net: Net,
        executor: Executor,
        outputs: async_channel::Sender<Output>,
    ) -> Navigator {
        Navigator {
            session,
            net,
            executor,
            outputs,
        }
    }
}

fn link(url: &str, vars: Option<IndexMap<String, String>>) -> Option<Url> {
    let mut url = Url::parse(url).ok()?;
    if !matches!(url.scheme(), "http" | "https") {
        return None;
    }
    if let Some(vars) = vars.filter(|vars| !vars.is_empty()) {
        url.query_pairs_mut().extend_pairs(vars);
    }
    Some(url)
}

impl NavigatorBackend for Navigator {
    fn navigate_to_url(
        &self,
        url: &str,
        _target: &str,
        vars_method: Option<(NavigationMethod, IndexMap<String, String>)>,
    ) {
        match link(url, vars_method.map(|(_, vars)| vars)) {
            Some(url) => {
                let _ = self.outputs.try_send(Output::Link(url));
            }
            None => tracing::info!(url, "link not opened"),
        }
    }

    fn fetch(&self, request: Request) -> OwnedFuture<Box<dyn SuccessResponse>, ErrorResponse> {
        let url = match self.resolve_url(request.url()) {
            Ok(url) => url,
            Err(error) => {
                return Box::pin(async move {
                    Err(ErrorResponse {
                        url: request.url().to_owned(),
                        error: Error::FetchError(error.to_string()),
                    })
                });
            }
        };
        let bank = bank_character(&url, &request).and_then(|id| self.session.bank_request(id));
        let response = self.net.fetch(HttpRequest {
            method: match request.method() {
                NavigationMethod::Get => Method::GET,
                NavigationMethod::Post => Method::POST,
            },
            url: url.clone(),
            headers: request
                .headers()
                .iter()
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect(),
            body: request.body().clone(),
        });
        Box::pin(async move {
            let head = response.await.map_err(|error| ErrorResponse {
                url: url.to_string(),
                error: Error::FetchError(error.to_string()),
            })?;
            if !(200..300).contains(&head.status) {
                return Err(ErrorResponse {
                    url: head.url.to_string(),
                    error: Error::HttpNotOk(
                        "HTTP request failed".into(),
                        head.status,
                        head.url != url,
                        head.length.unwrap_or(0),
                    ),
                });
            }
            Ok(Box::new(Response::new(&url, head, bank)) as Box<dyn SuccessResponse>)
        })
    }

    fn resolve_url(&self, url: &str) -> Result<Url, ParseError> {
        Url::parse(url)
    }

    fn spawn_future(&mut self, future: OwnedFuture<(), Error>) {
        self.executor.spawn_local(async move {
            if let Err(error) = future.await {
                tracing::error!(%error, "player task failed");
            }
        });
    }

    fn pre_process_url(&self, url: Url) -> Url {
        url
    }

    fn connect_socket(
        &mut self,
        host: String,
        port: u16,
        timeout: Duration,
        handle: SocketHandle,
        receiver: Receiver<Vec<u8>>,
        sender: Sender<SocketAction>,
    ) {
        let inbox = self.executor.inbox.clone();
        self.net
            .connect(host, port, timeout, receiver, move |event| {
                let action = match event {
                    SocketEvent::Connected => {
                        SocketAction::Connect(handle, ConnectionState::Connected)
                    }
                    SocketEvent::Failed => SocketAction::Connect(handle, ConnectionState::Failed),
                    SocketEvent::TimedOut => {
                        SocketAction::Connect(handle, ConnectionState::TimedOut)
                    }
                    SocketEvent::Data(bytes) => SocketAction::Data(handle, bytes),
                    SocketEvent::Closed => SocketAction::Close(handle),
                };
                let delivered = sender.try_send(action).is_ok();
                inbox.post(Msg::Wake);
                std::future::ready(delivered)
            });
    }
}

fn bank_character(url: &Url, request: &Request) -> Option<i64> {
    if url.scheme() != "https"
        || url.host_str() != Some("game.aq.com")
        || url.path() != "/game/api/char/bank"
        || !matches!(request.method(), NavigationMethod::Post)
    {
        return None;
    }
    let (body, _) = request.body().as_ref()?;
    let full = url::form_urlencoded::parse(body).any(|(key, value)| {
        key == "layout"
            && serde_json::from_str::<serde_json::Value>(&value)
                .is_ok_and(|layout| layout["cat"] == "all")
    });
    if !full {
        return None;
    }
    request
        .headers()
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("ccid"))?
        .1
        .parse()
        .ok()
}

struct BankBody {
    request: BankRequest,
    bytes: Vec<u8>,
}

struct Response {
    bank: Option<Rc<RefCell<BankBody>>>,
    url: String,
    status: u16,
    redirected: bool,
    encoding: Option<&'static encoding_rs::Encoding>,
    length: Option<u64>,
    body: HttpBody,
}

impl Response {
    fn new(requested: &Url, response: HttpResponse, bank: Option<BankRequest>) -> Response {
        Response {
            bank: bank.filter(|_| requested == &response.url).map(|request| {
                Rc::new(RefCell::new(BankBody {
                    request,
                    bytes: Vec::new(),
                }))
            }),
            redirected: response.url != *requested,
            url: response.url.to_string(),
            status: response.status,
            encoding: response.content_type.as_deref().and_then(get_encoding),
            length: response.length,
            body: response.body,
        }
    }
}

impl SuccessResponse for Response {
    fn url(&self) -> Cow<'_, str> {
        Cow::Borrowed(&self.url)
    }
    fn set_url(&mut self, url: String) {
        self.url = url;
    }
    fn body(self: Box<Self>) -> OwnedFuture<Vec<u8>, Error> {
        Box::pin(async move {
            let mut body = Vec::new();
            while let Some(chunk) = self
                .body
                .next_chunk()
                .await
                .map_err(|error| Error::FetchError(error.to_string()))?
            {
                body.extend(chunk);
            }
            if let Some(bank) = self.bank {
                bank.borrow().request.receive(&body);
            }
            Ok(body)
        })
    }
    fn text_encoding(&self) -> Option<&'static encoding_rs::Encoding> {
        self.encoding
    }
    fn status(&self) -> u16 {
        self.status
    }
    fn redirected(&self) -> bool {
        self.redirected
    }
    fn next_chunk(&mut self) -> OwnedFuture<Option<Vec<u8>>, Error> {
        let body = self.body.clone();
        let bank = self.bank.clone();
        Box::pin(async move {
            let chunk = body
                .next_chunk()
                .await
                .map_err(|error| Error::FetchError(error.to_string()))?;
            if let Some(bank) = bank {
                let mut bank = bank.borrow_mut();
                if let Some(bytes) = &chunk {
                    if bank.bytes.len() <= mira_protocol::wire::MAX_MESSAGE_BYTES {
                        bank.bytes.extend_from_slice(bytes);
                    }
                } else {
                    bank.request.receive(&bank.bytes);
                }
            }
            Ok(chunk)
        })
    }
    fn expected_length(&self) -> Result<Option<u64>, Error> {
        Ok(self.length)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_web_links_open_and_carry_their_variables() {
        let opened = |url, vars: &[(&str, &str)]| {
            let vars = vars
                .iter()
                .map(|&(key, value)| (key.to_owned(), value.to_owned()))
                .collect();
            link(url, Some(vars)).map(String::from)
        };
        assert_eq!(
            opened("https://www.aq.com/order-now/", &[]).as_deref(),
            Some("https://www.aq.com/order-now/")
        );
        assert_eq!(
            opened(
                "http://www.aq.com/game?a=1",
                &[("server", "Twig"), ("n", "a b")]
            )
            .as_deref(),
            Some("http://www.aq.com/game?a=1&server=Twig&n=a+b")
        );
        assert_eq!(opened("javascript:alert(1)", &[]), None);
        assert_eq!(opened("file:///etc/passwd", &[]), None);
        assert_eq!(opened("mailto:support@aq.com", &[]), None);
        assert_eq!(opened("order-now.html", &[]), None);
    }
}
