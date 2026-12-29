use std::time::Duration;

use mira_protocol::{
    ManualClock,
    testing::{Server, bounded},
};

use super::*;
use crate::{
    army::Armies,
    automation::{packets, sign_in::ConnectionStatus},
    domain::{
        packets::{Delivery, PacketTarget},
        roster::Roster,
    },
    net::PlayerNetwork,
    script_inputs::Supplied,
};

struct Running {
    runtime: Runtime,
    worker: Worker,
    outputs: async_channel::Receiver<Output>,
    exited: oneshot::Receiver<anyhow::Result<Shutdown>>,
    server: Server,
    folder: tempfile::TempDir,
}

impl Running {
    async fn start(io: Arc<crate::worker::AppIoRuntime>) -> Self {
        let server = Server::new().await;
        let folder = tempfile::tempdir().unwrap();
        let (emit, outputs) = async_channel::unbounded();
        let (done, exited) = oneshot::channel();
        let (runtime, worker) = Runtime::spawn_with(
            Launch {
                network: Arc::new(PlayerNetwork::new(io)),
                captured: packets::pending().0,
                automation: Default::default(),
                profiles: watch::channel(Arc::default()).1,
                armies: Armies::new(folder.path().into()),
                roster: Roster::default().seat().viewer(),
                span: tracing::Span::none(),
            },
            emit,
            done,
            Some(Config {
                base_url: server.http.base.clone(),
                http: server.http.client.clone(),
                clock: Arc::new(ManualClock::new(100_000)),
            }),
        )
        .unwrap();
        while !matches!(bounded(outputs.recv()).await.unwrap(), Output::Loaded) {}
        Self {
            runtime,
            worker,
            outputs,
            exited,
            server,
            folder,
        }
    }

    async fn polls(&self) -> usize {
        let (reply, count) = oneshot::channel();
        self.runtime.inbox.send(Msg::Probe(reply)).unwrap();
        bounded(count).await.unwrap()
    }

    async fn stop(mut self) {
        let mut active = self.runtime.until_stop().unwrap();
        self.runtime.stop();
        self.runtime.stop();
        assert!(self.runtime.closing());
        assert!(active.changed().await.is_err());
        bounded(self.exited).await.unwrap().unwrap();
        bounded(self.worker.join()).await;
        assert!(self.runtime.exit.failure().is_none());
        while let Ok(output) = self.outputs.try_recv() {
            assert!(!matches!(output, Output::Loaded));
        }
    }
}

#[tokio::test]
async fn loads_once_and_does_not_wake_while_idle() {
    let game = Running::start(Arc::default()).await;
    game.polls().await;
    let before = game.polls().await;
    tokio::time::sleep(Duration::from_millis(1100)).await;
    assert_eq!(game.polls().await, before);
    game.stop().await;
}

#[tokio::test]
async fn signs_in_and_runs_commands_on_the_session_worker() {
    let io = Arc::<crate::worker::AppIoRuntime>::default();
    let game = Running::start(io.clone()).await;
    game.runtime.sign_in(
        Credentials {
            username: "Aster".into(),
            password: "a+b &c".into(),
        },
        Some("Alpha".into()),
    );
    game.server.login().await;
    game.server.version().await;
    let mut peer = game.server.accept().await;
    peer.login("5.4").await;
    peer.enter_area(
        r#""cmd":"moveToArea","areaId":42,"areaName":"town-9","strMapName":"town""#,
        "[]",
    )
    .await;
    loop {
        match bounded(game.outputs.recv()).await.unwrap() {
            Output::Connection(ConnectionStatus::Online { server, .. }) => {
                assert_eq!(server.as_deref(), Some("Alpha"));
                break;
            }
            Output::Connection(ConnectionStatus::Failed(reason)) => panic!("{reason}"),
            Output::Loaded => panic!("loaded twice"),
            _ => {}
        }
    }
    let (sent, result) = async_channel::bounded(1);
    game.runtime.command(Command::SendPacket {
        target: PacketTarget::Server,
        packet: "%xt%zm%afk%{room}%true%".into(),
        sent,
    });
    assert_eq!(
        bounded(result.recv()).await.unwrap().unwrap(),
        Delivery::Sent
    );
    peer.expect("%xt%zm%afk%42%true%").await;
    game.stop().await;
    peer.expect("%xt%zm%cmd%1%logout%").await;
    peer.eof().await;
}

#[tokio::test]
async fn panic_publishes_failure_before_releasing_a_pending_script_call() {
    end_with_pending_call(true).await;
}

#[tokio::test]
async fn stop_releases_a_pending_script_call_without_a_failure() {
    end_with_pending_call(false).await;
}

async fn end_with_pending_call(panic: bool) {
    let mut game = Running::start(Arc::default()).await;
    let entry = game.folder.path().join("main.ts");
    std::fs::write(
        &entry,
        r#"import { Wait } from "mira";
export default function* () {
  yield* Wait.forPacket({ from: "server", cmd: "ct" });
}"#,
    )
    .unwrap();
    let post = game.runtime.script_sender();
    let (send, calls) = async_channel::unbounded();
    let (finish, ended) = oneshot::channel();
    let exit = game.runtime.exit.clone();
    let (run, _, worker) = scripting::Run::start(
        scripting::ScriptExecution {
            launch: scripting::Launch {
                entry,
                inputs: Supplied::Values(Default::default()),
            },
            packages: game.folder.path().join("packages"),
            limits: Default::default(),
            log: Box::new(|_, _| {}),
            player: Box::new(move |message| {
                let call = matches!(&message, ToPlayer::Call(_));
                post(message);
                if call {
                    let _ = send.try_send(());
                }
            }),
            dialogs: Box::new(|_| {}),
        },
        move |_| {
            let _ = finish.send(exit.failure().map(str::to_owned));
        },
    )
    .unwrap();
    bounded(calls.recv()).await.unwrap();
    bounded(calls.recv()).await.unwrap();
    game.polls().await;
    game.polls().await;
    if panic {
        game.runtime.inbox.send(Msg::Panic).unwrap();
    } else {
        game.runtime.stop();
    }
    bounded(game.runtime.exit.wait()).await;
    let expected = panic.then_some(session::UNEXPECTED_EXIT);
    assert_eq!(game.runtime.exit.failure(), expected);
    if panic {
        run.shut_down();
        assert!(bounded(game.exited).await.is_err());
    } else {
        bounded(game.exited).await.unwrap().unwrap();
    }
    assert_eq!(bounded(ended).await.unwrap().as_deref(), expected);
    bounded(worker.join()).await;
    bounded(game.worker.join()).await;
}
