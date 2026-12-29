use crate::scripting::{ToPlayer, lite_tests as scripts};
use crate::{
    army::Armies,
    automation::{packets, sign_in::ConnectionStatus},
    domain::roster::Roster,
    net::PlayerNetwork,
    ruffle::{Msg, Output, PlayerLaunch, Runtime, shared_objects::Folders},
};
use mira_protocol::loopback::*;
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
