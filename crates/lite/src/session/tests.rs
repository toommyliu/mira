use std::collections::{HashMap, VecDeque};
use std::io::{Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use base64::Engine;
use flate2::Compression;
use flate2::write::ZlibEncoder;
use mira_protocol::{AreaId, EntityId, ItemId, MonMapId, QuestId, ShopId, ShopItemId, packet};
use serde_json::{Value, json};

use super::*;
use crate::api::{Account, ApiError, HttpClient, Server, Token};
use crate::aura::Actor;
use crate::combat::Readiness;
use crate::event::{Direction, Event};
use crate::room::CombatState;

const TOKEN: &str = "tok-abc123";
const API_OK: &str = "<msg t='sys'><body action='apiOK' r='0'></body></msg>";
const JOIN_OK: &str = "<msg t='sys'><body action='joinOK' r='0'><uLs r='42'></uLs></body></msg>";
const LOGIN_OK: &str = "%xt%loginResponse%-1%true%7%player1%Welcome%0%sVersion=R0048%5.31%";
const FARM_SKILLS: &str = r#"{"cmd": "sAct", "actions": {"active": [
    {"ref": "aa", "nam": "Auto Attack", "cd": 2000, "mp": -10, "tgt": "h", "tgtMax": 1},
    {"ref": "a1", "nam": "Strike", "cd": 4000, "mp": 10, "tgt": "h", "tgtMax": 2},
    {"ref": "a2", "nam": "Shield", "cd": 4000, "mp": 5, "tgt": "s", "tgtMax": 1},
    {"ref": "a3", "nam": "Meteor", "cd": 4000, "mp": 999, "tgt": "h", "tgtMax": 1},
    {"ref": "a4", "nam": "Ultimate", "cd": 4000, "mp": 0, "tgt": "h", "tgtMax": 1, "isOK": false}
]}}"#;

#[derive(Default)]
struct FakeHttp {
    maps: Mutex<HashMap<String, Vec<u8>>>,
    map_hits: AtomicUsize,
    login_hits: AtomicUsize,
    bank_reply: Mutex<Option<Result<String, String>>>,
    login_replies: Mutex<VecDeque<Result<String, String>>>,
}

impl FakeHttp {
    fn new() -> Arc<FakeHttp> {
        Arc::new(FakeHttp::default())
    }

    fn set_map(&self, file: &str, bytes: Vec<u8>) {
        self.maps.lock().unwrap().insert(file.to_owned(), bytes);
    }

    fn set_bank(&self, body: String) {
        *self.bank_reply.lock().unwrap() = Some(Ok(body));
    }

    fn push_login(&self, body: String) {
        self.login_replies.lock().unwrap().push_back(Ok(body));
    }
}

impl HttpClient for FakeHttp {
    fn get_bytes(&self, url: &str) -> Result<Vec<u8>, ApiError> {
        self.map_hits.fetch_add(1, Ordering::SeqCst);
        let file = url.rsplit('/').next().unwrap_or_default();
        self.maps
            .lock()
            .unwrap()
            .get(file)
            .cloned()
            .ok_or_else(|| ApiError::Parse(format!("missing fixture {file}")))
    }

    fn post_form(
        &self,
        url: &str,
        _headers: &[(&str, &str)],
        _form: &[(&str, &str)],
    ) -> Result<String, ApiError> {
        if url.contains("/char/bank") {
            return match self.bank_reply.lock().unwrap().clone() {
                Some(Ok(body)) => Ok(body),
                Some(Err(msg)) => Err(ApiError::Http(msg)),
                None => Err(ApiError::Http("no bank fixture".into())),
            };
        }
        if url.contains("/login/now") {
            self.login_hits.fetch_add(1, Ordering::SeqCst);
            return match self.login_replies.lock().unwrap().pop_front() {
                Some(Ok(body)) => Ok(body),
                Some(Err(msg)) => Err(ApiError::Http(msg)),
                None => Err(ApiError::Http("no login fixture".into())),
            };
        }
        Err(ApiError::Http(format!("unexpected POST {url}")))
    }
}

struct Peer {
    stream: TcpStream,
    buf: Vec<u8>,
}

impl Peer {
    fn accept(listener: &TcpListener) -> Peer {
        let (stream, _) = listener.accept().unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        Peer {
            stream,
            buf: Vec::new(),
        }
    }

    fn take_frame(&mut self) -> Option<String> {
        let end = self.buf.iter().position(|&b| b == 0)?;
        let frame: Vec<u8> = self.buf.drain(..=end).collect();
        Some(String::from_utf8(frame[..end].to_vec()).unwrap())
    }

    fn recv(&mut self) -> String {
        loop {
            if let Some(frame) = self.take_frame() {
                return frame;
            }
            let mut chunk = [0u8; 4096];
            let n = self.stream.read(&mut chunk).unwrap();
            assert!(n > 0, "the client closed the connection");
            self.buf.extend_from_slice(&chunk[..n]);
        }
    }

    fn expect(&mut self, expected: &str) {
        assert_eq!(self.recv(), expected);
    }

    fn send(&mut self, text: &str) {
        self.send_bytes(text.as_bytes());
    }

    fn send_bytes(&mut self, frame: &[u8]) {
        self.stream.write_all(frame).unwrap();
        self.stream.write_all(&[0]).unwrap();
    }

    fn wait_for_close(&mut self) {
        let mut chunk = [0u8; 4096];
        while self.stream.read(&mut chunk).unwrap() > 0 {}
    }

    fn serve_to_ready(&mut self) {
        self.serve(
            DEFAULT_CLIENT_VERSION,
            TOKEN,
            json!([
                {"ItemID": 100, "CharItemID": 5000, "sName": "Default Sword", "iQty": 1, "iStk": 1,
                 "sType": "Sword", "sES": "Weapon", "bEquip": 1, "EnhID": 5, "EnhLvl": 50, "EnhPID": 9},
                {"ItemID": 101, "CharItemID": 5001, "sName": "Health Potion", "iQty": 5,
                 "iStk": 10, "sType": "Item", "sES": "None", "sLink": "potion", "bEquip": false},
                {"ItemID": 102, "CharItemID": 5002, "sName": "Basic House", "iQty": 1,
                 "iStk": 1, "sType": "House", "sES": "ho", "bHouse": 1, "bEquip": 0},
                {"ItemID": 103, "CharItemID": 5003, "sName": "Raw Blade", "iQty": 1,
                 "iStk": 1, "sType": "Sword", "sES": "Weapon", "bEquip": 0}
            ]),
            json!([]),
            10,
        );
    }

    fn serve(&mut self, version: &str, token: &str, items: Value, hitems: Value, bag_slots: u32) {
        self.expect(&packet::version_check());
        self.send(API_OK);
        self.expect(&packet::login("player1", version, token).unwrap());
        self.send(LOGIN_OK);
        self.expect(&packet::first_join());
        self.expect(&packet::clear_ignore_list());
        self.send(&move_to_area(42, "battleon-1", ""));
        self.send(JOIN_OK);
        self.send("%xt%server%-1%You joined \"battleon-1\"!%");
        self.expect(&packet::move_to_cell(AreaId(42), "Enter", "Spawn").unwrap());
        self.expect(&packet::retrieve_user_data(AreaId(42), EntityId(7)));
        self.expect(&packet::retrieve_user_datas(AreaId(42), &[EntityId(8)]));
        self.send(&json_message(json!({
            "cmd": "initUserData",
            "uid": 7,
            "data": {
                "intLevel": "50", "intGold": 1200, "intCoins": 30, "intExp": 400, "intExpToLevel": 2000,
                "strQuests": format!("00A{}", "0".repeat(97)),
                "iUpgDays": -1, "iCP": 899, "iBagSlots": bag_slots,
                "CharID": "4242", "iBankSlots": 3, "iHouseSlots": 2,
                "strClassName": "Starter",
                "strEmail": "player1@example.com", "strIP": "192.0.2.1"
            }
        })));
        self.expect(&packet::retrieve_inventory(AreaId(42), EntityId(7)));
        self.send(&json_message(json!({"cmd": "sAct", "actions": {"active": [
            {"ref": "aa", "nam": "Auto Attack", "cd": 2000, "mp": -10, "tgt": "h", "tgtMax": 1}
        ]}})));
        self.send(&json_message(json!({"cmd": "stu", "sta": {"$tha": 0.05}})));
        let inventory = json_message(json!({
            "cmd": "loadInventoryBig",
            "items": items,
            "hitems": hitems,
            "bankCount": 1,
            "factions": [{"FactionID": "46", "sName": "Good", "iRep": "1000"}]
        }));
        self.send_bytes(&compress(&inventory));
    }

    fn serve_farm(&mut self) {
        self.serve_to_ready();
        self.send(&json_message(serde_json::from_str(FARM_SKILLS).unwrap()));
        self.send(&json_message(
            json!({"cmd": "stu", "sta": {"$tha": 0.5, "$cmc": 1}}),
        ));
        self.send(&json_message(json!({
            "cmd": "moveToArea", "areaId": 43, "areaName": "farm-1",
            "uoBranch": [{"entID": 7, "strUsername": "player1", "strFrame": "Enter",
                          "intHP": 1000, "intHPMax": 1000, "intMP": 100, "intMPMax": 100}],
            "mondef": [{"MonID": 10, "strMonName": "Mosquito"}, {"MonID": 11, "strMonName": "Frogzard"}],
            "monmap": [
                {"MonMapID": 1, "MonID": 10, "strFrame": "Enter", "bRed": 1},
                {"MonMapID": 2, "MonID": 10, "strFrame": "Enter", "bRed": 0},
                {"MonMapID": 3, "MonID": 11, "strFrame": "r2", "bRed": 0}
            ],
            "monBranch": [
                {"MonMapID": 1, "MonID": 10, "intHP": 500, "intHPMax": 500, "intState": 1},
                {"MonMapID": 2, "MonID": 10, "intHP": 200, "intHPMax": 500, "intState": 1},
                {"MonMapID": 3, "MonID": 11, "intHP": 800, "intHPMax": 800, "intState": 1}
            ]
        })));
        self.send("%xt%server%-1%You joined \"farm-1\"!%");
        self.expect(&packet::move_to_cell(AreaId(43), "Enter", "Spawn").unwrap());
        self.expect(&packet::aggro_mon(AreaId(43), &[MonMapId(1)]));
    }
}

impl Drop for Peer {
    fn drop(&mut self) {
        let _ = self.stream.shutdown(Shutdown::Write);
    }
}

struct Harness {
    session: Handle,
    events: mpsc::Receiver<Event>,
    script: JoinHandle<()>,
}

impl Harness {
    fn start(
        http: Arc<dyn HttpClient>,
        options: Options,
        script: impl FnOnce(TcpListener) + Send + 'static,
    ) -> Harness {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let server = Server {
            name: "Test".into(),
            host: "127.0.0.1".into(),
            port: listener.local_addr().unwrap().port(),
            players: 0,
            capacity: 10,
            online: true,
            members_only: false,
            chat: 0,
            min_level: 0,
        };
        let account = Account {
            username: "player1".into(),
            token: Token::new(TOKEN.into()),
            member: false,
            canned_chat: false,
            age: 18,
            email_status: 5,
            servers: vec![server.clone()],
            api: "https://game.aq.com/game/api".into(),
        };
        let script = thread::spawn(move || script(listener));
        let (session, events) = spawn(http, &account, server, options).unwrap();
        Harness {
            session,
            events,
            script,
        }
    }

    fn finish(self) -> Vec<Event> {
        let events = self.events.iter().collect();
        self.script.join().expect("fake server failed");
        events
    }
}

fn json_message(o: Value) -> String {
    json!({"t": "xt", "b": {"r": -1, "o": o}}).to_string()
}

fn move_to_area(area: i64, name: &str, file: &str) -> String {
    json_message(json!({
        "cmd": "moveToArea",
        "areaId": area,
        "areaName": name,
        "strMapFileName": file,
        "uoBranch": [
            {"entID": 7, "strUsername": "player1", "strFrame": "Enter", "intHP": 950, "intHPMax": 1000},
            {"entID": 8, "strUsername": "player2", "strFrame": "Enter"}
        ]
    }))
}

fn compress(text: &str) -> Vec<u8> {
    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(text.as_bytes()).unwrap();
    let encoded = base64::engine::general_purpose::STANDARD.encode(encoder.finish().unwrap());
    [b"Z".as_slice(), encoded.as_bytes()].concat()
}

fn minimal_map_swf(cells: &[&str]) -> Vec<u8> {
    fn tag(body: &mut Vec<u8>, kind: u16, data: &[u8]) {
        body.extend_from_slice(&((kind << 6) | data.len() as u16).to_le_bytes());
        body.extend_from_slice(data);
    }
    let mut body = vec![0, 0, 24, 1, 0];
    for cell in cells {
        tag(&mut body, 43, &[cell.as_bytes(), &[0]].concat());
        tag(&mut body, 1, &[]);
    }
    body.extend_from_slice(&[0, 0]);
    [
        b"FWS\x0a".as_slice(),
        &((body.len() + 8) as u32).to_le_bytes(),
        &body,
    ]
    .concat()
}

#[test]
fn login_version_retry_runtime_trace_redaction_and_wait_closed() {
    let http = FakeHttp::new();
    let harness = Harness::start(http, Options::default(), |listener| {
        let mut first = Peer::accept(&listener);
        first.expect(&packet::version_check());
        first.send(API_OK);
        first.expect(&packet::login("player1", DEFAULT_CLIENT_VERSION, TOKEN).unwrap());
        first.stream
            .write_all(
                b"%xt%loginResponse%-1%false%-1%%Your client requires AQW game version 5.40.%\0trailing-partial",
            )
            .unwrap();
        drop(first);

        let mut second = Peer::accept(&listener);
        second.serve("5.40", TOKEN, json!([]), json!([]), 5);
        second.expect(&packet::walk(AreaId(42), 100, 200, 8.0).unwrap());
        second.expect(&packet::logout());
        second.send("<msg t='sys'><body action='logout' r='0'></body></msg>");
        second.wait_for_close();
    });

    harness.session.ready().wait().unwrap();
    assert!(!harness.session.is_closed());
    assert!(!harness.session.snapshot().settings.trace_packets);

    harness.session.set_trace_packets(true);
    harness.session.walk(100, 200).wait().unwrap();
    harness.session.logout();
    assert!(harness.session.wait_closed(Duration::from_secs(3)));
    assert!(harness.session.is_closed());

    let events = harness.finish();
    assert!(events.iter().any(|e| matches!(
        e,
        Event::Packet {
            direction: Direction::Out,
            text,
        } if text == "%xt%zm%mv%42%100%200%8%"
    )));
    assert!(events.iter().all(|e| !matches!(
        e,
        Event::Packet { text, .. } if text.contains(TOKEN) || text.contains("player1@example.com")
    )));
    assert!(events.iter().all(|e| !matches!(
        e,
        Event::Phase(Phase::Closed {
            reason: Disconnect::ClientVersion(_)
        })
    )));
    assert!(events.iter().any(|e| matches!(
        e,
        Event::Phase(Phase::Closed {
            reason: Disconnect::LoggedOut
        })
    )));
}

#[test]
fn shared_map_cache_reuses_parsed_map_across_sessions() {
    let http = FakeHttp::new();
    http.set_map("town-Battleon.swf", minimal_map_swf(&["Enter", "r2"]));
    let cache = MapCache::new();

    for _ in 0..2 {
        let options = Options {
            map_cache: Some(cache.clone()),
            ..Options::default()
        };
        let harness = Harness::start(
            Arc::clone(&http) as Arc<dyn HttpClient>,
            options,
            |listener| {
                let mut peer = Peer::accept(&listener);
                peer.expect(&packet::version_check());
                peer.send(API_OK);
                peer.expect(&packet::login("player1", DEFAULT_CLIENT_VERSION, TOKEN).unwrap());
                peer.send(LOGIN_OK);
                peer.expect(&packet::first_join());
                peer.expect(&packet::clear_ignore_list());
                peer.send(&move_to_area(42, "battleon-1", "town-Battleon.swf"));
                peer.send("%xt%server%-1%You joined \"battleon-1\"!%");
                peer.expect(&packet::move_to_cell(AreaId(42), "Enter", "Spawn").unwrap());
                peer.expect(&packet::retrieve_user_data(AreaId(42), EntityId(7)));
                peer.expect(&packet::retrieve_user_datas(AreaId(42), &[EntityId(8)]));
                peer.send(&json_message(json!({
                    "cmd": "initUserData", "uid": 7,
                    "data": {"intLevel": 50, "intGold": 0, "CharID": 1, "iBagSlots": 10}
                })));
                peer.expect(&packet::retrieve_inventory(AreaId(42), EntityId(7)));
                peer.send(&json_message(
                    json!({"cmd": "loadInventoryBig", "items": []}),
                ));
                peer.expect(&packet::logout());
                peer.send("<msg t='sys'><body action='logout' r='0'></body></msg>");
            },
        );
        harness.session.ready().wait().unwrap();
        harness.session.load_cells().wait().unwrap();
        let room = harness.session.snapshot().room.clone().unwrap();
        assert_eq!(room.cells, vec!["Enter", "r2"]);
        harness.session.logout();
        harness.finish();
    }
    assert_eq!(http.map_hits.load(Ordering::SeqCst), 1);
}

#[test]
fn combat_settles_sara_extends_counters_and_restores_respawned_monsters() {
    let http = FakeHttp::new();
    let harness = Harness::start(http, Options::default(), |listener| {
        let mut peer = Peer::accept(&listener);
        peer.serve_farm();
        peer.expect(
            &packet::gar(
                0,
                "a1",
                &[Aim::Monster(MonMapId(1)), Aim::Monster(MonMapId(2))],
            )
            .unwrap(),
        );
        peer.send(&json_message(json!({
            "cmd": "ct",
            "m": {"1": {"intHP": 0, "intState": 0}},
            "sara": [{"iRes": 1, "actionResult": {"actID": 0, "cInf": "p:7", "tInf": "m:1", "hp": 100}}],
            "anims": [{"cInf": "m:2", "msg": ["Mosquito prepares a Counter Attack!"]}],
        })));
        peer.send("%xt%respawnMon%-1%1%");
        peer.expect(&packet::aggro_mon(AreaId(43), &[MonMapId(1)]));
        peer.expect(&packet::move_to_cell(AreaId(43), "r2", "Left").unwrap());
        peer.expect(&packet::logout());
        peer.send("<msg t='sys'><body action='logout' r='0'></body></msg>");
    });

    harness.session.ready().wait().unwrap();
    while harness
        .session
        .snapshot()
        .room
        .as_ref()
        .is_none_or(|r| r.name != "farm-1")
    {
        thread::sleep(Duration::from_millis(5));
    }
    harness.session.set_counter_hold(CounterHold::Attacks);
    harness
        .session
        .use_skill("a1", Some(Aim::Monster(MonMapId(1))))
        .wait()
        .unwrap();
    harness.session.sync().wait().unwrap();

    let world = harness.session.snapshot();
    let room = world.room.as_ref().unwrap();
    let m1 = room.monster(MonMapId(1)).unwrap();
    assert!(m1.alive());
    assert_eq!(m1.hp, 500);
    let m2 = room.monster(MonMapId(2)).unwrap();
    assert!(m2.countering(Instant::now()));

    harness.session.move_to_cell("r2", "Left").wait().unwrap();
    assert_eq!(harness.session.snapshot().target, None);
    harness.session.logout();
    let events = harness.finish();
    assert!(events.iter().any(|e| matches!(
        e,
        Event::CounterStarted {
            monster: MonMapId(2)
        }
    )));
}

#[test]
fn equip_allows_unenhanced_house_and_preserves_consumable_across_class_change() {
    let http = FakeHttp::new();
    let harness = Harness::start(http, Options::default(), |listener| {
        let mut peer = Peer::accept(&listener);
        peer.serve_to_ready();
        peer.expect(&packet::equip_item(AreaId(42), ItemId(102)));
        peer.send(&json_message(json!({
            "cmd": "equipItem", "uid": 7, "ItemID": 102
        })));
        peer.expect(&packet::geia(AreaId(42), "potion", "", ItemId(101)).unwrap());
        peer.send(&json_message(json!({
            "cmd": "seia", "iRes": 1,
            "o": {"cd": 3000, "mp": 0, "tgt": "s", "tgtMax": 1}
        })));
        peer.send(&json_message(json!({
            "cmd": "updateClass", "uid": 7, "sClassName": "Paladin", "iCP": 1200
        })));
        peer.send(&json_message(json!({
            "cmd": "sAct", "actions": {"active": [
                {"ref": "aa", "nam": "Auto Attack", "cd": 2000, "mp": 0, "tgt": "h", "tgtMax": 1},
                {"ref": "i1", "nam": "Placeholder", "cd": 9999, "mp": 0, "tgt": "s", "tgtMax": 1}
            ]}
        })));
        peer.send(&json_message(json!({
            "cmd": "enhanceItemLocal", "ItemID": 103, "EnhID": 9, "EnhPID": 9, "EnhLvl": 50
        })));
        peer.send(&json_message(json!({
            "cmd": "wearItem", "uid": 7, "ItemID": 100, "success": false
        })));
        peer.expect(&packet::logout());
        peer.send("<msg t='sys'><body action='logout' r='0'></body></msg>");
    });

    harness.session.ready().wait().unwrap();
    assert!(matches!(
        harness.session.equip(ItemId(103)).wait(),
        Err(ActionError::Unusable(_))
    ));
    harness.session.equip(ItemId(102)).wait().unwrap();
    harness.session.equip(ItemId(101)).wait().unwrap();
    harness.session.sync().wait().unwrap();

    while harness
        .session
        .snapshot()
        .inventory
        .iter()
        .find(|i| i.id == ItemId(103))
        .and_then(|i| i.enhancement.as_ref())
        .is_none()
    {
        thread::sleep(Duration::from_millis(5));
    }

    let world = harness.session.snapshot();
    let me = world.me.as_ref().unwrap();
    assert_eq!(me.class_name, "Paladin");
    let item_skill = me.skills.iter().find(|s| s.slot == "i1").unwrap();
    assert_eq!(item_skill.cooldown_ms, 3000);
    assert_eq!(world.readiness.get("i1"), Some(&Readiness::Ready));
    assert!(
        !world
            .inventory
            .iter()
            .find(|i| i.id == ItemId(100))
            .unwrap()
            .worn
    );

    harness.session.logout();
    harness.finish();
}

#[test]
fn shops_send_default_bundle_without_qty_and_handle_sell_refusal() {
    let http = FakeHttp::new();
    let harness = Harness::start(http, Options::default(), |listener| {
        let mut peer = Peer::accept(&listener);
        peer.serve_to_ready();
        peer.expect(&packet::load_shop(AreaId(42), ShopId(10)));
        peer.send(&json_message(json!({
            "cmd": "loadShop",
            "shopinfo": {
                "ShopID": 10, "sName": "General", "Location": "Menu",
                "items": [{
                    "ShopItemID": 20, "ItemID": 200, "sName": "Tonic", "iQty": 1, "iStk": 10,
                    "iCost": 100, "sType": "Item", "sES": "None"
                }]
            }
        })));
        peer.expect(&packet::buy_item(
            AreaId(42),
            ItemId(200),
            ShopId(10),
            ShopItemId(20),
            None,
        ));
        peer.send(&json_message(json!({
            "cmd": "buyItem", "bitSuccess": 1, "ItemID": 200, "CharItemID": 7000, "iQty": 1
        })));
        peer.expect(&packet::buy_item(
            AreaId(42),
            ItemId(200),
            ShopId(10),
            ShopItemId(20),
            Some(2),
        ));
        peer.send(&json_message(json!({
            "cmd": "buyItem", "bitSuccess": 1, "ItemID": 200, "CharItemID": 7000, "iQty": 2
        })));
        peer.expect(&packet::sell_item(
            AreaId(42),
            ItemId(200),
            1,
            mira_protocol::CharItemId(7000),
        ));
        peer.send(&json_message(json!({
            "cmd": "sellItem", "bSuccess": 0, "CharItemID": 7000, "iQty": 1, "intAmount": 25
        })));
        peer.expect(&packet::logout());
        peer.send("<msg t='sys'><body action='logout' r='0'></body></msg>");
    });

    harness.session.ready().wait().unwrap();
    harness.session.load_shop(ShopId(10)).wait().unwrap();
    harness.session.buy(ShopItemId(20), 1).wait().unwrap();
    harness.session.buy(ShopItemId(20), 2).wait().unwrap();
    assert_eq!(harness.session.snapshot().me.as_ref().unwrap().gold, 900);
    assert_eq!(
        harness
            .session
            .snapshot()
            .inventory
            .iter()
            .find(|i| i.id == ItemId(200))
            .unwrap()
            .qty,
        3
    );
    assert!(matches!(
        harness.session.sell(ItemId(200), 1).wait(),
        Err(ActionError::Refused(_))
    ));
    assert_eq!(harness.session.snapshot().me.as_ref().unwrap().gold, 900);

    harness.session.logout();
    harness.finish();
}

#[test]
fn bank_loads_via_http_and_moves_items_and_quests_validate_turn_ins() {
    let http = FakeHttp::new();
    http.set_bank(
        json!([{"ItemID": 300, "CharItemID": 8000, "sName": "Bank Gem", "iQty": 2, "iStk": 10,
                "sType": "Item", "sES": "None"}])
        .to_string(),
    );
    let harness = Harness::start(http, Options::default(), |listener| {
        let mut peer = Peer::accept(&listener);
        peer.serve_to_ready();
        peer.expect(&packet::bank_to_inv(
            AreaId(42),
            ItemId(300),
            mira_protocol::CharItemId(8000),
        ));
        peer.send(&json_message(json!({"cmd": "bankToInv", "ItemID": 300})));
        peer.expect(&packet::get_quests(AreaId(42), &[QuestId(55)]));
        peer.send(&json_message(json!({
            "cmd": "getQuests",
            "quests": {"55": {
                "QuestID": 55, "sName": "Gem Hunt", "iSlot": -1, "iValue": 0,
                "turnin": [{"ItemID": 300, "sName": "Bank Gem", "iQty": 2}],
                "reward": [{"ItemID": 301, "sName": "Prize", "iQty": 1, "iType": 2}]
            }}
        })));
        peer.expect(&packet::accept_quest(AreaId(42), QuestId(55)));
        peer.send(&json_message(
            json!({"cmd": "acceptQuest", "QuestID": 55, "bSuccess": 1}),
        ));
        peer.expect(&packet::try_quest_complete(
            AreaId(42),
            QuestId(55),
            Some(ItemId(301)),
            1,
        ));
        peer.send(&json_message(
            json!({"cmd": "ccqr", "QuestID": 55, "bSuccess": 1}),
        ));
        peer.expect(&packet::logout());
        peer.send("<msg t='sys'><body action='logout' r='0'></body></msg>");
    });

    harness.session.ready().wait().unwrap();
    harness.session.withdraw(ItemId(300)).wait().unwrap();
    assert!(
        harness
            .session
            .snapshot()
            .inventory
            .iter()
            .any(|i| i.id == ItemId(300))
    );

    harness.session.accept_quest(QuestId(55)).wait().unwrap();
    assert!(matches!(
        harness.session.complete_quest(QuestId(55), None, 1).wait(),
        Err(ActionError::Unusable(_))
    ));
    harness
        .session
        .complete_quest(QuestId(55), Some(ItemId(301)), 1)
        .wait()
        .unwrap();
    assert!(
        !harness
            .session
            .snapshot()
            .accepted_quests
            .contains(&QuestId(55))
    );

    harness.session.logout();
    let events = harness.finish();
    assert!(
        events
            .iter()
            .any(|e| matches!(e, Event::QuestCompleted { id: QuestId(55) }))
    );
}

#[test]
fn reconnects_via_injected_http_and_invalidates_stale_epoch_requests() {
    let http = FakeHttp::new();
    let http_for_server = Arc::clone(&http);
    let options = Options {
        reconnect: Some(Reconnect {
            password: "secret".into(),
            delay: Duration::from_millis(80),
            attempts: Some(2),
        }),
        ..Options::default()
    };
    let harness = Harness::start(http, options, move |listener| {
        let port = listener.local_addr().unwrap().port();
        http_for_server.push_login(
            json!({
                "login": {"bSuccess": 1, "sToken": "tok-second", "iUpgDays": -1},
                "servers": [{"sName": "Test", "sIP": "127.0.0.1", "iPort": port, "bOnline": 1}]
            })
            .to_string(),
        );
        let mut first = Peer::accept(&listener);
        first.serve_to_ready();
        first.expect(&packet::walk(AreaId(42), 50, 50, 8.0).unwrap());
        drop(first);

        let mut second = Peer::accept(&listener);
        second.serve(
            DEFAULT_CLIENT_VERSION,
            "tok-second",
            json!([]),
            json!([]),
            5,
        );
        second.expect(&packet::logout());
        second.send("<msg t='sys'><body action='logout' r='0'></body></msg>");
    });

    harness.session.ready().wait().unwrap();
    harness.session.walk(50, 50).wait().unwrap();
    while !matches!(harness.session.snapshot().phase, Phase::Reconnecting { .. }) {
        thread::sleep(Duration::from_millis(5));
    }
    let stale_err = harness.session.walk(10, 10).wait().unwrap_err();
    assert!(matches!(stale_err, ActionError::Closed(_)));

    while harness.session.snapshot().phase != Phase::Ready {
        thread::sleep(Duration::from_millis(5));
    }
    harness.session.ready().wait().unwrap();
    harness.session.logout();
    let events = harness.finish();
    assert!(
        events
            .iter()
            .any(|e| matches!(e, Event::Phase(Phase::Reconnecting { attempt: 1, .. })))
    );
}

#[test]
fn xt_and_json_uotls_updates_apply_consistently() {
    let http = FakeHttp::new();
    let harness = Harness::start(http, Options::default(), |listener| {
        let mut peer = Peer::accept(&listener);
        peer.serve_to_ready();
        peer.send("%xt%uotls%-1%player1%intHP:0,intState:0,afk:true%");
        peer.send(&json_message(json!({
            "cmd": "uotls",
            "unm": "player2",
            "o": {"strFrame": "r2", "strPad": "Right", "afk": true, "intLevel": 40}
        })));
        peer.expect(&packet::logout());
        peer.send("<msg t='sys'><body action='logout' r='0'></body></msg>");
    });

    harness.session.ready().wait().unwrap();
    while !harness.session.snapshot().me.as_ref().unwrap().away {
        thread::sleep(Duration::from_millis(5));
    }
    while harness
        .session
        .snapshot()
        .room
        .as_ref()
        .unwrap()
        .players
        .iter()
        .find(|p| p.name == "player2")
        .is_none_or(|p| p.cell.as_deref() != Some("r2"))
    {
        thread::sleep(Duration::from_millis(5));
    }
    let world = harness.session.snapshot();
    assert_eq!(world.me.as_ref().unwrap().state, CombatState::Dead);
    assert_eq!(world.me.as_ref().unwrap().hp, 0);
    let peer = world
        .room
        .as_ref()
        .unwrap()
        .players
        .iter()
        .find(|p| p.name == "player2")
        .unwrap();
    assert!(peer.away);
    assert_eq!(peer.level, 40);
    assert_eq!(peer.pad.as_deref(), Some("Right"));

    harness.session.logout();
    let events = harness.finish();
    assert!(events.iter().any(|e| matches!(e, Event::Died)));
    assert!(
        events
            .iter()
            .any(|e| matches!(e, Event::AwayChanged { away: true }))
    );
    assert!(events.iter().any(|e| matches!(
        e,
        Event::PlayerJumped { name, cell, pad } if name == "player2" && cell == "r2" && pad == "Right"
    )));
}

#[test]
fn multi_target_aura_and_disabling_expiry_update_all_actors() {
    let http = FakeHttp::new();
    let harness = Harness::start(http, Options::default(), |listener| {
        let mut peer = Peer::accept(&listener);
        peer.serve_to_ready();
        peer.send(&json_message(json!({
            "cmd": "aura+",
            "tInf": "p:7,p:8",
            "cInf": "p:7",
            "auras": [{"nam": "Blessing", "dur": 10, "isNew": true}]
        })));
        peer.send(&json_message(json!({
            "cmd": "addItems",
            "items": {"900": {"sName": "Temp Dust", "iQty": 1, "iQtyNow": 1, "bTemp": 1}}
        })));
        peer.send(&json_message(json!({
            "cmd": "addItems",
            "items": {"900": {"sName": "Temp Dust", "iQty": 2, "iQtyNow": 1, "bTemp": 1}}
        })));
        peer.expect(&packet::logout());
        peer.send("<msg t='sys'><body action='logout' r='0'></body></msg>");
    });

    harness.session.ready().wait().unwrap();
    while harness
        .session
        .snapshot()
        .me
        .as_ref()
        .unwrap()
        .auras
        .active
        .is_empty()
        || harness
            .session
            .snapshot()
            .temp
            .first()
            .is_none_or(|item| item.qty < 3)
    {
        thread::sleep(Duration::from_millis(5));
    }
    let world = harness.session.snapshot();
    assert_eq!(world.me.as_ref().unwrap().auras.active[0].name, "Blessing");
    let peer = world
        .room
        .as_ref()
        .unwrap()
        .players
        .iter()
        .find(|p| p.eid == EntityId(8))
        .unwrap();
    assert_eq!(peer.auras.active[0].name, "Blessing");

    harness.session.logout();
    let events = harness.finish();
    assert!(events.iter().any(|e| matches!(
        e,
        Event::AuraAdded {
            on: Actor::Player(EntityId(7)),
            name,
            ..
        } if name == "Blessing"
    )));
    assert!(events.iter().any(|e| matches!(
        e,
        Event::AuraAdded {
            on: Actor::Player(EntityId(8)),
            name,
            ..
        } if name == "Blessing"
    )));
    assert!(events.iter().any(|e| matches!(
        e,
        Event::ItemReceived {
            id: ItemId(900),
            qty: 3,
            place: crate::event::Place::Temp,
        }
    )));
}

#[test]
fn disabling_auto_relogin_during_reconnecting_closes_without_relogging() {
    let http = FakeHttp::new();
    let options = Options {
        reconnect: Some(Reconnect {
            password: "secret".into(),
            delay: Duration::from_secs(5),
            attempts: Some(3),
        }),
        ..Options::default()
    };
    let harness = Harness::start(
        Arc::clone(&http) as Arc<dyn HttpClient>,
        options,
        |listener| {
            let mut first = Peer::accept(&listener);
            first.serve_to_ready();
            first.expect(&packet::walk(AreaId(42), 50, 50, 8.0).unwrap());
            drop(first);
        },
    );

    harness.session.ready().wait().unwrap();
    harness.session.walk(50, 50).wait().unwrap();
    while !matches!(harness.session.snapshot().phase, Phase::Reconnecting { .. }) {
        thread::sleep(Duration::from_millis(5));
    }
    harness.session.set_auto_relogin(false);
    assert!(harness.session.wait_closed(Duration::from_secs(2)));
    assert!(matches!(
        harness.session.snapshot().phase,
        Phase::Closed {
            reason: Disconnect::ConnectionLost(_)
        }
    ));
    let events = harness.finish();
    assert_eq!(http.login_hits.load(Ordering::SeqCst), 0);
    assert!(events.iter().any(|e| matches!(
        e,
        Event::Phase(Phase::Closed {
            reason: Disconnect::ConnectionLost(_)
        })
    )));
}

#[test]
fn late_buy_reply_still_updates_gold_and_inventory() {
    let http = FakeHttp::new();
    let (sent_tx, sent_rx) = mpsc::channel();
    let (reply_tx, reply_rx) = mpsc::channel();
    let harness = Harness::start(http, Options::default(), move |listener| {
        let mut peer = Peer::accept(&listener);
        peer.serve_to_ready();
        peer.expect(&packet::load_shop(AreaId(42), ShopId(10)));
        peer.send(&json_message(json!({
            "cmd": "loadShop",
            "shopinfo": {
                "ShopID": 10,
                "sName": "Potions",
                "items": [{
                    "ShopItemID": 500,
                    "ItemID": 400,
                    "sName": "Late Potion",
                    "iCost": 250,
                    "iQty": 1,
                    "iStk": 10,
                    "sType": "Item",
                    "sES": "None",
                    "bCoins": 0
                }]
            }
        })));
        peer.expect(&packet::buy_item(
            AreaId(42),
            ItemId(400),
            ShopId(10),
            ShopItemId(500),
            None,
        ));
        sent_tx.send(()).unwrap();
        reply_rx.recv().unwrap();
        peer.send(&json_message(json!({
            "cmd": "buyItem",
            "bitSuccess": 1,
            "ItemID": 400,
            "CharItemID": 9400,
            "iQty": 1
        })));
        peer.expect(&packet::logout());
        peer.send("<msg t='sys'><body action='logout' r='0'></body></msg>");
    });

    harness.session.ready().wait().unwrap();
    harness.session.load_shop(ShopId(10)).wait().unwrap();
    let buy = harness.session.buy(ShopItemId(500), 1);
    sent_rx.recv().unwrap();
    harness.session.cancel(buy.id());
    assert!(matches!(buy.wait(), Err(ActionError::Cancelled)));

    reply_tx.send(()).unwrap();
    while !harness
        .session
        .snapshot()
        .inventory
        .iter()
        .any(|i| i.id == ItemId(400))
    {
        thread::sleep(Duration::from_millis(5));
    }
    let world = harness.session.snapshot();
    assert_eq!(world.me.as_ref().unwrap().gold, 950);
    let bought = world
        .inventory
        .iter()
        .find(|i| i.id == ItemId(400))
        .unwrap();
    assert_eq!(bought.qty, 1);

    harness.session.logout();
    let events = harness.finish();
    assert!(events.iter().any(|e| matches!(
        e,
        Event::ItemBought {
            char_item_id: mira_protocol::CharItemId(9400)
        }
    )));
    assert!(events.iter().any(|e| matches!(
        e,
        Event::ItemChanged {
            id: ItemId(400),
            qty: 1,
            place: crate::event::Place::Inventory,
            ..
        }
    )));
}

#[test]
fn bank_bound_rewards_before_bank_load_keep_bank_count_accurate() {
    let http = FakeHttp::new();
    http.set_bank(
        json!([
            {"ItemID": 700, "CharItemID": 9700, "sName": "Bank Trophy", "iQty": 2, "iStk": 10,
             "sType": "Resource", "sES": "None", "bCoins": 0},
            {"ItemID": 701, "CharItemID": 9701, "sName": "Old Shield", "iQty": 1, "iStk": 1,
             "sType": "Armor", "sES": "co", "bCoins": 0},
            {"ItemID": 702, "CharItemID": 9702, "sName": "Iron Helm", "iQty": 1, "iStk": 1,
             "sType": "Helm", "sES": "he", "bCoins": 0},
            {"ItemID": 703, "CharItemID": 9703, "sName": "AC Cape", "iQty": 1, "iStk": 1,
             "sType": "Cape", "sES": "ba", "bCoins": 1}
        ])
        .to_string(),
    );
    let harness = Harness::start(http, Options::default(), |listener| {
        let mut peer = Peer::accept(&listener);
        peer.serve_to_ready();
        peer.send(&json_message(json!({
            "cmd": "addItems",
            "items": {
                "700": {
                    "ItemID": 700,
                    "CharItemID": 9700,
                    "sName": "Bank Trophy",
                    "iQty": 1,
                    "iQtyNow": 1,
                    "bBank": 1,
                    "bCoins": 0
                }
            }
        })));
        peer.send(&json_message(json!({
            "cmd": "addItems",
            "items": {
                "700": {
                    "ItemID": 700,
                    "CharItemID": 9700,
                    "sName": "Bank Trophy",
                    "iQty": 1,
                    "iQtyNow": 2,
                    "bBank": 1,
                    "bCoins": 0
                }
            }
        })));
        peer.send("%xt%uotls%-1%player1%afk:true%");
        peer.expect(&packet::logout());
        peer.send("<msg t='sys'><body action='logout' r='0'></body></msg>");
    });

    harness.session.ready().wait().unwrap();
    while !harness.session.snapshot().me.as_ref().unwrap().away {
        thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(
        harness.session.snapshot().me.as_ref().unwrap().bank_count,
        2
    );

    harness.session.load_bank().wait().unwrap();
    let world = harness.session.snapshot();
    assert_eq!(world.me.as_ref().unwrap().bank_count, 3);
    assert_eq!(world.bank.as_ref().unwrap().len(), 4);

    harness.session.logout();
    let events = harness.finish();
    assert!(events.iter().any(|e| matches!(
        e,
        Event::ItemReceived {
            id: ItemId(700),
            qty: 2,
            place: crate::event::Place::Bank,
        }
    )));
}

#[test]
fn unidentified_buy_reply_matches_active_purchase_over_expired_one() {
    let server = Server {
        name: "Local".into(),
        host: "127.0.0.1".into(),
        port: 5588,
        online: true,
        players: 1,
        capacity: 1000,
        members_only: false,
        chat: 2,
        min_level: 1,
    };
    let account = Account {
        username: "player1".into(),
        token: Token::new(TOKEN.into()),
        member: false,
        canned_chat: false,
        age: 18,
        email_status: 5,
        servers: vec![server.clone()],
        api: "https://game.aq.com/game/api".into(),
    };
    let (mut session, _handle, _events, _) =
        Session::build(FakeHttp::new(), &account, server, Options::default()).unwrap();
    session.phase = Phase::Ready;
    session.room = Some(Arc::new(crate::room::Room {
        area: AreaId(42),
        name: "battleon-1".into(),
        map_name: "battleon".into(),
        file: String::new(),
        cells: Vec::new(),
        cells_loaded: true,
        cell: "Enter".into(),
        pad: "Spawn".into(),
        x: 0,
        y: 0,
        players: Vec::new(),
        monsters: Vec::new(),
        zone: None,
        house_owner: None,
        spawn_point: ("Enter".into(), "Spawn".into()),
        kill_locks: Default::default(),
        kills: 0,
    }));
    let me = crate::player::Me {
        gold: 1000,
        bag_slots: 40,
        ..Default::default()
    };
    session.character = Some(Arc::new(me));
    session.shop = Some(Arc::new(
        serde_json::from_value(json!({
            "ShopID": 10,
            "sName": "Potions",
            "items": [
                {
                    "ShopItemID": 500,
                    "ItemID": 400,
                    "sName": "Old Sword",
                    "iCost": 250,
                    "iQty": 1,
                    "iStk": 10,
                    "sType": "Sword",
                    "sES": "Weapon",
                    "bCoins": 0
                },
                {
                    "ShopItemID": 501,
                    "ItemID": 401,
                    "sName": "New Potion",
                    "iCost": 50,
                    "iQty": 1,
                    "iStk": 10,
                    "sType": "Item",
                    "sES": "None",
                    "bCoins": 0
                }
            ]
        }))
        .unwrap(),
    ));

    let t0 = Instant::now() - crate::REPLY_TIMEOUT - Duration::from_secs(5);
    let (tx_a, rx_a) = mpsc::sync_channel(1);
    let op_a = Op::Trade {
        reply: Reply {
            id: ActionId(1),
            tx: Some(tx_a),
        },
        trade: shops::Trade::Buy {
            listing: ShopItemId(500),
            qty: 1,
        },
        stage: shops::TradeStage::Waiting { wake: None },
    };
    session.current = session.step(op_a, t0);
    assert!(session.current.is_some());

    let t1 = t0 + crate::REPLY_TIMEOUT;
    let timed_out = session.current.take().unwrap();
    session.current = session.step(timed_out, t1);
    assert!(session.current.is_none());
    session.publish();
    assert!(matches!(
        rx_a.try_recv().unwrap(),
        Err(ActionError::NoReply)
    ));

    let t2 = t1 + Duration::from_secs(2);
    let (tx_b, rx_b) = mpsc::sync_channel(1);
    let op_b = Op::Trade {
        reply: Reply {
            id: ActionId(2),
            tx: Some(tx_b),
        },
        trade: shops::Trade::Buy {
            listing: ShopItemId(501),
            qty: 1,
        },
        stage: shops::TradeStage::Waiting { wake: None },
    };
    session.current = session.step(op_b, t2);
    assert!(session.current.is_some());

    session.on_bought(
        serde_json::from_value(json!({
            "bitSuccess": 1,
            "CharItemID": 9401,
            "iQty": 1
        }))
        .unwrap(),
    );
    session.publish();
    assert!(rx_b.try_recv().unwrap().is_ok());
    assert_eq!(session.character.as_ref().unwrap().gold, 950);
    assert!(session.inventory.items.iter().any(|i| i.id == ItemId(401)));
    assert!(!session.inventory.items.iter().any(|i| i.id == ItemId(400)));

    session.on_bought(
        serde_json::from_value(json!({
            "bitSuccess": 1,
            "ItemID": 400,
            "CharItemID": 9400,
            "iQty": 1
        }))
        .unwrap(),
    );
    assert_eq!(session.character.as_ref().unwrap().gold, 700);
    assert!(session.inventory.items.iter().any(|i| i.id == ItemId(400)));

    let t3 = t2 + Duration::from_secs(2);
    for (idx, listing) in [(3, ShopItemId(500)), (4, ShopItemId(501))] {
        let (tx, _rx) = mpsc::sync_channel(1);
        let op = Op::Trade {
            reply: Reply {
                id: ActionId(idx),
                tx: Some(tx),
            },
            trade: shops::Trade::Buy { listing, qty: 1 },
            stage: shops::TradeStage::Waiting { wake: None },
        };
        let sent_at = t3 + Duration::from_secs(idx * 2);
        let in_flight = session.step(op, sent_at).unwrap();
        assert!(
            session
                .step(in_flight, sent_at + crate::REPLY_TIMEOUT)
                .is_none()
        );
    }
    let before_gold = session.character.as_ref().unwrap().gold;
    let before_qty: u32 = session.inventory.items.iter().map(|i| i.qty).sum();
    session.on_bought(
        serde_json::from_value(json!({
            "bitSuccess": 1,
            "CharItemID": 9999,
            "iQty": 1
        }))
        .unwrap(),
    );
    assert_eq!(session.character.as_ref().unwrap().gold, before_gold);
    assert_eq!(
        session.inventory.items.iter().map(|i| i.qty).sum::<u32>(),
        before_qty
    );
}
