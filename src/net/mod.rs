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
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
    sync::{mpsc, watch},
};
use tracing::Instrument as _;
use url::Url;

use crate::worker::AppIoRuntime;
use aqw::{GameHost, dial};
pub(crate) use aqw::{Server, servers};

pub(crate) struct PlayerNetwork {
    pub(crate) io: Arc<AppIoRuntime>,
    http: OnceCell<reqwest::Client>,
}

impl PlayerNetwork {
    pub(crate) fn new(io: Arc<AppIoRuntime>) -> Self {
        Self {
            io,
            http: OnceCell::new(),
        }
    }

    pub(crate) fn http(&self) -> reqwest::Result<reqwest::Client> {
        self.http
            .get_or_try_init(|| http_client(reqwest::Client::builder()))
            .cloned()
    }

    pub(crate) fn with_sockets<T>(
        &self,
        active: watch::Receiver<()>,
        run: impl FnOnce(Sockets) -> T,
    ) -> T {
        let (pending, mut closed) = mpsc::channel(1);
        let result = run(Sockets { active, pending });
        if matches!(closed.try_recv(), Err(mpsc::error::TryRecvError::Empty))
            && let Ok(runtime) = self.io.handle()
        {
            runtime.block_on(async {
                let _ = tokio::time::timeout(Duration::from_secs(1), closed.recv()).await;
            });
        }
        result
    }

    pub(crate) fn open(
        &self,
        rt: tokio::runtime::Handle,
        sockets: Sockets,
    ) -> Result<Net, NetError> {
        Ok(Net {
            rt,
            sockets,
            http: self.http()?,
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

#[derive(Clone)]
pub(crate) struct Sockets {
    active: watch::Receiver<()>,
    pending: mpsc::Sender<()>,
}

struct GameSocket {
    stream: TcpStream,
    active: watch::Receiver<()>,
}

impl Drop for GameSocket {
    fn drop(&mut self) {
        if self.active.has_changed().is_err() {
            let _ = self
                .stream
                .try_write(mira_protocol::encode::logout().as_bytes());
        }
    }
}

pub(crate) struct Net {
    sockets: Sockets,
    rt: tokio::runtime::Handle,
    http: reqwest::Client,
    cookies: Arc<reqwest::cookie::Jar>,
    cache: Option<Arc<cache::Cache>>,
    tasks: Mutex<Vec<tokio::task::AbortHandle>>,
}

pub(crate) struct HttpRequest {
    pub(crate) method: Method,
    pub(crate) url: Url,
    pub(crate) headers: Vec<(String, String)>,
    pub(crate) body: Option<(Vec<u8>, String)>,
}

pub(crate) struct HttpResponse {
    pub(crate) url: Url,
    pub(crate) status: u16,
    pub(crate) content_type: Option<String>,
    pub(crate) length: Option<u64>,
    pub(crate) body: HttpBody,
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
    pub(crate) fn connect(
        &self,
        host: String,
        port: u16,
        timeout: Duration,
        outgoing: async_channel::Receiver<Vec<u8>>,
        mut deliver: impl FnMut(SocketEvent) -> bool + Send + 'static,
    ) {
        let Some(host) = GameHost::parse(&host) else {
            tracing::warn!(%host, port, "socket host rejected");
            deliver(SocketEvent::Failed);
            return;
        };
        self.connect_to(
            async move {
                dial(&host, port).await.inspect_err(|error| {
                    tracing::warn!(host = %host.as_str(), port, %error, "socket connection failed");
                })
            },
            timeout,
            outgoing,
            deliver,
        );
    }

    fn connect_to(
        &self,
        connecting: impl Future<Output = std::io::Result<TcpStream>> + Send + 'static,
        timeout: Duration,
        outgoing: async_channel::Receiver<Vec<u8>>,
        mut deliver: impl FnMut(SocketEvent) -> bool + Send + 'static,
    ) {
        let sockets = self.sockets.clone();
        self.spawn(async move {
            let _pending = sockets.pending;
            let stream = match tokio::time::timeout(timeout, connecting).await {
                Ok(Ok(stream)) => stream,
                Ok(Err(_)) => {
                    deliver(SocketEvent::Failed);
                    return;
                }
                Err(_) => {
                    deliver(SocketEvent::TimedOut);
                    return;
                }
            };
            if !deliver(SocketEvent::Connected) {
                return;
            }
            let mut socket = GameSocket {
                stream,
                active: sockets.active,
            };
            let (mut read, mut write) = socket.stream.split();
            let reading = async {
                let mut bytes = [0; 4096];
                loop {
                    match read.read(&mut bytes).await {
                        Ok(0) | Err(_) => break,
                        Ok(count) => {
                            if !deliver(SocketEvent::Data(bytes[..count].to_vec())) {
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
            };
            tokio::select! { _ = reading => {}, _ = writing => {} }
            deliver(SocketEvent::Closed);
        });
    }

    fn spawn(&self, task: impl Future<Output = ()> + Send + 'static) {
        let task = self.rt.spawn(task.in_current_span());
        let mut tasks = self.tasks.lock().unwrap();
        tasks.retain(|task| !task.is_finished());
        tasks.push(task.abort_handle());
    }
}

impl Drop for Net {
    fn drop(&mut self) {
        for task in self.tasks.get_mut().unwrap().drain(..) {
            task.abort();
        }
    }
}

#[cfg(test)]
impl Sockets {
    fn test() -> Self {
        Self {
            active: watch::channel(()).1,
            pending: mpsc::channel(1).0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn player_worker_closes_the_socket_before_join_even_if_the_peer_stops_reading() {
        use std::io::Read as _;

        for stalled in [false, true] {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let address = listener.local_addr().unwrap();
            let (running, active) = watch::channel(());
            let (send, outgoing) = async_channel::unbounded();
            let worker = crate::worker::Worker::spawn("player-test", move || {
                let network = PlayerNetwork::new(Arc::default());
                let rt = network.io.handle().unwrap();
                network.with_sockets(active.clone(), |sockets| {
                    let net = network.open(rt.clone(), sockets).unwrap();
                    net.connect_to(
                        TcpStream::connect(address),
                        Duration::from_secs(2),
                        outgoing,
                        |_| true,
                    );
                    rt.block_on(active.clone().changed()).unwrap_err();
                });
            })
            .unwrap();
            let (mut peer, _) = listener.accept().await.unwrap();
            send.send(if stalled {
                vec![1; 16 * 1024 * 1024]
            } else {
                vec![1]
            })
            .await
            .unwrap();
            assert_eq!(peer.read_u8().await.unwrap(), 1);
            drop(running);
            tokio::time::timeout(Duration::from_secs(1), worker.join())
                .await
                .unwrap();
            if !stalled {
                let mut bytes = Vec::new();
                peer.into_std().unwrap().read_to_end(&mut bytes).unwrap();
                assert_eq!(bytes, b"%xt%zm%cmd%1%logout%\0");
            }
        }
    }

    #[test]
    fn closing_one_tab_cancels_only_its_tasks_on_the_app_runtime() {
        let network = PlayerNetwork::new(Arc::default());
        let runtime = network.io.handle().unwrap();
        let _timers = runtime.enter();
        let first = network.open(runtime.clone(), Sockets::test()).unwrap();
        let second = network.open(runtime.clone(), Sockets::test()).unwrap();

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
