use std::{fs, io, path::Path, time::Duration};

use mira_protocol::{
    model::auth::{GameHost, Server},
    wire::{self, encode::VERSION_CHECK},
};
use reqwest::header::{self, HeaderMap, HeaderValue};
use tokio::{
    io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader},
    time::Instant,
};
use url::Url;

const USER_AGENT: &str = "Ruffle/0.7.1 (https://ruffle.rs)";
const SERVERS: &str = "https://game.aq.com/game/api/data/servers";

pub(crate) fn load_device_id(path: &Path) -> anyhow::Result<HeaderValue> {
    if !path.try_exists()? {
        let mut bytes = [0; 16];
        getrandom::getrandom(&mut bytes).map_err(|e| anyhow::anyhow!(e.to_string()))?;
        let mut id = hex::encode(bytes);
        id.push('\n');
        let staged = crate::data_file::stage(path, id.as_bytes(), 0o600)?;
        if let Err(error) = staged.persist_noclobber(path)
            && error.error.kind() != io::ErrorKind::AlreadyExists
        {
            return Err(error.error.into());
        }
    }
    let text = fs::read_to_string(path)?;
    let id = text.trim();
    anyhow::ensure!(
        id.len() == 32
            && id
                .bytes()
                .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c)),
        "Invalid device ID in {}. Delete the file to generate a new ID.",
        path.display()
    );
    Ok(HeaderValue::from_str(id)?)
}

pub(super) fn identify(url: &Url, headers: &mut HeaderMap, device: &HeaderValue) -> bool {
    headers.insert(header::USER_AGENT, HeaderValue::from_static(USER_AGENT));
    headers.insert(header::ACCEPT, HeaderValue::from_static("*/*"));
    headers.remove(header::ACCEPT_ENCODING);
    headers.remove("x-device-id");
    let game = url.host_str().and_then(GameHost::parse).is_some();
    if game {
        headers.insert("x-device-id", device.clone());
    }
    game
}

pub(super) async fn dial(host: &GameHost, port: u16) -> std::io::Result<tokio::net::TcpStream> {
    tokio::net::TcpStream::connect((host.as_str(), port)).await
}

const PING_TIMEOUT: Duration = Duration::from_secs(2);

pub(crate) async fn servers(device: HeaderValue) -> anyhow::Result<Vec<Server>> {
    let url = Url::parse(SERVERS)?;
    let mut headers = HeaderMap::new();
    identify(&url, &mut headers, &device);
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
    let rows: Vec<serde_json::Value> = serde_json::from_slice(json)?;
    Ok(rows.iter().filter_map(Server::parse).collect())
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
    let request = wire::frame(VERSION_CHECK)?;
    let mut reply = Vec::new();
    let mut fastest = Duration::MAX;
    for exchange in 0..3 {
        let sent = Instant::now();
        stream.write_all(&request).await?;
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
                assert_eq!(request.strip_suffix(&[0]), Some(VERSION_CHECK.as_bytes()));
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

    #[test]
    fn device_id_is_stable_and_invalid_files_are_reported() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("device-id");
        let first = load_device_id(&path).unwrap();
        assert_eq!(first, load_device_id(&path).unwrap());
        fs::write(&path, "invalid").unwrap();
        assert!(load_device_id(&path).is_err());
    }

    #[test]
    fn a_first_launch_on_a_full_disk_does_not_block_the_next_launch() {
        use std::{env, process};

        const CHILD: &str = "MIRA_TEST_FULL_DISK";
        if let Some(path) = env::var_os(CHILD) {
            let limit = libc::rlimit {
                rlim_cur: 0,
                rlim_max: 0,
            };
            unsafe {
                libc::signal(libc::SIGXFSZ, libc::SIG_IGN);
                assert_eq!(libc::setrlimit(libc::RLIMIT_FSIZE, &limit), 0);
            }
            load_device_id(Path::new(&path)).unwrap_err();
            return;
        }
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("device-id");
        let first = process::Command::new(env::current_exe().unwrap())
            .args(["--exact", "--nocapture"])
            .arg(std::thread::current().name().unwrap())
            .env(CHILD, &path)
            .output()
            .unwrap();
        assert!(first.status.success());
        assert!(!path.exists());
        load_device_id(&path).unwrap();
    }
}
