mod support;

use std::sync::Arc;
use std::time::Duration;

use mira_protocol::auth::{self, AuthError, VersionCache};
use mira_protocol::encode::{Action, EncodeError, Target};
use mira_protocol::map_cache::MapCache;
use mira_protocol::session::{
    ActionError, DisconnectReason, Phase, SessionEvent, SessionEvents, SessionHandle,
};
use mira_protocol::{
    AreaId, EntityId, ItemId, ManualClock, MonMapId, QuestId, ShopId, ShopItemId, WorldEvent,
};
use reqwest::Client;
use support::*;
use swf::{Compression, Tag};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::time::timeout;
use url::Url;

const LOGIN: &str = "POST /game/api/login/now?ran=";
const BANK: &str = "POST /game/api/char/bank?v=";
const CHARACTER: &str =
    r#""cmd":"initUserData","uid":101,"data":{"strUsername":"Aster","CharID":"201"}"#;
const VERSION: &str = "GET /game/api/data/gameversion";
const MAP: &str = "GET /game/gamefiles/maps/Town/Hall.swf";

async fn bounded<T>(future: impl Future<Output = T>) -> T {
    timeout(Duration::from_secs(5), future)
        .await
        .expect("loopback timed out")
}

fn game_swf() -> Vec<u8> {
    let mut file = abc(&["vParam", "5.40"]);
    method(&mut file, 0, &[push(2), set(1)]);
    movie(
        Compression::Zlib,
        &[Tag::DoAbc(&bytes(file)), Tag::ShowFrame],
    )
}

fn map_swf() -> Vec<u8> {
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

struct Http {
    listener: TcpListener,
    client: Client,
    base: Url,
}

impl Http {
    async fn new() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = Url::parse(&format!("http://{}/game/", listener.local_addr().unwrap())).unwrap();
        Self {
            listener,
            base,
            client: Client::builder().no_proxy().build().unwrap(),
        }
    }

    fn maps(&self) -> MapCache {
        MapCache::new(self.client.clone(), self.base.clone())
    }

    async fn request(&self, route: &str) -> TcpStream {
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

    async fn reply(&self, route: &str, status: u16, data: impl AsRef<[u8]>) {
        respond(self.request(route).await, status, data.as_ref()).await;
    }

    fn no_more_requests(self) {
        assert_eq!(
            self.listener
                .into_std()
                .unwrap()
                .accept()
                .unwrap_err()
                .kind(),
            std::io::ErrorKind::WouldBlock
        );
    }
}

async fn respond(mut stream: TcpStream, status: u16, data: &[u8]) {
    let head = format!(
        "HTTP/1.1 {status} Test\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        data.len()
    );
    stream.write_all(head.as_bytes()).await.unwrap();
    stream.write_all(data).await.unwrap();
}

#[tokio::test]
async fn login_classifies_rejections_and_temporary_errors() {
    let http = Http::new().await;
    for (status, body) in [
        (401, ""),
        (403, ""),
        (
            200,
            r#"{"login":{"bSuccess":0,"sMsg":"denied","sToken":"unused"}}"#,
        ),
        (200, r#"{"login":{"bSuccess":"1","sToken":""}}"#),
        (503, ""),
    ] {
        let (result, ()) = tokio::join!(
            auth::login(&http.client, &http.base, "Aster", "a+b &c"),
            http.reply(LOGIN, status, body)
        );
        let err = result.unwrap_err();
        assert_eq!(err.retryable(), status == 503);
        assert_eq!(matches!(err, AuthError::Rejected(_)), status != 503);
    }
}

#[tokio::test]
async fn membership_uses_upgrade_days_then_falls_back_to_the_upgrade_flag() {
    let http = Http::new().await;
    for (fields, member) in [
        (r#""iUpgDays":0,"iUpg":0"#, true),
        (r#""iUpgDays":"-1","iUpg":1"#, false),
        (r#""iUpg":1"#, true),
        (r#""iUpg":0"#, false),
        (r#""iUpgDays":null,"iUpg":1"#, true),
        (r#""iUpgDays":"bad","iUpg":1"#, true),
    ] {
        let body = format!(r#"{{"login":{{"bSuccess":1,"sToken":"token",{fields}}}}}"#);
        let (result, ()) = tokio::join!(
            auth::login(&http.client, &http.base, "Aster", "a+b &c"),
            http.reply(LOGIN, 200, body)
        );
        assert_eq!(result.unwrap().member, member, "{fields}");
    }
}

#[tokio::test]
async fn server_list_skips_bad_rows_and_allows_uncapped_servers() {
    let http = Http::new().await;
    let body = r#"[{"sName":"Alpha","sIP":"127.0.0.1","iPort":"5588","iCount":99,"iMax":0,"bOnline":"1","bUpg":0},
        {"sName":"Bad","sIP":"localhost","iPort":65536},null,{"sName":"Bad","sIP":"","iPort":123},
        {"sName":"Beta","sIP":"localhost","iPort":5589,"iCount":9,"iMax":9,"bOnline":true}]"#;
    let (result, ()) = tokio::join!(
        auth::fetch_servers(&http.client, &http.base),
        http.reply("GET /game/api/data/servers", 200, body)
    );
    let servers = result.unwrap();
    assert_eq!(servers.len(), 2);
    let server = &servers[0];
    assert!(!server.full_for(false));
    assert_eq!(server.refusal(false), None);
    let mut capped = servers[1].clone();
    assert!(capped.full_for(false));
    assert!(capped.refusal(false).is_some());
    assert_eq!(capped.refusal(true), None);
    capped.players = 1008;
    assert_eq!(capped.refusal(true), None);
    capped.players = 1009;
    assert!(capped.refusal(true).is_some());
    for host in [&*server.host, "localhost"] {
        assert_eq!(
            auth::resolve_server_addr(host, server.port).await.unwrap(),
            "127.0.0.1:5588".parse().unwrap()
        );
    }
}

#[tokio::test]
async fn offline_and_full_servers_are_retryable_but_membership_is_required() {
    let http = Http::new().await;
    let body = r#"{"login":{"bSuccess":1,"sToken":"token","iUpgDays":-1},"servers":[
        {"sName":"Offline","sIP":"127.0.0.1","iPort":1,"bOnline":0},
        {"sName":"Full","sIP":"127.0.0.1","iPort":1,"bOnline":1,"iMax":2,"iCount":2},
        {"sName":"Members","sIP":"127.0.0.1","iPort":1,"bOnline":1,"bUpg":1}]}"#;
    let (result, ()) = tokio::join!(
        auth::login(&http.client, &http.base, "Aster", "a+b &c"),
        http.reply(LOGIN, 200, body)
    );
    let ticket = result.unwrap();
    assert_eq!(ticket.servers.len(), 3);
    for (server, retryable) in ticket.servers.iter().zip([true, true, false]) {
        let (session, _) = SessionHandle::connect(
            &ticket,
            server,
            "5.4".into(),
            http.maps(),
            Arc::new(ManualClock::default()),
        );
        let reason = bounded(session.closed()).await;
        assert_eq!(reason.retryable(), retryable);
        if retryable {
            assert!(matches!(reason, DisconnectReason::ServerUnavailable(_)));
        } else {
            assert_eq!(
                reason,
                DisconnectReason::Rejected("Membership required".into())
            );
        }
    }
}

#[tokio::test]
async fn game_version_rechecks_the_manifest_and_validates_each_filename() {
    let http = Http::new().await;
    let cache = VersionCache::default();
    let version = || auth::fetch_game_version(&http.client, &http.base, &cache);
    let mut downloaded = false;
    for name in ["Game.swf", "Game.swf", "../bad.swf", "Game2.swf"] {
        let (result, ()) = bounded(async {
            tokio::join!(version(), async {
                http.reply(VERSION, 200, format!(r#"{{"sFile":"{name}"}}"#))
                    .await;
                if name == "Game.swf" && !downloaded {
                    http.reply("GET /game/gamefiles/Game.swf", 200, game_swf())
                        .await;
                } else if name == "Game2.swf" {
                    let mut socket = http.request("GET /game/gamefiles/Game2.swf").await;
                    socket
                        .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 33554433\r\n\r\n")
                        .await
                        .unwrap();
                }
            })
        })
        .await;
        if name == "Game.swf" {
            assert_eq!(result.unwrap(), "5.40");
            downloaded = true;
        } else {
            assert!(matches!(result, Err(AuthError::Invalid(_))));
        }
    }
    http.no_more_requests();
}

#[tokio::test]
async fn shared_map_fetch_deduplicates_in_flight_work_and_retries_after_failure() {
    let http = Http::new().await;
    let cache = http.maps();
    let second = cache.clone();
    assert!(cache.get("../bad.swf").await.is_err());
    let file = "Town/Hall.swf";
    let (first, other, ()) = bounded(async {
        tokio::join!(cache.get(file), second.get(file), http.reply(MAP, 503, ""))
    })
    .await;
    assert!(first.unwrap_err().retryable());
    assert!(other.unwrap_err().retryable());
    let (first, other, ()) = bounded(async {
        tokio::join!(
            cache.get(file),
            second.get(file),
            http.reply(MAP, 200, map_swf())
        )
    })
    .await;
    let first = first.unwrap();
    assert!(Arc::ptr_eq(&first, &other.unwrap()));
    assert!(Arc::ptr_eq(
        &first,
        &bounded(cache.get(file)).await.unwrap()
    ));
    assert_eq!(first.door("Enter", 8).unwrap().cell, "Hall");
    http.no_more_requests();
}

struct Game {
    http: Http,
    maps: MapCache,
    tcp: TcpListener,
    handle: SessionHandle,
    events: SessionEvents,
    clock: Arc<ManualClock>,
}

struct Peer(BufReader<TcpStream>);

impl Peer {
    async fn expect(&mut self, expected: &str) {
        let mut frame = Vec::new();
        bounded(self.0.read_until(0, &mut frame)).await.unwrap();
        assert_eq!(String::from_utf8(frame).unwrap(), format!("{expected}\0"));
    }

    async fn send(&mut self, frame: &str) {
        self.0
            .get_mut()
            .write_all(format!("{frame}\0").as_bytes())
            .await
            .unwrap();
    }

    async fn eof(&mut self) {
        assert!(bounded(self.0.fill_buf()).await.unwrap().is_empty());
    }
}

fn object(fields: &str) -> String {
    format!(r#"{{"t":"xt","b":{{"r":-1,"o":{{{fields}}}}}}}"#)
}

impl Game {
    async fn connect() -> Self {
        let http = Http::new().await;
        let tcp = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = tcp.local_addr().unwrap().port();
        let body = format!(
            r#"{{"login":{{"bSuccess":1,"sToken":"ticket-secret","iUpgDays":"9"}},
            "servers":[{{"sName":"Alpha","sIP":"127.0.0.1","iPort":{port},"bOnline":1,"bUpg":1}}]}}"#
        );
        let (result, ()) = tokio::join!(
            auth::login(&http.client, &http.base, "Aster", "a+b &c"),
            http.reply(LOGIN, 200, body)
        );
        let ticket = result.unwrap();
        assert!(!format!("{ticket:?}").contains("ticket-secret"));
        let cache = VersionCache::default();
        let (version, ()) = tokio::join!(
            auth::fetch_game_version(&http.client, &http.base, &cache),
            async {
                http.reply(VERSION, 200, r#"{"sFile":"Game.swf"}"#).await;
                http.reply("GET /game/gamefiles/Game.swf", 200, game_swf())
                    .await;
            }
        );
        let clock = Arc::new(ManualClock::new(10_000));
        let maps = http.maps();
        let (handle, events) = SessionHandle::connect(
            &ticket,
            &ticket.servers[0],
            version.unwrap(),
            maps.clone(),
            clock.clone(),
        );
        Self {
            http,
            tcp,
            maps,
            handle,
            events,
            clock,
        }
    }

    async fn phase(&mut self, expected: Phase) {
        loop {
            let event = bounded(self.events.recv()).await.unwrap();
            match &*event {
                SessionEvent::Phase(phase) => {
                    assert_eq!(*phase, expected);
                    return;
                }
                SessionEvent::Outbound(text) => assert!(!text.contains("ticket-secret")),
                _ => {}
            }
        }
    }

    async fn until(&mut self, matches: impl Fn(&SessionEvent) -> bool) {
        bounded(async {
            loop {
                let event = self.events.recv().await.unwrap();
                if matches(&event) {
                    return;
                }
            }
        })
        .await
    }

    async fn version_check(&mut self) -> Peer {
        self.phase(Phase::Connecting).await;
        let (socket, _) = bounded(self.tcp.accept()).await.unwrap();
        socket.set_nodelay(true).unwrap();
        let mut peer = Peer(BufReader::new(socket));
        self.phase(Phase::Handshaking).await;
        peer.expect("<msg t='sys'><body action='verChk' r='0'><ver v='157' /></body></msg>")
            .await;
        peer
    }

    async fn handshake(&mut self, version: &str) -> Peer {
        let mut peer = self.version_check().await;
        peer.send("<msg t='sys'><body action='apiOK' r='0'/></msg>")
            .await;
        self.phase(Phase::LoggingIn).await;
        peer.expect(&format!("<msg t='sys'><body action='login' r='0'><login z='zone_master'><nick><![CDATA[SPIDER#0001~Aster~{version}]]></nick><pword><![CDATA[ticket-secret]]></pword></login></body></msg>")).await;
        peer
    }

    async fn enter(&mut self, peer: &mut Peer, map: &str, items: &str) {
        let area = format!(r#""cmd":"moveToArea","areaId":42,"strMapFileName":"{map}""#);
        self.enter_area(peer, &area, items).await;
    }

    async fn enter_area(&mut self, peer: &mut Peer, area: &str, items: &str) {
        peer.send("%xt%loginResponse%-1%true%101%aster%Welcome!%")
            .await;
        self.phase(Phase::Loading).await;
        peer.expect("%xt%zm%firstJoin%1%").await;
        peer.expect("%xt%zm%cmd%1%ignoreList%$clearAll%").await;
        peer.send("<msg t='sys'><body action='joinOK' r='3'/></msg>")
            .await;
        peer.send(&object(area)).await;
        peer.expect("%xt%zm%moveToCell%42%Enter%Spawn%").await;
        peer.expect("%xt%zm%retrieveUserData%42%101%").await;
        peer.expect("%xt%zm%retrieveInventory%42%101%").await;
        peer.send(&object(r#""cmd":"initUserData","uid":101,"data":{"strUsername":"Aster","iBankSlots":1,"iBagSlots":10,"intGold":500}"#)).await;
        peer.send(&object(&format!(
            r#""cmd":"loadInventoryBig","bankCount":0,"items":{items}"#
        )))
        .await;
        self.phase(Phase::Ready).await;
        assert_eq!(self.handle.phase(), Phase::Ready);
    }

    async fn ready(items: &str) -> (Self, Peer) {
        let mut game = Self::connect().await;
        let mut peer = game.handshake("5.4").await;
        game.enter(&mut peer, "", items).await;
        (game, peer)
    }

    async fn receive(&mut self, peer: &mut Peer, frame: &str) {
        peer.send(frame).await;
        self.until(|e| matches!(e, SessionEvent::Inbound(text) if text == frame))
            .await;
    }

    async fn update(&mut self, peer: &mut Peer, fields: &str) {
        self.receive(peer, &object(fields)).await;
    }
}

#[tokio::test]
async fn room_entry_requests_missing_player_classes_on_join_and_transfer() {
    let mut game = Game::connect().await;
    let mut peer = game.handshake("5.4").await;
    game.enter_area(
        &mut peer,
        r#""cmd":"moveToArea","areaId":42,"uoBranch":[
            {"strUsername":"Ash","entID":103},{"strUsername":"Birch","entID":102},
            {"strUsername":"Cedar","entID":102},{"strUsername":"Elm"},
            {"strUsername":"Fir","entID":104,"strClassName":"Warrior"}]"#,
        "[]",
    )
    .await;
    peer.expect("%xt%zm%retrieveUserDatas%42%102%103%").await;
    game.update(
        &mut peer,
        r#""cmd":"initUserDatas","a":[{"uid":102,"data":{"strUsername":"Birch","strClassName":"Mage"}},
            {"uid":103,"data":{"strUsername":"Ash","strClassName":"Rogue"}}]"#,
    )
    .await;
    game.handle.with_world(|w| {
        assert_eq!(w.room.players["birch"].class, "Mage");
        assert_eq!(w.room.players["ash"].class, "Rogue");
    });

    let players = (1..=51)
        .map(|id| format!(r#"{{"strUsername":"Player{id}","entID":{id}}}"#))
        .collect::<Vec<_>>()
        .join(",");
    game.update(
        &mut peer,
        &format!(r#""cmd":"moveToArea","areaId":43,"uoBranch":[{players}]"#),
    )
    .await;
    peer.expect("%xt%zm%moveToCell%43%Enter%Spawn%").await;
    let ids = (1..=50)
        .map(|id| id.to_string())
        .collect::<Vec<_>>()
        .join("%");
    peer.expect(&format!("%xt%zm%retrieveUserDatas%43%{ids}%"))
        .await;
    peer.expect("%xt%zm%retrieveUserDatas%43%51%").await;
    game.update(
        &mut peer,
        r#""cmd":"initUserDatas","a":[{"uid":51,"data":{"strUsername":"Player51","strClassName":"Healer"}}]"#,
    )
    .await;
    game.handle
        .with_world(|w| assert_eq!(w.room.players["player51"].class, "Healer"));
}

#[tokio::test]
async fn ready_before_map_download_then_door_moves_locally_and_logout_closes_tcp() {
    let mut game = Game::connect().await;
    let mut peer = game.handshake("5.4").await;
    game.enter(&mut peer, "Town/Hall.swf", "[]").await;
    let download = game.http.request(MAP).await;
    let h = game.handle.clone();
    h.with_world(|w| {
        assert!(w.inventory.loaded);
        assert!(w.room.map.is_none());
        assert_eq!(w.room.id, Some(AreaId(42)));
    });
    h.use_item(ItemId(77), None).await.unwrap();
    peer.expect("%xt%zm%serverUseItem%42%+%77%").await;
    game.receive(&mut peer, "%xt%mtcid%42%99%").await;
    respond(download, 200, &map_swf()).await;
    game.until(|e| matches!(e, SessionEvent::World(WorldEvent::UnresolvedDoor(99))))
        .await;
    game.until(|e| matches!(e, SessionEvent::MapLoaded)).await;
    h.jump_door(8).await.unwrap();
    peer.expect("%xt%zm%mtcid%42%8%").await;
    game.receive(&mut peer, "%xt%mtcid%42%8%").await;
    h.with_world(|w| assert_eq!(w.me().unwrap().cell, "Hall"));
    h.close();
    assert_eq!(bounded(h.closed()).await, DisconnectReason::LoggedOut);
    assert_eq!(h.phase(), Phase::Closed(DisconnectReason::LoggedOut));
    peer.expect("%xt%zm%cmd%1%logout%").await;
    peer.eof().await;
    game.http.no_more_requests();
}

#[tokio::test]
async fn failed_map_download_reports_queued_and_subsequent_doors() {
    let mut game = Game::connect().await;
    let mut peer = game.handshake("5.4").await;
    game.enter(&mut peer, "Town/Hall.swf", "[]").await;
    game.receive(&mut peer, "%xt%mtcid%42%8%").await;
    game.http.reply(MAP, 503, "").await;
    game.until(|e| matches!(e, SessionEvent::World(WorldEvent::UnresolvedDoor(8))))
        .await;
    game.until(|e| matches!(e, SessionEvent::MapFailed)).await;
    game.receive(&mut peer, "%xt%mtcid%42%9%").await;
    game.until(|e| matches!(e, SessionEvent::World(WorldEvent::UnresolvedDoor(9))))
        .await;
    game.handle.with_world(|w| assert!(w.room.map.is_none()));
}

#[tokio::test]
async fn rejected_smartfox_version_does_not_retry_the_game_version() {
    let mut game = Game::connect().await;
    let mut peer = game.version_check().await;
    peer.send("<msg t='sys'><body action='apiKO' r='0'/></msg>")
        .await;
    let reason = bounded(game.handle.closed()).await;
    assert_eq!(reason, DisconnectReason::ApiVersionRejected);
    assert!(!reason.retryable());
    peer.eof().await;
}

#[tokio::test]
async fn demanded_version_reopens_only_tcp_and_reuses_the_http_ticket() {
    let mut game = Game::connect().await;
    let mut peer = game.handshake("5.4").await;
    peer.send("%xt%loginResponse%-1%false%0%%This server requires AQW game version 5.60.%")
        .await;
    peer.eof().await;
    let mut next = game.handshake("5.6").await;
    game.enter(&mut next, "", "[]").await;
    game.http.no_more_requests();
    drop(game.handle);
    next.expect("%xt%zm%cmd%1%logout%").await;
    next.eof().await;
}

#[tokio::test]
async fn version_retry_is_bounded_to_three_reconnects() {
    let mut game = Game::connect().await;
    for i in 4..=7 {
        let mut peer = game.handshake(&format!("5.{i}")).await;
        peer.send(&format!(
            "%xt%loginResponse%-1%false%0%%This server requires AQW game version 5.{}.%",
            i + 1
        ))
        .await;
        peer.eof().await;
    }
    assert_eq!(
        bounded(game.handle.closed()).await,
        DisconnectReason::VersionRejected("5.8".into())
    );
    game.http.no_more_requests();
}

#[tokio::test]
async fn refusal_distinguishes_lockout_from_permanent_rejection() {
    for (message, expected) in [
        (
            "Access will be restored shortly.",
            DisconnectReason::LockedOut("Access will be restored shortly.".into()),
        ),
        (
            "Invalid token",
            DisconnectReason::Rejected("Invalid token".into()),
        ),
    ] {
        let mut game = Game::connect().await;
        let mut peer = game.handshake("5.4").await;
        peer.send(&format!("%xt%loginResponse%-1%false%0%%{message}%"))
            .await;
        let reason = bounded(game.handle.closed()).await;
        assert_eq!(reason, expected);
        assert_eq!(
            reason.retryable(),
            matches!(expected, DisconnectReason::LockedOut(_))
        );
        peer.eof().await;
    }
}

#[tokio::test]
async fn warnings_end_the_session_with_the_correct_retry_policy() {
    for (frame, reason, retryable) in [
        (
            "%xt%multiLoginWarning%-1%",
            DisconnectReason::LoggedInElsewhere,
            false,
        ),
        (
            "%xt%logoutWarning%-1%wait%45%",
            DisconnectReason::Kicked { secs: 45 },
            true,
        ),
    ] {
        let (mut game, mut peer) = Game::ready("[]").await;
        peer.send(frame).await;
        assert_eq!(bounded(game.handle.closed()).await, reason);
        assert_eq!(reason.retryable(), retryable);
        game.phase(Phase::Closed(reason)).await;
        peer.eof().await;
    }
}

#[tokio::test]
async fn obsolete_map_download_and_failed_scan_leave_the_current_room_usable() {
    let mut game = Game::connect().await;
    let mut peer = game.handshake("5.4").await;
    game.enter(&mut peer, "Town/Hall.swf", "[]").await;
    let old = game.http.request(MAP).await;
    game.handle.join_map("forest-7").await.unwrap();
    peer.expect("%xt%zm%cmd%1%tfer%aster%forest-7%").await;
    game.update(
        &mut peer,
        r#""cmd":"moveToArea","areaId":73,"strMapFileName":"Forest.swf""#,
    )
    .await;
    peer.expect("%xt%zm%moveToCell%73%Enter%Spawn%").await;
    game.http
        .reply("GET /game/gamefiles/maps/Forest.swf", 200, "invalid")
        .await;
    game.until(|e| matches!(e, SessionEvent::MapFailed)).await;
    respond(old, 200, &map_swf()).await;
    bounded(game.maps.get("Town/Hall.swf")).await.unwrap();
    game.handle.use_item(ItemId(7), None).await.unwrap();
    peer.expect("%xt%zm%serverUseItem%73%+%7%").await;
    game.handle.with_world(|w| assert!(w.room.map.is_none()));
}

#[tokio::test]
async fn refused_skill_refunds_only_its_cooldown_and_haste_shortens_the_gcd() {
    let (mut game, mut peer) = Game::ready("[]").await;
    let h = game.handle.clone();
    game.update(
        &mut peer,
        r#""cmd":"sAct","actions":{"active":[{"ref":"a1","cd":4000},{"ref":"aa","cd":0}]}"#,
    )
    .await;
    game.update(&mut peer, r#""cmd":"stu","sta":{"$tha":0.5}"#)
        .await;
    let target = [Target::Monster(MonMapId(3))];
    h.cast_skill(Action::Skill("a1"), &target).await.unwrap();
    peer.expect("%xt%zm%gar%1%0%a1>m:3%wvz%").await;
    h.with_world(|w| {
        assert_eq!(w.target, Some(target[0]));
        assert!(w.skills.cooling("a1", 11999));
        assert!(!w.skills.cooling("a1", 12000));
    });
    game.update(
        &mut peer,
        r#""cmd":"sars","cInf":"p:101","actID":0,"iRes":0"#,
    )
    .await;
    game.until(|e| {
        matches!(
            e,
            SessionEvent::World(WorldEvent::SkillResult {
                act_id: 0,
                result: 0,
                ..
            })
        )
    })
    .await;
    h.with_world(|w| assert!(!w.skills.cooling("a1", 10000)));
    game.clock.advance(749);
    assert_eq!(
        h.cast_skill(Action::Skill("a1"), &target).await,
        Err(ActionError::SkillUnavailable)
    );
    h.cast_skill(Action::Skill("aa"), &target).await.unwrap();
    peer.expect("%xt%zm%gar%1%1%aa>m:3%wvz%").await;
    game.clock.advance(1);
    h.cast_skill(Action::Skill("a1"), &target).await.unwrap();
    peer.expect("%xt%zm%gar%1%2%a1>m:3%wvz%").await;
    game.clock.advance(750);
    assert_eq!(
        h.cast_skill(Action::Skill("a1"), &target).await,
        Err(ActionError::SkillUnavailable)
    );
}

#[tokio::test]
async fn shop_actions_use_listing_bundles_and_live_character_item_ids() {
    let (mut game, mut peer) = Game::ready("[]").await;
    let h = game.handle.clone();
    let item = ItemId(12);
    h.load_shop(ShopId(8)).await.unwrap();
    peer.expect("%xt%zm%loadShop%42%8%").await;
    game.update(&mut peer,r#""cmd":"loadShop","shopinfo":{"ShopID":8,"items":[{"ItemID":12,"ShopItemID":37,"iQty":3,"iCost":5,"sName":"Shard"}]}"#).await;
    assert_eq!(
        h.buy_item(ShopItemId(37), 5).await,
        Err(ActionError::Encode(EncodeError::Quantity))
    );
    h.buy_item(ShopItemId(37), 6).await.unwrap();
    assert_eq!(
        h.buy_item(ShopItemId(37), 3).await,
        Err(ActionError::Pending)
    );
    peer.expect("%xt%zm%buyItem%42%12%8%37%6%").await;
    game.update(
        &mut peer,
        r#""cmd":"buyItem","ItemID":12,"CharItemID":712,"bitSuccess":1,"iQty":6"#,
    )
    .await;
    h.with_world(|w| {
        assert_eq!(w.inventory.item(item).unwrap().name, "Shard");
        assert_eq!(w.gold, 470);
    });
    h.sell_item(item, 2).await.unwrap();
    peer.expect("%xt%zm%sellItem%42%12%2%712%").await;
    game.update(
        &mut peer,
        r#""cmd":"sellItem","CharItemID":712,"iQty":2,"intAmount":10"#,
    )
    .await;
    h.enhance_item_shop(&[item], ItemId(90), ShopId(8))
        .await
        .unwrap();
    peer.expect("%xt%zm%enhanceItemShop%42%12%90%8%").await;
    game.update(
        &mut peer,
        r#""cmd":"enhanceItemShop","ItemIDs":[12],"EnhID":83,"EnhLvl":17,"iCost":20"#,
    )
    .await;
    h.load_hair_shop(ShopId(4)).await.unwrap();
    peer.expect("%xt%zm%loadHairShop%42%4%").await;
    game.update(&mut peer, r#""cmd":"loadHairShop","HairShopID":4"#)
        .await;
    h.with_world(|w| {
        let stack = w.inventory.item(item).unwrap();
        assert_eq!(stack.qty, 4);
        assert_eq!(stack.enhancement.unwrap().level, 17);
        assert_eq!(w.gold, 460);
        assert_eq!(w.hair_shop, Some(ShopId(4)));
    });
}

#[tokio::test]
async fn purchases_can_retry_after_expiry_area_change_or_slowdown() {
    let (mut game, mut peer) = Game::ready("[]").await;
    let h = game.handle.clone();
    game.update(
        &mut peer,
        r#""cmd":"loadShop","shopinfo":{"ShopID":8,"items":[
            {"ItemID":12,"ShopItemID":37},{"ItemID":13,"ShopItemID":38,"iCost":7}]}"#,
    )
    .await;
    let buy = || h.buy_item(ShopItemId(37), 1);
    buy().await.unwrap();
    peer.expect("%xt%zm%buyItem%42%12%8%37%1%").await;
    game.clock.advance(9_999);
    assert_eq!(buy().await, Err(ActionError::Pending));
    game.clock.advance(1);
    buy().await.unwrap();
    peer.expect("%xt%zm%buyItem%42%12%8%37%1%").await;
    game.update(&mut peer, r#""cmd":"buyItem","bitSuccess":0"#)
        .await;
    buy().await.unwrap();
    peer.expect("%xt%zm%buyItem%42%12%8%37%1%").await;
    game.update(&mut peer, r#""cmd":"moveToArea","areaId":43"#)
        .await;
    peer.expect("%xt%zm%moveToCell%43%Enter%Spawn%").await;
    buy().await.unwrap();
    peer.expect("%xt%zm%buyItem%43%12%8%37%1%").await;
    game.receive(&mut peer, "%xt%warning%-1%Please slow down!%")
        .await;
    tokio::time::pause();
    h.buy_item(ShopItemId(38), 1).await.unwrap();
    tokio::time::resume();
    peer.expect("%xt%zm%buyItem%43%13%8%38%1%").await;
    game.update(
        &mut peer,
        r#""cmd":"buyItem","ItemID":12,"CharItemID":712,"bitSuccess":1,"iQty":1"#,
    )
    .await;
    game.update(&mut peer, r#""cmd":"buyItem","bitSuccess":0"#)
        .await;
    game.update(
        &mut peer,
        r#""cmd":"buyItem","ItemID":13,"CharItemID":713,"bitSuccess":1,"iQty":1"#,
    )
    .await;
    h.with_world(|w| {
        assert!(w.inventory.item(ItemId(12)).is_none());
        assert_eq!(w.inventory.item(ItemId(13)).unwrap().qty, 1);
        assert_eq!(w.gold, 493);
    });
    game.until(|e| matches!(e, SessionEvent::World(WorldEvent::Purchased(ItemId(13)))))
        .await;
}

#[tokio::test]
async fn bank_failures_are_redacted_and_allow_retry() {
    let (mut game, mut peer) = Game::ready("[]").await;
    let h = game.handle.clone();
    assert_eq!(h.load_bank().await, Err(ActionError::NotReady));
    game.update(&mut peer, CHARACTER).await;
    for status in [503, 200] {
        let (result, ()) = tokio::join!(
            h.load_bank(),
            game.http
                .reply(BANK, status, r#"{"private":"ticket-secret"}"#)
        );
        let error = result.unwrap_err();
        assert!(matches!(error, ActionError::BankLoad(_)));
        let text = format!("{error:?} {error}");
        assert!(!text.contains("ticket-secret") && !text.contains("private"));
        h.with_world(|w| assert!(!w.inventory.bank_loaded));
    }
    let (result, ()) = tokio::join!(h.load_bank(), async {
        let mut socket = game.http.request(BANK).await;
        socket
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 8388609\r\n\r\n")
            .await
            .unwrap();
    });
    assert!(matches!(result, Err(ActionError::BankLoad(_))));
    let body = format!(r#"[{{"ItemID":1,"sDesc":"{}"}}]"#, "x".repeat(1024 * 1024));
    let (result, ()) = tokio::join!(h.load_bank(), game.http.reply(BANK, 200, body));
    result.unwrap();
    h.with_world(|w| assert_eq!(w.inventory.bank[0].id, ItemId(1)));
}

#[tokio::test]
async fn closing_or_losing_the_socket_cancels_the_bank_request() {
    for shutdown in [true, false] {
        let (mut game, mut peer) = Game::ready("[]").await;
        game.update(&mut peer, CHARACTER).await;
        let h = &game.handle;
        let (result, ()) = bounded(async {
            tokio::join!(h.load_bank(), async {
                let mut download = game.http.request(BANK).await;
                if shutdown {
                    h.close();
                    peer.expect("%xt%zm%cmd%1%logout%").await;
                }
                drop(peer);
                assert_eq!(download.read(&mut [0]).await.unwrap(), 0);
            })
        })
        .await;
        assert_eq!(result, Err(ActionError::Closed));
        h.with_world(|w| assert!(!w.inventory.bank_loaded));
    }
}

#[tokio::test]
async fn bank_actions_validate_at_send_and_reject_stale_loads() {
    let (mut game, mut peer) = Game::ready(
        r#"[{"ItemID":1,"CharItemID":11},{"ItemID":2,"CharItemID":22},
        {"ItemID":3,"CharItemID":33,"bEquip":true},{"ItemID":4,"CharItemID":44,"sType":"Class"}]"#,
    )
    .await;
    let h = game.handle.clone();
    for id in [3, 4] {
        assert_eq!(
            h.bank_from_inv(ItemId(id)).await,
            Err(ActionError::Encode(EncodeError::NotBankable))
        );
    }
    game.update(&mut peer, CHARACTER).await;
    let (result, ()) = bounded(async {
        tokio::join!(h.load_bank(), async {
            let download = game.http.request(BANK).await;
            assert_eq!(h.load_bank().await, Err(ActionError::Pending));
            h.bank_from_inv(ItemId(1)).await.unwrap();
            peer.expect("%xt%zm%bankFromInv%42%1%11%").await;
            game.update(
                &mut peer,
                r#""cmd":"bankFromInv","bSuccess":true,"ItemID":1"#,
            )
            .await;
            respond(download, 200, b"[]").await;
        })
    })
    .await;
    assert_eq!(result, Err(ActionError::Superseded));
    h.with_world(|w| {
        assert!(!w.inventory.bank_loaded);
        assert_eq!(w.inventory.bank[0].id, ItemId(1));
    });
    assert_eq!(
        h.bank_from_inv(ItemId(2)).await,
        Err(ActionError::Encode(EncodeError::BankFull))
    );
    let items = r#"[{"ItemID":1,"CharItemID":11},{"ItemID":"bad"},{"ItemID":6,"sType":"Class"},{"ItemID":5,"CharItemID":0}]"#;
    let (result, ()) = tokio::join!(h.load_bank(), game.http.reply(BANK, 200, items));
    result.unwrap();
    game.until(|e| matches!(e, SessionEvent::World(WorldEvent::Malformed("ItemID"))))
        .await;
    h.with_world(|w| assert_eq!(w.inventory.bank.len(), 2));
    assert_eq!(
        h.bank_swap_inv(ItemId(2), ItemId(5)).await,
        Err(ActionError::Encode(EncodeError::MissingCharItem))
    );
    h.bank_swap_inv(ItemId(2), ItemId(1)).await.unwrap();
    peer.expect("%xt%zm%bankSwapInv%42%2%22%1%11%").await;
    game.update(
        &mut peer,
        r#""cmd":"bankSwapInv","invItemID":2,"bankItemID":1"#,
    )
    .await;
    h.bank_to_inv(ItemId(2)).await.unwrap();
    peer.expect("%xt%zm%bankToInv%42%2%22%").await;
    game.update(&mut peer, r#""cmd":"bankToInv","ItemID":"2""#)
        .await;
    h.with_world(|w| {
        assert!(w.inventory.bank_loaded);
        assert_eq!(w.inventory.bank_count, 0);
        assert!(w.inventory.item(ItemId(1)).is_some());
        assert!(w.inventory.item(ItemId(2)).is_some());
    });
}

#[tokio::test]
async fn quests_drops_and_local_injection_share_the_reducer_without_echoing() {
    let (mut game, mut peer) = Game::ready("[]").await;
    let h = game.handle.clone();
    let quest = QuestId(7);
    h.load_quests(&[quest, QuestId(11)]).await.unwrap();
    peer.expect("%xt%zm%getQuests%42%7%11%").await;
    h.accept_quest(quest).await.unwrap();
    peer.expect("%xt%zm%acceptQuest%42%7%").await;
    game.update(&mut peer, r#""cmd":"acceptQuest","bSuccess":1,"QuestID":7"#)
        .await;
    h.with_world(|w| assert!(w.accepted_quests.contains(&quest)));
    let local = object(r#""cmd":"updateQuest","iIndex":106,"iValue":17"#);
    h.inject_client_packet(&local).await.unwrap();
    game.until(|e| matches!(e,SessionEvent::Injected(text) if text == &local))
        .await;
    h.with_world(|w| assert_eq!(w.progress.value(106), Some(17)));
    assert!(matches!(
        h.inject_client_packet("bad").await,
        Err(ActionError::Decode(_))
    ));
    h.complete_quest(quest, None, false, 1).await.unwrap();
    peer.expect("%xt%zm%tryQuestComplete%42%7%-1%false%1%wvz%")
        .await;
    game.update(&mut peer, r#""cmd":"ccqr","bSuccess":1,"QuestID":7"#)
        .await;
    game.update(
        &mut peer,
        r#""cmd":"dropItem","items":{"9":{"sName":"Rune"}} "#,
    )
    .await;
    h.get_drop(ItemId(9)).await.unwrap();
    peer.expect("%xt%zm%getDrop%42%9%").await;
    game.update(
        &mut peer,
        r#""cmd":"getDrop","bSuccess":1,"ItemID":9,"iQty":1,"CharItemID":91"#,
    )
    .await;
    h.with_world(|w| {
        assert!(!w.accepted_quests.contains(&quest));
        assert_eq!(w.inventory.item(ItemId(9)).unwrap().name, "Rune");
    });
    h.use_item(ItemId(9), Some(AreaId(-1))).await.unwrap();
    peer.expect("%xt%zm%serverUseItem%-1%+%9%").await;
    game.until(
        |e| matches!(e,SessionEvent::Outbound(text) if text=="%xt%zm%serverUseItem%-1%+%9%"),
    )
    .await;
}

#[tokio::test]
async fn slow_down_spaces_writes_and_prioritizes_items_and_the_latest_walk() {
    let (mut game, mut peer) = Game::ready("[]").await;
    let h = game.handle.clone();
    game.update(
        &mut peer,
        r#""cmd":"sAct","actions":{"active":[{"ref":"i1","cd":1000}]}"#,
    )
    .await;
    game.receive(&mut peer, "%xt%warning%-1%Please slow down!%")
        .await;
    tokio::time::pause();
    let start = tokio::time::Instant::now();
    let (normal, old, latest, item, aggro) = tokio::join!(
        biased;
        h.send_raw("%xt%zm%afk%1%false%"),
        h.walk(10,11,8),
        h.walk(20,21,8),
        h.cast_skill(Action::Item(ItemId(9)), &[Target::Player(EntityId(101))]),
        h.aggro(&[MonMapId(4),MonMapId(4)]),
    );
    assert!(start.elapsed() >= Duration::from_millis(1050));
    assert_eq!(old, Err(ActionError::Superseded));
    for sent in [normal, latest, item, aggro] {
        sent.unwrap();
    }
    assert_eq!(h.aggro(&[MonMapId(4)]).await, Err(ActionError::Superseded));
    tokio::time::advance(Duration::from_secs(31)).await;
    let resumed = tokio::time::Instant::now();
    h.aggro(&[MonMapId(4)]).await.unwrap();
    h.rest().await.unwrap();
    assert!(resumed.elapsed() < Duration::from_millis(100));
    tokio::time::resume();
    peer.expect("%xt%zm%gar%1%0%i1>p:101%9%wvz%").await;
    peer.expect("%xt%zm%mv%42%20%21%8%").await;
    peer.expect("%xt%zm%afk%1%false%").await;
    peer.expect("%xt%zm%aggroMon%42%4%").await;
    peer.expect("%xt%zm%aggroMon%42%4%").await;
    peer.expect("%xt%zm%restRequest%1%%").await;
    peer.expect("%xt%zm%emotea%1%rest%").await;
    h.with_world(|w| {
        let me = w.me().unwrap();
        assert_eq!((me.x, me.y), (20, 21));
    });
}

#[tokio::test]
async fn closing_during_backoff_cancels_queued_work_and_bypasses_pacing() {
    let (mut game, mut peer) = Game::ready("[]").await;
    game.receive(&mut peer, "%xt%server%-1%That was too soon.%")
        .await;
    let h = &game.handle;
    tokio::time::pause();
    let start = tokio::time::Instant::now();
    let (walk, reason) = tokio::join!(
        biased;
        h.walk(33, 44, 8),
        async {
            h.inject_client_packet(&object(r#""cmd":"updateQuest","iIndex":4,"iValue":1"#)).await.unwrap();
            h.close();
            h.closed().await
        }
    );
    assert_eq!(reason, DisconnectReason::LoggedOut);
    assert_eq!(walk, Err(ActionError::Closed));
    assert!(start.elapsed() < Duration::from_millis(100));
    tokio::time::resume();
    peer.expect("%xt%zm%cmd%1%logout%").await;
    peer.eof().await;
    h.with_world(|w| assert_eq!(w.me().unwrap().x, 0));
}
