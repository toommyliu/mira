use std::sync::mpsc;

use mira_protocol::{
    ManualClock,
    testing::{LOGIN, Peer, Server, VERSION, bounded},
};
use tokio::sync::Notify;

use super::*;
use crate::{
    bridge::{AuthBackend, Bridge, PacketsBackend, to_json},
    domain::Readiness,
};

struct Game {
    session: Rc<Session>,
    bridge: Bridge,
    server: Server,
    clock: Arc<ManualClock>,
    tasks: mpsc::Receiver<async_task::Runnable>,
    wake: Arc<Notify>,
}

impl Game {
    async fn new() -> Self {
        let server = Server::new().await;
        let clock = Arc::new(ManualClock::new(100_000));
        let bridge = Bridge::default();
        let (tx, tasks) = mpsc::channel();
        let wake = Arc::new(Notify::new());
        let notify = wake.clone();
        let executor = Executor::new(move |task| {
            tx.send(task).unwrap();
            notify.notify_one();
        });
        let session = Session::new(
            Config {
                base_url: server.http.base.clone(),
                http: server.http.client.clone(),
                clock: clock.clone(),
            },
            executor,
            bridge.downgrade(),
            || {},
        );
        Self {
            session,
            bridge,
            server,
            clock,
            tasks,
            wake,
        }
    }

    fn backend(&self) -> ProtocolBackend<'_> {
        ProtocolBackend {
            session: &self.session,
            callback: "test",
        }
    }

    async fn until(&self, done: impl Fn() -> bool) {
        bounded(async {
            while !done() {
                if let Ok(task) = self.tasks.try_recv() {
                    task.run();
                } else {
                    self.wake.notified().await;
                }
            }
        })
        .await;
    }

    async fn serve<T>(&self, work: impl Future<Output = T>) -> T {
        tokio::select! {
            result = work => result,
            () = self.until(||false) => unreachable!(),
        }
    }

    fn login(&self) {
        self.backend()
            .login("Aster".into(), "a+b &c".into())
            .unwrap();
    }

    async fn select(&self) {
        self.login();
        self.serve(self.server.login()).await;
        self.until(|| self.backend().is_server_selection_shown().unwrap())
            .await;
        assert_eq!(
            to_json(self.backend().connect_to("alpha".into()).unwrap())["status"],
            "selected"
        );
    }

    async fn connect(&self) -> Peer {
        self.select().await;
        self.serve(self.server.version()).await;
        self.until(|| self.session.connection.borrow().is_some())
            .await;
        let mut peer = self.server.accept().await;
        peer.login("5.4").await;
        assert!(!self.backend().is_logged_in().unwrap());
        self.until(|| self.backend().is_logged_in().unwrap()).await;
        peer
    }

    async fn ready(&self, items: &str) -> Peer {
        let mut peer = self.connect().await;
        peer.enter_area(
            r#""cmd":"moveToArea","areaId":42,"areaName":"town-9","strMapName":"town""#,
            items,
        )
        .await;
        self.until(|| self.session.readiness() == Readiness::Ready)
            .await;
        peer
    }
}

impl Drop for Game {
    fn drop(&mut self) {
        self.session.executor.cancel(&self.tasks);
    }
}

#[tokio::test]
async fn selection_reports_rejection_and_distinguishes_full_from_missing() {
    let game = Game::new().await;
    let backend = game.backend();
    game.login();
    game.serve(game.server.http.reply(
        LOGIN,
        200,
        r#"{"login":{"bSuccess":0,"sMsg":"wrong password"}}"#,
    ))
    .await;
    game.until(|| backend.is_server_selection_shown().is_err())
        .await;
    assert!(
        matches!(backend.is_server_selection_shown(),Err(BridgeError::Threw { message,.. }) if message=="wrong password")
    );
    game.login();
    game.serve(game.server.http.reply(LOGIN,200,r#"{"login":{"bSuccess":1,"sToken":"secret"},"servers":[{"sName":"Full","sIP":"127.0.0.1","iPort":5588,"bOnline":1,"iCount":10,"iMax":10}]}"#)).await;
    game.until(|| backend.is_server_selection_shown().unwrap())
        .await;
    assert_eq!(
        to_json(backend.connect_to("full".into()).unwrap())["reason"],
        "full"
    );
    assert_eq!(
        to_json(backend.connect_to("missing".into()).unwrap())["status"],
        "not-found"
    );
}

#[tokio::test]
async fn version_retry_keeps_one_connection_and_kick_expires() {
    let game = Game::new().await;
    let changes = game
        .bridge
        .subscribe(|e| matches!(e, Event::Connection { .. }));
    let mut peer = game.connect().await;
    peer.send("%xt%loginResponse%-1%false%0%%This server requires AQW game version 5.60.%")
        .await;
    peer.eof().await;
    let mut next = game.serve(game.server.accept()).await;
    next.login("5.6").await;
    next.enter_area(
        r#""cmd":"moveToArea","areaId":42,"strMapFileName":"Town/Hall.swf""#,
        "[]",
    )
    .await;
    game.until(|| game.session.readiness() == Readiness::InWorld)
        .await;
    game.server
        .http
        .reply(mira_protocol::testing::MAP, 503, "")
        .await;
    game.until(|| game.session.readiness() == Readiness::Ready)
        .await;
    next.send("%xt%logoutWarning%-1%wait%45%").await;
    game.until(|| !game.backend().is_logged_in().unwrap()).await;
    for status in ["OnConnection", "OnConnectionLost"] {
        assert_eq!(
            bounded(changes.next()).await.unwrap(),
            Event::Connection {
                status: status.into()
            }
        );
    }
    assert!(changes.try_drain().is_none());
    assert_eq!(game.backend().get_kick_seconds(), Ok(45.));
    game.clock.advance(45000);
    assert!(!game.backend().is_temporarily_kicked().unwrap());
}

#[tokio::test]
async fn logout_releases_the_old_socket_and_reconnects() {
    let game = Game::new().await;
    let mut peer = game.ready("[]").await;
    let changes = game
        .bridge
        .subscribe(|e| matches!(e, Event::Connection { .. }));
    game.backend().logout().unwrap();
    assert!(!game.backend().is_logged_in().unwrap());
    game.select().await;
    game.serve(
        game.server
            .http
            .reply(VERSION, 200, r#"{"sFile":"Game.swf"}"#),
    )
    .await;
    peer.expect("%xt%zm%cmd%1%logout%").await;
    peer.eof().await;
    let mut next = game.serve(game.server.accept()).await;
    next.login("5.4").await;
    game.until(|| game.backend().is_logged_in().unwrap()).await;
    for status in ["OnConnectionLost", "OnConnection"] {
        assert_eq!(
            bounded(changes.next()).await.unwrap(),
            Event::Connection {
                status: status.into()
            }
        );
    }
}

#[tokio::test]
async fn wire_capture_is_separate_from_injected_extensions() {
    let game = Game::new().await;
    let mut peer = game.ready("[]").await;
    let events = game.bridge.subscribe_unbounded(|_| true);
    game.backend().set_server_lines(true).unwrap();
    let xml = "<msg t='sys'><body action='joinOK' r='3'/></msg>";
    peer.send(xml).await;
    peer.send("%xt%server%-1%hello%").await;
    let json = mira_protocol::testing::object(r#""cmd":"levelUp","intLevel":31"#);
    peer.send(&json).await;
    for raw in [xml, "%xt%server%-1%hello%", &json] {
        assert_eq!(
            game.serve(events.next()).await,
            Event::SmartFoxDebug {
                line: format!("[ RECEIVED ]: {raw}")
            }
        );
        if raw == xml {
            continue;
        }
        let Event::ExtensionResponse { packet } = game.serve(events.next()).await else {
            panic!()
        };
        let envelope: serde_json::Value = serde_json::from_str(packet.text()).unwrap();
        assert_eq!(
            envelope,
            if raw == json {
                serde_json::json!({"type":"json","dataObj":{"cmd":"levelUp","intLevel":31}})
            } else {
                serde_json::json!({"type":"str","dataObj":["server","-1","hello"]})
            }
        );
    }
    game.backend()
        .send_to_client("%xt%server%-1%injected%".into(), "str".into())
        .unwrap();
    game.backend()
        .send_to_server("%xt%zm%afk%1%false%".into())
        .unwrap();
    peer.expect("%xt%zm%afk%1%false%").await;
    assert!(
        matches!(game.serve(events.next()).await,Event::ExtensionResponse{packet} if packet.text().contains("injected"))
    );
    assert_eq!(
        game.serve(events.next()).await,
        Event::SmartFoxDebug {
            line: "[Sending - STR]: %xt%zm%afk%1%false%".into()
        }
    );
}

impl Game {
    async fn inject(&self, fields: &str) {
        let packet = mira_protocol::testing::object(fields);
        let events = self
            .bridge
            .subscribe(|e| matches!(e, Event::ExtensionResponse { .. }));
        self.backend()
            .send_to_client(packet, "json".into())
            .unwrap();
        self.serve(events.next()).await.unwrap();
    }
}

#[tokio::test]
async fn departure_is_synchronous_and_each_move_is_published_once() {
    use crate::{
        bridge::{Loader, PlayerBackend},
        domain::player,
    };
    let game = Game::new().await;
    let mut peer = game.ready("[]").await;
    let bridge = game.bridge.clone();
    game.session
        .executor
        .spawn_local(player::land_moves(bridge.clone(), move |wants| {
            bridge.subscribe(wants)
        }));
    let report = Rc::new(Cell::new(false));
    let polled = report.clone();
    game.session
        .executor
        .spawn_local(async move { polled.set(true) });
    game.until(|| report.get()).await;
    let moves = game.bridge.moves();
    let before = moves.departed();
    let backend = game.backend();
    backend.jump("Hall".into(), "Left".into()).unwrap();
    assert_eq!(moves.departed_since(before), Some(before + 1));
    backend
        .join_map("yulgar".into(), "Enter".into(), "Spawn".into())
        .unwrap();
    backend.go_to_player("Hero".into()).unwrap();
    backend
        .send_to_server("%xt%zm%house%1%Hero%".into())
        .unwrap();
    assert_eq!(moves.departed(), before + 4);
    for text in [
        "%xt%zm%moveToCell%42%Hall%Left%",
        "%xt%zm%cmd%42%tfer%aster%yulgar%Enter%Spawn%",
        "%xt%zm%cmd%1%goto%Hero%",
        "%xt%zm%house%1%Hero%",
    ] {
        peer.expect(text).await;
    }
    game.inject(r#""cmd":"levelUp","intLevel":32"#).await;
    assert_eq!(moves.departed(), before + 4);
    backend.jump_local("Enter".into(), "Spawn".into()).unwrap();
    assert_eq!(backend.get_cell().unwrap().as_deref(), Some("Enter"));
    backend
        .send_to_server("%xt%zm%afk%1%false%".into())
        .unwrap();
    peer.expect("%xt%zm%afk%1%false%").await;
}

#[tokio::test]
async fn casts_are_reserved_before_write_and_then_use_the_hasted_cooldown() {
    use crate::{
        bridge::{CombatBackend, PlayerBackend, PlayersBackend, WorldBackend},
        domain::{players, world},
    };
    let game = Game::new().await;
    let mut peer = game.ready("[]").await;
    game.inject(r#""cmd":"moveToArea","areaId":42,"areaName":"town-9","strMapName":"town","uoBranch":[{"strUsername":"Aster","entID":101,"intState":1,"intHP":800,"intHPMax":900,"intMP":35,"intMPMax":100,"strFrame":"Enter"}],"mondef":[{"MonID":8,"strMonName":"Wolf","intHPMax":400}],"monmap":[{"MonID":8,"MonMapID":3,"strFrame":"Enter","intState":1,"intHP":250}]"#).await;
    game.inject(r#""cmd":"sAct","actions":{"active":[{"ref":"a1","tgt":"h","mp":30,"cd":4000},{"ref":"a2","tgt":"s","mp":80},{"ref":"a3","tgt":"s","isOK":false}]}"#).await;
    game.inject(r#""cmd":"stu","sta":{"$tha":0.25,"$cmc":1}"#)
        .await;
    game.inject(r#""cmd":"ct","a":[{"cmd":"aura+","tInf":"p:101","aura":{"nam":"Shield","dur":4,"t":"s","stk":2}}]"#).await;
    let backend = game.backend();
    assert!(backend.has_aura("shield".into()).unwrap());
    let me = players::player_from(PlayersBackend::get(&backend, "Aster".into()).unwrap()).unwrap();
    assert_eq!(me.cell, "Enter");
    let selector = object([field("name", "wolf")]);
    let mon = world::monster_from(backend.find_monster(selector.clone(), true).unwrap()).unwrap();
    assert_eq!(mon.mon_map_id, world::MonMapId(3));
    assert!(!backend.can_use_skill(1).unwrap());
    assert!(backend.attack_monster(selector).unwrap());
    assert!(backend.can_use_skill(1).unwrap());
    assert!(!backend.can_use_skill(2).unwrap());
    assert!(!backend.can_use_skill(3).unwrap());
    assert!(backend.use_skill("1".into(), None, false).unwrap());
    assert!(!backend.use_skill("1".into(), None, false).unwrap());
    let snapshot = to_json(backend.get_snapshot(true, true, false, 2).unwrap());
    assert_eq!(snapshot["skills"][1]["castable"], false);
    assert_eq!(snapshot["auras"][0]["stack"].as_f64(), Some(2.));
    peer.expect("%xt%zm%gar%1%0%a1>m:3%wvz%").await;
    game.inject(r#""cmd":"levelUp","intLevel":32"#).await;
    assert_eq!(backend.get_skill_cooldown_remaining(1), Ok(3000));
    game.clock.advance(3000);
    game.until(|| backend.can_use_skill(1).unwrap()).await;
    backend.cancel_target().unwrap();
    assert!(!backend.has_target().unwrap());
    assert_eq!(backend.get_target(), Ok(Value::Null));
    backend.walk_to(120, 225, 8.).unwrap();
    peer.expect("%xt%zm%mv%42%120%225%8%").await;
}
