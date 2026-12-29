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
    assert!(matches!(
        backend.is_server_selection_shown(),
        Err(BridgeError::Threw { message, .. }) if message == "wrong password"
    ));
    game.login();
    game.serve(game.server.http.reply(
        LOGIN,
        200,
        r#"{"login":{"bSuccess":1,"sToken":"secret"},
            "servers":[{"sName":"Full","sIP":"127.0.0.1","iPort":5588,"bOnline":1,"iCount":10,"iMax":10}]}"#,
    )).await;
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
        "14":{"sName":"Member","bOnce":1,"iSlot":1,"iValue":3}
    }"#,
    )
    .await;
    let b = &game.bridge;
    assert_eq!(
        quests::drop_names(b, &[11], true, true).unwrap(),
        ["Ring", "Ore"]
    );
    assert!(matches!(
        &quests::eligibility(b, &[99, 12, 11, 14]).unwrap()[..],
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
    for (id, max) in [(11, 4), (13, 1), (99, 0)] {
        assert_eq!(bridge::quests::get_max_turn_ins(b, id), Ok(max));
    }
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
        {"ShopItemID":3,"ItemID":5,"sName":"Cap","iCost":130,"iStk":99},
        {"ShopItemID":4,"ItemID":6,"sName":"Staff","bStaff":1}
    ]}"#).await;
    let b = &game.bridge;
    let shop = serde_json::to_value(shops::current(b).unwrap().unwrap()).unwrap();
    assert_eq!(shop["merge"], true);
    assert_eq!(shop["items"][0]["requirements"][0]["name"], "Ore");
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
    assert_eq!(again(), Err(backend.error(ActionError::Pending)));
    peer.expect("%xt%zm%buyItem%42%3%45%1%2%").await;
    game.inject(r#""cmd":"levelUp","intLevel":32"#).await;
    assert_eq!(again(), Err(backend.error(ActionError::Pending)));
    game.clock.advance(10_000);
    game.until(|| match again() {
        Ok(sent) => sent,
        Err(error) => {
            assert_eq!(error, backend.error(ActionError::Pending));
            false
        }
    })
    .await;
    peer.expect("%xt%zm%buyItem%42%3%45%1%2%").await;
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
    assert_eq!(
        backend.load_items(),
        Err(backend.error(ActionError::Pending))
    );
    game.serve(
        game.server
            .http
            .reply(BANK, 200, r#"[{"ItemID":7,"sName":"Ring"}]"#),
    )
    .await;
    game.until(|| backend.is_open().unwrap()).await;
    assert!(backend.open().unwrap());
    assert_eq!(to_json(backend.get_items().unwrap())[0]["name"], "Ring");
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
