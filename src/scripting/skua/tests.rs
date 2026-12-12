use std::{
    cell::RefCell,
    os::unix::net::UnixStream,
    path::PathBuf,
    rc::Rc,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
};

use super::{worker::read, worker::write, *};
use crate::scripting::calls::RunId;
use crate::{
    bridge::{Events, Value as Flash},
    domain::testing::FakeLoader,
    scripting::{
        feeds::{self, Tab},
        inputs::Definition,
        limits::Clock,
    },
};

fn compiled() -> Compiled {
    Compiled {
        assembly: PathBuf::from("/cache/entry.dll"),
        core: None,
        class: "FreeDailyBoost".into(),
        sources: Default::default(),
        source_hashes: None,
        outputs: Default::default(),
        definition: Definition::new(Vec::new()),
        unread: None,
    }
}

struct Home(PathBuf);

impl Home {
    fn new() -> Self {
        let path = env::temp_dir().join(format!("mira-skua-files-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&path).unwrap();
        Self(path)
    }

    fn in_use(&self) -> bool {
        let in_use = |path: &Path| {
            let home = fs::File::open(path).unwrap();
            match home.try_lock() {
                Ok(()) => {
                    home.unlock().unwrap();
                    false
                }
                Err(fs::TryLockError::WouldBlock) => true,
                Err(error) => panic!("{error}"),
            }
        };
        let home = in_use(&self.0);
        assert_eq!(in_use(&self.0.join("packages/mixed")), home);
        home
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct Harness {
    home: Home,
    session: Session,
    commands: mpsc::Receiver<Command>,
    inbox: mpsc::Sender<Command>,
    calls: Rc<RefCell<Vec<calls::Request>>>,
    logs: mpsc::Receiver<String>,
}

fn harness(worker: Arc<Worker>, grace: Duration) -> Harness {
    let (inbox, commands) = mpsc::channel();
    let run = RunId(7);
    assert!(worker.admit(run, &inbox));
    let calls = Rc::new(RefCell::new(Vec::new()));
    let seen = calls.clone();
    let (logged, logs) = mpsc::channel();
    let link = Link {
        run,
        player: Rc::new(move |message| {
            if let ToPlayer::Call(call) = message {
                seen.borrow_mut().push(call.request.clone());
                call.reply.send(Ok(json!("pong")));
            }
        }),
        dialogs: Rc::new(|_| {}),
        commands: inbox.clone(),
    };
    let home = Home::new();
    let packages = home.0.join("packages");
    let entry = packages.join("mixed/test.cs");
    fs::create_dir_all(entry.parent().unwrap()).unwrap();
    fs::write(&entry, "").unwrap();
    Harness {
        session: Session {
            files: Some(Arc::new(
                SkuaScripts::acquire(&home.0, &packages, &entry).unwrap(),
            )),
            worker,
            link,
            log: Box::new(move |_, text| {
                let _ = logged.send(text.to_owned());
            }),
            grace,
        },
        home,
        commands,
        inbox,
        calls,
        logs,
    }
}

fn frame(stream: &mut UnixStream, value: Json) {
    write(stream, &value).unwrap();
}

fn next(stream: &mut UnixStream) -> Json {
    read(stream).unwrap().expect("a frame")
}

#[test]
fn a_run_starts_relays_calls_and_ends_when_the_worker_says() {
    let (ours, mut theirs) = UnixStream::pair().unwrap();
    let harness = harness(Worker::connected(ours), STOP_GRACE);
    let fake = thread::spawn(move || {
        let start = next(&mut theirs);
        frame(
            &mut theirs,
            json!({ "type": "call", "run": 7, "id": 1, "request": {
                "domain": "skua", "op": "call", "function": "skua.availableMonsters"
            }}),
        );
        let reply = next(&mut theirs);
        frame(
            &mut theirs,
            json!({ "type": "call", "run": 7, "id": 2, "request": { "domain": "player", "op": "flyAway" } }),
        );
        let refused = next(&mut theirs);
        frame(
            &mut theirs,
            json!({ "type": "call", "run": 7, "id": 4, "request": { "domain": "player", "op": "cell" } }),
        );
        let _cell = next(&mut theirs);
        frame(
            &mut theirs,
            json!({ "type": "log", "run": 7, "level": "info", "text": "Bot Started" }),
        );
        frame(
            &mut theirs,
            json!({ "type": "ended", "run": 7, "outcome": { "kind": "completed" } }),
        );
        frame(
            &mut theirs,
            json!({ "type": "call", "run": 7, "id": 3, "request": {
                "domain": "skua", "op": "call", "function": "isNull", "args": ["late"]
            }}),
        );
        (start, reply, refused)
    });
    let options: Values = serde_json::from_value(json!({ "Mode": "Farm Mode" })).unwrap();
    let outcome = harness.session.run(
        &compiled(),
        Path::new("/skua/Scripts/Dailies/FreeDailyBoost.cs"),
        options,
        &Clock::new(),
        &harness.commands,
    );
    let (start, reply, refused) = fake.join().unwrap();
    assert_eq!(outcome, Outcome::Completed);
    assert!(!harness.home.in_use());
    assert_eq!(
        start,
        json!({
            "type": "start", "run": 7, "assembly": "/cache/entry.dll", "core": null,
            "class": "FreeDailyBoost", "script": "/skua/Scripts/Dailies/FreeDailyBoost.cs",
            "options": { "Mode": "Farm Mode" }
        })
    );
    assert_eq!(
        reply,
        json!({ "type": "reply", "run": 7, "id": 1, "ok": "pong" })
    );
    assert_eq!(refused["id"], 2);
    assert!(refused["error"].as_str().is_some());
    assert_eq!(
        *harness.calls.borrow(),
        [
            calls::Request::Skua(Request::Call {
                function: "skua.availableMonsters".into(),
                args: Vec::new(),
            }),
            calls::Request::Player(crate::scripting::player::Request::Cell),
        ]
    );
    assert_eq!(harness.logs.try_iter().collect::<Vec<_>>(), ["Bot Started"]);
}

#[test]
fn only_skua_alerts_are_logged_when_dialogs_open() {
    let (ours, _theirs) = UnixStream::pair().unwrap();
    let mut harness = harness(Worker::connected(ours), STOP_GRACE);
    let (opened, dialogs) = mpsc::channel();
    harness.session.link.dialogs = Rc::new(move |message| opened.send(message).unwrap());
    let requests = [
        json!({
            "op": "alert", "title": "EnhanceEquipped crashed",
            "message": "Cannot convert null to 'int'\nCoreBots.cs"
        }),
        json!({"op": "alert", "message": "Bank full"}),
        json!({"op": "prompt", "message": "Name?", "default": "Hero"}),
        json!({"op": "confirm", "message": "Continue?"}),
        json!({"op": "choose", "message": "Mode?", "choices": ["Solo", "Group"]}),
    ];
    for (id, request) in (1..).zip(requests) {
        harness.session.handle(Inbound::Ask {
            run: 7,
            id,
            request,
        });
        assert!(
            matches!(dialogs.try_recv(), Ok(ToDialogs::Open(dialog)) if dialog.id == CallId(id))
        );
    }
    assert_eq!(
        harness.logs.try_iter().collect::<Vec<_>>(),
        [
            "EnhanceEquipped crashed\nCannot convert null to 'int'\nCoreBots.cs",
            "Bank full"
        ]
    );
}

#[test]
fn stopping_asks_the_worker_and_waits_for_it_to_end_the_run() {
    let (ours, mut theirs) = UnixStream::pair().unwrap();
    let worker = Worker::connected(ours);
    let harness = harness(worker.clone(), STOP_GRACE);
    harness.inbox.send(Command::Stop).unwrap();
    let fake = thread::spawn(move || {
        let start = next(&mut theirs);
        let stop = next(&mut theirs);
        frame(
            &mut theirs,
            json!({ "type": "ended", "run": 7, "outcome": { "kind": "stopped" } }),
        );
        (start["type"].clone(), stop, theirs)
    });
    let outcome = harness.session.run(
        &compiled(),
        Path::new("/x.cs"),
        Values::new(),
        &Clock::new(),
        &harness.commands,
    );
    let (start, stop, _open) = fake.join().unwrap();
    assert_eq!(outcome, Outcome::Stopped);
    assert_eq!(start, "start");
    assert_eq!(stop, json!({ "type": "stop", "run": 7 }));
    let (other, _) = mpsc::channel();
    assert!(worker.admit(RunId(8), &other));
}

#[test]
fn a_run_that_fails_after_its_stop_is_stopped_and_logs_the_failure() {
    let (ours, mut theirs) = UnixStream::pair().unwrap();
    let harness = harness(Worker::connected(ours), STOP_GRACE);
    harness.inbox.send(Command::Stop).unwrap();
    let fake = thread::spawn(move || {
        let _start = next(&mut theirs);
        let _stop = next(&mut theirs);
        frame(
            &mut theirs,
            json!({ "type": "ended", "run": 7, "outcome": {
                "kind": "failed", "message": "cleanup broke", "stack": "at Script.Stopping()"
            }}),
        );
        theirs
    });
    let outcome = harness.session.run(
        &compiled(),
        Path::new("/x.cs"),
        Values::new(),
        &Clock::new(),
        &harness.commands,
    );
    let _open = fake.join().unwrap();
    assert_eq!(outcome, Outcome::Stopped);
    assert_eq!(
        harness.logs.try_iter().collect::<Vec<_>>(),
        ["cleanup broke\nat Script.Stopping()"]
    );
}

#[test]
fn a_run_that_ignores_stop_is_abandoned_and_its_worker_retired() {
    let (ours, mut theirs) = UnixStream::pair().unwrap();
    theirs
        .set_write_timeout(Some(Duration::from_millis(200)))
        .unwrap();
    let worker = Worker::connected(ours);
    let mut harness = harness(worker.clone(), Duration::from_millis(50));
    harness.session.log = Box::new(|_, _| thread::sleep(Duration::from_millis(1)));
    let ended = Arc::new(AtomicBool::new(false));
    let fake = thread::spawn({
        let ended = ended.clone();
        move || {
            let _start = next(&mut theirs);
            let started = Instant::now();
            let log = json!({ "type": "log", "run": 7, "level": "info", "text": "still going" });
            while !ended.load(Ordering::SeqCst)
                && started.elapsed() < Duration::from_secs(5)
                && write(&mut theirs, &log).is_ok()
            {}
        }
    });
    let clock = Clock::new();
    let inbox = harness.inbox.clone();
    let started = Instant::now();
    let outcome = thread::scope(|scope| {
        scope.spawn(|| {
            thread::sleep(Duration::from_millis(200));
            clock.request_stop();
            let _ = inbox.send(Command::Stop);
        });
        harness.session.run(
            &compiled(),
            Path::new("/x.cs"),
            Values::new(),
            &clock,
            &harness.commands,
        )
    });
    assert!(started.elapsed() < Duration::from_secs(1));
    assert_eq!(outcome, Outcome::Stopped);
    ended.store(true, Ordering::SeqCst);
    fake.join().unwrap();
    let (other, _) = mpsc::channel();
    assert!(!worker.admit(RunId(8), &other));
}

#[test]
fn a_run_that_ended_while_its_stop_ran_out_keeps_its_worker() {
    let (ours, mut theirs) = UnixStream::pair().unwrap();
    let worker = Worker::connected(ours);
    let mut harness = harness(worker.clone(), Duration::from_millis(50));
    harness.session.log = Box::new(|_, _| thread::sleep(Duration::from_millis(1)));
    harness.inbox.send(Command::Stop).unwrap();
    let fake = thread::spawn(move || {
        let _start = next(&mut theirs);
        let _stop = next(&mut theirs);
        let log = json!({ "type": "log", "run": 7, "level": "info", "text": "cleaning up" });
        for _ in 0..500 {
            write(&mut theirs, &log).unwrap();
        }
        frame(
            &mut theirs,
            json!({ "type": "ended", "run": 7, "outcome": { "kind": "stopped" } }),
        );
        theirs
    });
    let outcome = harness.session.run(
        &compiled(),
        Path::new("/x.cs"),
        Values::new(),
        &Clock::new(),
        &harness.commands,
    );
    let _open = fake.join().unwrap();
    assert_eq!(outcome, Outcome::Stopped);
    let (other, _) = mpsc::channel();
    assert!(worker.admit(RunId(8), &other));
}

#[test]
fn a_start_too_large_to_send_fails_the_run() {
    let (ours, _theirs) = UnixStream::pair().unwrap();
    let harness = harness(Worker::connected(ours), STOP_GRACE);
    let options: Values = serde_json::from_value(json!({ "Note": "x".repeat(17 << 20) })).unwrap();
    let outcome = harness.session.run(
        &compiled(),
        Path::new("/x.cs"),
        options,
        &Clock::new(),
        &harness.commands,
    );
    assert!(matches!(outcome, Outcome::Failed { .. }), "{outcome:?}");
}

#[test]
fn a_stop_during_startup_never_sends_start_to_the_worker() {
    let (ours, mut theirs) = UnixStream::pair().unwrap();
    let worker = Worker::connected(ours);
    let harness = harness(worker.clone(), STOP_GRACE);
    let clock = Clock::new();
    clock.stop_now();
    let outcome = harness.session.run(
        &compiled(),
        Path::new("/x.cs"),
        Values::new(),
        &clock,
        &harness.commands,
    );
    assert_eq!(outcome, Outcome::Stopped);
    assert!(!harness.home.in_use());
    worker.send(&json!({"type": "next"})).unwrap();
    assert_eq!(next(&mut theirs), json!({"type": "next"}));
}

#[test]
fn a_hard_stop_still_stops_the_run_and_keeps_the_worker_when_the_run_ends() {
    let (ours, mut theirs) = UnixStream::pair().unwrap();
    theirs
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    let worker = Worker::connected(ours);
    let harness = harness(worker.clone(), STOP_GRACE);
    let clock = Clock::new();
    let outcome = thread::scope(|scope| {
        scope.spawn(|| {
            assert_eq!(next(&mut theirs)["type"], "start");
            assert!(harness.home.in_use());
            clock.stop_now();
            harness.inbox.send(Command::Stop).unwrap();
        });
        harness.session.run(
            &compiled(),
            Path::new("/x.cs"),
            Values::new(),
            &clock,
            &harness.commands,
        )
    });
    assert_eq!(outcome, Outcome::Stopped);
    assert_eq!(next(&mut theirs), json!({ "type": "stop", "run": 7 }));
    assert!(harness.home.in_use());
    frame(
        &mut theirs,
        json!({ "type": "call", "run": 7, "id": 5, "request": { "domain": "player", "op": "cell" } }),
    );
    let refused = next(&mut theirs);
    assert_eq!(refused["id"], 5);
    assert!(refused["error"].as_str().is_some());
    frame(
        &mut theirs,
        json!({ "type": "ended", "run": 7, "outcome": { "kind": "stopped" } }),
    );
    let (other, received) = mpsc::channel();
    assert!(worker.admit(RunId(8), &other));
    frame(
        &mut theirs,
        json!({ "type": "log", "run": 8, "level": "info", "text": "next" }),
    );
    received.recv_timeout(Duration::from_secs(2)).unwrap();
    assert!(!harness.home.in_use());
}

#[test]
fn a_panicking_session_keeps_scripts_until_its_worker_exits() {
    let (ours, mut theirs) = UnixStream::pair().unwrap();
    let worker = Worker::connected(ours);
    let mut harness = harness(worker.clone(), STOP_GRACE);
    let (other, received) = mpsc::channel();
    assert!(worker.admit(RunId(8), &other));
    harness.session.log = Box::new(|_, _| panic!("log failed"));
    frame(
        &mut theirs,
        json!({ "type": "log", "run": 7, "level": "info", "text": "hello" }),
    );
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        harness.session.run(
            &compiled(),
            Path::new("/x.cs"),
            Values::new(),
            &Clock::new(),
            &harness.commands,
        )
    }));
    assert!(result.is_err());
    assert!(harness.home.in_use());
    assert_eq!(next(&mut theirs)["type"], "start");
    assert_eq!(next(&mut theirs)["type"], "stop");
    drop(theirs);
    assert!(matches!(
        received.recv_timeout(Duration::from_secs(2)),
        Ok(Command::Skua(Event::Lost(_)))
    ));
    assert!(!harness.home.in_use());
}

#[test]
fn a_reply_too_large_to_send_becomes_an_error() {
    let (ours, mut theirs) = UnixStream::pair().unwrap();
    let harness = harness(Worker::connected(ours), STOP_GRACE);
    harness
        .inbox
        .send(Command::Reply {
            id: CallId(3),
            reply: Ok(json!("x".repeat(17 << 20))),
        })
        .unwrap();
    let fake = thread::spawn(move || {
        let _start = next(&mut theirs);
        let reply = next(&mut theirs);
        frame(
            &mut theirs,
            json!({ "type": "ended", "run": 7, "outcome": { "kind": "completed" } }),
        );
        reply
    });
    let outcome = harness.session.run(
        &compiled(),
        Path::new("/x.cs"),
        Values::new(),
        &Clock::new(),
        &harness.commands,
    );
    let reply = fake.join().unwrap();
    assert_eq!(outcome, Outcome::Completed);
    assert_eq!(reply["id"], 3);
    assert!(reply["error"].as_str().is_some());
}

#[test]
fn losing_the_worker_fails_the_run() {
    let (ours, mut theirs) = UnixStream::pair().unwrap();
    let harness = harness(Worker::connected(ours), STOP_GRACE);
    let fake = thread::spawn(move || {
        let _start = next(&mut theirs);
    });
    let outcome = harness.session.run(
        &compiled(),
        Path::new("/x.cs"),
        Values::new(),
        &Clock::new(),
        &harness.commands,
    );
    fake.join().unwrap();
    assert!(!harness.home.in_use());
    assert_eq!(
        outcome,
        Outcome::Failed {
            message: "The Skua runner quit.".into(),
            stack: None
        }
    );
}

#[tokio::test]
async fn calls_reach_only_skua_and_flash_exports_and_events_stream_raw() {
    let loader = FakeLoader::new(|callback, args| {
        assert!(
            matches!(callback, "skua.walkTo" | "flash.getGameObject"),
            "{callback}"
        );
        assert_eq!(args.len(), 1);
        Ok(Flash::String("{}".into()))
    });
    let events = Events::default();
    let tab = Tab::default();
    let feeds = tab.feeds();
    let subscribe = |wants| events.subscribe_unbounded(wants);
    assert_eq!(
        serve(
            &loader,
            true,
            subscribe,
            &feeds,
            Request::Call {
                function: "skua.walkTo".into(),
                args: vec![json!(100)],
            }
        ),
        Ok(json!("{}"))
    );
    assert_eq!(
        serve(
            &loader,
            true,
            |wants| events.subscribe_unbounded(wants),
            &feeds,
            Request::Call {
                function: "flash.getGameObject".into(),
                args: vec![json!("world.strFrame")],
            }
        ),
        Ok(json!("{}"))
    );
    for refused in ["auth.login", "skua.notAFunction", "getGameObject"] {
        assert_eq!(
            serve(
                &loader,
                true,
                |wants| events.subscribe_unbounded(wants),
                &feeds,
                Request::Call {
                    function: refused.into(),
                    args: Vec::new(),
                }
            ),
            Err(CallError::NotExposed(refused.into()))
        );
    }
    assert_eq!(
        serve(
            &loader,
            true,
            |wants| events.subscribe_unbounded(wants),
            &feeds,
            Request::Call {
                function: "world.jumpToCell".into(),
                args: Vec::new(),
            }
        ),
        Err(CallError::NotExposed("world.jumpToCell".into()))
    );
    let id: FeedId = serde_json::from_value(json!(1)).unwrap();
    assert_eq!(
        serve(
            &loader,
            true,
            |wants| events.subscribe_unbounded(wants),
            &feeds,
            Request::Events { id }
        ),
        Ok(Json::Null)
    );
    tab.turn();
    events.publish(&LoaderEvent::Progress { percent: 40 });
    events.publish(&LoaderEvent::Debug {
        message: "ignored".into(),
    });
    events.publish(&LoaderEvent::Connection {
        status: "OnConnectionLost".into(),
    });
    events.publish(&LoaderEvent::Loaded);
    events.publish(&LoaderEvent::ExtensionResponse {
        packet: r#"{"cmd":"ct"}"#.into(),
    });
    events.publish(&LoaderEvent::SmartFoxDebug {
        line: "[Sending - STR]: %xt%zm%moveToCell%1%Enter%Spawn%".into(),
    });
    tab.turn();
    let next = || serde_json::from_value(json!({ "op": "next", "id": 1 })).unwrap();
    assert_eq!(
        feeds::serve(&feeds, next()).await,
        Ok(json!({ "lagged": false, "items": [
            { "event": "loaded" },
            { "event": "connection", "status": "OnConnectionLost" },
            { "event": "loaded" },
            { "event": "extensionResponse", "packet": r#"{"cmd":"ct"}"# },
            { "event": "smartFoxDebug", "line": "[Sending - STR]: %xt%zm%moveToCell%1%Enter%Spawn%" },
        ]}))
    );
}

#[derive(Default)]
struct Room {
    map: String,
    cell: String,
    loading: bool,
    reloading: bool,
    ignores_goto: bool,
    target: Option<f64>,
    fired: usize,
}

fn room_with_a_frogzard(room: &Rc<RefCell<Room>>, events: &Rc<Events>) -> Rc<FakeLoader> {
    let (room, events) = (room.clone(), events.clone());
    let send = move |packet: &str| {
        events.publish(&LoaderEvent::SmartFoxDebug {
            line: format!("[Sending - STR]: {packet}"),
        });
    };
    Rc::new(FakeLoader::new(move |callback, args| {
        let mut room = room.borrow_mut();
        Ok(match (callback, args) {
            ("player.getReadiness", _) => Flash::Number(if room.reloading { 1.0 } else { 3.0 }),
            ("auth.isLoggedIn", _) => Flash::Bool(true),
            ("player.getMap", _) => Flash::String(room.map.clone()),
            ("player.getCell", _) => Flash::String(room.cell.clone()),
            ("world.isCellReady", [Flash::String(cell), ..]) => {
                Flash::Bool(!room.loading && *cell == room.cell)
            }
            ("player.getAuras", _) => Flash::List(Vec::new()),
            ("combat.hasTarget", _) => Flash::Bool(room.target.is_some()),
            ("world.getAvailableMonsterMapIds", _) => Flash::List(vec![Flash::Number(7.0)]),
            ("combat.attackMonster", _) => {
                room.target = Some(7.0);
                room.fired += 1;
                Flash::Bool(true)
            }
            ("combat.getSnapshot", _) => {
                let skill = Flash::Object(
                    [
                        ("cooldown".to_owned(), Flash::Number(0.0)),
                        ("castable".to_owned(), Flash::Bool(true)),
                    ]
                    .into(),
                );
                Flash::Object([("skills".to_owned(), Flash::List(vec![skill; 6]))].into())
            }
            ("combat.useSkill", _) => {
                room.fired += 1;
                Flash::Bool(true)
            }
            ("skua.jumpCorrectRoom", [Flash::String(cell), Flash::String(pad), ..]) => {
                (room.cell, room.loading, room.target) = (cell.clone(), true, None);
                send(&format!("%xt%zm%moveToCell%1%{cell}%{pad}%"));
                Flash::Null
            }
            ("flash.callGameFunction", [Flash::String(path), Flash::String(name)])
                if path == "world.goto" =>
            {
                if !room.ignores_goto {
                    (room.map, room.cell) = ("yulgar".into(), "Enter".into());
                    (room.loading, room.target) = (true, None);
                    send(&format!("%xt%zm%cmd%1%goto%{name}%"));
                }
                Flash::Null
            }
            ("flash.callGameFunction0", [Flash::String(path)])
                if path == "world.reloadCurrentMap" =>
            {
                (room.reloading, room.loading, room.target) = (true, true, None);
                Flash::Null
            }
            ("flash.callGameFunction", [Flash::String(path), Flash::String(packet)])
                if path == "sfc.sendString" =>
            {
                if let Some(cell) = packet.strip_prefix("%xt%zm%moveToCell%1%") {
                    room.cell = cell.split('%').next().unwrap_or_default().into();
                    (room.loading, room.target) = (true, None);
                }
                send(packet);
                Flash::Null
            }
            (other, args) => panic!("unexpected call {other} {args:?}"),
        })
    }))
}

struct Fighting {
    room: Rc<RefCell<Room>>,
    events: Rc<Events>,
    loader: Rc<FakeLoader>,
    tab: Tab,
    _settings: tokio::sync::watch::Sender<crate::automation::auto_attack::Settings>,
    _library: tokio::sync::watch::Sender<Arc<crate::domain::profiles::Library>>,
}

const TICK: Duration = crate::domain::combat::TICK;

fn jump() -> (&'static str, Vec<Json>) {
    (
        "skua.jumpCorrectRoom",
        vec![json!("r2"), json!("Spawn"), json!(true), json!(false)],
    )
}

fn goto() -> (&'static str, Vec<Json>) {
    (
        "flash.callGameFunction",
        vec![json!("world.goto"), json!("Ally")],
    )
}

impl Fighting {
    async fn start() -> Self {
        use crate::{
            automation::auto_attack,
            domain::{counter_attack::CounterAttacks, profiles::Library},
        };

        let room = Rc::new(RefCell::new(Room {
            map: "battleon".into(),
            cell: "Enter".into(),
            ..Room::default()
        }));
        let events = Rc::new(Events::default());
        let loader = room_with_a_frogzard(&room, &events);
        let (_settings, settings) = tokio::sync::watch::channel(auto_attack::Settings {
            enabled: true,
            profile: None,
        });
        let (_library, library) = tokio::sync::watch::channel(Arc::new(Library::default()));
        tokio::task::spawn_local(auto_attack::run(
            loader.clone(),
            settings,
            CounterAttacks::default(),
            {
                let events = events.clone();
                move |wants| events.subscribe(wants)
            },
            library,
        ));
        tokio::task::spawn_local(crate::domain::player::land_moves(loader.clone(), {
            let events = events.clone();
            move |wants| events.subscribe(wants)
        }));
        tokio::time::sleep(TICK * 2).await;
        assert!(room.borrow().fired > 0);
        Self {
            room,
            events,
            loader,
            tab: Tab::default(),
            _settings,
            _library,
        }
    }

    fn fired(&self) -> usize {
        self.room.borrow().fired
    }

    fn skua(&self, (function, args): (&str, Vec<Json>)) -> Reply {
        let request = Request::Call {
            function: function.into(),
            args,
        };
        serve(
            &self.loader,
            true,
            |wants| self.events.subscribe_unbounded(wants),
            &self.tab.feeds(),
            request,
        )
    }

    fn game_sends(&self, packet: &str) {
        self.events.publish(&LoaderEvent::SmartFoxDebug {
            line: format!("[Sending - STR]: {packet}\n"),
        });
    }

    async fn holds_fire(&self, long: Duration) {
        let fired = self.fired();
        tokio::time::sleep(long).await;
        assert_eq!(self.fired(), fired);
    }

    async fn holds_fire_until_the_cell_is_ready(&self) {
        self.holds_fire(Duration::from_secs(1)).await;
        self.room.borrow_mut().loading = false;
        assert!(self.fires_again().await);
    }

    async fn fires_again(&self) -> bool {
        let fired = self.fired();
        tokio::time::sleep(TICK * 2).await;
        self.fired() > fired
    }
}

#[tokio::test(start_paused = true)]
async fn auto_attack_holds_its_fire_while_a_skua_move_lands() {
    tokio::task::LocalSet::new()
        .run_until(async {
            let fighting = Fighting::start().await;
            assert_eq!(fighting.skua(jump()), Ok(Json::Null));
            fighting.holds_fire_until_the_cell_is_ready().await;

            let fighting = Fighting::start().await;
            assert_eq!(fighting.skua(goto()), Ok(Json::Null));
            fighting.holds_fire(Duration::from_secs(1)).await;
            fighting.game_sends("%xt%zm%moveToCell%1%Enter%Spawn%");
            fighting.holds_fire_until_the_cell_is_ready().await;
        })
        .await;
}

#[tokio::test(start_paused = true)]
async fn a_skua_move_that_never_lands_holds_fire_only_until_its_deadline() {
    for (name, issued, deadline) in [
        ("jump", jump(), Duration::from_secs(5)),
        ("goto", goto(), Duration::from_secs(20)),
    ] {
        tokio::task::LocalSet::new()
            .run_until(async {
                let fighting = Fighting::start().await;
                assert_eq!(fighting.skua(issued), Ok(Json::Null), "{name}");
                fighting.holds_fire(deadline - TICK).await;
                tokio::time::sleep(TICK).await;
                assert!(fighting.fires_again().await, "{name}");
            })
            .await;
    }
}

#[tokio::test(start_paused = true)]
async fn a_skua_goto_the_game_ignores_or_refuses_holds_fire_no_longer() {
    tokio::task::LocalSet::new()
        .run_until(async {
            let fighting = Fighting::start().await;
            fighting.room.borrow_mut().ignores_goto = true;
            assert_eq!(fighting.skua(goto()), Ok(Json::Null));
            assert!(fighting.fires_again().await);

            fighting.room.borrow_mut().ignores_goto = false;
            assert_eq!(fighting.skua(goto()), Ok(Json::Null));
            fighting.holds_fire(Duration::from_secs(1)).await;
            fighting.events.publish(&LoaderEvent::ExtensionResponse {
                packet: r#"{"type":"str","dataObj":["warning","-1","Ally could not be found."]}"#
                    .into(),
            });
            assert!(fighting.fires_again().await);
        })
        .await;
}

#[tokio::test(start_paused = true)]
async fn auto_attack_holds_its_fire_while_a_skua_map_reload_lands() {
    tokio::task::LocalSet::new()
        .run_until(async {
            let fighting = Fighting::start().await;
            let reload = (
                "flash.callGameFunction0",
                vec![json!("world.reloadCurrentMap")],
            );
            assert_eq!(fighting.skua(reload), Ok(Json::Null));
            tokio::time::sleep(Duration::from_secs(1)).await;
            fighting.room.borrow_mut().reloading = false;
            fighting.game_sends("%xt%zm%moveToCell%1%Enter%Spawn%");
            fighting.holds_fire_until_the_cell_is_ready().await;
        })
        .await;
}

#[tokio::test(start_paused = true)]
async fn auto_attack_pauses_again_for_a_second_move_in_the_same_cell() {
    tokio::task::LocalSet::new()
        .run_until(async {
            let fighting = Fighting::start().await;
            assert_eq!(fighting.skua(jump()), Ok(Json::Null));
            fighting.holds_fire_until_the_cell_is_ready().await;

            {
                let mut room = fighting.room.borrow_mut();
                (room.loading, room.target) = (true, None);
            }
            fighting.game_sends("%xt%zm%moveToCell%1%r2%Left%");
            fighting.holds_fire_until_the_cell_is_ready().await;
        })
        .await;
}

#[tokio::test(start_paused = true)]
async fn auto_attack_holds_its_fire_while_a_move_sent_as_a_raw_packet_lands() {
    tokio::task::LocalSet::new()
        .run_until(async {
            let fighting = Fighting::start().await;
            let sent = crate::domain::packets::send_to_server(
                &fighting.loader,
                "%xt%zm%moveToCell%1%r2%Left%",
            );
            assert_eq!(sent, Ok(true));
            fighting.holds_fire_until_the_cell_is_ready().await;
        })
        .await;
}

#[test]
#[ignore = "needs dotnet, scripts/build-skua and MIRA_SKUA_TEST_HOME with a Scripts checkout"]
fn free_daily_boost_runs_through_the_real_worker() {
    let home = PathBuf::from(std::env::var("MIRA_SKUA_TEST_HOME").unwrap());
    let resources = env::current_dir().unwrap().join("target/Resources");
    init(
        Source::new(Some(resources), home.clone()),
        home.clone(),
        home.join("../packages"),
        home.join("../cache"),
    );
    let game: serde_json::Map<String, Json> = serde_json::from_value(json!({
        "skua.isLoggedIn": true, "skua.isKicked": false,
        "flash.getGameObject:world.myAvatar.items.length": "3",
        "flash.getGameObject:world.mapLoadInProgress": "false",
        "flash.callGameFunction0:world.myAvatar.pMC.artLoaded": "true",
        "flash.getGameObject:world.myAvatar.dataLeaf.intHP": "2500",
        "flash.getGameObject:world.strMapName": "\"battleon\"",
        "flash.getGameObject:world.myAvatar.items": "[]",
        "flash.getGameObject:world.myAvatar.houseitems": "[]",
    }))
    .unwrap();
    let launch = Launch {
        entry: home.join("Scripts/Dailies/FreeDailyBoost[Mem].cs"),
        inputs: crate::scripting::Supplied::Values(Values::new()),
    };
    let (inbox, commands) = mpsc::channel();
    let link = Link {
        run: RunId(99),
        player: Rc::new(move |message| {
            let ToPlayer::Call(call) = message else {
                return;
            };
            let answer = match &call.request {
                calls::Request::Skua(Request::Call { function, args }) => {
                    let key = match args.first().and_then(Json::as_str) {
                        Some(path) => format!("{function}:{path}"),
                        None => function.clone(),
                    };
                    game.get(&key).cloned().unwrap_or(match function.as_str() {
                        "flash.isNull" => json!(false),
                        _ => Json::Null,
                    })
                }
                calls::Request::Feeds(_) => {
                    thread::sleep(Duration::from_millis(50));
                    json!({ "items": [], "lagged": false })
                }
                calls::Request::Auth(_) => json!(true),
                calls::Request::Player(crate::scripting::player::Request::State) => json!("idle"),
                _ => Json::Null,
            };
            call.reply.send(Ok(answer));
        }),
        dialogs: Rc::new(|message| {
            if let ToDialogs::Open(dialog) = message {
                dialog.cancel();
            }
        }),
        commands: inbox,
    };
    let (logged, logs) = mpsc::channel();
    let outcome = execute(
        &launch,
        &Clock::new(),
        &commands,
        Box::new(move |_, text| {
            let _ = logged.send(text.to_owned());
        }),
        link,
        tokio::sync::oneshot::channel().0,
        &Startup::default(),
    );
    let logs: Vec<String> = logs.try_iter().collect();
    assert_eq!(outcome, Outcome::Completed, "{logs:#?}");
    assert!(
        logs.iter().any(|line| line.contains("Bot Configured")),
        "{logs:#?}"
    );
}

#[test]
fn a_script_whose_options_could_not_be_read_gets_the_saved_values_as_they_are() {
    let saved: Values = serde_json::from_value(json!({ "Mode": "Farm Mode" })).unwrap();
    let unread = Compiled {
        unread: Some("needs the game".into()),
        ..compiled()
    };
    assert_eq!(
        options("Lich.cs", &unread, &Supplied::Values(saved.clone())),
        Ok(saved.clone())
    );
    assert_eq!(
        options("Lich.cs", &compiled(), &Supplied::Values(saved)),
        Ok(Values::new())
    );
}

#[test]
fn the_first_dotnet_with_net_10_or_later_is_used_from_path_then_the_login_shell() {
    use std::os::unix::fs::PermissionsExt;

    let mut random = [0; 8];
    getrandom::getrandom(&mut random).unwrap();
    let temp = std::env::temp_dir().join(format!("mira-dotnet-{:x}", u64::from_ne_bytes(random)));
    let fake = |dir: &str, runtimes: &str| {
        let dir = temp.join(dir);
        std::fs::create_dir_all(&dir).unwrap();
        let dotnet = dir.join("dotnet");
        std::fs::write(&dotnet, format!("#!/bin/sh\nprintf '{runtimes}'\n")).unwrap();
        std::fs::set_permissions(&dotnet, std::fs::Permissions::from_mode(0o755)).unwrap();
        dotnet
    };
    let old = fake(
        "old",
        "Microsoft.AspNetCore.App 10.0.1 [/x]\\nMicrosoft.NETCore.App 8.0.11 [/x]\\n",
    );
    let current = fake("current", "Microsoft.NETCore.App 10.0.15 [/x]\\n");
    let next = fake("next", "Microsoft.NETCore.App 11.0.0 [/x]\\n");
    let path =
        std::env::join_paths([temp.join("empty"), temp.join("old"), temp.join("current")]).unwrap();
    assert_eq!(
        usable(on_path(Some(path)), &|| false).unwrap().path,
        current
    );
    assert_eq!(
        usable([old.clone(), next.clone()], &|| false).unwrap().path,
        next
    );
    assert!(usable([old], &|| false).is_none());
    let hung = temp.join("hung/dotnet");
    std::fs::create_dir_all(hung.parent().unwrap()).unwrap();
    std::fs::write(&hung, "#!/bin/sh\nexec sleep 30\n").unwrap();
    std::fs::set_permissions(&hung, std::fs::Permissions::from_mode(0o755)).unwrap();
    let probing = Instant::now();
    assert!(probe(hung.clone(), Duration::from_millis(200), &|| false).is_none());
    assert!(probing.elapsed() < Duration::from_secs(5));

    let started = hung.with_extension("started");
    std::fs::write(&hung, "#!/bin/sh\n: > \"$0.started\"\nexec sleep 30\n").unwrap();
    for login_shell in [false, true] {
        let (session, _) = crate::ruffle::Runtime::observed();
        let exit = session.exit.clone();
        let session = RefCell::new(session);
        let stopped = || {
            if started.exists() {
                session.borrow_mut().stop();
            }
            exit.stopped()
        };
        let probing = Instant::now();
        if login_shell {
            assert!(from_login_shell(hung.as_os_str(), &stopped).is_empty());
        } else {
            assert!(usable([hung.clone(), temp.join("current/dotnet")], &stopped).is_none());
        }
        assert!(session.borrow().closing());
        assert!(probing.elapsed() < Duration::from_secs(2));
        std::fs::remove_file(&started).unwrap();
    }

    let mise = temp.join("mise/dotnet-root");
    std::fs::create_dir_all(&mise).unwrap();
    std::fs::write(mise.join("dotnet"), "").unwrap();
    std::fs::write(
        temp.join(".zshrc"),
        "path=(\"$ZDOTDIR/mise/dotnet-root\" $path)\nalias dotnet='dotnet --nologo'\necho 'from the rc files'\n",
    )
    .unwrap();
    let shell = temp.join("zsh");
    std::fs::write(
        &shell,
        format!(
            "#!/bin/sh\nZDOTDIR='{}' exec /bin/zsh \"$@\"\n",
            temp.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&shell, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::set_permissions(mise.join("dotnet"), std::fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(
        from_login_shell(shell.as_os_str(), &|| false).first(),
        Some(&mise.join("dotnet"))
    );
    std::fs::remove_dir_all(temp).unwrap();
}

#[test]
fn external_runs_hold_shared_scripts_during_compile_and_worker_startup() {
    use std::os::unix::fs::PermissionsExt as _;

    const CHILD: &str = "MIRA_TEST_SCRIPT_HOME";
    let Some(root) = env::var_os(CHILD).map(PathBuf::from) else {
        let root = Home::new();
        let dotnet = root.0.join("dotnet");
        fs::write(
            &dotnet,
            r#"#!/bin/sh
if [ "$1" = --list-runtimes ]; then
    MIRA_TEST_PHASE=probe "$MIRA_TEST_BIN" --exact "$MIRA_TEST_CASE" >/dev/null || exit 1
    echo 'Microsoft.NETCore.App 10.0.16 [/fake]'
    exit 0
fi
MIRA_TEST_PHASE="$2" "$MIRA_TEST_BIN" --exact "$MIRA_TEST_CASE" >/dev/null || exit 1
[ "$2" = compile ] && [ "$4" = "$MIRA_SKUA_DIR/Scripts" ] || exit 1
echo '{"ok":{"assembly":"Example.dll","class":"Example","options":{"fields":[]}}}'
"#,
        )
        .unwrap();
        fs::set_permissions(&dotnet, fs::Permissions::from_mode(0o755)).unwrap();
        let binary = env::current_exe().unwrap();
        let test = thread::current();
        let name = test.name().unwrap();
        let status = Process::new(&binary)
            .args(["--exact", name])
            .env(CHILD, &root.0)
            .env("MIRA_TEST_BIN", &binary)
            .env("MIRA_TEST_CASE", name)
            .env("PATH", &root.0)
            .env("SHELL", "/usr/bin/false")
            .status()
            .unwrap();
        assert!(status.success());
        return;
    };
    let home = root.join("skua");
    let package = root.join("packages/mixed");
    let links = root.join("packages/links");
    if let Some(phase) = env::var_os("MIRA_TEST_PHASE") {
        for path in [&home, &links, &package] {
            let dir = fs::File::open(path).unwrap();
            assert!(matches!(dir.try_lock(), Err(fs::TryLockError::WouldBlock)));
        }
        fs::write(root.join(phase), "protected").unwrap();
        return;
    }

    let runner = root.join("Resources/skua/Mira.Skua.dll");
    fs::create_dir_all(runner.parent().unwrap()).unwrap();
    fs::write(&runner, "").unwrap();
    fs::create_dir_all(home.join("Scripts")).unwrap();
    fs::write(home.join("Scripts/CoreBots.cs"), "").unwrap();
    init(
        Source::new(Some(root.join("Resources")), root.clone()),
        home.clone(),
        root.join("packages"),
        root.join("cache"),
    );
    fs::create_dir_all(&package).unwrap();
    let entry = root.join("Example.cs");
    fs::write(package.join("Example.cs"), "//cs_include CoreBots.cs").unwrap();
    fs::create_dir(&links).unwrap();
    std::os::unix::fs::symlink("../mixed/Example.cs", links.join("entry.cs")).unwrap();
    std::os::unix::fs::symlink("packages/links/entry.cs", &entry).unwrap();
    let change = fs::File::open(&home).unwrap();
    change.try_lock().unwrap();
    assert!(
        matches!(describe(&entry, &|| false), Err(Halt::Failed(message)) if message.contains("Try again"))
    );
    assert!(!root.join("compile").exists());
    change.unlock().unwrap();

    let (inbox, commands) = mpsc::channel();
    let outcome = execute(
        &Launch {
            entry,
            inputs: Supplied::Values(Values::new()),
        },
        &Clock::new(),
        &commands,
        Box::new(|_, _| {}),
        Link {
            run: RunId(1),
            player: Rc::new(|_| {}),
            dialogs: Rc::new(|_| {}),
            commands: inbox,
        },
        tokio::sync::oneshot::channel().0,
        &Startup::default(),
    );
    assert!(matches!(outcome, Outcome::Failed { .. }));
    assert!(root.join("probe").exists());
    assert!(root.join("compile").exists());
    assert!(root.join("worker").exists());
    change.try_lock().unwrap();
    fs::File::open(links).unwrap().try_lock().unwrap();
    fs::File::open(package).unwrap().try_lock().unwrap();
}

#[test]
fn managed_launch_recovers_and_keeps_running_jobs_on_their_compiler_version() {
    use sha2::{Digest as _, Sha256};
    use std::os::unix::fs::PermissionsExt as _;

    const CHILD: &str = "MIRA_TEST_STANDALONE";
    if env::var_os(CHILD).is_none() {
        let root = env::temp_dir().join(format!("mira-runner-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&root).unwrap();
        let trap = root.join("dotnet");
        fs::write(
            &trap,
            "#!/bin/sh\n: > \"$MIRA_TEST_STANDALONE/probed\"\nexit 1\n",
        )
        .unwrap();
        fs::set_permissions(&trap, fs::Permissions::from_mode(0o755)).unwrap();
        let status = Process::new(env::current_exe().unwrap())
            .args(["--exact", thread::current().name().unwrap()])
            .env(CHILD, &root)
            .env("PATH", &root)
            .env("SHELL", trap)
            .status()
            .unwrap();
        let probed = root.join("probed").exists();
        fs::remove_dir_all(root).unwrap();
        assert!(status.success());
        assert!(!probed);
        return;
    }

    let root = PathBuf::from(env::var_os(CHILD).unwrap());
    let resources = root.join("Resources");
    let bundle = resources.join("skua");
    let manifest = bundle.join("manifest.json");
    let entry = root.join("Example.cs");
    fs::create_dir_all(&bundle).unwrap();
    fs::write(&entry, "class Example {}").unwrap();
    fs::write(bundle.join("Mira.Skua.dll"), "developer").unwrap();
    let cache = root.join("cache");
    init(
        Source::new(Some(resources), root.clone()),
        root.clone(),
        root.join("packages"),
        cache.clone(),
    );
    let select = |version: &str| {
        let digest = version.repeat(64);
        let release = json!({
            "name":"Mira.Skua","build": version, "protocol":1,"rid":"osx-arm64",
            "runtime":"10.0.16","asset":"Mira.Skua-osx-arm64.zip","bytes":1,"sha256":digest
        });
        fs::write(&manifest, release.to_string()).unwrap();
        root.join("runners/skua").join(digest)
    };
    let install = |dir: &Path| {
        let release: Json = serde_json::from_slice(&fs::read(&manifest).unwrap()).unwrap();
        let mut files = serde_json::Map::new();
        fs::create_dir_all(dir).unwrap();
        for file in [
            "Mira.Skua",
            "Mira.Skua.dll",
            "Mira.Skua.deps.json",
            "Mira.Skua.runtimeconfig.json",
            "libcoreclr.dylib",
            "libhostfxr.dylib",
            "libhostpolicy.dylib",
            "System.Private.CoreLib.dll",
        ] {
            let path = dir.join(file);
            if file == "Mira.Skua" {
                let script = r#"#!/bin/sh
case "$1" in
    compile) printf '{"ok":{"assembly":"%s/Entry.dll","class":"Example","options":{"fields":[]}}}\n' "$5" ;;
    worker)
        echo "$0" >> "$MIRA_SKUA_DIR/workers"
        printf '\000\000\000\035{"type":"ready","protocol":1}' >&3
        exec /bin/cat <&3 >&3 ;;
    *) exit 1 ;;
esac
"#;
                fs::write(&path, script).unwrap();
                fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
            } else {
                fs::write(&path, "valid").unwrap();
            }
            files.insert(
                file.into(),
                json!(hex::encode(Sha256::digest(fs::read(path).unwrap()))),
            );
        }
        fs::write(
            dir.join(".mira-runner.json"),
            json!({"manifest":release,"files":files}).to_string(),
        )
        .unwrap();
    };
    let check = || describe(&entry, &|| false).map(|(description, _)| description);
    let first = select("a");
    assert!(
        matches!(check(), Err(Halt::Failed(message)) if message.contains("Install C# support"))
    );
    install(&first);
    assert_eq!(check(), Ok(Described::Inputs(None)));
    let library = first.join("libcoreclr.dylib");
    fs::write(&library, "wrong").unwrap();
    assert!(matches!(check(), Err(Halt::Failed(message)) if message.contains("Repair C# support")));
    fs::write(&library, "valid").unwrap();
    assert_eq!(check(), Ok(Described::Inputs(None)));
    fs::write(&manifest, "{}").unwrap();
    assert!(
        matches!(check(), Err(Halt::Failed(message)) if message.contains("Reinstall Mira") && !message.contains(REPAIR))
    );
    select("a");
    let runners = root.join("runners");
    let original = root.join("original");
    fs::rename(&runners, &original).unwrap();
    std::os::unix::fs::symlink(&original, &runners).unwrap();
    assert!(
        matches!(check(), Err(Halt::Failed(message)) if message.contains("Restore the original folder") && !message.contains(REPAIR))
    );
    fs::remove_file(&runners).unwrap();
    fs::rename(original, runners).unwrap();

    let (inbox, events) = mpsc::channel();
    let attach = |runner, id| {
        worker::attach(
            runner,
            RunId(id),
            &inbox,
            &Clock::new(),
            &Startup::default(),
        )
        .unwrap()
    };
    let (runner, a, _) = compile(&entry, &|| false).unwrap();
    let second = select("b");
    install(&second);
    let old = attach(runner, 1);
    let (runner, b, _) = compile(&entry, &|| false).unwrap();
    assert_eq!(a.assembly, cache.join("a".repeat(64)).join("Entry.dll"));
    assert_eq!(b.assembly, cache.join("b".repeat(64)).join("Entry.dll"));
    let new = attach(runner, 2);
    let sibling = attach(compile(&entry, &|| false).unwrap().0, 3);
    let finder = second.join(".DS_Store");
    for (id, contents) in [(5, Some("created")), (6, Some("changed")), (7, None)] {
        let (selected, _, _) = compile(&entry, &|| false).unwrap();
        if let Some(contents) = contents {
            fs::write(&finder, contents).unwrap();
        } else {
            fs::remove_file(&finder).unwrap();
        }
        let worker = attach(selected, id);
        assert!(Arc::ptr_eq(&worker, &new));
        worker.leave(RunId(id));
    }
    let (stale, _, _) = compile(&entry, &|| false).unwrap();
    fs::write(second.join("Mira.Skua.dll"), "wrong").unwrap();
    let result = worker::attach(stale, RunId(4), &inbox, &Clock::new(), &Startup::default());
    assert!(matches!(result, Err(Halt::Failed(message)) if message.contains("Repair C# support")));
    let workers = fs::read_to_string(root.join("workers")).unwrap();
    assert_eq!(
        workers.lines().map(PathBuf::from).collect::<Vec<_>>(),
        [first.join("Mira.Skua"), second.join("Mira.Skua")]
    );
    for (id, worker) in [(2, new), (1, old), (3, sibling)] {
        worker
            .send(&json!({"type":"ended","run":id,"outcome":{"kind":"completed"}}))
            .unwrap();
        assert!(
            matches!(events.recv_timeout(Duration::from_secs(2)), Ok(Command::Skua(Event::Frame(Inbound::Ended { run, .. }))) if run == id)
        );
        worker.leave(RunId(id));
    }

    fs::remove_file(manifest).unwrap();
    fs::write(
        root.join("dotnet"),
        r#"#!/bin/sh
if [ "$1" = --list-runtimes ]; then
    echo 'Microsoft.NETCore.App 10.0.16 [/fake]'
elif [ "$1" = "$MIRA_SKUA_DIR/Resources/skua/Mira.Skua.dll" ] && [ "$2" = compile ]; then
    echo '{"ok":{"assembly":"Developer.dll","class":"Local","options":{"fields":[]}}}'
else
    exit 1
fi
"#,
    )
    .unwrap();
    let (_, developer, _) = compile(&entry, &|| false).unwrap();
    assert_eq!(developer.assembly, Path::new("Developer.dll"));
}
