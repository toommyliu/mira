mod aqw;
mod cache;
mod http;
#[cfg(test)]
mod origin;

use std::future::Future;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use once_cell::sync::OnceCell;
use reqwest::Method;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tracing::Instrument as _;
use url::Url;

use crate::worker::AppIoRuntime;
use aqw::dial;
pub(crate) use aqw::servers;
use mira_protocol::model::auth::GameHost;
pub(crate) use mira_protocol::model::auth::Server;

pub(crate) struct PlayerNetwork {
    #[cfg(test)]
    loopback: Option<std::net::SocketAddr>,
    pub(crate) io: Arc<AppIoRuntime>,
    http: OnceCell<reqwest::Client>,
}

impl PlayerNetwork {
    pub(crate) fn new(io: Arc<AppIoRuntime>) -> Self {
        Self {
            #[cfg(test)]
            loopback: None,
            io,
            http: OnceCell::new(),
        }
    }

    #[cfg(test)]
    pub(crate) fn offline(addr: std::net::SocketAddr) -> Self {
        assert!(addr.ip().is_loopback());
        let mut network = Self::new(Arc::default());
        network.loopback = Some(addr);
        let builder = reqwest::Client::builder()
            .no_proxy()
            .resolve("game.aq.com", addr);
        network.http.set(http_client(builder).unwrap()).unwrap();
        network
    }

    #[cfg(test)]
    pub(crate) fn is_offline(&self) -> bool {
        self.loopback.is_some()
    }

    #[cfg(test)]
    pub(crate) fn open(&self, rt: tokio::runtime::Handle) -> Result<Net, NetError> {
        self.open_player(rt, tokio::sync::watch::channel(()).0)
    }

    pub(crate) fn open_player(
        &self,
        rt: tokio::runtime::Handle,
        finishing: tokio::sync::watch::Sender<()>,
    ) -> Result<Net, NetError> {
        let http = self
            .http
            .get_or_try_init(|| http_client(reqwest::Client::builder()))?;
        Ok(Net {
            #[cfg(test)]
            loopback: self.loopback,
            rt,
            finishing,
            http: http.clone(),
            cookies: Default::default(),
            cache: cache::Cache::shared(),
            tasks: Mutex::new(Vec::new()),
        })
    }
}

fn http_client(builder: reqwest::ClientBuilder) -> reqwest::Result<reqwest::Client> {
    builder
        .redirect(reqwest::redirect::Policy::none())
        .cookie_store(false)
        .no_gzip()
        .no_brotli()
        .no_deflate()
        .no_zstd()
        .connect_timeout(Duration::from_secs(30))
        .read_timeout(Duration::from_secs(60))
        .build()
}

pub(crate) struct Net {
    #[cfg(test)]
    loopback: Option<std::net::SocketAddr>,
    rt: tokio::runtime::Handle,
    finishing: tokio::sync::watch::Sender<()>,
    http: reqwest::Client,
    cookies: Arc<reqwest::cookie::Jar>,
    cache: Option<Arc<cache::Cache>>,
    tasks: Mutex<Vec<tokio::task::AbortHandle>>,
}

pub(crate) struct HttpRequest {
    pub method: Method,
    pub url: Url,
    pub headers: Vec<(String, String)>,
    pub body: Option<(Vec<u8>, String)>,
}

pub(crate) struct HttpResponse {
    pub url: Url,
    pub status: u16,
    pub content_type: Option<String>,
    pub length: Option<u64>,
    pub body: HttpBody,
}

#[derive(Clone)]
pub(crate) struct HttpBody {
    chunks: async_channel::Receiver<Vec<u8>>,
    failure: Arc<OnceLock<NetError>>,
}

impl HttpBody {
    pub(crate) async fn next_chunk(&self) -> Result<Option<Vec<u8>>, NetError> {
        match self.chunks.recv().await {
            Ok(bytes) => Ok(Some(bytes)),
            Err(_) => match self.failure.get() {
                Some(error) => Err(error.clone()),
                None => Ok(None),
            },
        }
    }
}

#[derive(Clone, Debug, thiserror::Error)]
pub(crate) enum NetError {
    #[error("{0}")]
    Http(String),
    #[error("the request timed out")]
    TimedOut,
    #[error("the net runtime is gone")]
    Shutdown,
}

impl From<reqwest::Error> for NetError {
    fn from(error: reqwest::Error) -> Self {
        if error.is_timeout() {
            Self::TimedOut
        } else {
            Self::Http(error.to_string())
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum SocketEvent {
    Connected,
    Failed,
    TimedOut,
    Data(Vec<u8>),
    Closed,
}

impl Net {
    pub(crate) fn connect<F: Future<Output = bool> + Send>(
        &self,
        host: String,
        port: u16,
        timeout: Duration,
        outgoing: async_channel::Receiver<Vec<u8>>,
        mut deliver: impl FnMut(SocketEvent) -> F + Send + 'static,
    ) {
        #[cfg(test)]
        let loopback = self.loopback;
        // Aborting a socket task is asynchronous. Keep the next player waiting
        // until the stream itself has been dropped on the I/O runtime.
        let finishing = self.finishing.clone();
        self.spawn(async move {
            let _finishing = finishing;
            let Some(host) = GameHost::parse(&host) else {
                tracing::warn!(%host, port, "socket host rejected");
                deliver(SocketEvent::Failed).await;
                return;
            };
            let connecting = async {
                #[cfg(test)]
                if let Some(addr) = loopback {
                    return tokio::net::TcpStream::connect(addr).await;
                }
                dial(&host, port).await
            };
            let stream = match tokio::time::timeout(timeout, connecting).await {
                Ok(Ok(stream)) => stream,
                Ok(Err(error)) => {
                    tracing::warn!(host = %host.as_str(), port, %error, "socket connection failed");
                    deliver(SocketEvent::Failed).await;
                    return;
                }
                Err(_) => {
                    deliver(SocketEvent::TimedOut).await;
                    return;
                }
            };
            if !deliver(SocketEvent::Connected).await {
                return;
            }
            let (mut read, mut write) = stream.into_split();
            let reading = async {
                let mut bytes = [0; 4096];
                loop {
                    match read.read(&mut bytes).await {
                        Ok(0) | Err(_) => break,
                        Ok(count) => {
                            if !deliver(SocketEvent::Data(bytes[..count].to_vec())).await {
                                break;
                            }
                        }
                    }
                }
            };
            let writing = async {
                while let Ok(bytes) = outgoing.recv().await {
                    if write.write_all(&bytes).await.is_err() {
                        break;
                    }
                }
                let _ = write.shutdown().await;
            };
            tokio::select! { _ = reading => {}, _ = writing => {} }
            deliver(SocketEvent::Closed).await;
        });
    }

    pub(crate) fn game_url(&self, path: &str) -> Result<Url, url::ParseError> {
        #[cfg(test)]
        if let Some(addr) = self.loopback {
            return Url::parse(&format!("http://game.aq.com:{}/game/{path}", addr.port()));
        }
        Url::parse(&format!("https://game.aq.com/game/{path}"))
    }

    pub(crate) fn game_post(&self, path: &str) -> reqwest::RequestBuilder {
        let url = self.game_url(&format!("api/{path}")).unwrap();
        let mut headers = reqwest::header::HeaderMap::new();
        aqw::set_player_headers(&mut headers);
        self.http
            .post(url)
            .headers(headers)
            .timeout(Duration::from_secs(12))
    }

    pub(crate) fn cancel(&self) {
        for task in self.tasks.lock().unwrap().drain(..) {
            task.abort();
        }
    }

    pub(crate) fn spawn(
        &self,
        task: impl Future<Output = ()> + Send + 'static,
    ) -> tokio::task::AbortHandle {
        let task = self.rt.spawn(task.in_current_span());
        let mut tasks = self.tasks.lock().unwrap();
        tasks.retain(|task| !task.is_finished());
        tasks.push(task.abort_handle());
        task.abort_handle()
    }
}

impl Drop for Net {
    fn drop(&mut self) {
        self.cancel();
    }
}

#[cfg(test)]
pub(crate) fn sample_server(name: &str, players: u32, capacity: u32, ping: u64) -> Server {
    Server {
        name: name.into(),
        players,
        capacity,
        online: true,
        members: false,
        ping: Some(std::time::Duration::from_millis(ping)),
        ..Server::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_replacement_waits_for_the_old_socket_to_close() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let network = PlayerNetwork::offline(listener.local_addr().unwrap());
        let (finishing, mut finished) = tokio::sync::watch::channel(());
        let net = network
            .open_player(tokio::runtime::Handle::current(), finishing)
            .unwrap();
        let (_send, outgoing) = async_channel::bounded(1);
        let (opened, connected) = async_channel::bounded(1);
        net.connect(
            "one.aq.com".into(),
            5588,
            Duration::from_secs(5),
            outgoing,
            move |event| std::future::ready(opened.try_send(event).is_ok()),
        );
        assert_eq!(connected.recv().await.unwrap(), SocketEvent::Connected);
        let (mut peer, _) = listener.accept().await.unwrap();

        // Aborting a task only schedules cancellation on this single-thread runtime.
        drop(net);
        assert!(finished.has_changed().is_ok(), "the socket is still open");
        assert!(finished.changed().await.is_err());
        assert_eq!(peer.read(&mut [0]).await.unwrap(), 0);
    }

    #[test]
    fn closing_one_tab_cancels_only_its_tasks_on_the_app_runtime() {
        let network = PlayerNetwork::new(Arc::default());
        let runtime = network.io.handle().unwrap();
        let _timers = runtime.enter();
        let first = network.open(runtime.clone()).unwrap();
        let second = network.open(runtime.clone()).unwrap();

        let pending = |net: &Net| {
            let (mut tx, rx) = tokio::sync::oneshot::channel::<()>();
            net.spawn(async move { tx.closed().await });
            rx
        };
        let cancelled = pending(&first);
        let mut running = pending(&second);
        drop(first);
        runtime.block_on(async {
            assert!(
                tokio::time::timeout(Duration::from_secs(2), cancelled)
                    .await
                    .unwrap()
                    .is_err()
            );
            assert_eq!(
                running.try_recv(),
                Err(tokio::sync::oneshot::error::TryRecvError::Empty)
            );
        });
    }
}
