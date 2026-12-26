use std::sync::Arc;

use reqwest::{Method, header::HeaderValue};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use url::Url;

use super::{HttpRequest, Net, PlayerNetwork, cache::Cache, http_client};

pub(super) struct Origin {
    pub(super) network: PlayerNetwork,
    pub(super) address: std::net::SocketAddr,
    pub(super) requests: tokio::sync::mpsc::UnboundedReceiver<String>,
}

impl Origin {
    pub(super) async fn new(responses: impl IntoIterator<Item = String>) -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let (tx, requests) = tokio::sync::mpsc::unbounded_channel();
        let responses = responses.into_iter().collect::<Vec<_>>();
        tokio::spawn(async move {
            for response in responses {
                let (mut socket, _) = listener.accept().await.unwrap();
                let mut input = BufReader::new(&mut socket);
                let mut request = String::new();
                while !request.ends_with("\r\n\r\n") {
                    assert_ne!(input.read_line(&mut request).await.unwrap(), 0);
                }
                tx.send(request.to_ascii_lowercase()).unwrap();
                let response = response.replacen("\r\n", "\r\nConnection: close\r\n", 1);
                socket
                    .write_all(format!("HTTP/1.1 {response}").as_bytes())
                    .await
                    .unwrap();
            }
        });
        let network = PlayerNetwork::new(
            Arc::default(),
            HeaderValue::from_static("0123456789abcdef0123456789abcdef"),
        );
        network
            .http
            .set(
                http_client(
                    reqwest::Client::builder()
                        .no_proxy()
                        .resolve("game.aq.com", address),
                )
                .unwrap(),
            )
            .unwrap();
        Self {
            address,
            requests,
            network,
        }
    }

    pub(super) fn client(&self, cache: Arc<Cache>) -> Net {
        let mut net = self
            .network
            .open(tokio::runtime::Handle::current())
            .unwrap();
        net.cache = Some(cache);
        net
    }

    pub(super) fn request(&self, asset: &str) -> HttpRequest {
        HttpRequest {
            method: Method::GET,
            url: Url::parse(&format!(
                "http://game.aq.com:{}/game/gamefiles/{asset}",
                self.address.port()
            ))
            .unwrap(),
            headers: vec![],
            body: None,
        }
    }
}
