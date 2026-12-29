use std::{rc::Rc, sync::Arc, time::Duration};

use crate::{Api, Credentials, Driver, Error, Event, MonMapId, Update, VERSION_CHECK};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::{TcpListener, TcpStream},
    time::timeout,
};

const ROOM: &str = include_str!("../tests/fixtures/room.txt");
const OK: &str = "<msg t='sys'><body action='apiOK' r='0'/></msg>";
const LOGIN: &str = "%xt%loginResponse%-1%true%9%Walker%Welcome%0%";
const MULTI: &str = "%xt%multiLoginWarning%-1%";

async fn listen() -> TcpListener {
    TcpListener::bind("127.0.0.1:0").await.unwrap()
}
fn port(listener: &TcpListener) -> u16 {
    listener.local_addr().unwrap().port()
}
fn credentials() -> Credentials {
    Credentials {
        username: "Walker".into(),
        password: "a & b".into(),
    }
}

async fn request(listener: &TcpListener) -> (TcpStream, String) {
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

async fn respond(mut socket: TcpStream, status: u16, bytes: &[u8]) {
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

async fn grant(http: &TcpListener, tcp: &TcpListener) {
    let (socket, req) = request(http).await;
    assert!(req.starts_with("POST /game/api/login/now HTTP"));
    assert!(req.ends_with("user=Walker&pass=a+%26+b&option=1"));
    let data = serde_json::json!({"login":{"bSuccess":"1","sToken":"offline","iUpgDays":"0"},
    "servers":[{"sName":"Test","sIP":"127.0.0.1","iPort":port(tcp).to_string(),"iMax":0,"iCount":414,"bOnline":1}]});
    respond(socket, 200, data.to_string().as_bytes()).await;
}

type Peer = BufReader<TcpStream>;
async fn read(peer: &mut Peer) -> String {
    let mut data = Vec::new();
    peer.read_until(0, &mut data).await.unwrap();
    assert_eq!(data.pop(), Some(0));
    String::from_utf8(data).unwrap()
}
async fn send(peer: &mut Peer, text: &str) {
    peer.get_mut()
        .write_all(format!("{text}\0").as_bytes())
        .await
        .unwrap();
}

async fn accept(tcp: &TcpListener, version: &str, reply: &str) -> Peer {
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

async fn connect(api: &Api) -> Driver {
    let account = Rc::new(api.login(&credentials()).await.unwrap());
    assert!(!account.servers[0].full());
    assert!(account.member);
    Driver::connect(account, "test").await.unwrap()
}

#[tokio::test]
async fn authentication_rejections_are_terminal_and_network_errors_are_retryable() {
    for (status, body, permanent) in [
        (401, "", true),
        (403, "", true),
        (503, "", false),
        (
            200,
            r#"{"login":{"bSuccess":0,"sMsg":"Wrong password"}}"#,
            true,
        ),
        (200, r#"{"sMsg":"Banned"}"#, true),
    ] {
        let http = listen().await;
        let api = Api::loopback(port(&http));
        let creds = credentials();
        let (result, ()) = tokio::join!(api.login(&creds), async {
            let (stream, _) = request(&http).await;
            respond(stream, status, body.as_bytes()).await
        });
        let error = result.err().unwrap();
        assert_eq!(error.retryable(), !permanent);
    }
}

#[tokio::test]
async fn version_retry_reuses_the_token_and_another_login_ends_the_session() {
    let http = listen().await;
    let tcp = listen().await;
    let api = Api::loopback(port(&http));
    timeout(Duration::from_secs(5), async {
        let (result, ()) = tokio::join!(
            async {
                let driver = connect(&api).await;
                driver.run(|_| {}).await
            },
            async {
                grant(&http, &tcp).await;
                let mut first = accept(
                    &tcp,
                    "5.33",
                    "%xt%loginResponse%-1%0%-1%%Server requires AQW game version 5.40 or higher.%",
                )
                .await;
                assert_eq!(first.read(&mut [0]).await.unwrap(), 0);
                let mut second = accept(&tcp, "5.40", LOGIN).await;
                assert_eq!(read(&mut second).await, "%xt%zm%firstJoin%1%");
                assert_eq!(
                    read(&mut second).await,
                    "%xt%zm%cmd%1%ignoreList%$clearAll%"
                );
                send(&mut second, MULTI).await;
                assert_eq!(second.read(&mut [0]).await.unwrap(), 0);
            }
        );
        assert_eq!(result, Err(Error::MultiLogin));
        assert!(!result.unwrap_err().retryable());
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn entering_a_room_and_loading_the_bank_do_not_wait_for_swf_downloads() {
    let http = listen().await;
    let tcp = listen().await;
    let api = Api::loopback(port(&http));
    timeout(Duration::from_secs(5), async {
        let (map, ()) = tokio::join!(
            async {
                let driver = connect(&api).await;
                let client = driver.client();
                let mut bank = false;
                let mut map = None;
                driver
                    .run(|event| match event {
                        Event::Incoming {
                            update: Update::Ready,
                            ..
                        } => {
                            let mut game = client.borrow_mut();
                            assert!(game.world.ready && game.world.room.map.is_none());
                            game.load_bank().unwrap();
                        }
                        Event::Bank(true) => {
                            let game = client.borrow();
                            assert!(game.world.inventory.bank_loaded);
                            bank = true;
                            game.room("getMapItem", &["42"]).unwrap()
                        }
                        Event::Map(true) => {
                            assert!(bank);
                            map = client.borrow().world.room.map.clone();
                            client.borrow().command(&["goto", "Ally"]).unwrap();
                        }
                        Event::Incoming {
                            update: Update::Door(501),
                            ..
                        } => {
                            assert_eq!(client.borrow().world.me.cell, "Hall");
                            assert_eq!(client.borrow().world.me.pad, "Left");
                            client.borrow_mut().disconnect()
                        }
                        _ => {}
                    })
                    .await
                    .unwrap();
                map.unwrap()
            },
            async {
                grant(&http, &tcp).await;
                let mut peer = accept(&tcp, "5.33", LOGIN).await;
                for _ in 0..2 {
                    read(&mut peer).await;
                }
                let mut lines = ROOM.lines();
                send(&mut peer, lines.next().unwrap()).await;
                assert_eq!(read(&mut peer).await, "%xt%zm%moveToCell%32%Enter%Spawn%");
                assert_eq!(read(&mut peer).await, "%xt%zm%retrieveUserData%32%9%");
                let (download, get) = request(&http).await;
                assert!(get.starts_with("GET /game/gamefiles/maps/forest.swf HTTP"));
                send(&mut peer, lines.next().unwrap()).await;
                assert_eq!(read(&mut peer).await, "%xt%zm%retrieveInventory%32%9%");
                for line in lines.take(3) {
                    send(&mut peer, line).await;
                }
                let (socket, req) = request(&http).await;
                assert!(req.starts_with("POST /game/api/char/bank HTTP"));
                assert!(req.contains("ccid: 192") && req.contains("token: offline"));
                respond(socket, 200, b"[]").await;
                assert_eq!(read(&mut peer).await, "%xt%zm%getMapItem%32%42%");
                respond(download, 200, &crate::map_fixture::map_bytes()).await;
                assert_eq!(read(&mut peer).await, "%xt%zm%cmd%1%goto%Ally%");
                send(&mut peer, "%xt%mtcid%32%501%").await;
                assert_eq!(read(&mut peer).await, "%xt%zm%cmd%1%logout%");
                assert_eq!(peer.read(&mut [0]).await.unwrap(), 0);
            }
        );
        let again = api.clone().map("forest.swf").await.unwrap();
        assert!(Arc::ptr_eq(&map, &again));
    })
    .await
    .unwrap();
}

fn game() -> (
    crate::Client,
    tokio::sync::mpsc::Receiver<crate::actions::Command>,
) {
    let mut w = crate::World::new(9, "Walker");
    let now = std::time::Instant::now();
    for line in ROOM.lines() {
        w.apply(&crate::wire::parse(line).unwrap(), now).unwrap();
    }
    let (tx, rx) = tokio::sync::mpsc::channel(20);
    let (stop, _) = tokio::sync::oneshot::channel();
    (crate::Client::new(w, tx, stop), rx)
}

fn sent(rx: &mut tokio::sync::mpsc::Receiver<crate::actions::Command>) -> String {
    let crate::actions::Command::Write(frame) = rx.try_recv().unwrap() else {
        panic!()
    };
    frame
}

#[test]
fn idle_has_no_deadline_and_one_due_tick_sends_only_the_expired_actions() {
    let (mut client, mut rx) = game();
    let now = std::time::Instant::now();
    client.world.boosts.fill(None);
    client.tick(client.deadline().unwrap()).unwrap();
    assert!(client.world.me.auras.is_empty());
    assert_eq!(client.deadline(), None);
    client.tick(now).unwrap();
    assert_eq!(rx.len(), 0);
    client.jump("Hall", "Left").unwrap();
    assert_eq!(sent(&mut rx), "%xt%zm%moveToCell%32%Hall%Left%");
    client.attack(MonMapId(5), now).unwrap();
    assert_eq!(sent(&mut rx), "%xt%zm%gar%1%1%aa>m:5%wvz%");
    assert!(client.ready(1, now));
    assert_eq!(client.cast(1, None, false, now).unwrap(), 2);
    assert_eq!(sent(&mut rx), "%xt%zm%gar%1%2%a1>m:5%wvz%");
    assert_eq!(client.remaining(1, now), Duration::from_millis(1800));
    assert!(!client.ready(1, now));
    let refusal = crate::wire::parse(
        r#"{"b":{"o":{"cmd":"ct","sara":[{"iRes":0,"actID":1,"actionResult":{"cInf":"p:9"}},{"iRes":0,"actID":2,"actionResult":{"cInf":"p:9"}}]}}}"#,
    )
    .unwrap();
    let update = client.world.apply(&refusal, now).unwrap();
    client.acknowledge(&update);
    let global = Duration::from_millis(1125);
    assert_eq!(client.remaining(1, now), global);
    assert_eq!(client.remaining(2, now), global);
    assert!(client.ready(1, now + global));
    let due = now + Duration::from_millis(1500);
    assert_eq!(client.deadline(), Some(due));
    client.tick(due - Duration::from_millis(1)).unwrap();
    assert_eq!(rx.len(), 0);
    client.tick(due).unwrap();
    assert_eq!(rx.len(), 1);
    assert_eq!(sent(&mut rx), "%xt%zm%gar%1%3%aa>m:5%wvz%");
    client.untarget();
    assert_eq!(client.deadline(), None);
    client.attack(MonMapId(5), due).unwrap();
    assert!(matches!(rx.try_recv(), Ok(crate::actions::Command::Wake)));
    assert!(client.deadline().is_some());
    client.untarget();
    client.world.boosts[crate::Boost::Xp as usize] = Some(due);
    client.tick(due).unwrap();
    assert_eq!(rx.len(), 1);
    assert_eq!(sent(&mut rx), "%xt%zm%serverUseItem%-1%-%xpboost%");
    assert_eq!(client.deadline(), None);
}

#[test]
fn item_actions_send_server_ids_bundle_sizes_and_the_correct_rooms() {
    let (mut client, mut rx) = game();
    let now = std::time::Instant::now();
    let shop = crate::wire::parse(
        r#"{"b":{"o":{"cmd":"loadShop","shopinfo":{"ShopID":2,"items":[
        {"ShopItemID":31,"ItemID":99,"iQty":4,"iStk":16,"iCost":5},
        {"ShopItemID":32,"ItemID":22,"iLvl":10,"sType":"Enhancement","sES":"Weapon","iCost":100}
    ]}}}}"#,
    )
    .unwrap();
    client.world.apply(&shop, now).unwrap();
    client.buy(31, 5).unwrap();
    assert_eq!(client.buy(31, 1), Err(Error::Action));
    client.enhance(401, 32).unwrap();
    client.sell(402, 2).unwrap();
    client.use_item(402).unwrap();
    client.equip(503, false, true).unwrap();
    client.equip(401, true, false).unwrap();
    client.world.inventory.bank.push(crate::Item {
        item_id: 15,
        char_item_id: Some(0),
        ..Default::default()
    });
    client.bank(Some(402), Some(15)).unwrap();
    client.complete(32, -1, false, 3).unwrap();
    assert_eq!(rx.len(), 8);
    for expected in [
        "%xt%zm%buyItem%32%99%2%31%8%",
        "%xt%zm%enhanceItemShop%32%401%22%2%",
        "%xt%zm%sellItem%32%402%2%10002%",
        "%xt%zm%serverUseItem%-1%+%402%",
        "%xt%zm%equipItem%32%503%",
        "%xt%zm%unwearItem%32%Weapon%",
        "%xt%zm%bankSwapInv%32%402%10002%15%0%",
        "%xt%zm%tryQuestComplete%32%32%-1%false%3%wvz%",
    ] {
        assert_eq!(sent(&mut rx), expected);
    }
    assert!(client.join("battleon%fake", "Enter", "Spawn").is_err());
    assert!(client.send("%xt%zm%cmd%1%\0%").is_err());
    assert!(rx.is_empty());
}

#[test]
fn respawn_waits_for_the_server_delay_and_is_cancelled_by_revival() {
    let (mut client, mut rx) = game();
    client.world.boosts.fill(None);
    client.tick(client.deadline().unwrap()).unwrap();
    let now = std::time::Instant::now();
    let kill =
        crate::wire::parse(r#"{"b":{"o":{"cmd":"ct","p":{"Walker":{"intHP":0}}}}}"#).unwrap();
    let live =
        crate::wire::parse(r#"{"b":{"o":{"cmd":"ct","p":{"Walker":{"intHP":12}}}}}"#).unwrap();
    let due = now + Duration::from_secs(10);
    crate::driver::receive(&mut client, &kill, now).unwrap();
    assert_eq!(client.deadline(), Some(due));
    crate::driver::receive(&mut client, &live, now).unwrap();
    assert_eq!(client.deadline(), None);
    crate::driver::receive(&mut client, &kill, now).unwrap();
    let moved =
        crate::wire::parse(r#"{"b":{"o":{"cmd":"moveToArea","areaId":42,"areaName":"town-1"}}}"#)
            .unwrap();
    crate::driver::receive(&mut client, &moved, now).unwrap();
    assert_eq!(sent(&mut rx), "%xt%zm%moveToCell%42%Enter%Spawn%");
    client.tick(due - Duration::from_millis(1)).unwrap();
    assert_eq!(rx.len(), 0);
    client.tick(due).unwrap();
    assert_eq!(rx.len(), 1);
    assert_eq!(sent(&mut rx), "%xt%zm%resPlayerTimed%42%9%");
    assert_eq!(client.deadline(), None);
}

#[test]
fn refused_forced_skills_keep_their_cooldown_until_a_class_change() {
    let (mut client, mut rx) = game();
    let now = std::time::Instant::now();
    client.jump("Hall", "Left").unwrap();
    client.cast(1, Some(MonMapId(5)), false, now).unwrap();
    let one = Duration::from_millis(100);
    client.cast(1, None, true, now + one).unwrap();
    let refusal = crate::wire::parse(
        r#"{"b":{"o":{"cmd":"ct","sara":[{"iRes":0,"actID":2,"actionResult":{"cInf":"p:9"}}]}}}"#,
    )
    .unwrap();
    crate::driver::receive(&mut client, &refusal, now + one).unwrap();
    assert_eq!(client.remaining(1, now + one), Duration::from_millis(1700));
    let skills = crate::wire::parse(ROOM.lines().nth(2).unwrap()).unwrap();
    crate::driver::receive(&mut client, &skills, now + one).unwrap();
    assert!(!client.ready(1, now + one));
    let class =
        crate::wire::parse(r#"{"b":{"o":{"cmd":"updateClass","uid":9,"sClassName":"Rogue"}}}"#)
            .unwrap();
    crate::driver::receive(&mut client, &class, now + one).unwrap();
    crate::driver::receive(&mut client, &skills, now + one).unwrap();
    assert!(client.ready(1, now + one));
    assert_eq!(rx.len(), 3);
    assert!(sent(&mut rx).contains("moveToCell"));
}

#[test]
fn a_transfer_can_select_a_cell_only_on_maps_with_custom_entry() {
    let (mut client, mut rx) = game();
    for kind in [0, 1] {
        client.join("forest", "Hall", "Left").unwrap();
        assert_eq!(sent(&mut rx), "%xt%zm%cmd%32%tfer%Walker%forest%Hall%Left%");
        let area = ROOM.lines().next().unwrap().replace(
            "\"areaId\":32",
            &format!("\"intType\":{kind},\"areaId\":32"),
        );
        crate::driver::receive(
            &mut client,
            &crate::wire::parse(&area).unwrap(),
            std::time::Instant::now(),
        )
        .unwrap();
        if kind == 0 {
            assert_eq!(sent(&mut rx), "%xt%zm%moveToCell%32%Enter%Spawn%")
        } else {
            assert_eq!(sent(&mut rx), "%xt%zm%moveToCell%32%Hall%Left%")
        }
        assert!(rx.is_empty());
    }
}

#[test]
fn a_consumable_is_castable_only_after_its_action_is_confirmed() {
    let (mut client, mut rx) = game();
    let now = std::time::Instant::now();
    client.world.skills.push(crate::Action {
        reference: "i1".into(),
        target: "h".into(),
        unlocked: true,
        ..Default::default()
    });
    client.world.inventory.items.push(crate::Item {
        item_id: 77,
        category: "Item".into(),
        link: "scroll".into(),
        meta: "210".into(),
        quantity: 2,
        ..Default::default()
    });
    client.slot_item(77).unwrap();
    assert_eq!(sent(&mut rx), "%xt%zm%geia%32%scroll%210%77%");
    assert!(!client.ready(5, now));
    assert_eq!(client.slot_item(77), Err(Error::Action));
    let reply = |client: &mut crate::Client, id: i32, accepted: bool| {
        let raw = serde_json::json!({"b":{"o":{"cmd":"seia","iRes":accepted,"o":{"id":id,"tgt":"s","cd":700}}}}).to_string();
        crate::driver::receive(client, &crate::wire::parse(&raw).unwrap(), now).unwrap();
    };
    reply(&mut client, 211, true);
    assert!(!client.ready(5, now));
    reply(&mut client, 210, false);
    assert!(!client.ready(5, now));
    client.slot_item(77).unwrap();
    reply(&mut client, 210, true);
    assert!(client.ready(5, now));
    client.cast(5, None, false, now).unwrap();
    assert!(sent(&mut rx).contains("%geia%"));
    assert!(sent(&mut rx).contains("%i1>p:9%77%"));
}
