#[cfg(feature = "testing")]
use mira_protocol::testing;
#[cfg(not(feature = "testing"))]
#[path = "../src/testing.rs"]
mod testing;

use std::sync::Arc;
use std::time::Duration;

use mira_protocol::auth::{self, AuthError, VersionCache};
use mira_protocol::encode::{Action, Boost, EncodeError, Target};
use mira_protocol::map_cache::MapCache;
use mira_protocol::session::{
    ActionError, DisconnectReason, Phase, SessionEvent, SessionEvents, SessionHandle,
};
use mira_protocol::{
    AreaId, EntityId, ItemId, ManualClock, MapItemId, MonMapId, QuestId, ShopId, ShopItemId,
    WorldEvent,
};
use testing::*;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const CHARACTER: &str =
    r#""cmd":"initUserData","uid":101,"data":{"strUsername":"Aster","CharID":"201"}"#;

fn maps(http: &Http) -> MapCache {
    MapCache::new(http.client.clone(), http.base.clone())
}

#[tokio::test]
async fn login_classifies_rejections_and_temporary_errors() {
    let http = Http::new().await;
    for (status, body, rejected) in [
        (401, "", true),
        (
            200,
            r#"{"login":{"bSuccess":0,"sMsg":"denied","sToken":"unused"}}"#,
            true,
        ),
        (200, r#"{"login":{"bSuccess":false}}"#, true),
        (200, r#"{"login":null,"bSuccess":0,"sMsg":"denied"}"#, true),
        (
            200,
            r#"{"bSuccess":0,"sMsg":"The username and password did not match"}"#,
            true,
        ),
        (403, "", false),
        (503, "", false),
        (200, r#"{"login":{"bSuccess":"1","sToken":""}}"#, false),
        (200, r#"{"login":{"bSuccess":true}}"#, false),
        (200, r#"{"login":{"sToken":"unused"}}"#, false),
        (
            200,
            r#"{"login":{"bSuccess":"bad","sToken":"unused"}}"#,
            false,
        ),
        (200, "invalid JSON", false),
    ] {
        let (result, ()) = tokio::join!(
            auth::login(&http.client, &http.base, "Aster", "a+b &c"),
            http.reply(LOGIN, status, body)
        );
        let err = result.unwrap_err();
        assert_eq!(err.retryable(), !rejected, "{status} {body}");
        match err {
            AuthError::Rejected(_) => assert!(rejected),
            AuthError::HttpStatus(code) => assert_eq!(code, status),
            AuthError::Invalid(_) => assert_eq!(status, 200),
            _ => panic!("unexpected login error: {err}"),
        }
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
    let body = r#"{"login":{"bSuccess":1,"sToken":"token","iUpgDays":-1,
        "iAge":"12","bCCOnly":1,"iEmailStatus":"0"},"servers":[
        {"sName":"Offline","sIP":"127.0.0.1","iPort":1,"bOnline":0,"iChat":"2","iLevel":10},
        {"sName":"Full","sIP":"127.0.0.1","iPort":1,"bOnline":1,"iMax":2,"iCount":2},
        {"sName":"Members","sIP":"127.0.0.1","iPort":1,"bOnline":1,"bUpg":1}]}"#;
    let (result, ()) = tokio::join!(
        auth::login(&http.client, &http.base, "Aster", "a+b &c"),
        http.reply(LOGIN, 200, body)
    );
    let ticket = result.unwrap();
    assert_eq!(ticket.servers.len(), 3);
    assert_eq!((ticket.age, ticket.email_status), (Some(12), Some(0)));
    assert!(ticket.canned_chat_only);
    assert_eq!((ticket.servers[0].chat, ticket.servers[0].level), (2, 10));
    for (server, retryable) in ticket.servers.iter().zip([true, true, false]) {
        let (session, _) = SessionHandle::connect(
            &ticket,
            server,
            "5.4".into(),
            maps(&http),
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
    let cache = maps(&http);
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
    server: Server,
    maps: MapCache,
    handle: SessionHandle,
    events: SessionEvents,
    clock: Arc<ManualClock>,
}

impl Game {
    async fn connect() -> Self {
        let server = Server::new().await;
        let http = &server.http;
        let (result, ()) = tokio::join!(
            auth::login(&http.client, &http.base, "Aster", "a+b &c"),
            server.login()
        );
        let ticket = result.unwrap();
        assert!(!format!("{ticket:?}").contains("ticket-secret"));
        let cache = VersionCache::default();
        let (version, ()) = tokio::join!(
            auth::fetch_game_version(&http.client, &http.base, &cache),
            server.version()
        );
        let clock = Arc::new(ManualClock::new(10_000));
        let maps = maps(http);
        let (handle, events) = SessionHandle::connect(
            &ticket,
            &ticket.servers[0],
            version.unwrap(),
            maps.clone(),
            clock.clone(),
        );
        Self {
            server,
            maps,
            handle,
            events,
            clock,
        }
    }

    async fn phase(&mut self, expected: Phase) {
        loop {
            let event = bounded(self.events.recv()).await.unwrap();
            match &event {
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
        let peer = self.server.accept().await;
        self.phase(Phase::Handshaking).await;
        peer
    }

    async fn handshake(&mut self, version: &str) -> Peer {
        let mut peer = self.version_check().await;
        peer.login(version).await;
        self.phase(Phase::LoggingIn).await;
        peer
    }

    async fn enter(&mut self, peer: &mut Peer, map: &str, items: &str) {
        let area = format!(r#""cmd":"moveToArea","areaId":42,"strMapFileName":"{map}""#);
        self.enter_area(peer, &area, items).await;
    }

    async fn enter_area(&mut self, peer: &mut Peer, area: &str, items: &str) {
        peer.enter_area(area, items).await;
        self.phase(Phase::Loading).await;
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
        self.until(|e| matches!(e, SessionEvent::Inbound(packet, _) if packet.text == frame))
            .await;
    }

    async fn update(&mut self, peer: &mut Peer, fields: &str) {
        self.receive(peer, &object(fields)).await;
    }
}

#[tokio::test]
async fn unread_events_survive_a_burst_without_blocking_the_driver() {
    let (mut game, mut peer) = Game::ready("[]").await;
    for i in 0..1024 {
        peer.send(&format!("%xt%server%-1%{i}%")).await;
    }
    drop(peer);
    bounded(game.handle.closed()).await;
    let mut received = 0;
    while let Some(event) = bounded(game.events.recv()).await {
        if let SessionEvent::Inbound(packet, _) = event
            && packet.text.starts_with("%xt%server%")
        {
            assert_eq!(packet.text, format!("%xt%server%-1%{received}%"));
            received += 1;
        }
    }
    assert_eq!(received, 1024);
}

#[tokio::test]
async fn overflowing_the_event_queue_disconnects_a_stalled_session() {
    let (mut game, mut peer) = Game::ready("[]").await;
    peer.send(&"%xt%server%-1%burst%\0".repeat(game.events.max_capacity()))
        .await;
    let reason = DisconnectReason::ConnectionLost("event queue overflow".into());
    assert_eq!(bounded(game.handle.closed()).await, reason);
    game.phase(Phase::Closed(reason)).await;
}

#[tokio::test]
async fn rejecting_a_drop_and_jumping_locally_leave_the_wire_idle() {
    let (mut game, mut peer) = Game::ready("[]").await;
    game.update(
        &mut peer,
        r#""cmd":"dropItem","items":{"12":{"sName":"Leaf"},"14":{"sName":"Twig"}}"#,
    )
    .await;
    let h = &game.handle;
    h.jump_local("Hall", "Left").unwrap();
    h.reject_drop(ItemId(12)).unwrap();
    assert_eq!(h.reject_drop(ItemId(12)), Err(ActionError::MissingItem));
    h.with_world(|w| {
        let me = w.me().unwrap();
        assert_eq!((&*me.cell, &*me.pad), ("Hall", "Left"));
        assert_eq!(w.inventory.drops.len(), 1);
        assert_eq!(w.inventory.drops[0].id, ItemId(14));
    });
    h.get_monster_drops(MonMapId(9)).await.unwrap();
    peer.expect("%xt%zm%getMonsterDrops%42%9%").await;
    h.get_map_item(MapItemId(21)).await.unwrap();
    peer.expect("%xt%zm%getMapItem%42%21%").await;
}

#[tokio::test]
async fn character_actions_use_their_expected_rooms_and_arguments() {
    let (game, mut peer) = Game::ready("[]").await;
    let h = &game.handle;
    h.house("Oak").await.unwrap();
    peer.expect("%xt%zm%house%1%Oak%").await;
    h.afk(true).await.unwrap();
    peer.expect("%xt%zm%afk%1%true%").await;
    h.res_player_timed(EntityId(101)).await.unwrap();
    peer.expect("%xt%zm%resPlayerTimed%42%101%").await;
    h.end_boost(Boost::Gold).await.unwrap();
    peer.expect("%xt%zm%serverUseItem%-1%-%gboost%").await;
    h.geia("potion", None, ItemId(12)).await.unwrap();
    peer.expect("%xt%zm%geia%42%potion%%12%").await;
    for name in ["", "A%B", "A\0B"] {
        assert_eq!(
            h.equip_loadout(name, false).await,
            Err(ActionError::Encode(EncodeError::Argument))
        );
    }
    h.equip_loadout("Boss Set", true).await.unwrap();
    peer.expect("%xt%zm%equipLoadout%42%cmd%Boss Set%1%").await;
    h.wear_loadout("Casual", false).await.unwrap();
    peer.expect("%xt%zm%wearLoadout%42%cmd%Casual%0%").await;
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
    game.enter(&mut peer, "/Town/Hall.swf", "[]").await;
    let download = game.server.http.request(MAP).await;
    let h = game.handle.clone();
    h.with_world(|w| {
        assert!(w.inventory.loaded);
        assert!(w.room.map.is_none());
        assert_eq!(w.room.id, Some(AreaId(42)));
        assert_eq!(w.room.filename, "/Town/Hall.swf");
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
    game.server.http.no_more_requests();
}

#[tokio::test]
async fn injected_area_change_discards_stale_map_results() {
    for (status, room) in [(200, 73), (503, 42)] {
        let mut game = Game::connect().await;
        let mut peer = game.handshake("5.4").await;
        game.enter(&mut peer, "Town/Hall.swf", "[]").await;
        let download = game.server.http.request(MAP).await;
        let maps = game.maps.clone();
        let handle = game.handle.clone();
        let change = tokio::spawn(async move {
            let result = maps.get("Town/Hall.swf").await;
            assert_eq!(result.is_ok(), status == 200);
            let area = object(&format!(r#""cmd":"moveToArea","areaId":{room}"#));
            handle.inject_client_packet(&area).unwrap();
        });
        respond(download, status, &map_swf()).await;
        bounded(change).await.unwrap();
        game.until(|event| match event {
            SessionEvent::MapLoaded | SessionEvent::MapFailed => panic!("stale map event"),
            SessionEvent::World(WorldEvent::AreaChanged) => true,
            _ => false,
        })
        .await;
        game.handle.with_world(|w| {
            assert_eq!(w.room.id, Some(AreaId(room)));
            assert!(w.room.filename.is_empty());
            assert!(w.room.map.is_none());
        });
    }
}

#[tokio::test]
async fn failed_map_download_reports_queued_and_subsequent_doors() {
    let mut game = Game::connect().await;
    let mut peer = game.handshake("5.4").await;
    game.enter(&mut peer, "Town/Hall.swf", "[]").await;
    game.receive(&mut peer, "%xt%mtcid%42%8%").await;
    game.server.http.reply(MAP, 503, "").await;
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
    game.server.http.no_more_requests();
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
    game.server.http.no_more_requests();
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
    let old = game.server.http.request(MAP).await;
    game.handle.join_map("forest-7").await.unwrap();
    peer.expect("%xt%zm%cmd%1%tfer%aster%forest-7%").await;
    game.update(
        &mut peer,
        r#""cmd":"moveToArea","areaId":73,"strMapFileName":"Forest.swf""#,
    )
    .await;
    peer.expect("%xt%zm%moveToCell%73%Enter%Spawn%").await;
    game.server
        .http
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
    game.receive(
        &mut peer,
        "%xt%warning%-1%You cannot do that too soon after combat.%",
    )
    .await;
    assert_eq!(buy().await, Err(ActionError::Pending));
    tokio::time::pause();
    let start = tokio::time::Instant::now();
    h.afk(true).await.unwrap();
    h.afk(false).await.unwrap();
    assert!(start.elapsed() < Duration::from_millis(100));
    tokio::time::resume();
    peer.expect("%xt%zm%afk%1%true%").await;
    peer.expect("%xt%zm%afk%1%false%").await;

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
            game.server
                .http
                .reply(BANK, status, r#"{"private":"ticket-secret"}"#)
        );
        let error = result.unwrap_err();
        assert!(matches!(error, ActionError::BankLoad(_)));
        let text = format!("{error:?} {error}");
        assert!(!text.contains("ticket-secret") && !text.contains("private"));
        h.with_world(|w| assert!(!w.inventory.bank_loaded));
    }
    let (result, ()) = tokio::join!(h.load_bank(), async {
        let mut socket = game.server.http.request(BANK).await;
        socket
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 8388609\r\n\r\n")
            .await
            .unwrap();
    });
    assert!(matches!(result, Err(ActionError::BankLoad(_))));
    let body = format!(r#"[{{"ItemID":1,"sDesc":"{}"}}]"#, "x".repeat(1024 * 1024));
    let (result, ()) = tokio::join!(h.load_bank(), game.server.http.reply(BANK, 200, body));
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
                let mut download = game.server.http.request(BANK).await;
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
            let download = game.server.http.request(BANK).await;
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
    let (result, ()) = tokio::join!(h.load_bank(), game.server.http.reply(BANK, 200, items));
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
async fn injection_applies_once_before_returning_and_publishes_in_order() {
    let (mut game, _peer) = Game::ready("[]").await;
    let grant = object(r#""cmd":"addItems","items":[{"ItemID":9,"bTemp":0,"iQty":3}]"#);
    let accept = object(r#""cmd":"acceptQuest","QuestID":7,"bSuccess":1"#);
    let quantity = || {
        game.handle
            .with_world(|w| w.inventory.item(ItemId(9)).unwrap().qty)
    };
    game.handle
        .inject_client_packet(&format!("{grant}\0"))
        .unwrap();
    assert_eq!(quantity(), 3);
    game.handle.inject_client_packet(&accept).unwrap();
    let mut injected = Vec::new();
    loop {
        match bounded(game.events.recv()).await.unwrap() {
            SessionEvent::Injected(packet, _) => injected.push(packet.text),
            SessionEvent::World(WorldEvent::QuestAccepted(QuestId(7))) => break,
            _ => {}
        }
    }
    assert_eq!(injected, [grant, accept]);
    assert_eq!(quantity(), 3);
}

#[tokio::test]
async fn a_full_command_queue_rejects_injection_without_mutating_the_world() {
    let (game, _peer) = Game::ready("[]").await;
    let grant = object(r#""cmd":"addItems","items":[{"ItemID":9,"bTemp":0,"iQty":1}]"#);
    let mut count = 0;
    loop {
        match game.handle.inject_client_packet(&grant) {
            Ok(()) => count += 1,
            Err(ActionError::QueueFull) => break,
            Err(e) => panic!("{e}"),
        }
    }
    game.handle
        .with_world(|w| assert_eq!(w.inventory.item(ItemId(9)).unwrap().qty, count));
}

#[tokio::test]
async fn forgetting_quests_clears_acceptance_and_allows_reloading() {
    let mut game = Game::connect().await;
    let h = game.handle.clone();
    assert_eq!(h.forget_quests(), Err(ActionError::NotReady));
    let mut peer = game.handshake("5.4").await;
    game.enter(&mut peer, "", "[]").await;
    let quests = r#""cmd":"getQuests","quests":[{"QuestID":7}]"#;
    game.update(&mut peer, quests).await;
    game.update(&mut peer, r#""cmd":"acceptQuest","bSuccess":1,"QuestID":7"#)
        .await;
    h.with_world(|w| {
        assert!(w.quests.contains_key(&QuestId(7)));
        assert!(w.accepted_quests.contains(&QuestId(7)));
    });
    h.forget_quests().unwrap();
    h.with_world(|w| assert!(w.quests.is_empty() && w.accepted_quests.is_empty()));
    h.load_quests(&[QuestId(7)]).await.unwrap();
    peer.expect("%xt%zm%getQuests%42%7%").await;
    game.update(&mut peer, quests).await;
    h.with_world(|w| assert!(w.quests.contains_key(&QuestId(7)) && w.accepted_quests.is_empty()));
    h.close();
    bounded(h.closed()).await;
    assert_eq!(h.forget_quests(), Err(ActionError::Closed));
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
    h.inject_client_packet(&local).unwrap();
    h.with_world(|w| assert_eq!(w.progress.value(106), Some(17)));
    game.until(|e| matches!(e, SessionEvent::Injected(packet, _) if packet.text == local))
        .await;
    h.with_world(|w| assert_eq!(w.progress.value(106), Some(17)));
    assert!(matches!(
        h.inject_client_packet("bad"),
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
async fn raw_xt_prioritizes_only_long_packets_but_counts_both_forms_of_gar() {
    let (mut game, mut peer) = Game::ready("[]").await;
    game.update(
        &mut peer,
        r#""cmd":"sAct","actions":{"active":[{"ref":"aa","cd":0}]}"#,
    )
    .await;
    let h = &game.handle;
    let aggro = "%xt%zm%aggroMon%42%4%";
    let short_aggro = "%xt%aggroMon%42%4%";
    let short_item = "%xt%gar%1%0%i1>p:101%9%wvz%";
    let item = "%xt%zm%gar%1%1%i1>p:101%9%wvz%";
    tokio::try_join!(
        biased;
        h.send_raw(aggro),
        h.send_raw(short_aggro),
        h.send_raw(short_item),
        h.send_raw(item),
    )
    .unwrap();
    h.send_raw(short_aggro).await.unwrap();
    assert_eq!(h.send_raw(aggro).await, Err(ActionError::Superseded));
    h.cast_skill(Action::Skill("aa"), &[]).await.unwrap();
    for packet in [
        item,
        short_aggro,
        short_item,
        aggro,
        short_aggro,
        "%xt%zm%gar%1%2%aa>%wvz%",
    ] {
        peer.expect(packet).await;
    }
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
            h.inject_client_packet(&object(r#""cmd":"updateQuest","iIndex":4,"iValue":1"#)).unwrap();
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
