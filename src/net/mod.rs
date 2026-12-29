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
use aqw::{GameHost, dial, identify};
pub(crate) use aqw::{Server, servers};

pub(crate) struct PlayerNetwork {
    pub(crate) io: Arc<AppIoRuntime>,
    http: OnceCell<reqwest::Client>,
    api: OnceCell<mira_protocol::Api>,
}

impl PlayerNetwork {
    pub(crate) fn new(io: Arc<AppIoRuntime>) -> Self {
        Self {
            io,
            http: OnceCell::new(),
            api: OnceCell::new(),
        }
    }

    #[cfg(test)]
    pub(crate) fn loopback(port: u16) -> Self {
        Self {
            api: OnceCell::with_value(mira_protocol::Api::loopback(port)),
            ..Self::new(Default::default())
        }
    }

    pub(crate) fn api(&self) -> Result<mira_protocol::Api, NetError> {
        let http = self
            .http
            .get_or_try_init(|| http_client(reqwest::Client::builder()))?;
        Ok(self
            .api
            .get_or_init(|| mira_protocol::Api::new(http.clone()))
            .clone())
    }

    pub(super) fn open(
        &self,
        rt: tokio::runtime::Handle,
        finishing: tokio::sync::watch::Sender<()>,
    ) -> Result<Net, NetError> {
        let http = self
            .http
            .get_or_try_init(|| http_client(reqwest::Client::builder()))?;
        Ok(Net {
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

pub(super) struct Net {
    finishing: tokio::sync::watch::Sender<()>,
    rt: tokio::runtime::Handle,
    http: reqwest::Client,
    cookies: Arc<reqwest::cookie::Jar>,
    cache: Option<Arc<cache::Cache>>,
    tasks: Mutex<Vec<tokio::task::AbortHandle>>,
}

pub(super) struct HttpRequest {
    pub method: Method,
    pub url: Url,
    pub headers: Vec<(String, String)>,
    pub body: Option<(Vec<u8>, String)>,
}

pub(super) struct HttpResponse {
    pub url: Url,
    pub status: u16,
    pub content_type: Option<String>,
    pub length: Option<u64>,
    pub body: HttpBody,
}

#[derive(Clone)]
pub(super) struct HttpBody {
    chunks: async_channel::Receiver<Vec<u8>>,
    failure: Arc<OnceLock<NetError>>,
}

impl HttpBody {
    pub(super) async fn next_chunk(&self) -> Result<Option<Vec<u8>>, NetError> {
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
pub(super) enum NetError {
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
pub(super) enum SocketEvent {
    Connected,
    Failed,
    TimedOut,
    Data(Vec<u8>),
    Closed,
}

impl Net {
    pub(super) fn connect(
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
        self.connect_game((host, port), timeout, outgoing, deliver);
    }

    fn connect_game(
        &self,
        (host, port): (GameHost, u16),
        timeout: Duration,
        outgoing: async_channel::Receiver<Vec<u8>>,
        mut deliver: impl FnMut(SocketEvent) -> bool + Send + 'static,
    ) {
        let finishing = self.finishing.clone();
        self.spawn(async move {
            // Aborting the task only schedules cancellation. Keep the next login
            // waiting until both halves of this socket have actually dropped.
            let _finishing = finishing;
            let connecting = dial(&host, port);
            let stream = match tokio::time::timeout(timeout, connecting).await {
                Ok(Ok(stream)) => stream,
                Ok(Err(error)) => {
                    tracing::warn!(host = %host.as_str(), port, %error, "socket connection failed");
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
            let (mut read, mut write) = stream.into_split();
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
                let _ = write.shutdown().await;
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
mod tests {
    use super::*;

    #[test]
    fn closing_one_tab_cancels_only_its_tasks_on_the_app_runtime() {
        let network = PlayerNetwork::new(Arc::default());
        let runtime = network.io.handle().unwrap();
        let _timers = runtime.enter();
        let first = network
            .open(runtime.clone(), tokio::sync::watch::Sender::new(()))
            .unwrap();
        let second = network
            .open(runtime.clone(), tokio::sync::watch::Sender::new(()))
            .unwrap();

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
