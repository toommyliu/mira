use std::time::Duration;

use reqwest::header::{self, HeaderMap, HeaderValue};

pub(super) use mira_protocol::GameHost;
pub(crate) use mira_protocol::Server;
use mira_protocol::{USER_AGENT, VERSION_CHECK};
use tokio::{
    io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader},
    time::Instant,
};
use url::Url;

const SERVERS: &str = "https://game.aq.com/game/api/data/servers";

pub(super) fn identify(url: &Url, headers: &mut HeaderMap) -> bool {
    headers.insert(header::USER_AGENT, HeaderValue::from_static(USER_AGENT));
    headers.insert(header::ACCEPT, HeaderValue::from_static("*/*"));
    headers.remove(header::ACCEPT_ENCODING);
    headers.remove("x-device-id");
    url.host_str().and_then(GameHost::parse).is_some()
}

pub(super) async fn dial(host: &GameHost, port: u16) -> std::io::Result<tokio::net::TcpStream> {
    tokio::net::TcpStream::connect((host.as_str(), port)).await
}

const PING_TIMEOUT: Duration = Duration::from_secs(2);

pub(crate) async fn servers() -> anyhow::Result<Vec<Server>> {
    let url = Url::parse(SERVERS)?;
    let mut headers = HeaderMap::new();
    identify(&url, &mut headers);
    let body = reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .build()?
        .get(url)
        .headers(headers)
        .send()
        .await?
        .error_for_status()?
        .bytes()
        .await?;
    let mut servers = parse_servers(&body)?;
    let mut pings = tokio::task::JoinSet::new();
    for (index, server) in servers.iter().enumerate() {
        if server.online
            && let Some((host, port)) = server.address.clone()
        {
            pings.spawn(async move { (index, ping(&host, port).await) });
        }
    }
    while let Some(Ok((index, ping))) = pings.join_next().await {
        servers[index].ping = ping;
    }
    Ok(servers)
}

fn parse_servers(json: &[u8]) -> serde_json::Result<Vec<Server>> {
    let mut input = serde_json::Deserializer::from_slice(json);
    let servers = mira_protocol::servers(&mut input)?;
    input.end()?;
    Ok(servers)
}

async fn ping(host: &GameHost, port: u16) -> Option<Duration> {
    let probe = async {
        let mut stream = dial(host, port).await?;
        round_trip(&mut stream).await
    };
    tokio::time::timeout(PING_TIMEOUT, probe).await.ok()?.ok()
}

async fn round_trip(stream: impl AsyncRead + AsyncWrite + Unpin) -> std::io::Result<Duration> {
    let mut stream = BufReader::new(stream);
    let mut reply = Vec::new();
    let mut fastest = Duration::MAX;
    for exchange in 0..3 {
        let sent = Instant::now();
        stream.write_all(VERSION_CHECK).await?;
        reply.clear();
        stream.read_until(0, &mut reply).await?;
        if reply.last() != Some(&0) {
            return Err(std::io::ErrorKind::UnexpectedEof.into());
        }
        if exchange > 0 {
            fastest = fastest.min(sent.elapsed());
        }
    }
    Ok(fastest)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cancelled_game_socket_keeps_the_next_login_waiting_until_drop() {
        use crate::net::{PlayerNetwork, SocketEvent};
        use std::sync::mpsc;
        use tokio::{io::AsyncReadExt as _, sync::watch};
        let network = PlayerNetwork::new(Default::default());
        let rt = network.io.handle().unwrap();
        rt.block_on(async {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let port = listener.local_addr().unwrap().port();
            let roster = format!(r#"[{{"sName":"Local","sIP":"127.0.0.1","iPort":{port}}}]"#);
            let addr = parse_servers(roster.as_bytes())
                .unwrap()
                .pop()
                .unwrap()
                .address
                .unwrap();
            let (hold, mut finishing) = watch::channel(());
            let net = network.open(rt.clone(), hold).unwrap();
            let (connected, waiting) = mpsc::channel();
            let (resume, pause) = mpsc::channel();
            let (_write, outgoing) = async_channel::bounded(1);
            let limit = Duration::from_secs(3);
            net.connect_game(addr, limit, outgoing, move |event| {
                if event == SocketEvent::Connected {
                    connected.send(()).unwrap();
                    pause.recv_timeout(limit).unwrap();
                }
                true
            });
            waiting.recv_timeout(limit).unwrap();
            drop(net);
            assert!(finishing.has_changed().is_ok());
            resume.send(()).unwrap();
            assert!(
                tokio::time::timeout(limit, finishing.changed())
                    .await
                    .unwrap()
                    .is_err()
            );
            let (mut peer, _) = tokio::time::timeout(limit, listener.accept())
                .await
                .unwrap()
                .unwrap();
            assert_eq!(
                tokio::time::timeout(limit, peer.read(&mut [0]))
                    .await
                    .unwrap()
                    .unwrap(),
                0
            );
        });
    }

    #[test]
    fn the_server_list_keeps_each_servers_population_in_order() {
        let json = br#"[
            {"sName":"Twilly","sIP":"sock7.aq.com","iPort":5593,"iCount":949,"iMax":1000,"bOnline":1,"bUpg":0},
            {"sName":" ","sIP":"sock7.aq.com","iPort":5594,"iCount":0,"iMax":1000,"bOnline":0,"bUpg":0},
            {"sName":"Sir Ver","sIP":"example.com","iPort":5589,"iCount":12,"iMax":1200,"bOnline":0,"bUpg":1}
        ]"#;
        let servers = parse_servers(json).unwrap();
        let summary: Vec<_> = servers
            .iter()
            .map(|s| (s.name.as_str(), s.players, s.capacity, s.online, s.members))
            .collect();
        assert_eq!(
            summary,
            [
                ("Twilly", 949, 1000, true, false),
                ("Sir Ver", 12, 1200, false, true)
            ]
        );
        assert_eq!(
            servers[0].address,
            Some((GameHost::parse("sock7.aq.com").unwrap(), 5593))
        );
        assert_eq!(servers[1].address, None);
        assert!(parse_servers(b"<html>").is_err());
    }

    #[tokio::test(start_paused = true)]
    async fn ping_skips_the_first_exchange_and_keeps_the_fastest_of_the_rest() {
        async fn serve(mut server: tokio::io::DuplexStream, delays: &[u64]) {
            let mut server = BufReader::new(&mut server);
            let mut request = Vec::new();
            for &delay in delays {
                request.clear();
                server.read_until(0, &mut request).await.unwrap();
                assert_eq!(request, VERSION_CHECK);
                tokio::time::sleep(Duration::from_millis(delay)).await;
                server
                    .write_all(b"<msg t='sys'><body action='apiOK' r='0'></body></msg>\0")
                    .await
                    .unwrap();
            }
        }

        let (client, server) = tokio::io::duplex(1024);
        let (rtt, ()) = tokio::join!(round_trip(client), serve(server, &[300, 80, 50]));
        assert_eq!(rtt.unwrap(), Duration::from_millis(50));

        let (client, server) = tokio::io::duplex(1024);
        let (rtt, ()) = tokio::join!(round_trip(client), serve(server, &[300]));
        assert!(rtt.is_err());
    }
}
