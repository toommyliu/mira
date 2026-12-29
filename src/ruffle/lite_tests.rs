use crate::scripting::{ToPlayer, lite_tests as scripts};
use crate::{
    army::Armies,
    automation::{packets, sign_in::ConnectionStatus},
    domain::roster::Roster,
    net::PlayerNetwork,
    ruffle::{Msg, Output, PlayerLaunch, Runtime, shared_objects::Folders},
};
use mira_protocol::loopback::*;
use serde_json::json;
use std::{sync::Arc, time::Duration};
use tokio::{
    io::AsyncReadExt,
    sync::{oneshot, watch},
    time::timeout,
};

struct Game {
    tab: Runtime,
    received: async_channel::Receiver<Output>,
    capture: packets::PacketInbox,
    worker: crate::worker::Worker,
    exit: oneshot::Receiver<anyhow::Result<crate::ruffle::Shutdown>>,
    socket: Peer,
    http: tokio::net::TcpListener,
    _folder: tempfile::TempDir,
}

fn launch(
    dir: &std::path::Path,
    port: u16,
) -> (
    PlayerLaunch,
    async_channel::Receiver<Output>,
    packets::PacketInbox,
) {
    let (outputs, received) = async_channel::unbounded();
    let (captured, capture) = packets::pending();
    let seat = Roster::default().seat();
    let launch = PlayerLaunch {
        previous: None,
        lite: true,
        preferences: Default::default(),
        storage: Folders::default().storage(dir.into(), None, |_| vec![]),
        network: Arc::new(PlayerNetwork::loopback(port)),
        outputs,
        captured,
        stats: watch::Sender::new(None),
        automation: Default::default(),
        extras: watch::channel(Default::default()).1,
        profiles: watch::channel(Default::default()).1,
        armies: Armies::new(dir.into()),
        roster: seat.viewer(),
        span: tracing::Span::none(),
    };
    (launch, received, capture)
}

impl Game {
    async fn enter() -> Self {
        Self::connect(false).await
    }
    async fn connect(diagnostics: bool) -> Self {
        let http = listen().await;
        let tcp = listen().await;
        let folder = tempfile::tempdir().unwrap();
        let (launch, received, capture) = launch(folder.path(), port(&http));
        if diagnostics {
            launch.automation.set_capture(true);
            launch.automation.update_auto_relogin(|settings| {
                settings.enabled = true;
                settings.delay_seconds = 0;
            });
        }
        let (finished, exit) = oneshot::channel();
        let (tab, worker) = Runtime::spawn(launch, finished).unwrap();
        tab.sign_in(credentials(), Some("Test".into()));
        grant(&http, &tcp).await;
        let mut socket = accept(&tcp, "5.33", LOGIN).await;
        assert_eq!(read(&mut socket).await, "%xt%zm%firstJoin%1%");
        assert_eq!(
            read(&mut socket).await,
            "%xt%zm%cmd%1%ignoreList%$clearAll%"
        );
        for line in ROOM.lines().take(5) {
            send(
                &mut socket,
                &line.replace(r#""cd":"2000""#, r#""cd":"250""#),
            )
            .await;
        }
        for expected in [
            "moveToCell%32%Enter%Spawn",
            "retrieveUserData%32%9",
            "retrieveInventory%32%9",
        ] {
            assert_eq!(read(&mut socket).await, format!("%xt%zm%{expected}%"));
        }
        loop {
            match received.recv().await.unwrap() {
                Output::Connection(ConnectionStatus::Online { .. }) => break,
                Output::Connection(ConnectionStatus::Failed(error)) => panic!("{error}"),
                Output::FrameClock(true) => panic!("Lite requested frames"),
                _ => {}
            }
        }
        Self {
            tab,
            received,
            capture,
            worker,
            exit,
            socket,
            http,
            _folder: folder,
        }
    }

    fn player(&self) -> Box<dyn Fn(ToPlayer) + Send> {
        let inbox = self.tab.inbox();
        Box::new(move |message| inbox.post(Msg::Script(message)))
    }

    async fn stop(mut self) {
        assert!(self.capture.take().captured.is_empty());
        self.tab.stop();
        assert_eq!(read(&mut self.socket).await, "%xt%zm%cmd%1%logout%");
        assert_eq!(self.socket.read(&mut [0]).await.unwrap(), 0);
        self.exit.await.unwrap().unwrap();
        self.worker.join().await;
    }
}

#[tokio::test]
async fn hunt_example_waits_for_respawns_and_counts_hp_only_kills() {
    timeout(Duration::from_secs(25), async {
        let mut game = Game::enter().await;
        let player = game.player();
        let hunt = async {
            tokio::task::spawn_blocking(move || scripts::hunt(player))
                .await
                .unwrap()
        };
        let (logs, ()) = tokio::join!(hunt, async {
            let (_download, get) = request(&game.http).await;
            assert!(get.starts_with("GET /game/gamefiles/maps/forest.swf HTTP"));
            let peer = &mut game.socket;
            let jump = read(peer).await;
            assert_eq!(jump, "%xt%zm%moveToCell%32%Hall%Spawn%");
            for kill in 1..=5 {
                let mut frame = read(peer).await;
                if frame.contains("%a1>m:5%") {
                    frame = read(peer).await;
                }
                assert!(
                    frame.starts_with("%xt%zm%gar%1%") && frame.contains("%aa>m:5%"),
                    "{frame}"
                );
                send(peer, ROOM.lines().nth(7).unwrap()).await;
                if kill < 5 {
                    send(peer, ROOM.lines().nth(9).unwrap()).await;
                }
            }
        });
        assert_eq!(logs.last().unwrap(), "killed 5/5");
        assert_eq!(
            logs.iter()
                .filter(|l| l.starts_with("hunting Frogzard"))
                .count(),
            5
        );
        game.stop().await;
    })
    .await
    .unwrap()
}

async fn packet(socket: &mut Peer, data: serde_json::Value) {
    send(socket, &json!({"t":"xt","b":{"r":32,"o":data}}).to_string()).await
}

async fn farmer(game: &mut Game) {
    let (_download, get) = request(&game.http).await;
    assert!(get.contains("forest.swf"));
    let (bank, post) = request(&game.http).await;
    assert!(post.starts_with("POST /game/api/char/bank "));
    respond(
        bank,
        200,
        br#"[{"ItemID":20,"sName":"Spare","iQty":2,"CharItemID":0}]"#,
    )
    .await;
    let peer = &mut game.socket;
    assert_eq!(read(peer).await, "%xt%zm%getQuests%32%71%");
    packet(
        peer,
        json!({"cmd":"aura+","tInf":"p:9","auras":[
            {"nam":"Ward","stk":2,"val":2.5,"dur":120}, {"nam":"Focus","stk":3,"val":1,"dur":45}
        ]}),
    )
    .await;
    packet(peer,json!({"cmd":"getQuests","quests":{"71":{
        "QuestID":71,"sName":"Collect a Scale","iSlot":9,"iValue":1,
        "oRewards":{"itemsS":{"700":{"ItemID":700,"sName":"Shell","iQty":1,"iStk":99}}},
        "turnin":[{"ItemID":601,"iQty":1}],"oItems":{"601":{"ItemID":601,"sName":"Scale","bTemp":1}}
    }}})).await;
    assert_eq!(read(peer).await, "%xt%zm%acceptQuest%32%71%");
    packet(peer, json!({"cmd":"acceptQuest","QuestID":72,"bSuccess":1})).await;
    packet(peer, json!({"cmd":"acceptQuest","QuestID":71,"bSuccess":1})).await;
    assert_eq!(read(peer).await, "%xt%zm%moveToCell%32%Hall%Spawn%");
    assert_eq!(read(peer).await, "%xt%zm%gar%1%1%aa>m:5%wvz%");
    packet(
        peer,
        json!({"cmd":"addItems","items":{"601":{"ItemID":601,"sName":"Scale","bTemp":1,"iQty":2}}}),
    )
    .await;
    packet(
        peer,
        json!({"cmd":"dropItem","items":[{"ItemID":604,"sName":"Crystal","iQty":1}]}),
    )
    .await;
    send(peer, ROOM.lines().nth(7).unwrap()).await;
    assert_eq!(read(peer).await, "%xt%zm%getDrop%32%604%");
    packet(
        peer,
        json!({"cmd":"getDrop","ItemID":604,"bSuccess":1,"CharItemID":730}),
    )
    .await;
    assert_eq!(
        read(peer).await,
        "%xt%zm%tryQuestComplete%32%71%-1%false%2%wvz%"
    );
    packet(peer, json!({"cmd":"turnIn","sItems":"601:2"})).await;
    packet(
        peer,
        json!({"cmd":"ccqr","QuestID":71,"sName":"Collect a Scale","bSuccess":1}),
    )
    .await;
    assert_eq!(read(peer).await, "%xt%zm%loadShop%32%2%");
    packet(peer,json!({"cmd":"loadShop","shopinfo":{"ShopID":2,"sName":"Stall","items":[
        {"ShopItemID":31,"ItemID":99,"sName":"Tonic","sType":"Item","iQty":4,"iStk":16,"iCost":5}
    ]}})).await;
    assert_eq!(read(peer).await, "%xt%zm%buyItem%32%99%2%31%8%");
    packet(
        peer,
        json!({"cmd":"buyItem","bitSuccess":1,"ItemID":99,"CharItemID":10005,"iQty":8}),
    )
    .await;
    assert_eq!(read(peer).await, "%xt%zm%loadHairShop%32%6%");
    packet(peer, json!({"cmd":"loadHairShop","ShopID":6})).await;
}

async fn farm(script: fn(Box<dyn Fn(ToPlayer) + Send>)) {
    timeout(Duration::from_secs(40), async {
        let mut game = Game::enter().await;
        let player = game.player();
        let script = tokio::task::spawn_blocking(move || script(player));
        tokio::join!(async { script.await.unwrap() }, farmer(&mut game));
        game.stop().await;
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn farmer_joe_request_replay_completes_a_quest_and_buys_bundles() {
    farm(scripts::requests).await;
}

#[tokio::test]
#[ignore = "needs scripts/build-skua and MIRA_SKUA_TEST_HOME/Scripts/CoreBots.cs"]
async fn corebots_farmer_joe_through_the_dotnet_worker() {
    farm(scripts::corebots).await;
}

#[tokio::test]
async fn another_login_ends_the_connection_even_with_relogin_enabled() {
    use crate::{
        automation::{auto_relogin::Relogin, packets::Captured},
        bridge::packets::Sender,
    };
    timeout(Duration::from_secs(20), async {
        let mut game = Game::connect(true).await;
        let mut sent = Vec::new();
        let mut received = 0;
        while sent.len() < 5 || received < 5 {
            for row in game.capture.recv().await.unwrap().captured {
                let Captured::Packet { from, text, .. } = row else {
                    panic!("unexpected capture overflow")
                };
                assert!(!text.contains("offline") && !text.contains("pword"));
                match from {
                    Sender::Client => sent.push(text),
                    Sender::Server => received += 1,
                }
            }
        }
        assert_eq!(
            sent,
            [
                "%xt%zm%firstJoin%1%",
                "%xt%zm%cmd%1%ignoreList%$clearAll%",
                "%xt%zm%moveToCell%32%Enter%Spawn%",
                "%xt%zm%retrieveUserData%32%9%",
                "%xt%zm%retrieveInventory%32%9%"
            ]
        );
        let (_download, _) = request(&game.http).await;
        send(&mut game.socket, MULTI).await;
        assert_eq!(game.socket.read(&mut [0]).await.unwrap(), 0);
        loop {
            let output = tokio::select! {
                _ = game.http.accept() => panic!("started another login"),
                event = game.received.recv() => event.unwrap(),
            };
            if let Output::Connection(ConnectionStatus::Disconnected(Relogin::GaveUp(reason))) =
                output
            {
                assert!(reason.contains("signed in elsewhere"), "{reason}");
                break;
            }
        }
        game.tab.stop();
        game.exit.await.unwrap().unwrap();
        game.worker.join().await;
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn a_rejected_login_fails_without_a_second_http_request() {
    timeout(Duration::from_secs(20), async {
        let http = listen().await;
        let folder = tempfile::tempdir().unwrap();
        let (launch, received, _) = launch(folder.path(), port(&http));
        let (finished, exit) = oneshot::channel();
        let (mut tab, worker) = Runtime::spawn(launch, finished).unwrap();
        tab.sign_in(credentials(), Some("Test".into()));
        let (socket, _) = request(&http).await;
        respond(socket, 401, b"unauthorized").await;
        loop {
            let output = tokio::select! {
                _ = http.accept() => panic!("retried a rejected login"),
                event = received.recv() => event.unwrap(),
            };
            match output {
                Output::Connection(ConnectionStatus::Failed(reason)) => {
                    assert!(reason.contains("rejected"), "{reason}");
                    break;
                }
                Output::Connection(ConnectionStatus::LoggingIn { attempt, .. }) => {
                    assert_eq!(attempt, 1);
                }
                _ => {}
            }
        }
        tab.stop();
        exit.await.unwrap().unwrap();
        worker.join().await;
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn choosing_a_server_uses_the_existing_http_login() {
    use crate::automation::auto_relogin::Report;
    timeout(Duration::from_secs(10), async {
        let http = listen().await;
        let tcp = listen().await;
        let folder = tempfile::tempdir().unwrap();
        let (launch, outputs, _) = launch(folder.path(), port(&http));
        let (finished, exit) = oneshot::channel();
        let (mut tab, worker) = Runtime::spawn(launch, finished).unwrap();
        tab.sign_in(credentials(), None);
        grant(&http, &tcp).await;
        let mut names = Vec::new();
        loop {
            match outputs.recv().await.unwrap() {
                Output::AutoRelogin(Report::Servers(list)) => names = list,
                Output::Connection(ConnectionStatus::ChooseServer) => break,
                Output::Connection(ConnectionStatus::Failed(error)) => panic!("{error}"),
                _ => {}
            }
        }
        assert_eq!(names, ["Test"]);
        tab.sign_in(credentials(), Some("Test".into()));
        let mut socket = tokio::select! {
            socket=accept(&tcp,"5.33",LOGIN)=>socket,
            _=http.accept()=>panic!("requested a second HTTP token"),
        };
        assert_eq!(read(&mut socket).await, "%xt%zm%firstJoin%1%");
        tab.stop();
        exit.await.unwrap().unwrap();
        worker.join().await;
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn stop_cancels_a_mode_switch_before_the_previous_socket_is_released() {
    timeout(Duration::from_secs(5), async {
        let http = listen().await;
        let folder = tempfile::tempdir().unwrap();
        for lite in [true, false] {
            let (held, finishing) = watch::channel(());
            let (mut launch, outputs, _) = launch(folder.path(), port(&http));
            launch.lite = lite;
            launch.previous = Some(finishing);
            let (finished, exit) = oneshot::channel();
            let (mut tab, worker) = Runtime::spawn(launch, finished).unwrap();
            tab.sign_in(credentials(), Some("Test".into()));
            tab.resize(super::Viewport::new(500.0, 300.0, 1.0).unwrap());
            tab.stop();
            exit.await.unwrap().unwrap();
            worker.join().await;
            assert!(outputs.try_recv().is_err());
            drop(held);
        }
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn switching_back_keeps_the_tab_waiting_until_the_first_connection_finishes() {
    timeout(Duration::from_secs(12), async {
        let mut old = Game::enter().await;
        let folder = tempfile::tempdir().unwrap();
        let http = listen().await;
        let (mut regular, _, _) = launch(folder.path(), port(&http));
        let network = regular.network.clone();
        regular.lite = false;
        regular.previous = Some(old.tab.finishing.clone());
        let (finished, exit) = oneshot::channel();
        let (mut middle, worker) = Runtime::spawn(regular, finished).unwrap();
        middle.stop();
        exit.await.unwrap().unwrap();
        worker.join().await;
        assert!(middle.finishing.has_changed().is_ok());

        let (mut lite, _, _) = launch(folder.path(), port(&http));
        lite.network = network;
        lite.previous = Some(middle.finishing.clone());
        let (finished, exit) = oneshot::channel();
        let (mut next, worker) = Runtime::spawn(lite, finished).unwrap();
        next.sign_in(credentials(), Some("Test".into()));
        old.tab.stop();
        assert_eq!(read(&mut old.socket).await, "%xt%zm%cmd%1%logout%");
        let (socket, req) = request(&http).await;
        assert!(req.starts_with("POST /game/api/login/now"));
        assert!(old.tab.finishing.has_changed().is_err());
        assert!(middle.finishing.has_changed().is_err());
        assert_eq!(old.socket.read(&mut [0]).await.unwrap(), 0);
        respond(socket, 401, b"unauthorized").await;
        next.stop();
        exit.await.unwrap().unwrap();
        worker.join().await;
        old.exit.await.unwrap().unwrap();
        old.worker.join().await;
    })
    .await
    .unwrap();
}
