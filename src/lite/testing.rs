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

pub(super) struct Game {
    pub(super) session: Rc<Session>,
    pub(super) bridge: Bridge,
    pub(super) server: Server,
    pub(super) clock: Arc<ManualClock>,
    tasks: mpsc::Receiver<async_task::Runnable>,
    wake: Arc<Notify>,
}

impl Game {
    pub(super) async fn new() -> Self {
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
            Arc::new(Resources {
                clock: clock.clone(),
                ..Resources::for_server(server.http.base.clone())
            }),
            executor,
            bridge.downgrade(),
            || {},
        )
        .unwrap();
        session.attach(&bridge);
        Self {
            session,
            bridge,
            server,
            clock,
            tasks,
            wake,
        }
    }

    pub(super) fn backend(&self) -> ProtocolBackend<'_> {
        ProtocolBackend {
            session: &self.session,
            callback: "test",
        }
    }

    pub(super) async fn until(&self, done: impl Fn() -> bool) {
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

    pub(super) async fn serve<T>(&self, work: impl Future<Output = T>) -> T {
        tokio::select! {
            result = work => result,
            () = self.until(||false) => unreachable!(),
        }
    }

    pub(super) fn login(&self) {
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

    pub(super) async fn connect(&self) -> Peer {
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

    pub(super) async fn ready(&self, items: &str) -> Peer {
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
async fn selection_reports_login_rejection_and_server_refusals_in_order() {
    let game = Game::new().await;
    let backend = game.backend();
    game.login();
    game.serve(game.server.http.reply(
        LOGIN,
        200,
        r#"{"login":{"bSuccess":0,"sMsg":"wrong password"}}"#,
    ))
    .await;
    game.until(|| !matches!(*game.session.login.borrow(), Login::Pending))
        .await;
    assert_eq!(
        backend.is_server_selection_shown(),
        Err(BridgeError::LoginRejected("wrong password".into()))
    );
    assert_eq!(backend.is_server_selection_shown(), Ok(false));
    game.login();
    game.serve(game.server.http.reply(
        LOGIN,
        200,
        r#"{"login":{"bSuccess":1,"sToken":"secret"},"servers":[
            {"sName":"Offline","sIP":"127.0.0.1","iPort":5588,"bOnline":0,"bUpg":1},
            {"sName":"Members","sIP":"127.0.0.1","iPort":5588,"bOnline":1,"bUpg":1,"iCount":10,"iMax":10},
            {"sName":"Full","sIP":"127.0.0.1","iPort":5588,"bOnline":1,"iCount":9,"iMax":9}]}"#,
    )).await;
    game.until(|| backend.is_server_selection_shown().unwrap())
        .await;
    for (name, code, message) in [
        ("offline", "offline", "Server is offline"),
        ("members", "member-only", "Membership required"),
        ("full", "full", "Server is full"),
    ] {
        let result = to_json(backend.connect_to(name.into()).unwrap());
        assert_eq!(result["reason"], code);
        assert_eq!(result["message"], message);
    }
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
async fn logout_releases_the_old_socket_and_reconnects_with_the_same_walk_speed() {
    use crate::bridge::{PlayerBackend, SettingsBackend};

    let game = Game::new().await;
    let mut peer = game.ready("[]").await;
    let changes = game
        .bridge
        .subscribe(|e| matches!(e, Event::Connection { .. }));
    game.backend().set_walk_speed(17).unwrap();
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
    next.enter_area(
        r#""cmd":"moveToArea","areaId":42,"strMapName":"town""#,
        "[]",
    )
    .await;
    game.until(|| game.session.readiness() == Readiness::Ready)
        .await;
    game.backend().walk_to(120, 225, 0.).unwrap();
    next.expect("%xt%zm%mv%42%120%225%17%").await;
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
    peer.send("%xt%server%-1%uncaptured%").await;
    assert!(matches!(
        game.serve(events.next()).await,
        Event::ExtensionResponse { packet } if packet.text().contains("uncaptured")
    ));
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
    assert!(matches!(
        game.serve(events.next()).await,
        Event::ExtensionResponse { packet } if packet.text().contains("injected")
    ));
    assert_eq!(
        game.serve(events.next()).await,
        Event::SmartFoxDebug {
            line: "[Sending - STR]: %xt%zm%afk%1%false%".into()
        }
    );
}

impl Game {
    pub(super) async fn inject(&self, fields: &str) {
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
    game.bridge
        .call("player.jump", vec!["Hall".into(), "Left".into()])
        .unwrap();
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
async fn server_moves_depart_once_before_the_response_and_use_the_area_spawn() {
    use crate::bridge::WorldBackend;

    let game = Game::new().await;
    let mut peer = game.ready("[]").await;
    let backend = game.backend();
    backend
        .set_spawn_point(Some("r2".into()), Some("Left".into()))
        .unwrap();
    game.inject(r#""cmd":"moveToArea","areaId":99,"pvpTeam":"bad""#)
        .await;
    let events = game.bridge.subscribe_unbounded(|_| true);
    let mut expect_move = async |packet: &str, cell: &str, pad: &str| {
        peer.send(packet).await;
        let sent = format!("%xt%zm%moveToCell%42%{cell}%{pad}%");
        assert_eq!(
            game.serve(events.next()).await,
            Event::SmartFoxDebug {
                line: format!("[Sending - STR]: {sent}")
            }
        );
        assert!(matches!(
            game.serve(events.next()).await,
            Event::ExtensionResponse { .. }
        ));
        assert!(
            backend
                .is_cell_ready(cell.into(), Some(pad.into()))
                .unwrap()
        );
        peer.expect(&sent).await;
    };
    expect_move("%xt%gtc%-1%Hall%Right%", "Hall", "Right").await;
    expect_move("%xt%resTimed%-1%Exit%North%", "Exit", "North").await;
    expect_move("%xt%resTimed%-1%", "r2", "Left").await;
    game.inject(ARENA).await;
    assert!(matches!(
        events.next().await,
        Event::ExtensionResponse { .. }
    ));
    expect_move("%xt%resTimed%-1%", "Enter", "Spawn").await;
    game.inject(r#""cmd":"levelUp","intLevel":32"#).await;
    assert!(matches!(
        events.next().await,
        Event::ExtensionResponse { .. }
    ));
}

#[tokio::test]
async fn server_moves_do_not_follow_the_player_into_a_new_room() {
    use crate::bridge::WorldBackend;

    let area = mira_protocol::testing::object(r#""cmd":"moveToArea","areaId":43"#);
    for packet in ["%xt%gtc%-1%Hall%Right%", "%xt%resTimed%-1%"] {
        let game = Game::new().await;
        let mut peer = game.ready("[]").await;
        let backend = game.backend();
        backend
            .set_spawn_point(Some("Hall".into()), Some("Right".into()))
            .unwrap();
        peer.send(&format!("{packet}\0{area}")).await;
        peer.expect("%xt%zm%moveToCell%43%Enter%Spawn%").await;
        game.drain();
        backend.get_map_item(9).unwrap();
        peer.expect("%xt%zm%getMapItem%43%9%").await;
        assert!(
            backend
                .is_cell_ready("Enter".into(), Some("Spawn".into()))
                .unwrap()
        );
    }
}

#[tokio::test]
async fn locked_server_moves_neither_announce_departure_nor_send_a_move() {
    use crate::bridge::WorldBackend;

    let game = Game::new().await;
    let mut peer = game.ready("[]").await;
    game.inject(r#""cmd":"moveToArea","areaId":42,"objLock":{"Hall":1}"#)
        .await;
    let backend = game.backend();
    backend
        .set_spawn_point(Some("Hall".into()), Some("Right".into()))
        .unwrap();
    let events = game.bridge.subscribe_unbounded(|_| true);
    for packet in ["%xt%gtc%-1%Hall%Right%", "%xt%resTimed%-1%"] {
        peer.send(packet).await;
        assert!(matches!(
            game.serve(events.next()).await,
            Event::ExtensionResponse { .. }
        ));
    }
    backend.get_map_item(9).unwrap();
    peer.expect("%xt%zm%getMapItem%42%9%").await;
    assert!(
        backend
            .is_cell_ready("Enter".into(), Some("Spawn".into()))
            .unwrap()
    );
}

#[tokio::test]
async fn queued_cast_returns_the_action_id_sent_after_a_raw_attack() {
    let game = Game::new().await;
    let mut peer = game.ready("[]").await;
    game.inject(r#""cmd":"sAct","actions":{"active":[{"ref":"a1","tgt":"s"}]}"#)
        .await;
    let backend = game.backend();
    let raw = "%xt%zm%gar%1%0%aa>m:3%wvz%";
    backend.send_to_server(raw.into()).unwrap();
    let (id, _) = backend.cast(1, None, None, false).unwrap().unwrap();
    peer.expect(raw).await;
    peer.expect(&format!("%xt%zm%gar%1%{id}%a1>p:101%wvz%"))
        .await;
    assert_ne!(id, 0);
}

#[tokio::test]
async fn casts_are_reserved_before_write_and_then_use_the_hasted_cooldown() {
    use crate::{
        bridge::{CombatBackend, PlayerBackend, PlayersBackend, WorldBackend},
        domain::{players, world},
    };
    let game = Game::new().await;
    let mut peer = game.ready("[]").await;
    game.inject(
        r#""cmd":"moveToArea","areaId":42,"areaName":"town-9","strMapName":"town",
        "uoBranch":[{
            "strUsername":"Aster","entID":101,"intState":1,"intHP":800,"intHPMax":900,
            "intMP":35,"intMPMax":100,"strFrame":"Enter"
        }],
        "mondef":[{"MonID":8,"strMonName":"Wolf","intHPMax":400}],
        "monmap":[
            {"MonID":8,"MonMapID":3,"strFrame":"Enter","intState":1,"intHP":250},
            {"MonID":8,"MonMapID":4,"strFrame":"Enter","intState":0,"intHP":0},
            {"MonID":8,"MonMapID":5,"strFrame":"Hall","intState":1,"intHP":250}
        ]"#,
    )
    .await;
    game.inject(
        r#""cmd":"sAct","actions":{"active":[
        {"ref":"a1","tgt":"h","mp":30,"cd":4000},
        {"ref":"a2","tgt":"s","mp":80},
        {"ref":"a3","tgt":"s","isOK":false}
    ]}"#,
    )
    .await;
    game.inject(r#""cmd":"stu","sta":{"$tha":0.25,"$cmc":1}"#)
        .await;
    game.inject(
        r#""cmd":"ct","a":[{
        "cmd":"aura+","tInf":"p:101","aura":{"nam":"Shield","dur":4,"t":"s","stk":2}
    }]"#,
    )
    .await;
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
    use crate::bridge::SettingsBackend;
    backend.set_walk_speed(14).unwrap();
    backend.walk_to(120, 225, 0.).unwrap();
    peer.expect("%xt%zm%mv%42%120%225%14%").await;
    backend.provoke_cell().unwrap();
    peer.expect("%xt%zm%aggroMon%42%3%").await;
}

#[tokio::test]
async fn carried_stacks_keep_their_pool_and_equipment_rules() {
    use crate::{
        bridge,
        domain::{
            bank, drops, house,
            inventory::{self, ItemQuery},
            items, player,
        },
    };
    let game = Game::new().await;
    let mut peer = game.ready(r#"[
        {"ItemID":1,"sName":"Mage","sType":"Class","iQty":302500,"bEquip":1},
        {"ItemID":2,"sName":"Blade","sES":"Weapon","EnhID":11,"EnhLvl":30,"EnhPID":9,"sMeta":"dmgall:1.3,rep:1.2"},
        {"ItemID":3,"sName":"Lamp","sType":"Floor Item"},
        {"ItemID":4,"sName":"Token","sType":"Resource","iQty":5},
        {"ItemID":5,"sName":"Crown","sES":"he"},
        {"ItemID":6,"sName":"Potion","sType":"Item","sLink":"elixir","sMeta":"heal"}
    ]"#).await;
    game.inject(
        r#""cmd":"initUserData","uid":101,"data":{
        "strUsername":"Aster","intHP":10,"intState":1,"intLevel":24
    }"#,
    )
    .await;
    game.inject(
        r#""cmd":"addItems","items":[{"ItemID":7,"sName":"Temporary","iQty":3,"bTemp":1}]"#,
    )
    .await;
    game.inject(
        r#""cmd":"loadBank","bitSuccess":1,"items":[{"ItemID":8,"sName":"Staff","CharItemID":11}]"#,
    )
    .await;
    game.inject(r#""cmd":"loadPrefs","success":true,"result":{"loadouts":{"Fire":{"ar":1}}}"#)
        .await;
    let b = &game.bridge;
    let query = |item_id| ItemQuery::ItemId { item_id };
    assert_eq!(inventory::items(b).unwrap().len(), 5);
    assert_eq!(house::items(b).unwrap().len(), 1);
    assert_eq!(bank::items(b).await.unwrap().len(), 1);
    assert_eq!(inventory::temp_quantity(b, &query(7)), Ok(3));
    assert_eq!(items::held(b, &query(7)).unwrap().unwrap().quantity, 3);
    assert_eq!(player::outfit_names(b).unwrap(), ["Fire"]);
    let class = serde_json::to_value(inventory::item(b, &query(1)).unwrap().unwrap()).unwrap();
    assert_eq!(class["classRank"], 10);
    assert_eq!(class["quantity"], 1);
    let blade = serde_json::to_value(inventory::item(b, &query(2)).unwrap().unwrap()).unwrap();
    assert_eq!(blade["boosts"][0]["percent"], 30);
    assert_eq!(blade["enhancement"]["patternId"], 9);
    for id in [1, 2, 5, 99] {
        assert!(!bridge::inventory::equip(b, object([field("itemId", id)])).unwrap());
    }
    assert!(!bridge::bank::deposit(b, object([field("itemId", 1)])).unwrap());
    assert!(bridge::inventory::equip(b, object([field("itemId", 6)])).unwrap());
    peer.expect("%xt%zm%geia%42%elixir%heal%6%").await;
    game.inject(r#""cmd":"dropItem","items":[{"ItemID":55,"sName":"Gem","iQty":7}]"#)
        .await;
    assert_eq!(drops::items(b).unwrap()[0].quantity, 7);
    assert!(drops::reject(b, &query(55)).unwrap());
    assert!(drops::items(b).unwrap().is_empty());
    assert!(bridge::bank::withdraw(b, object([field("itemId", 8)])).unwrap());
    peer.expect("%xt%zm%bankToInv%42%8%11%").await;
}

#[tokio::test]
async fn quest_batches_preserve_order_requirements_and_reward_choices() {
    use crate::{
        bridge,
        domain::quests::{self, QuestAction},
    };
    let game = Game::new().await;
    let mut peer = game
        .ready(r#"[{"ItemID":6,"sName":"Ore","iQty":12}]"#)
        .await;
    game.inject(
        r#""cmd":"getQuests","quests":{
        "11":{
            "sName":"Delivery","turnin":[{"ItemID":6,"iQty":3}],"oItems":{"6":{"sName":"Ore"}},
            "oRewards":{"itemsC":[{"ItemID":77,"sName":"Ring","iQty":1}]}
        },
        "12":{"sName":"Sealed","iLvl":80},
        "13":{"sName":"Daily","sField":"id0","iIndex":1,"turnin":[{"ItemID":6,"iQty":2}]},
        "14":{"sName":"Member","bOnce":1,"iSlot":1,"iValue":3},
        "15":{"sName":"Once","bOnce":1,"iSlot":1,"iValue":1,"turnin":[{"ItemID":6,"iQty":2}]},
        "16":{"sName":"Free"}
    }"#,
    )
    .await;
    let b = &game.bridge;
    assert_eq!(
        quests::drop_names(b, &[11], true, true).unwrap(),
        ["Ring", "Ore"]
    );
    assert!(matches!(
        &quests::eligibility(b, &[99, 12, 11, 14, 15]).unwrap()[..],
        [(99, QuestAction::Load), (11, QuestAction::Accept)]
    ));
    assert!(bridge::quests::accept(b, 11).unwrap());
    peer.expect("%xt%zm%acceptQuest%42%11%").await;
    game.inject(r#""cmd":"acceptQuest","bSuccess":1,"QuestID":11"#)
        .await;
    assert!(matches!(
        &quests::eligibility(b, &[11]).unwrap()[..],
        [(11, QuestAction::Complete { needs_choice: true })]
    ));
    let accepted = serde_json::to_value(quests::accepted(b).unwrap()).unwrap();
    assert_eq!(accepted[0]["requirements"][0]["quantity"], 3);
    assert_eq!(accepted[0]["rewards"][0]["kind"], "choice");
    assert_eq!(
        bridge::quests::complete_max(b, 11, -1).unwrap().as_deref(),
        Some("blocked")
    );
    assert_eq!(
        bridge::quests::complete_max(b, 11, 77).unwrap().as_deref(),
        Some("sent")
    );
    peer.expect("%xt%zm%tryQuestComplete%42%11%77%false%4%wvz%")
        .await;
    assert!(bridge::quests::abandon(b, 11).unwrap());
    assert!(quests::accepted(b).unwrap().is_empty());
    game.inject(r#""cmd":"updateQuest","iIndex":1,"iValue":0"#)
        .await;
    for id in [13, 15, 16] {
        game.clock.advance(5000);
        assert!(bridge::quests::accept(b, id).unwrap());
        peer.expect(&format!("%xt%zm%acceptQuest%42%{id}%")).await;
        game.inject(&format!(
            r#""cmd":"acceptQuest","bSuccess":1,"QuestID":{id}"#
        ))
        .await;
        assert_eq!(
            bridge::quests::complete_max(b, id, -1).unwrap().as_deref(),
            Some("sent")
        );
        peer.expect(&format!("%xt%zm%tryQuestComplete%42%{id}%-1%false%1%wvz%"))
            .await;
    }
}

#[tokio::test]
async fn shop_limits_follow_funds_materials_membership_and_stack_space() {
    use crate::{
        bridge,
        domain::shops::{self, ShopItemQuery},
    };
    let game = Game::new().await;
    let mut peer = game
        .ready(
            r#"[
        {"ItemID":2,"sName":"Ore","iQty":8,"iStk":99},
        {"ItemID":3,"sName":"Bar","iQty":6,"iStk":10}
    ]"#,
        )
        .await;
    game.inject(r#""cmd":"initUserData","uid":101,"data":{"strUsername":"Aster","iUpgDays":-1}"#)
        .await;
    game.inject(r#""cmd":"loadShop","shopinfo":{"ShopID":45,"sName":"Forge","items":[
        {"ShopItemID":1,"ItemID":3,"sName":"Bar","iCost":10,"iStk":10,"turnin":[{"ItemID":2,"sName":"Ore","iQty":3}]},
        {"ShopItemID":2,"ItemID":4,"sName":"Blade","bUpg":1},
        {"ShopItemID":3,"ItemID":5,"sName":"Cap","iCost":130,"iStk":99,"iQSindex":7,"iQSvalue":0},
        {"ShopItemID":4,"ItemID":6,"sName":"Staff","bStaff":1}
    ]}"#).await;
    let b = &game.bridge;
    let shop = serde_json::to_value(shops::current(b).unwrap().unwrap()).unwrap();
    assert_eq!(shop["merge"], true);
    assert_eq!(shop["items"][0]["requirements"][0]["name"], "Ore");
    let cap = ShopItemQuery::ShopItemId { shop_item_id: 3 };
    assert_eq!(shops::can_buy(b, &cap, 3), Ok(false));
    game.inject(r#""cmd":"updateQuest","iIndex":7,"iValue":0"#)
        .await;
    for (shop_item_id, qty, can) in [
        (1, 2, true),
        (1, 3, false),
        (2, 1, false),
        (3, 3, true),
        (3, 4, false),
        (4, 1, false),
    ] {
        let query = ShopItemQuery::ShopItemId { shop_item_id };
        assert_eq!(
            shops::can_buy(b, &query, qty),
            Ok(can),
            "{shop_item_id} x {qty}"
        );
    }
    assert!(bridge::shops::buy(b, object([field("shopItemId", 1)]), Some(2)).unwrap());
    let backend = game.backend();
    let again = || crate::bridge::ShopsBackend::buy(&backend, object([field("shopItemId", 1)]), 2);
    assert_eq!(again(), Ok(false));
    peer.expect("%xt%zm%buyItem%42%3%45%1%2%").await;
    game.inject(r#""cmd":"levelUp","intLevel":32"#).await;
    game.clock.advance(9_999);
    assert_eq!(again(), Ok(false));
    game.clock.advance(1);
    game.until(|| again().unwrap()).await;
    peer.expect("%xt%zm%buyItem%42%3%45%1%2%").await;
}

#[tokio::test]
async fn merge_bundles_charge_the_price_per_unit() {
    use crate::bridge::shops;

    let game = Game::new().await;
    let _peer = game
        .ready(r#"[{"ItemID":2,"sName":"Ore","iQty":99,"iStk":99}]"#)
        .await;
    game.inject(r#""cmd":"initUserData","uid":101,"data":{"strUsername":"Aster","intGold":100}"#)
        .await;
    game.inject(
        r#""cmd":"loadShop","shopinfo":{"ShopID":45,"items":[
            {"ShopItemID":1,"ItemID":3,"sName":"Bar","iCost":10,"iQty":5,"iStk":99,
             "turnin":[{"ItemID":2,"sName":"Ore","iQty":3}]}
        ]}"#,
    )
    .await;
    let b = &game.bridge;
    let item = || object([field("shopItemId", 1)]);
    assert_eq!(shops::get_max_buy_quantity(b, item()), Ok(10));
    assert_eq!(shops::can_buy_item(b, item(), Some(10)), Ok(true));
    assert_eq!(shops::can_buy_item(b, item(), Some(15)), Ok(false));
    assert_eq!(shops::can_buy_item(b, item(), Some(50)), Ok(false));
}

#[tokio::test]
async fn default_purchase_buys_one_bundle_and_checks_limits_in_units() {
    use crate::bridge::shops;

    let game = Game::new().await;
    let mut peer = game.ready("[]").await;
    game.inject(
        r#""cmd":"loadShop","shopinfo":{"ShopID":45,"bLimited":1,"items":[
        {"ShopItemID":1,"ItemID":7,"iQty":5,"iStk":12,"iQtyRemain":9},
        {"ShopItemID":2,"ItemID":8,"iQty":5,"iStk":12,"iQtyRemain":4},
        {"ShopItemID":3,"ItemID":9,"iQty":5,"iStk":4}
    ]}"#,
    )
    .await;
    let b = &game.bridge;
    let item = |id: i32| object([field("shopItemId", id)]);
    assert_eq!(shops::get_max_buy_quantity(b, item(1)), Ok(12));
    assert_eq!(shops::can_buy_item(b, item(1), None), Ok(true));
    assert_eq!(shops::can_buy_item(b, item(1), Some(6)), Ok(false));
    assert_eq!(shops::can_buy_item(b, item(1), Some(10)), Ok(false));
    assert_eq!(shops::can_buy_item(b, item(2), None), Ok(false));
    assert_eq!(shops::can_buy_item(b, item(3), None), Ok(false));
    assert_eq!(shops::buy(b, item(1), None), Ok(true));
    peer.expect("%xt%zm%buyItem%42%7%45%1%5%").await;
}

#[tokio::test]
async fn failure_before_handshake_does_not_publish_a_disconnect() {
    let game = Game::new().await;
    let changes = game
        .bridge
        .subscribe(|e| matches!(e, Event::Connection { .. }));
    let login = serde_json::json!({
        "login": { "bSuccess": 1, "sToken": "ticket", "unm": "invalid~name" },
        "servers": [{
            "sName": "Alpha", "sIP": "127.0.0.1", "bOnline": 1,
            "iPort": game.server.http.base.port().unwrap(),
        }],
    });
    game.login();
    game.serve(game.server.http.reply(LOGIN, 200, login.to_string()))
        .await;
    game.until(|| game.backend().is_server_selection_shown().unwrap())
        .await;
    game.backend().connect_to("Alpha".into()).unwrap();
    game.serve(game.server.version()).await;
    assert_eq!(
        game.serve(changes.next()).await.unwrap(),
        Event::Connection {
            status: "OnConnectionFailed".into()
        }
    );
    assert_eq!(game.session.readiness(), Readiness::Offline);
    assert!(!game.backend().is_logged_in().unwrap());
    assert!(changes.try_drain().is_none());
}

#[tokio::test]
async fn a_backlogged_pump_preserves_every_extension_in_wire_order() {
    let game = Game::new().await;
    let mut peer = game.ready("[]").await;
    let responses = game
        .bridge
        .subscribe_unbounded(|e| matches!(e, Event::ExtensionResponse { .. }));
    for n in 0..600 {
        peer.send(&format!("%xt%server%-1%{n}%")).await;
    }
    game.until(|| responses.pending() == 600).await;
    for (n, event) in responses.drain().await.into_iter().enumerate() {
        let Event::ExtensionResponse { packet } = event else {
            panic!()
        };
        assert_eq!(
            packet.text(),
            format!(r#"{{"type":"str","dataObj":["server","-1","{n}"]}}"#)
        );
    }
}

#[tokio::test]
async fn queue_pressure_rejects_new_commands_without_cancelling_accepted_writes() {
    let game = Game::new().await;
    let mut peer = game.ready("[]").await;
    let backend = game.backend();
    let send = |n| backend.send_to_server(format!("%xt%zm%cmd%1%test%{n}%"));
    for n in 0..64 {
        send(n).unwrap();
    }
    assert_eq!(send(64), Err(backend.error(ActionError::QueueFull)));
    for n in 0..64 {
        peer.expect(&format!("%xt%zm%cmd%1%test%{n}%")).await;
    }
    game.inject(r#""cmd":"levelUp","intLevel":32"#).await;
}

#[tokio::test]
async fn map_metadata_controls_cells_and_pad_checks_after_loading() {
    use crate::{bridge::WorldBackend, domain::world};
    use mira_protocol::testing::{MAP, map_swf};
    let game = Game::new().await;
    let mut peer = game.connect().await;
    peer.enter_area(
        r#""cmd":"moveToArea","areaId":42,"strMapFileName":"Town/Hall.swf""#,
        "[]",
    )
    .await;
    game.until(|| game.session.readiness() == Readiness::InWorld)
        .await;
    assert!(game.backend().has_pad("Missing".into()).unwrap());
    game.server.http.reply(MAP, 200, map_swf()).await;
    game.until(|| game.session.readiness() == Readiness::Ready)
        .await;
    assert!(!game.backend().has_pad("Missing".into()).unwrap());
    assert_eq!(world::cells(&game.bridge).unwrap(), ["Enter", "Hall"]);
}

#[tokio::test]
async fn bank_swap_rejects_a_zero_stack_id_before_queueing() {
    use crate::bridge::bank;

    let game = Game::new().await;
    let _peer = game.ready(r#"[{"ItemID":1,"CharItemID":11}]"#).await;
    game.inject(r#""cmd":"loadBank","bitSuccess":1,"items":[{"ItemID":3,"CharItemID":0}]"#)
        .await;
    let item = |id: i32| object([field("itemId", id)]);
    assert!(!bank::swap(&game.bridge, item(1), item(3)).unwrap());
}

#[tokio::test]
async fn opening_a_bank_fetches_the_inventory_once_and_reuses_it() {
    use crate::bridge::BankBackend;
    use mira_protocol::testing::BANK;
    let game = Game::new().await;
    let _peer = game.ready("[]").await;
    game.inject(r#""cmd":"initUserData","uid":101,"data":{"strUsername":"Aster","CharID":"201"}"#)
        .await;
    let backend = game.backend();
    assert!(!backend.is_loaded().unwrap());
    assert!(backend.open().unwrap());
    assert_eq!(backend.load_items(), Ok(()));
    game.serve(
        game.server
            .http
            .reply(BANK, 200, r#"[{"ItemID":7,"sName":"Ring"}]"#),
    )
    .await;
    game.until(|| backend.is_open().unwrap()).await;
    assert!(backend.open().unwrap());
    assert_eq!(to_json(backend.get_items().unwrap())[0]["name"], "Ring");
    game.server.http.no_more_requests();
}

#[tokio::test]
async fn writes_observe_closure_before_the_pump_delivers_connection_loss() {
    let game = Game::new().await;
    let mut peer = game.connect().await;
    let backend = game.backend();
    let send = || backend.send_to_server("%xt%zm%afk%1%false%".into());
    assert_eq!(send(), Err(backend.error(ActionError::NotReady)));
    peer.enter_area(r#""cmd":"moveToArea","areaId":42"#, "[]")
        .await;
    game.until(|| game.session.readiness() == Readiness::Ready)
        .await;
    let link = backend.connection().unwrap();
    link.handle.close();
    bounded(link.handle.closed()).await;
    assert!(backend.is_logged_in().unwrap());
    assert_eq!(send(), Err(backend.error(ActionError::Closed)));
    game.until(|| !backend.is_logged_in().unwrap()).await;
    assert_eq!(game.session.readiness(), Readiness::Offline);
}

const ARENA: &str = r#""cmd":"moveToArea","areaId":42,"areaName":"arena-1","strMapName":"arena",
    "uoBranch":[{"strUsername":"Aster","entID":101,"intState":1,"intHP":800,"intMP":100,"strFrame":"Enter"}],
    "mondef":[{"MonID":8,"strMonName":"Wolf","intHPMax":400}],
    "monmap":[
        {"MonID":8,"MonMapID":3,"strFrame":"Enter","intState":1,"intHP":250,"bRed":1},
        {"MonID":8,"MonMapID":4,"strFrame":"Enter","intState":0,"intHP":0},
        {"MonID":8,"MonMapID":5,"strFrame":"Hall","intState":0,"intHP":0,"bRed":1}
    ]"#;

impl Game {
    async fn arena(&self) -> (Peer, mpsc::Sender<()>) {
        let (manual_time, waiting) = mpsc::channel();
        tokio::task::spawn_blocking(move || {
            waiting.recv_timeout(std::time::Duration::from_secs(5))
        });
        let peer = self.ready("[]").await;
        self.inject(ARENA).await;
        self.inject(
            r#""cmd":"sAct","actions":{"active":[
            {"ref":"aa","tgt":"h","cd":2000},
            {"ref":"a1","tgt":"h","cd":4000},
            {"ref":"a2","tgt":"s","cd":1000}
        ]}"#,
        )
        .await;
        self.inject(r#""cmd":"stu","sta":{"$tha":0.25}"#).await;
        (peer, manual_time)
    }

    fn drain(&self) {
        for task in self.tasks.try_iter() {
            task.run();
        }
    }

    async fn advance(&self, ms: i64) {
        self.drain();
        self.clock.advance(ms);
        tokio::time::advance(std::time::Duration::from_millis(ms as u64)).await;
        tokio::task::yield_now().await;
    }

    async fn quiet(&self, ms: i64) {
        self.advance(ms).await;
        assert!(
            self.tasks.try_recv().is_err(),
            "unexpected wake after {ms} ms"
        );
    }
}

fn wolf() -> Value {
    object([field("monsterMapId", 3)])
}

#[tokio::test(start_paused = true)]
async fn hostile_cast_delays_the_next_attack_until_the_shared_cooldown_expires() {
    use crate::bridge::CombatBackend;

    let game = Game::new().await;
    let (mut peer, _manual_time) = game.arena().await;
    game.inject(
        r#""cmd":"sAct","actions":{"active":[
            {"ref":"aa","tgt":"h","cd":500,"auto":false},
            {"ref":"a1","tgt":"h","cd":4000}
        ]}"#,
    )
    .await;
    let backend = game.backend();
    assert!(backend.use_skill("1".into(), Some(wolf()), false).unwrap());
    peer.expect("%xt%zm%gar%1%0%a1>m:3%wvz%").await;
    game.quiet(1124).await;
    assert_eq!(backend.get_skill_cooldown_remaining(0), Ok(1));
    game.advance(1).await;
    game.serve(peer.expect("%xt%zm%gar%1%2%aa>m:3%wvz%")).await;
}

#[tokio::test(start_paused = true)]
async fn explicit_auto_flags_control_the_global_cooldown_and_attack_timer() {
    use crate::bridge::CombatBackend;

    let game = Game::new().await;
    let (mut peer, _manual_time) = game.arena().await;
    game.inject(
        r#""cmd":"sAct","actions":{"active":[
            {"ref":"aa","tgt":"h","cd":500,"auto":false},
            {"ref":"a1","tgt":"s","cd":1000},
            {"ref":"a2","tgt":"s","cd":500,"auto":true}
        ]}"#,
    )
    .await;
    let backend = game.backend();
    assert!(backend.attack_monster(wolf()).unwrap());
    peer.expect("%xt%zm%gar%1%0%aa>m:3%wvz%").await;
    game.quiet(125).await;
    assert_eq!(backend.get_skill_cooldown_remaining(1), Ok(1000));
    assert!(!backend.can_use_skill(1).unwrap());
    assert_eq!(backend.get_skill_cooldown_remaining(2), Ok(0));
    assert!(backend.can_use_skill(2).unwrap());
    assert!(backend.use_skill("2".into(), None, false).unwrap());
    peer.expect("%xt%zm%gar%1%1%a2>p:101%wvz%").await;
    assert_eq!(backend.get_skill_cooldown_remaining(2), Ok(375));
    game.quiet(999).await;
    assert_eq!(backend.get_skill_cooldown_remaining(0), Ok(1));
    assert!(!backend.can_use_skill(0).unwrap());
    game.advance(1).await;
    game.serve(peer.expect("%xt%zm%gar%1%2%aa>m:3%wvz%")).await;
}

#[tokio::test(start_paused = true)]
async fn auto_attack_follows_haste_and_sleeps_only_while_engaged() {
    use crate::bridge::CombatBackend;

    let game = Game::new().await;
    let (mut peer, _manual_time) = game.arena().await;
    let backend = game.backend();
    game.quiet(60_000).await;
    assert!(backend.attack_monster(wolf()).unwrap());
    peer.expect("%xt%zm%gar%1%0%aa>m:3%wvz%").await;
    game.quiet(1499).await;
    game.advance(1).await;
    game.serve(peer.expect("%xt%zm%gar%1%1%aa>m:3%wvz%")).await;
    game.inject(r#""cmd":"stu","sta":{"$tha":0.5}"#).await;
    game.quiet(999).await;
    game.advance(1).await;
    game.serve(peer.expect("%xt%zm%gar%1%2%aa>m:3%wvz%")).await;
    backend.cancel_auto_attack().unwrap();
    assert!(backend.has_target().unwrap());
    game.quiet(10_000).await;
    assert!(backend.use_skill("2".into(), None, false).unwrap());
    peer.expect("%xt%zm%gar%1%3%a2>p:101%wvz%").await;
    game.quiet(2000).await;
    assert!(backend.use_skill("1".into(), Some(wolf()), false).unwrap());
    peer.expect("%xt%zm%gar%1%4%a1>m:3%wvz%").await;
    peer.expect("%xt%zm%gar%1%5%aa>m:3%wvz%").await;
    game.drain();
    backend.cancel_target().unwrap();
    game.quiet(10_000).await;
    assert!(!backend.has_target().unwrap());
}

#[tokio::test(start_paused = true)]
async fn rejected_server_moves_keep_auto_attacking_until_a_door_opens() {
    use crate::bridge::CombatBackend;
    use mira_protocol::testing::{MAP, map_swf};

    let game = Game::new().await;
    let (mut peer, _manual_time) = game.arena().await;
    game.inject(&format!(r#"{ARENA},"strMapFileName":"Town/Hall.swf""#))
        .await;
    let backend = game.backend();
    assert!(backend.attack_monster(wolf()).unwrap());
    peer.expect("%xt%zm%gar%1%0%aa>m:3%wvz%").await;
    let events = game
        .bridge
        .subscribe(|e| matches!(e, Event::ExtensionResponse { .. }));
    for packet in [
        "%xt%dungeonMTC%-1%false%End,Right%",
        "%xt%mtcid%-1%bad%",
        "%xt%mtcid%-1%8%",
    ] {
        peer.send(packet).await;
        game.serve(events.next()).await.unwrap();
    }
    game.advance(1500).await;
    game.serve(peer.expect("%xt%zm%gar%1%1%aa>m:3%wvz%")).await;
    game.server.http.reply(MAP, 200, map_swf()).await;
    game.until(|| game.session.readiness() == Readiness::Ready)
        .await;
    assert!(!backend.has_target().unwrap());
    game.quiet(10_000).await;
}

#[tokio::test(start_paused = true)]
async fn death_movement_and_teardown_cancel_the_attack_deadline() {
    use crate::bridge::{CombatBackend, PlayerBackend};

    let game = Game::new().await;
    let (mut peer, _manual_time) = game.arena().await;
    let backend = game.backend();
    for id in 0..5 {
        assert!(backend.attack_monster(wolf()).unwrap());
        peer.expect(&format!("%xt%zm%gar%1%{id}%aa>m:3%wvz%")).await;
        game.drain();
        match id {
            0 => {
                game.inject(r#""cmd":"ct","m":{"3":{"intState":0,"intHP":0}}"#)
                    .await
            }
            1 => backend.jump_local("Hall".into(), "Left".into()).unwrap(),
            2 => game.inject(ARENA).await,
            3 => {
                game.inject(r#""cmd":"ct","p":{"aster":{"intHP":0}}"#).await;
                game.inject(r#""cmd":"ct","p":{"aster":{"intHP":500}}"#)
                    .await;
            }
            _ => {
                backend.logout().unwrap();
                peer.expect("%xt%zm%cmd%1%logout%").await;
                peer.eof().await;
            }
        }
        game.quiet(20_000).await;
        if id < 2 {
            game.inject(ARENA).await;
        }
    }
}

#[tokio::test(start_paused = true)]
async fn respawn_is_one_shot_per_death_and_cancels_on_revival_or_area_change() {
    let game = Game::new().await;
    let (mut peer, _manual_time) = game.arena().await;
    let death = r#""cmd":"uotls","unm":"aster","o":{"intState":0}"#;
    let alive = r#""cmd":"uotls","unm":"aster","o":{"intState":1,"intHP":500}"#;
    game.inject(death).await;
    game.quiet(4000).await;
    game.inject(death).await;
    game.quiet(5999).await;
    game.advance(1).await;
    game.serve(peer.expect("%xt%zm%resPlayerTimed%42%101%"))
        .await;
    game.inject(death).await;
    game.quiet(30_000).await;
    game.inject(alive).await;
    game.inject(r#""cmd":"ct","p":{"aster":{"intHP":0}}"#).await;
    game.quiet(9000).await;
    game.inject(alive).await;
    game.quiet(20_000).await;
    game.inject(death).await;
    game.inject(ARENA).await;
    game.quiet(20_000).await;
}

#[tokio::test(start_paused = true)]
async fn aggressive_respawns_require_a_living_player_in_the_cell() {
    let game = Game::new().await;
    let (mut peer, _manual_time) = game.arena().await;
    peer.send("%xt%respawnMon%-1%4,5,3%").await;
    game.serve(peer.expect("%xt%zm%aggroMon%42%3%")).await;
    game.inject(r#""cmd":"ct","p":{"aster":{"intState":0}}"#)
        .await;
    peer.send("%xt%respawnMon%-1%3%").await;
    let event = game
        .bridge
        .subscribe(|e| matches!(e, Event::ExtensionResponse { .. }));
    game.serve(event.next()).await.unwrap();
    game.backend()
        .send_to_server("%xt%zm%afk%1%false%".into())
        .unwrap();
    peer.expect("%xt%zm%afk%1%false%").await;
    game.inject(r#""cmd":"ct","p":{"aster":{"intState":2}}"#)
        .await;
    game.quiet(2000).await;
    peer.send("%xt%respawnMon%-1%3%").await;
    game.serve(peer.expect("%xt%zm%aggroMon%42%3%")).await;
}

#[tokio::test(start_paused = true)]
async fn boost_expiry_survives_area_changes_until_cleared_or_disconnected() {
    use crate::domain::player::{Boost, has_boost};

    let game = Game::new().await;
    let (mut peer, _manual_time) = game.arena().await;
    game.inject(
        r#""cmd":"initUserData","uid":101,"data":{"strUsername":"Aster","iBoostXP":5,"iBoostG":6}"#,
    )
    .await;
    assert!(has_boost(&game.bridge, Boost::Gold).unwrap());
    game.quiet(2000).await;
    game.inject(r#""cmd":"xpboost","op":"+","iSecsLeft":8"#)
        .await;
    game.inject(r#""cmd":"gboost","op":"-""#).await;
    assert!(!has_boost(&game.bridge, Boost::Gold).unwrap());
    assert!(has_boost(&game.bridge, Boost::Xp).unwrap());
    game.quiet(6999).await;
    game.advance(1).await;
    game.serve(peer.expect("%xt%zm%serverUseItem%-1%-%xpboost%"))
        .await;
    game.quiet(20_000).await;
    game.inject(r#""cmd":"repboost","op":"+","iSecsLeft":4"#)
        .await;
    game.inject(ARENA).await;
    game.quiet(2999).await;
    game.advance(1).await;
    game.serve(peer.expect("%xt%zm%serverUseItem%-1%-%repboost%"))
        .await;
    game.inject(r#""cmd":"cpboost","op":"+","iSecsLeft":4"#)
        .await;
    assert!(has_boost(&game.bridge, Boost::ClassPoints).unwrap());
    game.backend().logout().unwrap();
    peer.expect("%xt%zm%cmd%1%logout%").await;
    peer.eof().await;
    game.quiet(10_000).await;
}

#[tokio::test(start_paused = true)]
async fn action_locks_are_independent_and_rejections_do_not_extend_them() {
    use crate::bridge::{GameAction, PlayerBackend, ShopsBackend, WorldBackend};

    let game = Game::new().await;
    let (mut peer, _manual_time) = game.arena().await;
    let backend = game.backend();
    let ready = |action| backend.is_action_available(action).unwrap();
    assert!(ready(GameAction::Rest));
    assert!(backend.rest().unwrap());
    peer.expect("%xt%zm%restRequest%1%%").await;
    peer.expect("%xt%zm%emotea%1%rest%").await;
    backend.load(5).unwrap();
    backend.load(7).unwrap();
    peer.expect("%xt%zm%loadShop%42%5%").await;
    backend.get_map_item(9).unwrap();
    peer.expect("%xt%zm%getMapItem%42%9%").await;
    backend
        .join_map("town".into(), "Enter".into(), "Spawn".into())
        .unwrap();
    peer.expect("%xt%zm%cmd%42%tfer%aster%town%Enter%Spawn%")
        .await;
    for packet in [
        "%xt%zm%loadShop%42%7%",
        "%xt%zm%ia%1%1%door%Hall%",
        "%xt%zm%dungeonQueue%42%1%",
        "%xt%zm%dungeonRejoin%42%",
    ] {
        for _ in 0..2 {
            backend.send_to_server(packet.into()).unwrap();
            peer.expect(packet).await;
        }
    }
    assert!(ready(GameAction::DoIA));
    assert!(ready(GameAction::DungeonQueue) && ready(GameAction::DungeonRejoin));
    game.quiet(999).await;
    assert!(!ready(GameAction::GetMapItem));
    game.quiet(1).await;
    assert!(ready(GameAction::GetMapItem));
    game.quiet(899).await;
    assert!(!backend.rest().unwrap());
    game.quiet(1).await;
    assert!(ready(GameAction::Rest));
    game.quiet(1099).await;
    assert!(!ready(GameAction::LoadShop) && !ready(GameAction::Tfer));
    game.quiet(1).await;
    assert!(ready(GameAction::LoadShop) && ready(GameAction::Tfer));
    backend.load(7).unwrap();
    peer.expect("%xt%zm%loadShop%42%7%").await;
}

#[tokio::test(start_paused = true)]
async fn attacks_wait_for_skills_and_timed_disables_without_polling() {
    use crate::bridge::CombatBackend;

    let game = Game::new().await;
    let (mut peer, _manual_time) = game.arena().await;
    game.inject(r#""cmd":"sAct","actions":{"active":[]}"#).await;
    assert!(game.backend().attack_monster(wolf()).unwrap());
    game.quiet(5000).await;
    game.inject(r#""cmd":"sAct","actions":{"active":[{"ref":"aa","tgt":"h","cd":2000}]}"#)
        .await;
    game.serve(peer.expect("%xt%zm%gar%1%0%aa>m:3%wvz%")).await;
    let stun = r#""cmd":"ct","a":[{
        "cmd":"aura+","tInf":"p:101","aura":{"nam":"Stun","cat":"stun","dur":4,"t":"s"}
    }]"#;
    game.inject(stun).await;
    game.quiet(3999).await;
    game.advance(1).await;
    game.serve(peer.expect("%xt%zm%gar%1%1%aa>m:3%wvz%")).await;
    game.inject(stun).await;
    game.quiet(2000).await;
    game.inject(r#""cmd":"ct","a":[{"cmd":"aura-","tInf":"p:101","aura":{"nam":"Stun"}}]"#)
        .await;
    game.serve(peer.expect("%xt%zm%gar%1%2%aa>m:3%wvz%")).await;
    game.backend().cancel_target().unwrap();
    game.quiet(10_000).await;
}

#[tokio::test(start_paused = true)]
async fn a_rejected_first_attack_does_not_engage_the_target() {
    use crate::bridge::CombatBackend;

    let game = Game::new().await;
    let (mut peer, _manual_time) = game.arena().await;
    let backend = game.backend();
    for _ in 0..64 {
        backend
            .send_to_server("%xt%zm%afk%1%false%".into())
            .unwrap();
    }
    assert_eq!(
        backend.attack_monster(wolf()),
        Err(backend.error(ActionError::QueueFull))
    );
    for _ in 0..64 {
        peer.expect("%xt%zm%afk%1%false%").await;
    }
    game.inject(r#""cmd":"ct","p":{"aster":{"intHP":800}}"#)
        .await;
    game.quiet(5000).await;
    assert!(backend.attack_monster(wolf()).unwrap());
    peer.expect("%xt%zm%gar%1%0%aa>m:3%wvz%").await;
}

#[tokio::test]
async fn grabber_raw_copy_returns_each_source_as_json() {
    use crate::domain::grabber::{self, GrabJob, GrabSource};

    let game = Game::new().await;
    let _peer = game.ready(r#"[{"ItemID":1,"sName":"Sword"}]"#).await;
    for packet in [
        ARENA,
        r#""cmd":"addItems","items":[{"ItemID":2,"sName":"Token","bTemp":1,"iQty":1}]"#,
        r#""cmd":"loadBank","bitSuccess":1,"items":[{"ItemID":3,"sName":"Staff","CharItemID":11}]"#,
        r#""cmd":"loadShop","shopinfo":{"ShopID":45,"items":[{"ShopItemID":1,"ItemID":4,"sName":"Gem"}]}"#,
        r#""cmd":"getQuests","quests":[{"QuestID":5,"sName":"Delivery"}]"#,
    ] {
        game.inject(packet).await;
    }
    for source in GrabSource::ALL {
        let (reply, answer) = async_channel::bounded(1);
        grabber::run(
            &game.bridge,
            |wants| game.bridge.subscribe(wants),
            &Default::default(),
            GrabJob::Raw { source, reply },
        )
        .await;
        let text = answer.try_recv().unwrap().unwrap().unwrap();
        let data: serde_json::Value = serde_json::from_str(&text).unwrap();
        let (path, name) = match source {
            GrabSource::Shop => ("/items/0/sName", "Gem"),
            GrabSource::Quests => ("/5/sName", "Delivery"),
            GrabSource::Inventory => ("/0/sName", "Sword"),
            GrabSource::TempInventory => ("/0/sName", "Token"),
            GrabSource::Bank => ("/0/sName", "Staff"),
            GrabSource::Monsters => ("/0/name", "Wolf"),
        };
        assert_eq!(
            data.pointer(path).and_then(|v| v.as_str()),
            Some(name),
            "{source:?}: {text}"
        );
    }
}
