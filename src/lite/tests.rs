use std::{
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::sync::{oneshot, watch};

use mira_protocol::testing::{LOGIN, MAP, Peer, Server, VERSION, bounded, map_swf, object};

use super::{Resources, Runtime, runtime::Msg};
use crate::{
    army::Armies,
    automation::{
        auto_relogin::{Recovery, Relogin},
        packets::{self, Captured, PacketInbox},
        quests::Registered,
        settings::Automation,
        sign_in::ConnectionStatus,
    },
    bridge::packets::Sender,
    domain::{
        auth::{Credentials, Logins, Request as AuthRequest},
        inventory::ItemQuery,
        packets::{Delivery, PacketTarget},
        roster::Roster,
    },
    script_inputs::Supplied,
    scripting::{self, ToPlayer},
    session::{self, Command, Launch, Output, Shutdown},
    worker::Worker,
};

const TOWN: &str = r#""cmd":"moveToArea","areaId":42,"areaName":"town-9","strMapName":"town",
    "uoBranch":[{"strUsername":"Aster","entID":101,"strFrame":"Enter","intState":1,"intHP":800,"intMP":100}],
    "mondef":[{"MonID":8,"strMonName":"Frogzard","intHPMax":400}],
    "monmap":[{"MonID":8,"MonMapID":3,"strFrame":"Enter","intState":1,"intHP":400,"bRed":1}]"#;

struct Running {
    resources: Arc<Resources>,
    automation: Automation,
    captured: PacketInbox,
    runtime: Runtime,
    worker: Worker,
    outputs: async_channel::Receiver<Output>,
    exited: oneshot::Receiver<anyhow::Result<Shutdown>>,
    server: Arc<Server>,
    folder: tempfile::TempDir,
}

impl Running {
    async fn start() -> Self {
        let server = Arc::new(Server::new().await);
        let resources = Arc::new(Resources::for_server(server.http.base.clone()));
        Self::with_resources(server, resources).await
    }

    async fn with_resources(server: Arc<Server>, resources: Arc<Resources>) -> Self {
        let folder = tempfile::tempdir().unwrap();
        let (emit, outputs) = async_channel::unbounded();
        let (done, exited) = oneshot::channel();
        let automation = Automation::default();
        let (outbox, captured) = packets::pending();
        let (runtime, worker) = Runtime::spawn_with(
            resources.clone(),
            Launch {
                captured: outbox,
                automation: automation.clone(),
                profiles: watch::channel(Arc::default()).1,
                armies: Armies::new(folder.path().into()),
                roster: Roster::default().seat().viewer(),
                span: tracing::Span::none(),
            },
            emit,
            done,
            Logins::default(),
        )
        .unwrap();
        while !matches!(bounded(outputs.recv()).await.unwrap(), Output::Loaded) {}
        Self {
            resources,
            automation,
            captured,
            runtime,
            worker,
            outputs,
            exited,
            server,
            folder,
        }
    }

    fn sign_in(&self) {
        self.runtime.login(AuthRequest::SignIn {
            credentials: Credentials {
                username: "Aster".into(),
                password: "a+b &c".into(),
            },
            server: Some("Alpha".into()),
        });
    }

    async fn enter(&self, area: &str, items: &str) -> Peer {
        self.sign_in();
        self.server.login().await;
        self.server.version().await;
        let mut peer = self.server.accept().await;
        peer.login("5.4").await;
        peer.enter_area(area, items).await;
        if area.contains("strMapFileName") {
            self.server.http.reply(MAP, 200, map_swf()).await;
        }
        self.online().await;
        peer
    }

    async fn status(&self) -> ConnectionStatus {
        loop {
            match bounded(self.outputs.recv()).await.unwrap() {
                Output::Connection(status) => return status,
                Output::Loaded => panic!("loaded twice"),
                _ => {}
            }
        }
    }

    async fn online(&self) {
        loop {
            match self.status().await {
                ConnectionStatus::Online { server, .. } => {
                    assert_eq!(server.as_deref(), Some("Alpha"));
                    return;
                }
                ConnectionStatus::Failed(reason)
                | ConnectionStatus::Disconnected(Relogin::GaveUp(reason)) => panic!("{reason}"),
                _ => {}
            }
        }
    }

    fn script(&self, name: &str, source: &str) -> Script {
        let entry = self.folder.path().join(name);
        std::fs::write(&entry, source).unwrap();
        let (log, lines) = async_channel::unbounded();
        let (finish, ended) = oneshot::channel();
        let (run, _, worker) = scripting::Run::start(
            scripting::ScriptExecution {
                launch: scripting::Launch {
                    entry,
                    inputs: Supplied::Values(Default::default()),
                },
                packages: self.folder.path().join("packages"),
                limits: Default::default(),
                log: Box::new(move |_, text| {
                    let _ = log.try_send(text.to_owned());
                }),
                player: self.runtime.script_sender(),
                dialogs: Box::new(|message| {
                    if let scripting::ToDialogs::Open(dialog) = message {
                        panic!("unexpected dialog: {:?}", dialog.request);
                    }
                }),
            },
            move |outcome| {
                let _ = finish.send(outcome);
            },
        )
        .unwrap();
        Script {
            run,
            worker,
            lines,
            ended,
        }
    }

    async fn skills(&self, peer: &mut Peer, skills: &str) {
        self.automation.set_capture(true);
        self.polls().await;
        let packet = object(&format!(r#""cmd":"sAct","actions":{{"active":{skills}}}"#));
        peer.send(&packet).await;
        let batch = bounded(self.captured.recv()).await.unwrap();
        assert!(
            matches!(batch.captured.back(), Some(Captured::Packet { from: Sender::Server, text, .. }) if *text == packet)
        );
        self.automation.set_capture(false);
    }

    async fn idle(&self) {
        self.polls().await;
        let before = self.polls().await;
        tokio::time::sleep(Duration::from_millis(1100)).await;
        assert_eq!(self.polls().await, before);
    }

    async fn polls(&self) -> usize {
        let (reply, count) = oneshot::channel();
        self.runtime.inbox.send(Msg::Probe(reply)).unwrap();
        bounded(count).await.unwrap()
    }

    async fn logout(self, mut peer: Peer) {
        self.stop().await;
        peer.expect("%xt%zm%cmd%1%logout%").await;
        peer.eof().await;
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
async fn two_sessions_download_the_game_and_map_once() {
    let first = Running::start().await;
    let server = first.server.clone();
    let second = Running::with_resources(server.clone(), first.resources.clone()).await;
    let area = format!(r#"{TOWN},"strMapFileName":"Town/Hall.swf""#);
    let a = first.enter(&area, "[]").await;
    second.sign_in();
    server.login().await;
    server
        .http
        .reply(VERSION, 200, r#"{"sFile":"Game.swf"}"#)
        .await;
    let mut b = server.accept().await;
    b.login("5.4").await;
    b.enter_area(&area, "[]").await;
    second.online().await;
    server.http.no_more_requests();
    first.logout(a).await;
    second.logout(b).await;
}

#[tokio::test]
async fn flash_settings_and_custom_walk_speed_leave_an_online_session_idle() {
    use crate::automation::game_settings::{RenderingMode, Settings};

    let game = Running::start().await;
    let saved = Settings {
        infinite_range: true,
        enemy_magnet: true,
        hide_players: true,
        skip_cutscenes: true,
        animations: false,
        collisions: false,
        ads: false,
        rendering: RenderingMode::Minimal.into(),
        run_frame_rate: Some(20),
        custom_name: Some("Star".into()),
        custom_guild: Some("Stars".into()),
        walk_speed: 17,
        ..Settings::default()
    };
    game.automation.load_game_settings(saved.clone(), Some(30));
    let peer = game.enter(TOWN, "[]").await;
    game.idle().await;
    assert_eq!(game.automation.game_settings(), saved);
    game.logout(peer).await;
}

#[tokio::test]
async fn loads_once_and_does_not_wake_while_idle() {
    let game = Running::start().await;
    game.idle().await;
    game.stop().await;
}

#[tokio::test]
async fn shutdown_waits_for_the_driver_to_log_out_and_close_the_socket() {
    use std::io::Read as _;

    let mut game = Running::start().await;
    let peer = game.enter(TOWN, "[]").await.into_stream();
    let io = game.resources.network.io.handle().unwrap();
    let (paused, mut ready) = tokio::sync::mpsc::channel(2);
    let (release, blocked) = async_channel::bounded::<()>(1);
    for _ in 0..2 {
        let paused = paused.clone();
        let blocked = blocked.clone();
        io.spawn(async move {
            paused.try_send(()).unwrap();
            let _ = blocked.recv_blocking();
        });
        bounded(ready.recv()).await.unwrap();
    }
    game.runtime.stop();
    let mut join = std::pin::pin!(game.worker.join());
    assert!(
        tokio::time::timeout(Duration::from_millis(50), &mut join)
            .await
            .is_err()
    );
    drop(release);
    tokio::time::timeout(Duration::from_secs(1), join)
        .await
        .unwrap();
    game.exited.await.unwrap().unwrap();
    let mut bytes = Vec::new();
    peer.into_std().unwrap().read_to_end(&mut bytes).unwrap();
    assert_eq!(bytes, b"%xt%zm%cmd%1%logout%\0");
}

#[tokio::test]
async fn shutdown_joins_within_a_second_when_the_peer_stops_reading() {
    use tokio::io::AsyncReadExt as _;

    let game = Running::start().await;
    let mut peer = game.enter(TOWN, "[]").await.into_stream();
    let (sent, result) = async_channel::bounded(1);
    game.runtime.command(Command::SendPacket {
        target: PacketTarget::Server,
        packet: "x".repeat(mira_protocol::MAX_FRAME_BYTES),
        sent,
    });
    assert_eq!(
        bounded(result.recv()).await.unwrap().unwrap(),
        Delivery::Sent
    );
    assert_eq!(bounded(peer.read_u8()).await.unwrap(), b'x');
    tokio::time::timeout(Duration::from_secs(1), game.stop())
        .await
        .unwrap();
}

#[tokio::test]
async fn signs_in_and_runs_commands_on_the_session_worker() {
    let game = Running::start().await;
    let mut peer = game.enter(TOWN, "[]").await;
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
    game.logout(peer).await;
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
    let mut game = Running::start().await;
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

struct Script {
    run: scripting::Run,
    worker: Worker,
    lines: async_channel::Receiver<String>,
    ended: oneshot::Receiver<scripting::Outcome>,
}

impl Script {
    async fn line(&self, expected: &str) {
        assert_eq!(bounded(self.lines.recv()).await.unwrap(), expected);
    }

    async fn finish(self) {
        assert_eq!(
            bounded(self.ended).await.unwrap(),
            scripting::Outcome::Completed
        );
        bounded(self.worker.join()).await;
        assert!(self.lines.try_recv().is_err());
        drop(self.run);
    }
}

#[tokio::test]
#[ignore = "needs scripts/build-skua"]
async fn csharp_runner_buys_and_completes_a_quest_in_lite() {
    let game = Running::start().await;
    let mut peer = game.enter(TOWN, r#"[{"ItemID":1,"sName":"Blade"}]"#).await;
    let home = game.folder.path();
    std::fs::create_dir(home.join("Scripts")).unwrap();
    scripting::init_skua_runner(
        crate::packages::dotnet::init(
            &std::env::current_dir().unwrap().join("target/Resources"),
            home.join("runtimes"),
            Default::default(),
            game.resources.network.io.clone(),
        ),
        home.to_owned(),
        home.join("packages"),
        home.join("cache"),
    );
    let mut script = game.script(
        "Scripts/Main.cs",
        r#"using Skua.Core.Interfaces;

public class Main
{
    public void ScriptMain(IScriptInterface bot)
    {
        bot.Shops.Load(45);
        if (!bot.Wait.ForTrue(() => bot.Shops.ID == 45, 20))
            throw new Exception("Shop did not load");
        var row = bot.Flash.GetArrayObject<System.Dynamic.ExpandoObject>("world.shopinfo.items", 0);
        bot.Flash.CallGameFunction("world.sendBuyItemRequestWithQuantity", new { accept = 1, iSel = row, iQty = 2 });
        if (!bot.Wait.ForTrue(() => bot.Inventory.Contains(32, 2), 20))
            throw new Exception("Missing purchase");
        if (!bot.Quests.Accept(7))
            throw new Exception("Quest was not accepted");
        int count = bot.Flash.CallGameFunction<int>("world.maximumQuestTurnIns", 7);
        bot.Flash.CallGameFunction("world.tryQuestComplete", 7, -1, false, count);
        if (!bot.Wait.ForQuestComplete(7) || bot.Quests.IsInProgress(7))
            throw new Exception("Quest did not complete");
    }
}"#,
    );
    let exchange = async {
        peer.expect_within("%xt%zm%loadShop%42%45%", Duration::from_secs(60))
            .await;
        peer.send(&object(
            r#""cmd":"loadShop","shopinfo":{"ShopID":45,"sName":"Forge","items":[
        {"ItemID":32,"ShopItemID":13,"sName":"Shield","iStk":10,"iCost":80}]}"#,
        ))
        .await;
        peer.expect("%xt%zm%buyItem%42%32%45%13%2%").await;
        peer.send(&object(
            r#""cmd":"buyItem","bitSuccess":1,"ItemID":32,"iQty":2,"CharItemID":201"#,
        ))
        .await;
        peer.expect("%xt%zm%getQuests%42%7%").await;
        peer.send(&object(
            r#""cmd":"getQuests","quests":[{"QuestID":7,"sName":"Forge",
        "turnin":[{"ItemID":32,"iQty":1}],"oItems":{"32":{"sName":"Shield"}}}]"#,
        ))
        .await;
        peer.expect("%xt%zm%acceptQuest%42%7%").await;
        peer.send(&object(r#""cmd":"acceptQuest","bSuccess":1,"QuestID":7"#))
            .await;
        peer.expect("%xt%zm%tryQuestComplete%42%7%-1%false%2%wvz%")
            .await;
        peer.send(&object(r#""cmd":"ccqr","bSuccess":1,"QuestID":7"#))
            .await;
    };
    tokio::select! {
        result = &mut script.ended => panic!("script ended before the quest reply: {result:?}"),
        () = exchange => {}
    }
    script.finish().await;
    game.logout(peer).await;
}

#[tokio::test]
async fn hunt_example_jumps_to_the_prey_and_finishes_after_five_kills() {
    let game = Running::start().await;
    let mut peer = game.enter(
        r#""cmd":"moveToArea","areaId":42,"areaName":"town-9","strMapName":"town","strMapFileName":"Town/Hall.swf",
        "uoBranch":[{"strUsername":"Aster","entID":101,"strFrame":"Enter","intState":1,"intHP":800,"intMP":100}],
        "mondef":[{"MonID":8,"strMonName":"Frogzard","intHPMax":400}],
        "monmap":[{"MonID":8,"MonMapID":7,"strFrame":"Hall","intState":1,"intHP":400}]"#,
        "[]",
    ).await;
    game.skills(&mut peer, r#"[{"ref":"aa","tgt":"h","cd":250}]"#)
        .await;
    let script = game.script("main.ts", include_str!("../../examples/hunt.ts"));
    peer.expect("%xt%zm%moveToCell%42%Hall%Spawn%").await;
    for kill in 1..=5 {
        if kill > 1 {
            peer.send("%xt%respawnMon%-1%7%").await;
        }
        script.line("hunting Frogzard (#7) in Hall").await;
        peer.expect(&format!("%xt%zm%gar%1%{}%aa>m:7%wvz%", kill - 1))
            .await;
        peer.send(&object(
            r#""cmd":"dropItem","items":{"5":{"ItemID":5,"sName":"Scale","iQty":1}}"#,
        ))
        .await;
        peer.send(&object(r#""cmd":"ct","m":{"7":{"intState":0,"intHP":0}}"#))
            .await;
        script.line(&format!("killed {kill}/5")).await;
    }
    script.finish().await;
    game.idle().await;
    game.logout(peer).await;
}

#[tokio::test]
async fn auto_attack_uses_skills_and_stops_the_basic_attack_when_disabled() {
    let game = Running::start().await;
    let mut peer = game.enter(TOWN, "[]").await;
    game.skills(
        &mut peer,
        r#"[{"ref":"aa","tgt":"h","cd":500},{"ref":"a1","tgt":"h","cd":4000}]"#,
    )
    .await;
    game.automation
        .update_auto_attack(|settings| settings.enabled = true);
    peer.expect("%xt%zm%gar%1%0%aa>m:3%wvz%").await;
    peer.expect("%xt%zm%gar%1%1%a1>m:3%wvz%").await;
    peer.expect("%xt%zm%gar%1%2%aa>m:3%wvz%").await;
    game.automation
        .update_auto_attack(|settings| settings.enabled = false);
    game.idle().await;
    game.logout(peer).await;
}

#[tokio::test]
async fn drops_collect_only_the_registered_requirement_and_quests_turn_it_in() {
    let game = Running::start().await;
    let mut peer = game.enter(TOWN, "[]").await;
    let script = game.script(
        "main.ts",
        r#"import { Drops, Packets, Quests, Wait } from "mira";
export default function* () {
  const quest = yield* Wait.forEvent(
    { type: "questCompleted" },
    { trigger: () => Packets.sendToServer("%xt%zm%afk%1%false%") },
  );
  console.log(quest.questId, quest.name);
  console.log(yield* Drops.contains("Junk"), yield* Quests.isInProgress(11));
}"#,
    );
    peer.expect("%xt%zm%afk%1%false%").await;
    game.automation.update_drops(|state| {
        state.items.push(ItemQuery::ItemId { item_id: 6 });
        state.config.reject_others = true;
    });
    game.automation.update_quests(|state| {
        state.register([Registered {
            quest_id: 11,
            reward_item_id: None,
        }]);
    });
    peer.expect("%xt%zm%getQuests%42%11%").await;
    peer.send(&object(
        r#""cmd":"getQuests","quests":{
        "11":{"sName":"Delivery","turnin":[{"ItemID":6,"iQty":1}],"oItems":{"6":{"sName":"Ore"}}}
    }"#,
    ))
    .await;
    peer.expect("%xt%zm%acceptQuest%42%11%").await;
    peer.send(&object(r#""cmd":"acceptQuest","bSuccess":1,"QuestID":11"#))
        .await;
    peer.send(&object(
        r#""cmd":"dropItem","items":{
        "5":{"ItemID":5,"sName":"Junk","iQty":1},
        "6":{"ItemID":6,"sName":"Ore","iQty":1}
    }"#,
    ))
    .await;
    peer.expect("%xt%zm%getDrop%42%6%").await;
    peer.send(&object(
        r#""cmd":"getDrop","bSuccess":1,"ItemID":6,"iQty":1"#,
    ))
    .await;
    peer.expect("%xt%zm%tryQuestComplete%42%11%-1%false%1%wvz%")
        .await;
    game.automation.update_quests(|state| state.quests.clear());
    peer.send(&object(r#""cmd":"turnIn","sItems":"6:1""#)).await;
    peer.send(&object(
        r#""cmd":"ccqr","QuestID":11,"bSuccess":1,"sName":"Delivery""#,
    ))
    .await;
    script.line("11 Delivery").await;
    script.line("false false").await;
    script.finish().await;
    game.logout(peer).await;
}

#[tokio::test]
async fn boost_automation_uses_the_item_and_expires_it_once() {
    let game = Running::start().await;
    let mut peer = game.enter(TOWN, r#"[{"ItemID":9,"sName":"XP Boost","sType":"ServerUse","sLink":"xpboost::20","iQty":1}]"#).await;
    game.automation
        .update_boosts(|state| state.items.push(ItemQuery::ItemId { item_id: 9 }));
    peer.expect("%xt%zm%serverUseItem%-1%+%9%").await;
    peer.send(&object(r#""cmd":"turnIn","sItems":"9:1""#)).await;
    let start = Instant::now();
    peer.send(&object(r#""cmd":"xpboost","op":"+","iSecsLeft":2"#))
        .await;
    game.automation.update_boosts(|state| state.items.clear());
    peer.expect_within(
        "%xt%zm%serverUseItem%-1%-%xpboost%",
        Duration::from_millis(1900),
    )
    .await;
    assert!(start.elapsed() >= Duration::from_millis(990));
    game.idle().await;
    game.logout(peer).await;
}

#[tokio::test]
async fn dropped_connections_retry_transient_errors_and_stop_on_rejected_credentials() {
    let game = Running::start().await;
    game.automation.update_game_settings(|s| s.walk_speed = 17);
    game.automation.update_auto_relogin(|settings| {
        settings.enabled = true;
        settings.delay_seconds = 0;
        settings.backoff_seconds = 1;
    });
    let mut old = game.enter(TOWN, "[]").await;
    let script = game.script(
        "speed.ts",
        r#"import { Flash } from "mira";
export default function* () {
  yield* Flash.set("world.WALKSPEED", 31);
  console.log(yield* Flash.get("world.WALKSPEED"));
}"#,
    );
    script.line("31").await;
    script.finish().await;
    old.shutdown().await;
    let mut next = {
        let reconnect = async {
            game.server.http.reply(LOGIN, 403, "").await;
            loop {
                match game.status().await {
                    ConnectionStatus::Reconnecting(Recovery::Backoff { attempt: 1, .. }) => break,
                    ConnectionStatus::Disconnected(Relogin::GaveUp(reason)) => panic!("{reason}"),
                    _ => {}
                }
            }
            game.server.login().await;
            game.server
                .http
                .reply(VERSION, 200, r#"{"sFile":"Game.swf"}"#)
                .await;
            game.server.accept().await
        };
        tokio::pin!(reconnect);
        tokio::select! {
            biased;
            _ = &mut reconnect => panic!("connected before the old socket closed"),
            () = old.eof() => {}
        }
        reconnect.await
    };
    next.login("5.4").await;
    next.enter_area(TOWN, "[]").await;
    game.online().await;
    let script = game.script(
        "main.ts",
        r#"import { Flash, Player } from "mira";
export default function* () {
  console.log(yield* Player.isReady());
  console.log(yield* Flash.get("world.WALKSPEED"));
}"#,
    );
    script.line("true").await;
    script.line("17").await;
    script.finish().await;
    drop(next);
    game.server
        .http
        .reply(
            LOGIN,
            200,
            r#"{"login":{"bSuccess":0,"sMsg":"wrong password"}}"#,
        )
        .await;
    loop {
        match game.status().await {
            ConnectionStatus::Disconnected(Relogin::GaveUp(reason)) => {
                assert_eq!(reason, "wrong password");
                break;
            }
            ConnectionStatus::Reconnecting(
                Recovery::Backoff { .. } | Recovery::Attempt { attempt: 2.., .. },
            ) => panic!("retry after credential rejection"),
            _ => {}
        }
    }
    game.idle().await;
    game.stop().await;
}

#[tokio::test]
async fn capture_only_gates_the_packet_log_while_scripts_receive_packets_and_events() {
    let game = Running::start().await;
    let mut peer = game.enter(TOWN, "[]").await;
    let level = object(r#""cmd":"levelUp","intLevel":31"#);
    let death = object(r#""cmd":"ct","m":{"3":{"intState":0,"intHP":0}}"#);
    for on in [false, true, false] {
        game.automation.set_capture(on);
        game.polls().await;
        let script = game.script(
            "main.ts",
            r#"import { Packets, Wait } from "mira";
export default function* () {
  const packet = yield* Wait.forPacket(
    { from: "server", cmd: "levelUp" },
    { trigger: () => Packets.sendToServer("%xt%zm%afk%1%true%") },
  );
  console.log(packet.cmd);
  const event = yield* Wait.forEvent(
    { type: "monsterDeath" },
    { trigger: () => Packets.sendToServer("%xt%zm%afk%1%false%") },
  );
  console.log(event.monMapId);
}"#,
        );
        peer.expect("%xt%zm%afk%1%true%").await;
        peer.send(&level).await;
        script.line("levelUp").await;
        peer.expect("%xt%zm%afk%1%false%").await;
        peer.send(&death).await;
        script.line("3").await;
        script.finish().await;
        let captured = game.captured.take();
        assert_eq!(captured.evicted, 0);
        let lines: Vec<_> = captured
            .captured
            .iter()
            .map(|entry| match entry {
                Captured::Packet { from, text, .. } => (*from, text.as_str()),
                Captured::Lost { .. } => panic!("lost packets"),
            })
            .collect();
        if on {
            assert_eq!(
                lines,
                [
                    (Sender::Client, "%xt%zm%afk%1%true%"),
                    (Sender::Server, level.as_str()),
                    (Sender::Client, "%xt%zm%afk%1%false%"),
                    (Sender::Server, death.as_str()),
                ]
            );
        } else {
            assert!(lines.is_empty());
        }
    }
    game.logout(peer).await;
}

#[tokio::test]
async fn aggressive_monsters_reengage_and_dead_players_respawn_after_ten_seconds() {
    let game = Running::start().await;
    let mut peer = game.enter(TOWN, "[]").await;
    peer.send(&object(r#""cmd":"ct","m":{"3":{"intState":0,"intHP":0}}"#))
        .await;
    peer.send("%xt%respawnMon%-1%3%").await;
    peer.expect("%xt%zm%aggroMon%42%3%").await;
    let start = Instant::now();
    peer.send(&object(
        r#""cmd":"ct","p":{"aster":{"intState":0,"intHP":0}}"#,
    ))
    .await;
    peer.expect_within("%xt%zm%resPlayerTimed%42%101%", Duration::from_secs(12))
        .await;
    assert!(start.elapsed() >= Duration::from_millis(9990));
    game.logout(peer).await;
}
