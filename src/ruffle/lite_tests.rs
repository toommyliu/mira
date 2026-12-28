use super::*;
use crate::{
    domain::roster::Roster,
    script_inputs::{Supplied, Values},
    scripting::{Launch, Limits, Outcome, Run, ScriptExecution},
};
use mira_protocol::{AreaId, EntityId, ItemId, wire::encode};
use serde_json::{Value, json};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::{TcpListener, TcpStream},
    sync::{oneshot, watch},
};

struct Server(TcpListener);

pub(crate) enum LoginReply {
    Full,
    Unavailable,
}

pub(crate) fn switching_server(
    before_join: &'static [LoginReply],
) -> (Arc<net::PlayerNetwork>, tokio::task::JoinHandle<()>) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let network = Arc::new(net::PlayerNetwork::offline(listener.local_addr().unwrap()));
    let worker = network.io.handle().unwrap().spawn(async move {
        let server = Server(TcpListener::from_std(listener).unwrap());
        for reply in before_join {
            match reply {
                LoginReply::Full => server.login(1000).await,
                LoginReply::Unavailable => {
                    server
                        .reply("login/now", "503 Service Unavailable", Value::Null)
                        .await
                }
            }
        }
        let mut socket = server.join().await;
        socket.0.read_to_end(&mut Vec::new()).await.unwrap();
    });
    (network, worker)
}

impl Server {
    async fn post(&self, endpoint: &str) -> TcpStream {
        let mut stream = BufReader::new(self.0.accept().await.unwrap().0);
        let mut headers = String::new();
        while !headers.ends_with("\r\n\r\n") {
            assert_ne!(stream.read_line(&mut headers).await.unwrap(), 0);
        }
        let headers = headers.to_lowercase();
        assert!(headers.starts_with(&format!("post /game/api/{endpoint}?")));
        assert!(!headers.contains("x-device-id:"));
        let len = headers
            .lines()
            .find_map(|line| line.strip_prefix("content-length: "))
            .unwrap();
        let mut form = vec![0; len.parse().unwrap()];
        stream.read_exact(&mut form).await.unwrap();
        let form = String::from_utf8(form).unwrap();
        if endpoint == "login/now" {
            assert_eq!(form, "user=Hero&pass=fixture&option=1");
        } else {
            assert!(headers.contains("ccid: 4242") && headers.contains("token: grant"));
            assert_eq!(form, "layout=%7B%22cat%22%3A%22all%22%7D");
        }
        stream.into_inner()
    }

    async fn reply(&self, endpoint: &str, status: &str, response: Value) {
        let mut stream = self.post(endpoint).await;
        let body = response.to_string();
        let reply = format!(
            "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        stream.write_all(reply.as_bytes()).await.unwrap();
    }

    async fn map(&self) {
        let mut stream = BufReader::new(self.0.accept().await.unwrap().0);
        let mut headers = String::new();
        while !headers.ends_with("\r\n\r\n") {
            assert_ne!(stream.read_line(&mut headers).await.unwrap(), 0);
        }
        assert!(headers.starts_with("GET /game/gamefiles/maps/cave/fixture.swf "));
        let mut swf = b"FWS\x0a\0\0\0\0\0\0\x18\x02\0".to_vec();
        let mut tag = |kind: u16, data: &[u8]| {
            swf.extend_from_slice(&((kind << 6) | data.len() as u16).to_le_bytes());
            swf.extend_from_slice(data);
        };
        tag(76, b"\x01\0\x01\0fixture.Pad_1\0");
        tag(43, b"Enter\0");
        tag(26, b"\x22\x01\0\x01\0Spawn\0");
        tag(1, &[]);
        tag(43, b"Vault\0");
        tag(1, &[]);
        tag(0, &[]);
        let size = swf.len();
        swf[4..8].copy_from_slice(&(size as u32).to_le_bytes());
        let head = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/x-shockwave-flash\r\nContent-Length: {size}\r\nConnection: close\r\n\r\n"
        );
        stream.get_mut().write_all(head.as_bytes()).await.unwrap();
        stream.get_mut().write_all(&swf).await.unwrap();
    }

    async fn login(&self, busy_players: u32) {
        self.reply("login/now", "200 OK", json!({
            "login":{"bSuccess":1,"unm":"Hero","sToken":"grant","iAge":18,"iUpgDays":-1},
            "servers":[
                {"sName":"Twilly","sIP":"one.aq.com","iPort":5588,"iCount":5,"iMax":1000,"bOnline":1},
                {"sName":"Members","sIP":"two.aq.com","iPort":5588,"iCount":1,"iMax":1000,"bOnline":1,"bUpg":1},
                {"sName":"Busy","sIP":"three.aq.com","iPort":5588,"iCount":busy_players,"iMax":1000,"bOnline":1}
            ]
        })).await;
    }

    async fn join(&self) -> Socket {
        self.login(1).await;
        let mut socket = Socket(BufReader::new(self.0.accept().await.unwrap().0));
        assert_eq!(socket.read().await, encode::VERSION_CHECK);
        socket
            .write("<msg t='sys'><body action='apiOK' r='0'></body></msg>")
            .await;
        assert_eq!(socket.read().await, encode::login("hero", "5.33", "grant"));
        socket
            .write("%xt%loginResponse%-1%true%7%Hero%Welcome%0%")
            .await;
        assert_eq!(socket.read().await, encode::first_join());
        socket.send(json!({
            "cmd":"moveToArea","areaId":42,"areaName":"battleunderb-1","strMapName":"battleunderb","strMapFileName":"Cave/Fixture.swf",
            "uoBranch":[{"entID":7,"strUsername":"Hero","strFrame":"Enter","strPad":"Spawn",
                         "intHP":1000,"intHPMax":1000,"intMP":80,"intMPMax":100,"intState":1}],
            "mondef":[{"MonID":"6","strMonName":"Skeleton Warrior","sRace":"Undead"}],
            "monmap":[{"MonMapID":1,"strFrame":"Vault"}],
            "monBranch":[{"MonMapID":1,"MonID":6,"intHP":100,"intHPMax":100,"intState":1}]
        })).await;
        socket
            .write(r#"%xt%server%-1%You joined "battleunderb-1"!%"#)
            .await;
        let (area, me) = (AreaId(42), EntityId(7));
        assert_eq!(
            socket.read().await,
            encode::move_to_cell(area, "Enter", "Spawn")
        );
        assert_eq!(socket.read().await, encode::retrieve_user_data(area, me));
        socket.send(json!({"cmd":"initUserData","uid":7,"data":{
            "CharID":4242,"iUpgDays":-1,"ia1":0,"strUsername":"Hero","intLevel":50,"strClassName":"Warrior","iBagSlots":50
        }})).await;
        assert_eq!(socket.read().await, encode::retrieve_inventory(area, me));
        socket
            .send(json!({"cmd":"sAct","actions":{"active":[
                {"ref":"aa","nam":"Auto Attack","cd":2000,"tgt":"h","mp":-10},
                {"ref":"a1","nam":"Strike","cd":4000,"tgt":"h","mp":10}
            ]}}))
            .await;
        socket.send(json!({"cmd":"loadInventoryBig","items":[
            {"ItemID":8,"CharItemID":53,"sName":"Warrior","sType":"Class","sES":"ar","bEquip":1,"iQty":0},
            {"ItemID":78457,"CharItemID":55,"sName":"Sword","sType":"Sword","sES":"Weapon","iQty":1,
             "ProcID":"419","iEnh":9}
        ]})).await;
        self.map().await;
        socket
    }
}

struct Socket(BufReader<TcpStream>);

impl Socket {
    async fn read(&mut self) -> String {
        let mut bytes = Vec::new();
        self.0.read_until(0, &mut bytes).await.unwrap();
        assert_eq!(bytes.pop(), Some(0), "connection closed");
        String::from_utf8(bytes).unwrap()
    }

    async fn write(&mut self, packet: &str) {
        self.0
            .get_mut()
            .write_all(format!("{packet}\0").as_bytes())
            .await
            .unwrap();
    }

    async fn send(&mut self, body: Value) {
        self.write(&json!({"t":"xt","b":{"r":-1,"o":body}}).to_string())
            .await;
    }
}

async fn execute(runtime: &Runtime, entry: &std::path::Path) -> (Outcome, Vec<String>) {
    let packages = tempfile::tempdir().unwrap();
    let logs = Arc::new(Mutex::new(Vec::new()));
    let sink = logs.clone();
    let inbox = runtime.inbox();
    let (finished, outcome) = oneshot::channel();
    let (_run, _, worker) = Run::start(
        ScriptExecution {
            launch: Launch {
                entry: entry.to_owned(),
                inputs: Supplied::Values(Values::new()),
            },
            packages: packages.path().to_owned(),
            limits: Limits::default(),
            log: Box::new(move |_, message| sink.lock().unwrap().push(message.to_string())),
            player: Box::new(move |msg| inbox.post(Msg::Script(msg))),
            dialogs: Box::new(|msg| {
                if let scripting::ToDialogs::Open(dialog) = msg {
                    dialog.cancel();
                }
            }),
        },
        move |result| {
            let _ = finished.send(result);
        },
    )
    .unwrap();
    let result = outcome.await.unwrap();
    worker.join().await;
    (result, logs.lock().unwrap().clone())
}

async fn run_script(runtime: &Runtime, entry: &std::path::Path) -> Vec<String> {
    let (result, logs) = execute(runtime, entry).await;
    assert_eq!(result, Outcome::Completed, "{logs:?}");
    logs
}

#[tokio::test]
async fn lite_signs_in_and_runs_the_farm_example_without_a_viewport_or_frames() {
    tokio::time::timeout(Duration::from_secs(15), exercise(None))
        .await
        .expect("Lite stalled");
}

#[tokio::test]
async fn lite_bank_withdraw_batch_continues_after_a_failed_fetch() {
    let fixture = tempfile::tempdir().unwrap();
    let entry = fixture.path().join("bank.ts");
    std::fs::write(
        &entry,
        r#"import { Bank } from "mira";
export default function* () {
  console.log(JSON.stringify(yield* Bank.withdrawBatch(["Gem", "Quartz", "Ore"])));
}"#,
    )
    .unwrap();
    let check = with_lite(
        async |runtime| assert_eq!(run_script(runtime, &entry).await, ["[false,false,true]"]),
        async |server, socket| {
            server
                .reply("char/bank", "503 Service Unavailable", Value::Null)
                .await;
            server
                .post("char/bank")
                .await
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 80\r\nConnection: close\r\n\r\n[")
                .await
                .unwrap();
            let rows = json!([
                {"ItemID":50,"CharItemID":57,"sName":"Gem","iQty":1,"bBank":1},
                {"ItemID":51,"CharItemID":56,"sName":"Ore","iQty":1,"bBank":1}
            ]);
            server.reply("char/bank", "200 OK", rows).await;
            assert_eq!(
                socket.read().await,
                encode::bank_to_inv(AreaId(42), ItemId(51), mira_protocol::CharItemId(56))
            );
            socket
                .send(json!({"cmd":"bankToInv","ItemID":51,"CharItemID":56,"bSuccess":1}))
                .await;
        },
    );
    tokio::time::timeout(Duration::from_secs(15), check)
        .await
        .expect("Lite stalled");
}

#[tokio::test]
#[ignore = "needs scripts/build-skua and MIRA_SKUA_TEST_HOME with a Scripts checkout"]
async fn lite_runs_corebots_through_the_bundled_skua_worker() {
    if !crate::test_support::in_own_process() {
        return;
    }
    let home = std::path::PathBuf::from(std::env::var("MIRA_SKUA_TEST_HOME").unwrap());
    let tmp = tempfile::tempdir().unwrap();
    let resources = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("target/Resources");
    scripting::init_skua_runner(
        crate::packages::dotnet::init(
            &resources,
            tmp.path().join("runtime"),
            Default::default(),
            Default::default(),
        ),
        home.clone(),
        tmp.path().join("packages"),
        tmp.path().join("cache"),
    );
    tokio::time::timeout(Duration::from_secs(90), exercise(Some(&home)))
        .await
        .expect("Skua stalled");
}

async fn with_lite(
    script: impl AsyncFnOnce(&Runtime),
    respond: impl AsyncFnOnce(&Server, &mut Socket),
) {
    let server = Server(TcpListener::bind("127.0.0.1:0").await.unwrap());
    let network = net::PlayerNetwork::offline(server.0.local_addr().unwrap());
    let (exit, exited) = oneshot::channel();
    let (outputs, rx) = async_channel::unbounded();
    let (extras, presentation) = watch::channel(Default::default());
    let (profiles, library) = watch::channel(Default::default());
    let seat = Roster::default().seat();
    let (mut runtime, worker) = Runtime::spawn(
        PlayerLaunch {
            preferences: Default::default(),
            storage: None,
            network: Arc::new(network),
            outputs,
            captured: packet_capture::pending().0,
            stats: watch::channel(None).0,
            automation: Automation::default(),
            extras: presentation,
            profiles: library,
            armies: Armies::new(Default::default()),
            roster: seat.viewer(),
            span: tracing::Span::none(),
            previous: None,
        },
        exit,
    )
    .unwrap();
    assert!(runtime.is_lite());
    runtime.sign_in(
        Credentials {
            username: "Hero".into(),
            password: "fixture".into(),
        },
        Some("Twilly".into()),
    );
    let tab = async {
        let mut loaded = false;
        let mut online = false;
        let mut located = false;
        while !online || !located {
            match rx.recv().await.unwrap() {
                Output::Loaded => loaded = true,
                Output::Connection(ConnectionStatus::Online { server, player }) => {
                    assert_eq!(server.as_deref(), Some("Twilly"));
                    assert_eq!(player.name, "Hero");
                    online = true;
                }
                Output::Location(Some(arrival)) => {
                    assert_eq!(arrival.location.map, "battleunderb");
                    assert_eq!(arrival.location.cell, "Enter");
                    located = true;
                }
                Output::Connection(ConnectionStatus::Failed(why)) => panic!("{why}"),
                Output::FrameClock(true) => panic!("unexpected frame clock"),
                _ => {}
            }
        }
        assert!(loaded);
        script(&runtime).await;
    };
    let game = async {
        let mut socket = server.join().await;
        respond(&server, &mut socket).await;
        socket
    };
    let ((), _connection) = tokio::join!(tab, game);
    runtime.stop();
    worker.join().await;
    exited.await.unwrap().unwrap();
    drop((extras, profiles));
}

async fn exercise(skua: Option<&std::path::Path>) {
    let tab = async |runtime: &Runtime| {
        let (reply, choices) = async_channel::bounded(1);
        runtime.command(Command::JumpChoices {
            here: Location {
                map: "battleunderb".into(),
                room: Some(1),
                house: None,
                cell: "Enter".into(),
                pad: "Spawn".into(),
            },
            include_cells: true,
            reply,
        });
        let choices = choices.recv().await.unwrap().unwrap();
        assert_eq!(choices.cells.unwrap(), ["Enter", "Vault"]);
        assert_eq!(choices.pads, ["Spawn"]);
        let farm = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/farm.ts");
        let logs = run_script(runtime, &farm).await;
        assert_eq!(logs, ["holding 5 Bone Dust"]);
        if let Some(home) = skua {
            let entry = home.join("Scripts/Dailies/FreeDailyBoost[Mem].cs");
            let daily = run_script(runtime, &entry).await;
            assert!(
                daily.iter().any(|line| line.contains("Bot Configured")),
                "{daily:?}"
            );
            let fixture = tempfile::tempdir().unwrap();
            let check = fixture.path().join("CheckInventory.cs");
            std::fs::write(
                &check,
                r#"//cs_include Scripts/CoreBots.cs
using Skua.Core.Interfaces;
public class CheckInventory {
    public void ScriptMain(IScriptInterface bot) {
        var core = CoreBots.Instance;
        var servers = bot.Servers.ServerList;
        if (!string.IsNullOrEmpty(bot.Player.Password) || servers.Count != 3
            || servers[0].IP != "one.aq.com" || servers[0].Port != 5588 || !servers[1].Upgrade)
            throw new System.Exception("Wrong login details");
        var weapon = bot.Inventory.GetItem(78457) ?? throw new System.Exception("Missing weapon");
        if (core.GetItemProperty<int>(weapon, "ProcID") != 419 || core.GetItemProperty<int>(weapon, "iEnh") != 9)
            throw new System.Exception("Wrong weapon enhancement");
        if (!core.CheckInventory("Bone Dust", 5))
            throw new System.Exception("The farmed stack is missing");
        if (!core.CheckInventory("Silver Ore") || !bot.Inventory.Contains("Silver Ore"))
            throw new System.Exception("Missing bank withdrawal");
        for (int i = 0; i < 10; ++i)
            if (core.CheckInventory("Voucher of Nulgath (non-mem)"))
                throw new System.Exception("Unexpected voucher");
    }
}"#,
            )
            .unwrap();
            run_script(runtime, &check).await;

            let unknown = fixture.path().join("Unsupported.cs");
            std::fs::write(
                &unknown,
                r#"using Skua.Core.Interfaces;
public class Unsupported {
    public void ScriptMain(IScriptInterface bot) {
        bot.Flash.GetGameObject<int>("world.unknownGameplayField");
    }
}"#,
            )
            .unwrap();
            let (result, logs) = execute(runtime, &unknown).await;
            assert!(
                matches!(&result, Outcome::Failed { message, .. }
                if message.contains("world.unknownGameplayField") && message.contains("regular Mira")),
                "{result:?} {logs:?}"
            );
        }
    };
    let game = async |server: &Server, socket: &mut Socket| {
        server.reply("char/bank", "200 OK", json!([
            {"ItemID":51,"CharItemID":56,"sName":"Silver Ore","sType":"Resource","iQty":1,"iStk":50,"bBank":1}
        ])).await;
        assert_eq!(
            socket.read().await,
            encode::move_to_cell(AreaId(42), "Vault", "Spawn")
        );
        let attack = socket.read().await;
        assert!(
            attack.starts_with("%xt%zm%gar%") && attack.contains("m:1"),
            "{attack}"
        );
        socket.send(json!({"cmd":"dropItem","items":{"50":{"sName":"Bone Dust","sType":"Resource","iQty":5,"iStk":999}}})).await;
        loop {
            let packet = socket.read().await;
            if packet == encode::get_drop(AreaId(42), ItemId(50)) {
                break;
            }
            assert!(packet.starts_with("%xt%zm%gar%"), "{packet}");
        }
        socket
            .send(json!({"cmd":"getDrop","bSuccess":1,"ItemID":50,"CharItemID":54}))
            .await;
        if skua.is_some() {
            loop {
                let request = socket.read().await;
                if request.starts_with("%xt%zm%mailList%") {
                    socket
                        .send(json!({"cmd":"mailList","mails":[],"next":0}))
                        .await;
                } else if request.starts_with("%xt%zm%bankToInv%") {
                    assert_eq!(
                        request,
                        encode::bank_to_inv(AreaId(42), ItemId(51), mira_protocol::CharItemId(56))
                    );
                    socket
                        .send(json!({"cmd":"bankToInv","ItemID":51,"CharItemID":56,"bSuccess":1}))
                        .await;
                    break;
                }
            }
        }
    };
    with_lite(tab, game).await;
}
