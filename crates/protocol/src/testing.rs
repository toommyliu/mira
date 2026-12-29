#[path = "../tests/support/mod.rs"]
mod support;

use reqwest::Client;
use std::time::Duration;
use support::*;
use swf::{Compression, Tag};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::time::timeout;
use url::Url;

pub const LOGIN: &str = "POST /game/api/login/now?ran=";
pub const BANK: &str = "POST /game/api/char/bank?v=";
pub const VERSION: &str = "GET /game/api/data/gameversion";
pub const MAP: &str = "GET /game/gamefiles/maps/Town/Hall.swf";

pub async fn bounded<T>(future: impl Future<Output = T>) -> T {
    timeout(Duration::from_secs(5), future)
        .await
        .expect("loopback timed out")
}

pub fn game_swf() -> Vec<u8> {
    let mut file = abc(&["vParam", "5.40"]);
    method(&mut file, 0, &[push(2), set(1)]);
    movie(
        Compression::Zlib,
        &[Tag::DoAbc(&bytes(file)), Tag::ShowFrame],
    )
}

pub fn map_swf() -> Vec<u8> {
    let mut file = abc(&["__setProp_ia8_Scene_0", "tCell", "tPad", "Hall", "Left"]);
    method(&mut file, 1, &[push(4), set(2), push(5), set(3)]);
    movie(
        Compression::Zlib,
        &[
            Tag::DoAbc(&bytes(file)),
            label("Enter"),
            Tag::ShowFrame,
            label("Hall"),
            Tag::ShowFrame,
        ],
    )
}

pub struct Http {
    listener: TcpListener,
    pub client: Client,
    pub base: Url,
}

impl Http {
    pub async fn new() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = Url::parse(&format!("http://{}/game/", listener.local_addr().unwrap())).unwrap();
        Self {
            listener,
            base,
            client: Client::builder().no_proxy().build().unwrap(),
        }
    }

    pub async fn request(&self, route: &str) -> TcpStream {
        let (stream, _) = bounded(self.listener.accept()).await.unwrap();
        let mut reader = BufReader::new(stream);
        let mut line = String::new();
        reader.read_line(&mut line).await.unwrap();
        let path = line.strip_suffix(" HTTP/1.1\r\n").unwrap();
        if matches!(route, LOGIN | BANK) {
            path.strip_prefix(route)
                .unwrap()
                .strip_prefix("0.")
                .unwrap()
                .parse::<u32>()
                .unwrap();
        } else {
            assert_eq!(path, route);
        }
        let mut headers = std::collections::HashMap::new();
        loop {
            line.clear();
            assert_ne!(reader.read_line(&mut line).await.unwrap(), 0);
            if line == "\r\n" {
                break;
            }
            let (key, value) = line.trim().split_once(": ").unwrap();
            headers.insert(key.to_ascii_lowercase(), value.to_string());
        }
        assert!(!headers.contains_key("x-device-id"));
        assert_eq!(headers["user-agent"], "Ruffle/0.7.1 (https://ruffle.rs)");
        if matches!(route, LOGIN | BANK) {
            assert_eq!(headers["content-type"], "application/x-www-form-urlencoded");
            let mut body = vec![0; headers["content-length"].parse().unwrap()];
            reader.read_exact(&mut body).await.unwrap();
            if route == BANK {
                assert_eq!(headers["ccid"], "201");
                assert_eq!(headers["token"], "ticket-secret");
                assert_eq!(body, b"layout=%7B%22cat%22%3A%22all%22%7D");
            } else {
                assert_eq!(body, b"user=Aster&pass=a%2Bb+%26c&option=1");
            }
        }
        reader.into_inner()
    }

    pub async fn reply(&self, route: &str, status: u16, data: impl AsRef<[u8]>) {
        respond(self.request(route).await, status, data.as_ref()).await;
    }

    pub fn no_more_requests(&self) {
        assert_eq!(
            socket2::SockRef::from(&self.listener)
                .accept()
                .unwrap_err()
                .kind(),
            std::io::ErrorKind::WouldBlock
        );
    }
}

pub async fn respond(mut stream: TcpStream, status: u16, data: &[u8]) {
    let head = format!(
        "HTTP/1.1 {status} Test\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        data.len()
    );
    stream.write_all(head.as_bytes()).await.unwrap();
    stream.write_all(data).await.unwrap();
}

pub struct Peer(BufReader<TcpStream>);

pub fn object(fields: &str) -> String {
    format!(r#"{{"t":"xt","b":{{"r":-1,"o":{{{fields}}}}}}}"#)
}

pub struct Server {
    pub http: Http,
    tcp: TcpListener,
}

impl Server {
    pub async fn new() -> Self {
        Self {
            http: Http::new().await,
            tcp: TcpListener::bind("127.0.0.1:0").await.unwrap(),
        }
    }

    pub async fn login(&self) {
        let port = self.tcp.local_addr().unwrap().port();
        let body = format!(
            r#"{{"login":{{"bSuccess":1,"sToken":"ticket-secret","iUpgDays":"9"}},
            "servers":[{{"sName":"Alpha","sIP":"127.0.0.1","iPort":{port},"bOnline":1,"bUpg":1}}]}}"#
        );
        self.http.reply(LOGIN, 200, body).await;
    }

    pub async fn version(&self) {
        self.http
            .reply(VERSION, 200, r#"{"sFile":"Game.swf"}"#)
            .await;
        self.http
            .reply("GET /game/gamefiles/Game.swf", 200, game_swf())
            .await;
    }

    pub async fn accept(&self) -> Peer {
        let (socket, _) = bounded(self.tcp.accept()).await.unwrap();
        socket.set_nodelay(true).unwrap();
        let mut peer = Peer(BufReader::new(socket));
        peer.expect("<msg t='sys'><body action='verChk' r='0'><ver v='157' /></body></msg>")
            .await;
        peer
    }
}

impl Peer {
    pub fn into_stream(self) -> TcpStream {
        assert!(self.0.buffer().is_empty());
        self.0.into_inner()
    }

    pub async fn expect(&mut self, expected: &str) {
        self.expect_within(expected, Duration::from_secs(5)).await;
    }

    pub async fn expect_within(&mut self, expected: &str, limit: Duration) {
        let mut frame = Vec::new();
        timeout(limit, self.0.read_until(0, &mut frame))
            .await
            .expect("missing frame")
            .unwrap();
        assert_eq!(String::from_utf8(frame).unwrap(), format!("{expected}\0"));
    }

    pub async fn send(&mut self, frame: &str) {
        self.0
            .get_mut()
            .write_all(format!("{frame}\0").as_bytes())
            .await
            .unwrap();
    }

    pub async fn shutdown(&mut self) {
        self.0.get_mut().shutdown().await.unwrap();
    }

    pub async fn eof(&mut self) {
        assert!(bounded(self.0.fill_buf()).await.unwrap().is_empty());
    }

    pub async fn login(&mut self, version: &str) {
        self.send("<msg t='sys'><body action='apiOK' r='0'/></msg>")
            .await;
        self.expect(&format!("<msg t='sys'><body action='login' r='0'><login z='zone_master'><nick><![CDATA[SPIDER#0001~Aster~{version}]]></nick><pword><![CDATA[ticket-secret]]></pword></login></body></msg>")).await;
    }

    pub async fn enter_area(&mut self, area: &str, items: &str) {
        self.send("%xt%loginResponse%-1%true%101%aster%Welcome!%")
            .await;
        self.expect("%xt%zm%firstJoin%1%").await;
        self.expect("%xt%zm%cmd%1%ignoreList%$clearAll%").await;
        self.send("<msg t='sys'><body action='joinOK' r='3'/></msg>")
            .await;
        self.send(&object(area)).await;
        self.expect("%xt%zm%moveToCell%42%Enter%Spawn%").await;
        self.expect("%xt%zm%retrieveUserData%42%101%").await;
        self.expect("%xt%zm%retrieveInventory%42%101%").await;
        self.send(&object(r#""cmd":"initUserData","uid":101,"data":{"strUsername":"Aster","iBankSlots":1,"iBagSlots":10,"intGold":500}"#)).await;
        self.send(&object(&format!(
            r#""cmd":"loadInventoryBig","bankCount":0,"items":{items}"#
        )))
        .await;
    }
}
