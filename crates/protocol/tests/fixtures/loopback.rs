use crate::{Credentials, VERSION_CHECK};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::{TcpListener, TcpStream},
};

pub const ROOM: &str = include_str!("room.txt");
pub const OK: &str = "<msg t='sys'><body action='apiOK' r='0'/></msg>";
pub const LOGIN: &str = "%xt%loginResponse%-1%true%9%Walker%Welcome%0%";
pub const MULTI: &str = "%xt%multiLoginWarning%-1%";

pub async fn listen() -> TcpListener {
    TcpListener::bind("127.0.0.1:0").await.unwrap()
}
pub fn port(listener: &TcpListener) -> u16 {
    listener.local_addr().unwrap().port()
}
pub fn credentials() -> Credentials {
    Credentials {
        username: "Walker".into(),
        password: "a & b".into(),
    }
}

pub async fn request(listener: &TcpListener) -> (TcpStream, String) {
    let mut socket = BufReader::new(listener.accept().await.unwrap().0);
    let mut headers = String::new();
    while !headers.ends_with("\r\n\r\n") {
        assert!(socket.read_line(&mut headers).await.unwrap() > 0);
    }
    let len = headers
        .to_ascii_lowercase()
        .lines()
        .find_map(|l| l.strip_prefix("content-length: ")?.parse().ok())
        .unwrap_or(0);
    let mut bytes = vec![0; len];
    socket.read_exact(&mut bytes).await.unwrap();
    headers.push_str(std::str::from_utf8(&bytes).unwrap());
    assert!(!headers.to_ascii_lowercase().contains("x-device-id"));
    (socket.into_inner(), headers)
}

pub async fn respond(mut socket: TcpStream, status: u16, bytes: &[u8]) {
    socket
        .write_all(
            format!(
                "HTTP/1.1 {status} reply\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                bytes.len()
            )
            .as_bytes(),
        )
        .await
        .unwrap();
    socket.write_all(bytes).await.unwrap();
}

pub async fn grant(http: &TcpListener, tcp: &TcpListener) {
    let (socket, req) = request(http).await;
    assert!(req.starts_with("POST /game/api/login/now HTTP"));
    assert!(req.ends_with("user=Walker&pass=a+%26+b&option=1"));
    let data = serde_json::json!({"login":{"bSuccess":"1","sToken":"offline","iUpgDays":"0"},
    "servers":[{"sName":"Test","sIP":"127.0.0.1","iPort":port(tcp).to_string(),"iMax":0,"iCount":414,"bOnline":1}]});
    respond(socket, 200, data.to_string().as_bytes()).await;
}

pub type Peer = BufReader<TcpStream>;
pub async fn read(peer: &mut Peer) -> String {
    let mut data = Vec::new();
    peer.read_until(0, &mut data).await.unwrap();
    assert_eq!(data.pop(), Some(0));
    String::from_utf8(data).unwrap()
}
pub async fn send(peer: &mut Peer, text: &str) {
    peer.get_mut()
        .write_all(format!("{text}\0").as_bytes())
        .await
        .unwrap();
}

pub async fn accept(tcp: &TcpListener, version: &str, reply: &str) -> Peer {
    let mut peer = BufReader::new(tcp.accept().await.unwrap().0);
    let mut ver = Vec::new();
    peer.read_until(0, &mut ver).await.unwrap();
    assert_eq!(ver, VERSION_CHECK);
    send(&mut peer, "%xt%server%-1%hello%").await;
    send(&mut peer, OK).await;
    let login = read(&mut peer).await;
    assert!(login.contains(&format!("SPIDER#0001~Walker~{version}")));
    assert!(login.contains("<pword><![CDATA[offline]]></pword>"));
    send(&mut peer, "<msg t='sys'><body action='logOK'/></msg>").await;
    send(&mut peer, reply).await;
    peer
}
