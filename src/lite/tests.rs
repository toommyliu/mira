use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use mira_lite::{ApiError, HttpClient, MapCache};
use serde_json::{Value as Json, json};
use tokio::sync::watch;

use super::*;
use crate::{
    automation::packets::{self as packet_capture, Captured},
    bridge::{self, Bridge, BridgeError, EXPORTS, Loader, Value, packets::Sender},
    domain::{
        auth::{self, Credentials},
        bank, drops,
        inventory::{self, ItemQuery},
        player, quests, shops, world,
    },
};

const API_OK: &str = "<msg t='sys'><body action='apiOK' r='0'></body></msg>";
const JOIN_OK: &str = "<msg t='sys'><body action='joinOK' r='0'><uLs r='42'></uLs></body></msg>";
const LOGIN_OK: &str = "%xt%loginResponse%-1%true%7%player1%Welcome%0%sVersion=R0048%5.31%";
const SKILLS_JSON: &str = r#"{"cmd":"sAct","actions":{"active":[
    {"ref":"aa","nam":"Auto Attack","cd":2000,"mp":-10,"tgt":"h","tgtMax":1},
    {"ref":"a1","nam":"Strike","cd":4000,"mp":10,"tgt":"h","tgtMax":2},
    {"ref":"a2","nam":"Shield","cd":4000,"mp":5,"tgt":"s","tgtMax":1},
    {"ref":"i1","nam":"Scroll","cd":4000,"mp":0,"tgt":"h","tgtMax":1,"isOK":true,"ItemID":777}
]}}"#;

#[derive(Default)]
struct StubHttp;

impl HttpClient for StubHttp {
    fn get_bytes(&self, _url: &str) -> Result<Vec<u8>, ApiError> {
        Err(ApiError::Http("stub".into()))
    }

    fn post_form(
        &self,
        _url: &str,
        _headers: &[(&str, &str)],
        _form: &[(&str, &str)],
    ) -> Result<String, ApiError> {
        Err(ApiError::Http("stub".into()))
    }
}

struct MockHttp {
    login_body: String,
    bank_body: String,
    maps: Mutex<HashMap<String, Vec<u8>>>,
}

impl HttpClient for MockHttp {
    fn get_bytes(&self, url: &str) -> Result<Vec<u8>, ApiError> {
        let file = url.rsplit('/').next().unwrap_or_default();
        self.maps
            .lock()
            .unwrap()
            .get(file)
            .cloned()
            .ok_or_else(|| ApiError::Http(format!("missing map {file}")))
    }

    fn post_form(
        &self,
        url: &str,
        _headers: &[(&str, &str)],
        _form: &[(&str, &str)],
    ) -> Result<String, ApiError> {
        if url.contains("/login/now") {
            return Ok(self.login_body.clone());
        }
        if url.contains("/char/bank") {
            return Ok(self.bank_body.clone());
        }
        Err(ApiError::Http(format!("unexpected POST {url}")))
    }
}

struct FakePeer {
    stream: TcpStream,
    buf: Vec<u8>,
}

impl FakePeer {
    fn accept(listener: &TcpListener) -> Self {
        let (stream, _) = listener.accept().unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        Self {
            stream,
            buf: Vec::new(),
        }
    }

    fn recv(&mut self) -> String {
        loop {
            if let Some(pos) = self.buf.iter().position(|&b| b == 0) {
                let raw: Vec<u8> = self.buf.drain(..=pos).collect();
                return String::from_utf8(raw[..pos].to_vec()).unwrap();
            }
            let mut chunk = [0u8; 4096];
            let n = self.stream.read(&mut chunk).unwrap();
            assert!(n > 0, "peer closed before sending frame");
            self.buf.extend_from_slice(&chunk[..n]);
        }
    }

    fn send(&mut self, frame: &str) {
        self.stream.write_all(frame.as_bytes()).unwrap();
        self.stream.write_all(&[0]).unwrap();
        self.stream.flush().unwrap();
    }
}

fn xt_json(o: Json) -> String {
    json!({"t": "xt", "b": {"r": -1, "o": o}}).to_string()
}

fn build_swf_tag(code: u16, payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    if payload.len() < 63 {
        let header = (code << 6) | (payload.len() as u16);
        out.extend_from_slice(&header.to_le_bytes());
    } else {
        let header = (code << 6) | 63;
        out.extend_from_slice(&header.to_le_bytes());
        out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    }
    out.extend_from_slice(payload);
    out
}

fn minimal_map_swf() -> Vec<u8> {
    let mut body = Vec::new();
    body.push(0); // RECT with Nbits = 0
    body.extend_from_slice(&[0, 24]); // 24 fps
    body.extend_from_slice(&2u16.to_le_bytes()); // 2 frames

    // SymbolClass (tag 76): character 1 -> "battleon_fla.Pad_1"
    let mut sym = Vec::new();
    sym.extend_from_slice(&1u16.to_le_bytes());
    sym.extend_from_slice(&1u16.to_le_bytes());
    sym.extend_from_slice(b"battleon_fla.Pad_1\0");
    body.extend_from_slice(&build_swf_tag(76, &sym));

    // Frame 1: label "Enter", place "Spawn" and "Left"
    body.extend_from_slice(&build_swf_tag(43, b"Enter\0"));
    for (depth, name) in [(1u16, "Spawn"), (2u16, "Left")] {
        let mut p = Vec::new();
        p.push(0x22); // has_name | has_character
        p.extend_from_slice(&depth.to_le_bytes());
        p.extend_from_slice(&1u16.to_le_bytes());
        p.extend_from_slice(name.as_bytes());
        p.push(0);
        body.extend_from_slice(&build_swf_tag(26, &p));
    }
    body.extend_from_slice(&build_swf_tag(1, &[])); // ShowFrame

    // Frame 2: label "r2", place "Right"
    body.extend_from_slice(&build_swf_tag(43, b"r2\0"));
    let mut p = Vec::new();
    p.push(0x22);
    p.extend_from_slice(&3u16.to_le_bytes());
    p.extend_from_slice(&1u16.to_le_bytes());
    p.extend_from_slice(b"Right\0");
    body.extend_from_slice(&build_swf_tag(26, &p));
    body.extend_from_slice(&build_swf_tag(1, &[])); // ShowFrame
    body.extend_from_slice(&build_swf_tag(0, &[])); // End

    let total_len = (8 + body.len()) as u32;
    let mut swf = Vec::with_capacity(total_len as usize);
    swf.extend_from_slice(b"FWS");
    swf.push(10);
    swf.extend_from_slice(&total_len.to_le_bytes());
    swf.extend_from_slice(&body);
    assert!(mira_lite::map::read(&swf).is_ok());
    swf
}

#[tokio::test]
async fn every_exported_bridge_callback_is_handled() {
    let (loader, _pump) = LiteLoader::with_http(
        Arc::new(StubHttp),
        "http://127.0.0.1".into(),
        MapCache::new(),
        tokio::runtime::Handle::current(),
    );
    let mut missing = Vec::new();
    for &callback in EXPORTS {
        if matches!(
            loader.call(callback, Vec::new()),
            Err(BridgeError::Unavailable(_))
        ) {
            missing.push(callback);
        }
    }
    assert!(
        missing.is_empty(),
        "unhandled bridge callbacks in LiteLoader: {missing:?}"
    );
}

#[tokio::test]
async fn end_to_end_lite_adapter_serves_domain_capture_and_skua() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let login_body = json!({
        "login": {
            "bSuccess": 1,
            "sToken": "tok-lite-test",
            "unm": "player1",
            "iUpgDays": 10,
            "iAge": 21,
            "iEmailStatus": 5,
            "bCCOnly": 0
        },
        "servers": [{
            "sName": "Local",
            "sIP": "127.0.0.1",
            "iPort": port,
            "iCount": 5,
            "iMax": 1000,
            "bOnline": 1,
            "bUpg": 0,
            "iChat": 2,
            "iLevel": 1
        }]
    })
    .to_string();
    let bank_body = json!([
        {
            "ItemID": 301,
            "CharItemID": 8301,
            "sName": "Bank Blade",
            "iQty": 1,
            "iStk": 1,
            "sType": "Sword",
            "sES": "Weapon",
            "bCoins": 0
        }
    ])
    .to_string();
    let mut maps = HashMap::new();
    maps.insert("battleon.swf".to_owned(), minimal_map_swf());
    let http = Arc::new(MockHttp {
        login_body,
        bank_body,
        maps: Mutex::new(maps),
    });

    let server = thread::spawn(move || {
        let mut peer = FakePeer::accept(&listener);
        assert!(peer.recv().contains("verChk"));
        peer.send(API_OK);
        assert!(peer.recv().contains("login"));
        peer.send(LOGIN_OK);
        assert_eq!(peer.recv(), "%xt%zm%firstJoin%1%");
        assert_eq!(peer.recv(), "%xt%zm%cmd%1%ignoreList%$clearAll%");
        peer.send(&xt_json(json!({
            "cmd": "moveToArea",
            "areaId": 42,
            "areaName": "battleon-1",
            "strMapFileName": "battleon.swf",
            "uoBranch": [
                {"entID": 7, "strUsername": "player1", "strFrame": "Enter", "strPad": "Spawn", "intHP": 950, "intHPMax": 1000, "intMP": 100, "intMPMax": 100, "intLevel": 80}
            ],
            "mondef": [
                {"MonID": 55, "strMonName": "Slime", "sRace": "None"}
            ],
            "monmap": [
                {"MonMapID": 1, "MonID": 55, "strFrame": "Enter", "bRed": 0}
            ],
            "monBranch": [
                {"MonMapID": 1, "MonID": 55, "intHP": 500, "intHPMax": 500, "iLvl": 5, "intState": 1}
            ]
        })));
        peer.send(JOIN_OK);
        peer.send("%xt%server%-1%You joined \"battleon-1\"!%");
        assert_eq!(peer.recv(), "%xt%zm%moveToCell%42%Enter%Spawn%");
        assert_eq!(peer.recv(), "%xt%zm%retrieveUserData%42%7%");
        peer.send(&xt_json(json!({
            "cmd": "initUserData",
            "uid": 7,
            "data": {
                "strUsername": "player1",
                "CharID": 99,
                "intLevel": 80,
                "intGold": 5000,
                "intCoins": 250,
                "iBagSlots": 50,
                "iBankSlots": 30,
                "iHouseSlots": 20,
                "iUpgDays": 10,
                "strClassName": "Paladin",
                "strGender": "M",
                "guild": {"Name": "MiraGuild"}
            }
        })));
        assert_eq!(peer.recv(), "%xt%zm%retrieveInventory%42%7%");
        peer.send(&xt_json(serde_json::from_str(SKILLS_JSON).unwrap()));
        peer.send(&xt_json(json!({
            "cmd": "loadInventoryBig",
            "items": [
                {
                    "ItemID": 101,
                    "CharItemID": 8101,
                    "sName": "Health Potion",
                    "iQty": 3,
                    "iStk": 10,
                    "sType": "Item",
                    "sES": "None",
                    "bCoins": 0
                }
            ],
            "hitems": [],
            "factions": [
                {"FactionID": 10, "sName": "Good", "iRank": 10, "iRep": 302500}
            ],
            "bankCount": 1
        })));
        peer.send(&xt_json(json!({
            "cmd": "dropItem",
            "items": {
                "202": {
                    "ItemID": 202,
                    "sName": "Slime Gel",
                    "iQty": 1,
                    "iStk": 10,
                    "sType": "Resource",
                    "sES": "None",
                    "bCoins": 0
                }
            }
        })));
        peer.send(&xt_json(json!({
            "cmd": "ct",
            "a": [{
                "cmd": "aura+",
                "tInf": "p:7",
                "auras": [{"nam": "Blessing", "dur": 30, "val": 2, "icon": "iib"}]
            }]
        })));

        loop {
            let pkt = peer.recv();
            if pkt.starts_with("%xt%zm%mv%42%") {
                peer.send("%xt%uotls%-1%player1%tx:120,ty:240,sp:8,strFrame:Enter%");
            } else if pkt.starts_with("%xt%zm%moveToCell%42%r2%Right%") {
                peer.send("%xt%uotls%-1%player1%strFrame:r2,strPad:Right,tx:0,ty:0%");
            } else if pkt.starts_with("%xt%zm%getQuests%42%100%") {
                peer.send(&xt_json(json!({
                    "cmd": "getQuests",
                    "quests": {
                        "100": {
                            "QuestID": 100,
                            "sName": "Slime Hunt",
                            "iSlot": -1,
                            "iValue": 0,
                            "turnin": [{"ItemID": 202, "sName": "Slime Gel", "iQty": 1}]
                        }
                    }
                })));
            } else if pkt.starts_with("%xt%zm%acceptQuest%42%100%") {
                peer.send(&xt_json(json!({
                    "cmd": "acceptQuest",
                    "QuestID": 100,
                    "bSuccess": 1
                })));
            } else if pkt.starts_with("%xt%zm%loadShop%42%10%") {
                peer.send(&xt_json(json!({
                    "cmd": "loadShop",
                    "shopinfo": {
                        "ShopID": 10,
                        "sName": "Potions",
                        "items": [{
                            "ShopItemID": 500,
                            "ItemID": 400,
                            "sName": "Mana Vial",
                            "iCost": 100,
                            "iQty": 1,
                            "iStk": 10,
                            "sType": "Item",
                            "sES": "None",
                            "bCoins": 0
                        }]
                    }
                })));
            } else if pkt.starts_with("%xt%zm%buyItem%42%400%10%500%") {
                peer.send(&xt_json(json!({
                    "cmd": "buyItem",
                    "bitSuccess": 1,
                    "ItemID": 400,
                    "CharItemID": 8400,
                    "iQty": 1
                })));
            } else if pkt.starts_with("%xt%zm%getDrop%42%202%") {
                peer.send(&xt_json(json!({
                    "cmd": "getDrop",
                    "ItemID": 202,
                    "CharItemID": 8202,
                    "bSuccess": 1,
                    "iQty": 1,
                    "iQtyNow": 1
                })));
            } else if pkt == "%xt%zm%ping%1%" {
                peer.send("%xt%warning%-1%Pong%");
            } else if pkt == "%xt%zm%cmd%1%logout%" {
                peer.send("<msg t='sys'><body action='logout' r='0'></body></msg>");
                break;
            }
        }
    });

    let local = tokio::task::LocalSet::new();
    local
        .run_until(async move {
            let (loader, pump) = LiteLoader::with_http(
                http,
                "http://127.0.0.1".into(),
                MapCache::new(),
                tokio::runtime::Handle::current(),
            );
            let bridge = Bridge::for_loader(loader.clone());
            let mut dialog = bridge.watch_connection_dialog();
            let (capture_out, capture_in) = packet_capture::pending();
            let (capture_tx, capture_rx) = watch::channel(false);

            tokio::task::spawn_local(pump.run(bridge.clone(), || {}));
            tokio::task::spawn_local(packet_capture::capture(
                bridge.clone(),
                {
                    let bridge = bridge.clone();
                    move || bridge.subscribe(packet_capture::wants)
                },
                capture_rx,
                capture_out,
            ));

            bridge.ready().await;
            let connections =
                bridge.subscribe(|event| matches!(event, bridge::Event::Connection { .. }));

            let outcome = auth::login(
                &bridge,
                &Credentials {
                    username: "player1".into(),
                    password: "secret".into(),
                },
            )
            .await
            .unwrap();
            assert_eq!(outcome, auth::LoginOutcome::ServerSelection);
            let servers = auth::servers(&bridge).unwrap();
            assert_eq!(servers.len(), 1);
            assert_eq!(servers[0].name, "Local");

            auth::connect(&bridge, "Local").await.unwrap();
            assert!(auth::in_game(&bridge).unwrap());
            assert!(!*dialog.borrow_and_update());
            assert_eq!(
                connections.next().await,
                Ok(bridge::Event::Connection {
                    status: "OnConnection".into()
                })
            );

            // Wait for map SWF cells to populate from MockHttp
            for _ in 0..40 {
                if !world::cells(&bridge).unwrap().is_empty() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
            assert_eq!(world::cells(&bridge).unwrap(), vec!["Enter", "r2"]);
            assert_eq!(world::cell_pads(&bridge).unwrap(), vec!["Spawn", "Left"]);
            let here = world::Location {
                map: "battleon".into(),
                room: Some(1),
                house: None,
                cell: "Enter".into(),
                pad: "Spawn".into(),
            };
            let choices = world::jump_choices(&bridge, &here, true)
                .await
                .unwrap()
                .unwrap();
            assert_eq!(choices.cells.unwrap(), vec!["Enter", "r2"]);
            assert_eq!(choices.pads, vec!["Spawn", "Left"]);

            // Player, factions, auras, walk
            let identity = player::identity(&bridge).unwrap().unwrap();
            assert_eq!(identity.name, "player1");
            assert_eq!(identity.guild.as_deref(), Some("MiraGuild"));
            assert_eq!(player::factions(&bridge).unwrap().len(), 1);
            assert!(bridge::player::has_aura(&bridge, "Blessing").unwrap());
            assert!(player::walk_to(&bridge, 120, 240).unwrap());
            for _ in 0..40 {
                if player::position(&bridge).unwrap() == Some((120.0, 240.0)) {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            assert_eq!(player::position(&bridge).unwrap(), Some((120.0, 240.0)));

            // Combat target & skills
            assert!(
                bridge::combat::attack_monster(
                    &bridge,
                    Value::Object([("monsterMapId".into(), Value::Number(1.0))].into()),
                )
                .unwrap()
            );
            assert!(bridge::combat::has_target(&bridge).unwrap());
            assert!(bridge::combat::can_use_skill(&bridge, 1).unwrap());
            assert!(bridge::combat::use_skill(&bridge, "1", None, Some(false)).unwrap());
            bridge::combat::cancel_target(&bridge).unwrap();
            assert!(!bridge::combat::has_target(&bridge).unwrap());

            // Inventory, bank, drops
            assert_eq!(
                inventory::quantity(&bridge, &ItemQuery::ItemId { item_id: 101 }).unwrap(),
                3
            );
            assert!(bank::load(&bridge).await.unwrap());
            let bank_items = bank::items(&bridge).await.unwrap();
            assert_eq!(bank_items.len(), 1);
            assert_eq!(bank_items[0].name(), "Bank Blade");

            assert_eq!(drops::items(&bridge).unwrap().len(), 1);
            assert!(
                drops::accept(
                    &bridge,
                    |wants| bridge.subscribe(wants),
                    &ItemQuery::ItemId { item_id: 202 },
                )
                .await
                .unwrap()
            );
            assert_eq!(
                inventory::quantity(&bridge, &ItemQuery::ItemId { item_id: 202 }).unwrap(),
                1
            );

            // Quests & shops
            let loaded_quests = quests::load_batch(&bridge, &[100], true).await.unwrap();
            assert_eq!(loaded_quests.len(), 1);
            assert!(
                quests::accept(&bridge, |wants| bridge.subscribe(wants), 100, true)
                    .await
                    .unwrap()
            );
            assert_eq!(quests::accepted(&bridge).unwrap().len(), 1);

            assert!(
                shops::load(&bridge, |wants| bridge.subscribe(wants), 10)
                    .await
                    .unwrap()
            );
            let shop = shops::current(&bridge).unwrap().unwrap();
            assert_eq!(shop.items.len(), 1);
            let shop_query = shops::ShopItemQuery::Item(ItemQuery::ItemId { item_id: 400 });
            assert!(shops::can_buy(&bridge, &shop_query, 1).unwrap());
            assert!(
                shops::buy(&bridge, |wants| bridge.subscribe(wants), &shop_query, 1)
                    .await
                    .unwrap()
            );
            assert_eq!(
                inventory::quantity(&bridge, &ItemQuery::ItemId { item_id: 400 }).unwrap(),
                1
            );
            assert_eq!(bridge::player::get_gold(&bridge).unwrap(), 4900);

            // Packet capture gating: while capture is off, server lines are suppressed
            assert!(
                bridge::flash::call_game_function(
                    &bridge,
                    "sfc.sendString",
                    vec![Value::String("%xt%zm%ping%1%".into())],
                )
                .is_ok()
            );
            tokio::time::sleep(Duration::from_millis(50)).await;
            assert!(capture_in.take().captured.is_empty());

            // Turn capture on and confirm both directions are captured
            capture_tx.send(true).unwrap();
            tokio::task::yield_now().await;
            tokio::time::sleep(Duration::from_millis(20)).await;
            bridge::flash::call_game_function(
                &bridge,
                "sfc.sendString",
                vec![Value::String("%xt%zm%ping%1%".into())],
            )
            .unwrap();
            let mut got_client = false;
            let mut got_server = false;
            for _ in 0..40 {
                let batch = capture_in.take();
                for entry in batch.captured {
                    if let Captured::Packet { from, text, .. } = entry {
                        if from == Sender::Client && text == "%xt%zm%ping%1%" {
                            got_client = true;
                        }
                        if from == Sender::Server && text == "%xt%warning%-1%Pong%" {
                            got_server = true;
                        }
                    }
                }
                if got_client && got_server {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            assert!(got_client && got_server);

            // Flash paths & Skua bridge calls
            assert_eq!(
                bridge::flash::get_game_object(&bridge, "world.strMapName").unwrap(),
                Some("\"battleon\"".into())
            );
            assert_eq!(
                bridge::flash::get_game_object(&bridge, "world.myAvatar.pMC.mcChar").unwrap(),
                None
            );
            bridge::flash::send_client_packet(
                &bridge,
                r#"{"t":"xt","b":{"r":-1,"o":{"cmd":"uotls","unm":"player1","o":{"afk":true}}}}"#,
                "json",
            )
            .unwrap();
            for _ in 0..40 {
                if bridge::player::is_afk(&bridge).unwrap() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            assert!(bridge::player::is_afk(&bridge).unwrap());
            assert!(
                bridge::skua::get_aura_snapshots(&bridge, "Self")
                    .unwrap()
                    .unwrap()
                    .contains("Blessing")
            );
            assert!(
                bridge::skua::available_monsters(&bridge)
                    .unwrap()
                    .unwrap()
                    .contains("Slime")
            );

            // Jump cell
            assert!(
                player::jump(&bridge, "r2", Some("Right"), false)
                    .await
                    .unwrap()
            );
            assert_eq!(
                bridge::player::get_cell(&bridge).unwrap().as_deref(),
                Some("r2")
            );

            // Logout & detach
            bridge::auth::logout(&bridge).unwrap();
            assert_eq!(
                connections.next().await,
                Ok(bridge::Event::Connection {
                    status: "OnConnectionLost".into()
                })
            );
            bridge.detach();
            assert!(matches!(
                bridge::player::get_hp(&bridge),
                Err(BridgeError::Stopped)
            ));
            loader.shutdown();
        })
        .await;

    server.join().expect("mock AQW server failed");
}
