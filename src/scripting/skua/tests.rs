mod properties;
mod protocol;

use std::{
    cell::RefCell,
    env, fs,
    future::pending,
    os::unix::net::UnixStream,
    path::PathBuf,
    rc::Rc,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
};

use super::{compile::compile, worker::read, worker::write, *};
use crate::ids::RunId;
use crate::{
    bridge::{Events, Value as Flash},
    domain::testing::FakeLoader,
    script_inputs::Definition,
    scripting::{
        RunTerminal,
        feeds::{self, Tab},
        limits::Clock,
    },
};

pub(super) fn protocol() -> Json {
    serde_json::from_str(include_str!("../../../skua/Fixtures/protocol-v1.json")).unwrap()
}

fn compiled() -> Compiled {
    Compiled {
        assembly: PathBuf::from("/cache/assembly/Entry.dll"),
        core: Some("/cache/core/SkuaCore.dll".into()),
        class: "Trip".into(),
        sources: Default::default(),
        source_hashes: Default::default(),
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
    calls: Rc<RefCell<Vec<calls::ScriptRequest>>>,
    logs: mpsc::Receiver<String>,
}

fn harness(worker: Arc<Worker>, grace: Duration) -> Harness {
    let (inbox, commands) = mpsc::channel();
    let run = RunId(7);
    assert!(worker.admit(run, &inbox));
    let calls = Rc::new(RefCell::new(Vec::new()));
    let seen = calls.clone();
    let (logged, logs) = mpsc::channel();
    let channels = RunChannels {
        activity: tokio::sync::watch::Sender::new(None),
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
            channels,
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
        for text in [
            "[23:13:51] (SetOptions) Bot Started",
            "[Quest] Reset at [00:00:00]",
            "[1:2:3] Ratio",
        ] {
            frame(
                &mut theirs,
                json!({ "type": "log", "run": 7, "level": "info", "text": text }),
            );
        }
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
    let v1 = protocol();
    let options: Values = serde_json::from_value(v1["start"]["options"].clone()).unwrap();
    let outcome = harness.session.run(
        &compiled(),
        Path::new("/Scripts/Trip.cs"),
        options,
        &Clock::new(),
        &harness.commands,
    );
    let (start, reply, refused) = fake.join().unwrap();
    assert_eq!(outcome, Outcome::Completed);
    assert!(!harness.home.in_use());
    assert_eq!(start, v1["start"]);
    assert_eq!(
        reply,
        json!({ "type": "reply", "run": 7, "id": 1, "ok": "pong" })
    );
    assert_eq!(refused["id"], 2);
    assert!(refused["error"].as_str().is_some());
    assert_eq!(
        *harness.calls.borrow(),
        [
            calls::ScriptRequest::Skua(Request::Call {
                function: "skua.availableMonsters".into(),
                args: Vec::new(),
            }),
            calls::ScriptRequest::Player(crate::scripting::player::Request::Cell),
        ]
    );
    assert_eq!(
        harness.logs.try_iter().collect::<Vec<_>>(),
        [
            "(SetOptions) Bot Started",
            "[Quest] Reset at [00:00:00]",
            "[1:2:3] Ratio",
        ]
    );
}

#[test]
fn only_skua_alerts_are_logged_when_dialogs_open() {
    let (ours, _theirs) = UnixStream::pair().unwrap();
    let mut harness = harness(Worker::connected(ours), STOP_GRACE);
    let (opened, dialogs) = mpsc::channel();
    harness.session.channels.dialogs = Rc::new(move |message| opened.send(message).unwrap());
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
        frame(&mut theirs, protocol()["stopped"].take());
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
    assert_eq!(stop, protocol()["stop"]);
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
            harness.inbox.send(Command::Shutdown).unwrap();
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

#[test]
fn losing_the_worker_after_a_hard_stop_stops_the_run() {
    let lost = || Command::Skua(Event::Lost("The Skua runner quit.".into()));
    let refused = || Command::Reply {
        id: CallId(3),
        reply: Err(crate::bridge::BridgeError::Stopped.into()),
    };
    for command in [lost(), refused()] {
        let (ours, mut theirs) = UnixStream::pair().unwrap();
        let harness = harness(Worker::connected(ours), STOP_GRACE);
        let clock = Clock::new();
        let outcome = thread::scope(|scope| {
            scope.spawn(|| {
                assert_eq!(next(&mut theirs)["type"], "start");
                clock.stop_now();
                harness.inbox.send(Command::Shutdown).unwrap();
                harness.inbox.send(command).unwrap();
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
    }
}

#[test]
fn a_run_that_ended_before_a_hard_stop_keeps_its_outcome() {
    for (reported, expected) in [
        (json!({ "kind": "completed" }), Outcome::Completed),
        (
            json!({ "kind": "failed", "message": "broken", "stack": null }),
            Outcome::Failed {
                message: "broken".into(),
                stack: None,
            },
        ),
    ] {
        let (ours, mut theirs) = UnixStream::pair().unwrap();
        let harness = harness(Worker::connected(ours), STOP_GRACE);
        let clock = Clock::new();
        let outcome = thread::scope(|scope| {
            scope.spawn(|| {
                assert_eq!(next(&mut theirs)["type"], "start");
                clock.stop_now();
                frame(
                    &mut theirs,
                    json!({ "type": "ended", "run": 7, "outcome": reported }),
                );
            });
            harness.session.run(
                &compiled(),
                Path::new("/x.cs"),
                Values::new(),
                &clock,
                &harness.commands,
            )
        });
        assert_eq!(outcome, expected);
    }
}

#[test]
fn a_hard_stop_while_an_earlier_line_is_logged_keeps_the_outcome_the_worker_sent() {
    let outcomes = [
        (json!({ "kind": "completed" }), Outcome::Completed),
        (json!({ "kind": "stopped" }), Outcome::Stopped),
    ];
    for (reported, expected) in outcomes {
        let (ours, mut theirs) = UnixStream::pair().unwrap();
        let worker = Worker::connected(ours);
        let mut harness = harness(worker.clone(), STOP_GRACE);
        let clock = Clock::new();
        let (logging, logged) = mpsc::channel();
        let (resume, stalled) = mpsc::channel::<()>();
        harness.session.log = Box::new(move |_, text| {
            logging.send(text.to_owned()).unwrap();
            if text == "first" {
                stalled.recv_timeout(Duration::from_secs(5)).unwrap();
            }
        });
        let inbox = harness.inbox.clone();
        let stopper = &clock;
        let outcome = thread::scope(|scope| {
            let fake = scope.spawn(move || {
                assert_eq!(next(&mut theirs)["type"], "start");
                let line = |text| json!({ "type": "log", "run": 7, "level": "info", "text": text });
                frame(&mut theirs, line("first"));
                frame(&mut theirs, line("last"));
                frame(
                    &mut theirs,
                    json!({ "type": "ended", "run": 7, "outcome": reported }),
                );
                assert_eq!(logged.recv().unwrap(), "first");
                let (other, received) = mpsc::channel();
                assert!(worker.admit(RunId(8), &other));
                frame(
                    &mut theirs,
                    json!({ "type": "log", "run": 8, "level": "info", "text": "read" }),
                );
                received.recv_timeout(Duration::from_secs(2)).unwrap();
                stopper.stop_now();
                inbox.send(Command::Shutdown).unwrap();
                resume.send(()).unwrap();
                assert_eq!(logged.recv().unwrap(), "last");
            });
            let outcome = harness.session.run(
                &compiled(),
                Path::new("/x.cs"),
                Values::new(),
                &clock,
                &harness.commands,
            );
            fake.join().unwrap();
            outcome
        });
        assert_eq!(
            RunTerminal::new(outcome, &clock),
            RunTerminal {
                outcome: expected,
                shutdown: false
            }
        );
        assert!(!harness.home.in_use());
    }
}

fn log_frame(text: &str) -> Command {
    let line = json!({ "type": "log", "run": 7, "level": "info", "text": text });
    Command::Skua(Event::Frame(serde_json::from_value(line).unwrap()))
}

fn shut_down_while_logging(behind: Vec<Command>) -> (RunTerminal, Vec<String>) {
    const ENDLESS: usize = 1000;
    let (ours, _theirs) = UnixStream::pair().unwrap();
    let mut harness = harness(Worker::connected(ours), STOP_GRACE);
    harness.inbox.send(log_frame("first")).unwrap();
    for command in behind {
        harness.inbox.send(command).unwrap();
    }
    let clock = Clock::new();
    let (logging, logs) = mpsc::channel();
    let stopper = clock.clone();
    let inbox = harness.inbox.clone();
    let lines = std::cell::Cell::new(0);
    harness.session.log = Box::new(move |_, text| {
        logging.send(text.to_owned()).unwrap();
        stopper.stop_now();
        if lines.replace(lines.get() + 1) == 0 {
            inbox.send(Command::Shutdown).unwrap();
        }
        if lines.get() < ENDLESS {
            inbox.send(log_frame("after")).unwrap();
        }
    });
    let outcome = harness.session.run(
        &compiled(),
        Path::new("/x.cs"),
        Values::new(),
        &clock,
        &harness.commands,
    );
    (RunTerminal::new(outcome, &clock), logs.try_iter().collect())
}

#[test]
fn a_hard_stop_leaves_the_lines_a_script_keeps_logging() {
    let (terminal, logs) = shut_down_while_logging(Vec::new());
    assert_eq!(
        terminal,
        RunTerminal {
            outcome: Outcome::Stopped,
            shutdown: true
        }
    );
    assert_eq!(logs, ["first"]);
}

#[test]
fn a_worker_lost_before_a_hard_stop_fails_the_run() {
    let lost = Command::Skua(Event::Lost("The Skua runner quit.".into()));
    let (terminal, _) = shut_down_while_logging(vec![log_frame("before"), lost]);
    assert_eq!(
        terminal,
        RunTerminal {
            outcome: Outcome::Failed {
                message: "The Skua runner quit.".into(),
                stack: None
            },
            shutdown: false
        }
    );
}

fn ended_frame(outcome: Json) -> Command {
    let ended = json!({ "type": "ended", "run": 7, "outcome": outcome });
    Command::Skua(Event::Frame(serde_json::from_value(ended).unwrap()))
}

#[test]
fn a_run_that_fails_between_its_stop_and_a_hard_stop_is_stopped() {
    let lost = Command::Skua(Event::Lost("cleanup broke".into()));
    let failed = ended_frame(json!({ "kind": "failed", "message": "cleanup broke" }));
    for ending in [lost, failed] {
        let (terminal, logs) = shut_down_while_logging(vec![Command::Stop, ending]);
        assert_eq!(
            terminal,
            RunTerminal {
                outcome: Outcome::Stopped,
                shutdown: false
            }
        );
        assert_eq!(logs, ["first", "cleanup broke"]);
    }
}

#[test]
fn a_failure_read_after_a_requested_stop_and_a_hard_stop_is_stopped() {
    let (ours, _theirs) = UnixStream::pair().unwrap();
    let mut harness = harness(Worker::connected(ours), STOP_GRACE);
    let failed = ended_frame(json!({ "kind": "failed", "message": "cleanup broke" }));
    for command in [log_frame("first"), failed, Command::Stop, Command::Shutdown] {
        harness.inbox.send(command).unwrap();
    }
    let clock = Clock::new();
    let stopper = clock.clone();
    harness.session.log = Box::new(move |_, _| {
        stopper.request_stop();
        stopper.stop_now();
    });
    let outcome = harness.session.run(
        &compiled(),
        Path::new("/x.cs"),
        Values::new(),
        &clock,
        &harness.commands,
    );
    assert_eq!(
        RunTerminal::new(outcome, &clock),
        RunTerminal {
            outcome: Outcome::Stopped,
            shutdown: false
        }
    );
}

#[test]
fn a_run_that_completes_before_a_hard_stop_logs_its_last_line() {
    let completed = ended_frame(json!({ "kind": "completed" }));
    let (terminal, logs) = shut_down_while_logging(vec![log_frame("last"), completed]);
    assert_eq!(
        terminal,
        RunTerminal {
            outcome: Outcome::Completed,
            shutdown: false
        }
    );
    assert_eq!(logs, ["first", "last"]);
}

#[test]
fn a_start_the_worker_misses_during_a_hard_stop_stops_the_run() {
    let (ours, theirs) = UnixStream::pair().unwrap();
    let harness = harness(Worker::connected(ours), STOP_GRACE);
    let options: Values = serde_json::from_value(json!({ "Note": "x".repeat(15 << 20) })).unwrap();
    let clock = Clock::new();
    let outcome = thread::scope(|scope| {
        let clock = &clock;
        scope.spawn(move || {
            let mut theirs = theirs;
            std::io::Read::read_exact(&mut theirs, &mut [0]).unwrap();
            clock.stop_now();
        });
        harness.session.run(
            &compiled(),
            Path::new("/x.cs"),
            options,
            clock,
            &harness.commands,
        )
    });
    assert_eq!(outcome, Outcome::Stopped);
}

#[tokio::test]
async fn only_supported_callbacks_reach_the_loader_and_events_stream_raw() {
    let loader = FakeLoader::new(|callback, args| {
        assert!(
            matches!(callback, "skua.findAddedItem" | "flash.getGameObject"),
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
            &CounterAttacks::default(),
            &feeds,
            Request::Call {
                function: "skua.findAddedItem".into(),
                args: vec![json!(100)],
            }
        )
        .await,
        Ok(json!("{}"))
    );
    assert_eq!(
        serve(
            &loader,
            true,
            |wants| events.subscribe_unbounded(wants),
            &CounterAttacks::default(),
            &feeds,
            Request::Call {
                function: "flash.getGameObject".into(),
                args: vec![json!("world.strFrame")],
            }
        )
        .await,
        Ok(json!("{}"))
    );
    for refused in [
        "auth.login",
        "skua.notAFunction",
        "getGameObject",
        "world.jumpToCell",
        "skua.jumpCorrectRoom",
        "skua.walkTo",
        "flash.setServerPacketLines",
    ] {
        assert_eq!(
            serve(
                &loader,
                true,
                |wants| events.subscribe_unbounded(wants),
                &CounterAttacks::default(),
                &feeds,
                Request::Call {
                    function: refused.into(),
                    args: Vec::new(),
                }
            )
            .await,
            Err(OperationError::NotExposed(refused.into()))
        );
    }
    assert_eq!(loader.total_calls(), 2);
    let mut v1 = protocol();
    let call = |frame| {
        let Inbound::Call {
            run: 7,
            id,
            request,
        } = serde_json::from_value(frame).unwrap()
        else {
            panic!("expected a call for run 7");
        };
        (id, asked(request).unwrap())
    };
    let (1, calls::ScriptRequest::Skua(subscribe)) = call(v1["events"].take()) else {
        panic!("expected an event subscription");
    };
    assert_eq!(
        serve(
            &loader,
            true,
            |wants| events.subscribe_unbounded(wants),
            &CounterAttacks::default(),
            &feeds,
            subscribe
        )
        .await,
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
        packet: r#"{"type":"json","dataObj":{"cmd":"moveToArea","strMapName":"Town"}}"#.into(),
    });
    events.publish(&LoaderEvent::SmartFoxDebug {
        line: "[Sending - STR]: %xt%zm%acceptQuest%1%42%".into(),
    });
    tab.turn();
    let (2, calls::ScriptRequest::Feeds(next)) = call(v1["next"].take()) else {
        panic!("expected a feed request");
    };
    assert_eq!(
        feeds::serve(&feeds, next.clone()).await,
        Ok(v1["notifications"]["ok"].take())
    );
    for _ in 0..=bridge::MAILBOX_CAPACITY {
        events.publish(&LoaderEvent::Loaded);
    }
    tab.turn();
    assert_eq!(
        feeds::serve(&feeds, next).await,
        Ok(v1["lagged"]["ok"].take())
    );
}

#[tokio::test(start_paused = true)]
async fn client_only_jumps_guard_the_landing_even_without_a_move_packet() {
    let mut ready = false;
    let loader = FakeLoader::new(move |callback, args| {
        Ok(match callback {
            "player.getReadiness" => Flash::Number(3.0),
            "world.getCells" => Flash::List(vec!["Den".into()]),
            "skua.jumpCorrectRoom" => {
                assert_eq!(
                    args,
                    [
                        "Den".into(),
                        "Left".into(),
                        Flash::Bool(false),
                        Flash::Bool(true)
                    ]
                );
                Flash::Null
            }
            "world.isCellReady" => Flash::Bool(std::mem::replace(&mut ready, true)),
            "flash.isNull" => Flash::Bool(false),
            other => panic!("unexpected call {other}"),
        })
    });
    let feeds = Tab::default().feeds();
    let attacks = CounterAttacks::default();
    let jump = || {
        let calls::ScriptRequest::Skua(request) = asked(json!({
            "domain": "skua", "op": "jump", "cell": "den", "pad": "Left",
            "autoCorrect": true, "clientOnly": true
        }))
        .unwrap() else {
            panic!("expected Skua jump");
        };
        serve(&loader, true, |_| unreachable!(), &attacks, &feeds, request)
    };
    let mut landing = std::pin::pin!(jump());
    assert!(futures::poll!(&mut landing).is_pending());
    assert!(loader.moves().guarded());
    assert!(!loader.moves().departing());
    assert_eq!(loader.total_calls(), 5);
    assert_eq!(landing.await, Ok(json!(true)));
    assert_eq!(loader.total_calls(), 8);
    assert!(!loader.moves().moving());
}

#[tokio::test(start_paused = true)]
async fn skua_jumps_to_cells_the_map_does_not_list() {
    let frame = Rc::new(RefCell::new(String::from("Enter")));
    let loader = FakeLoader::new({
        let frame = frame.clone();
        move |callback, args| {
            Ok(match (callback, args) {
                ("player.getReadiness", _) => Flash::Number(3.0),
                ("world.getCells", _) => Flash::List(vec!["Enter".into(), "Den".into()]),
                ("player.jump", [Flash::String(cell), _]) => {
                    *frame.borrow_mut() = cell.clone();
                    Flash::Undefined
                }
                ("world.isCellReady", [Flash::String(cell), ..]) => {
                    Flash::Bool(*cell == *frame.borrow())
                }
                ("flash.isNull", _) => Flash::Bool(false),
                (other, args) => panic!("unexpected call {other} {args:?}"),
            })
        }
    });
    let feeds = Tab::default().feeds();
    let attacks = CounterAttacks::default();
    let jump = |cell: &str, correct: bool| {
        let calls::ScriptRequest::Skua(request) = asked(json!({
            "domain": "skua", "op": "jump", "cell": cell, "pad": "Left",
            "autoCorrect": correct, "clientOnly": false
        }))
        .unwrap() else {
            panic!("expected Skua jump");
        };
        serve(&loader, true, |_| unreachable!(), &attacks, &feeds, request)
    };
    for (cell, correct, landed) in [
        ("Boss", true, "Boss"),
        ("Boss", false, "Boss"),
        ("den", true, "Den"),
        ("den", false, "den"),
    ] {
        *frame.borrow_mut() = "Enter".into();
        let before = loader.total_calls();
        assert_eq!(
            jump(cell, correct).await,
            Ok(json!(true)),
            "{cell} {correct}"
        );
        assert_eq!(*frame.borrow(), landed, "{cell} {correct}");
        assert_eq!(
            loader.total_calls() - before,
            if correct { 6 } else { 4 },
            "{cell} {correct}"
        );
    }

    let before = loader.total_calls();
    assert_eq!(jump(" ", true).await, Ok(json!(false)));
    assert_eq!(loader.total_calls(), before);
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
            ("world.getCells", _) => Flash::List(vec!["Enter".into(), "r2".into()]),
            ("flash.isNull", _) => Flash::Bool(false),
            ("player.getCell", _) => Flash::String(room.cell.clone()),
            ("world.isCellReady", [Flash::String(cell), ..]) => {
                Flash::Bool(!room.loading && *cell == room.cell)
            }
            ("player.getAuras", _) => Flash::List(Vec::new()),
            ("player.hasAura", _) => Flash::Bool(false),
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
            ("player.jump", [Flash::String(cell), Flash::String(pad)]) => {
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
    _library: tokio::sync::watch::Sender<Arc<crate::domain::profiles::ProfileLibrary>>,
}

const TICK: Duration = crate::domain::combat::TICK;

fn jump() -> Request {
    Request::Jump {
        cell: "r2".into(),
        pad: "Spawn".into(),
        auto_correct: true,
        client_only: false,
    }
}

fn goto() -> Request {
    Request::Call {
        function: "flash.callGameFunction".into(),
        args: vec![json!("world.goto"), json!("Ally")],
    }
}

impl Fighting {
    async fn start() -> Self {
        use crate::{
            automation::auto_attack,
            domain::{counter_attack::CounterAttacks, profiles::ProfileLibrary},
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
        let (_library, library) = tokio::sync::watch::channel(Arc::new(ProfileLibrary::default()));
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

    async fn skua(&self, request: Request) -> CallResult {
        serve(
            &self.loader,
            true,
            |wants| self.events.subscribe_unbounded(wants),
            &CounterAttacks::default(),
            &self.tab.feeds(),
            request,
        )
        .await
    }

    async fn jump_and_land(&self) {
        let mut moving = std::pin::pin!(self.skua(jump()));
        assert!(futures::poll!(&mut moving).is_pending());
        assert!(self.loader.moves().guarded());
        self.holds_fire(Duration::from_secs(1)).await;
        self.room.borrow_mut().loading = false;
        assert_eq!(moving.await, Ok(json!(true)));
        assert!(self.fires_again().await);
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
            fighting.jump_and_land().await;

            let fighting = Fighting::start().await;
            assert_eq!(fighting.skua(goto()).await, Ok(Json::Null));
            fighting.holds_fire(Duration::from_secs(1)).await;
            fighting.game_sends("%xt%zm%moveToCell%1%Enter%Spawn%");
            fighting.holds_fire_until_the_cell_is_ready().await;
        })
        .await;
}

#[tokio::test(start_paused = true)]
async fn a_skua_move_that_never_lands_holds_fire_only_until_its_deadline() {
    for (name, issued, deadline, expected) in [
        ("jump", jump(), Duration::from_secs(5), json!(false)),
        ("goto", goto(), Duration::from_secs(20), Json::Null),
    ] {
        tokio::task::LocalSet::new()
            .run_until(async {
                let fighting = Fighting::start().await;
                let started = tokio::time::Instant::now();
                let (reply, ()) = tokio::join!(
                    biased;
                    fighting.skua(issued),
                    fighting.holds_fire(deadline - TICK)
                );
                assert_eq!(reply, Ok(expected), "{name}");
                assert!(started.elapsed() <= deadline, "{name}");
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
            assert_eq!(fighting.skua(goto()).await, Ok(Json::Null));
            assert!(fighting.fires_again().await);

            fighting.room.borrow_mut().ignores_goto = false;
            assert_eq!(fighting.skua(goto()).await, Ok(Json::Null));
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
            let reload = Request::Call {
                function: "flash.callGameFunction0".into(),
                args: vec![json!("world.reloadCurrentMap")],
            };
            assert_eq!(fighting.skua(reload).await, Ok(Json::Null));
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
            fighting.jump_and_land().await;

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
#[ignore = "needs scripts/build-skua and MIRA_SKUA_TEST_HOME with a Scripts checkout"]
fn free_daily_boost_runs_through_the_real_worker() {
    let home = PathBuf::from(std::env::var("MIRA_SKUA_TEST_HOME").unwrap());
    let resources = env::current_dir().unwrap().join("target/Resources");
    let runtimes = tempfile::tempdir().unwrap();
    init(
        crate::packages::dotnet::init(
            &resources,
            runtimes.path().to_owned(),
            Default::default(),
            Default::default(),
        ),
        home.clone(),
        home.join("../packages"),
        home.join("../cache"),
    );
    let game: serde_json::Map<String, Json> = serde_json::from_value(json!({
        "skua.isLoggedIn": true, "skua.isPlayerLoaded": true, "skua.isKicked": false,
        "flash.getGameObject:world.myAvatar.items": "[]",
        "flash.getGameObject:world.myAvatar.houseitems": "[]",
    }))
    .unwrap();
    let launch = Launch {
        entry: home.join("Scripts/Dailies/FreeDailyBoost[Mem].cs"),
        inputs: crate::script_inputs::Supplied::Values(Values::new()),
    };
    let (inbox, commands) = mpsc::channel();
    let channels = RunChannels {
        activity: tokio::sync::watch::Sender::new(None),
        run: RunId(99),
        player: Rc::new(move |message| {
            let ToPlayer::Call(call) = message else {
                return;
            };
            let answer = match &call.request {
                calls::ScriptRequest::Skua(Request::Call { function, args }) => {
                    let key = match args.first().and_then(Json::as_str) {
                        Some(path) => format!("{function}:{path}"),
                        None => function.clone(),
                    };
                    game.get(&key).cloned().unwrap_or(match function.as_str() {
                        "flash.isNull" => json!(false),
                        _ => Json::Null,
                    })
                }
                calls::ScriptRequest::Skua(Request::MapName) => json!("battleon"),
                calls::ScriptRequest::Feeds(_) => {
                    thread::sleep(Duration::from_millis(50));
                    json!({ "items": [], "lagged": false })
                }
                calls::ScriptRequest::Auth(_) => json!(true),
                calls::ScriptRequest::Player(crate::scripting::player::Request::State) => {
                    json!("idle")
                }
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
        channels,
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

pub(crate) fn fake_runner(resources: &Path, script: &str) {
    use std::os::unix::fs::PermissionsExt as _;

    let bundle = resources.join("skua");
    fs::create_dir_all(&bundle).unwrap();
    for name in REQUIRED {
        fs::write(bundle.join(name), "fixture").unwrap();
    }
    fs::write(bundle.join(HOST), script).unwrap();
    let dir = resources
        .parent()
        .unwrap()
        .join("private")
        .join(dotnet::PIN.version.to_string());
    fs::create_dir_all(&dir).unwrap();
    dotnet::install_fake_runtime(&dir);
    let host = dir.join("dotnet");
    fs::write(&host, "#!/bin/sh\nexec /bin/sh \"$@\"\n").unwrap();
    fs::set_permissions(host, fs::Permissions::from_mode(0o755)).unwrap();
}

#[test]
fn external_runs_hold_shared_scripts_during_compile_and_worker_startup() {
    const CHILD: &str = "MIRA_TEST_SCRIPT_HOME";
    let Some(root) = env::var_os(CHILD).map(PathBuf::from) else {
        let root = Home::new();
        fake_runner(
            &root.0.join("Resources"),
            r#"#!/bin/sh
MIRA_TEST_PHASE="$1" "$MIRA_TEST_BIN" --exact "$MIRA_TEST_CASE" >/dev/null || exit 1
[ "$1" = compile ] && [ "$3" = "$MIRA_SKUA_DIR/Scripts" ] || exit 1
echo '{"ok":{"assembly":"Example.dll","class":"Example","options":{"fields":[]}}}'
"#,
        );
        let binary = env::current_exe().unwrap();
        let test = thread::current();
        let name = test.name().unwrap();
        let status = Process::new(&binary)
            .args(["--exact", name])
            .env(CHILD, &root.0)
            .env("MIRA_TEST_BIN", &binary)
            .env("MIRA_TEST_CASE", name)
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

    fs::create_dir_all(home.join("Scripts")).unwrap();
    fs::write(home.join("Scripts/CoreBots.cs"), "").unwrap();
    init(
        crate::packages::dotnet::init(
            &root.join("Resources"),
            root.join("private"),
            Default::default(),
            Default::default(),
        ),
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
        matches!(describe(&entry, Discovery::Explicit, pending()), Err(Halt::Failed(message)) if message.contains("Try again"))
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
        RunChannels {
            activity: tokio::sync::watch::Sender::new(None),
            run: RunId(1),
            player: Rc::new(|_| {}),
            dialogs: Rc::new(|_| {}),
            commands: inbox,
        },
        tokio::sync::oneshot::channel().0,
        &Startup::default(),
    );
    assert!(matches!(outcome, Outcome::Failed { .. }));
    assert!(root.join("compile").exists());
    assert!(root.join("worker").exists());
    change.try_lock().unwrap();
    fs::File::open(links).unwrap().try_lock().unwrap();
    fs::File::open(package).unwrap().try_lock().unwrap();
}

#[test]
fn private_runtime_keeps_running_jobs_on_their_compiler_version() {
    use std::os::unix::fs::PermissionsExt as _;

    const CHILD: &str = "MIRA_TEST_BUNDLED";
    let Some(root) = env::var_os(CHILD).map(PathBuf::from) else {
        let root = Home::new();
        let trap = root.0.join("dotnet");
        fs::write(
            &trap,
            "#!/bin/sh\n: > \"$MIRA_TEST_BUNDLED/probed\"\nexit 1\n",
        )
        .unwrap();
        fs::set_permissions(&trap, fs::Permissions::from_mode(0o755)).unwrap();
        let status = Process::new(env::current_exe().unwrap())
            .args(["--exact", thread::current().name().unwrap()])
            .env(CHILD, &root.0)
            .env("PATH", &root.0)
            .env("SHELL", trap)
            .status()
            .unwrap();
        assert!(status.success());
        assert!(!root.0.join("probed").exists());
        return;
    };

    let resources = root.join("Resources");
    let bundle = resources.join("skua");
    let entry = root.join("Example.cs");
    fs::create_dir_all(&bundle).unwrap();
    fs::write(&entry, "class Example {}").unwrap();
    init(
        crate::packages::dotnet::init(
            &resources,
            root.join("private"),
            Default::default(),
            Default::default(),
        ),
        root.clone(),
        root.join("packages"),
        root.join("cache"),
    );
    let check =
        || describe(&entry, Discovery::Explicit, pending()).map(|(description, _)| description);
    let unavailable = || {
        assert!(matches!(check(), Err(Halt::Failed(message))
            if message.contains("Reinstall Mira") && message.contains("scripts/build-skua")));
    };
    unavailable();
    for status in [0, 147] {
        fake_runner(&resources, &format!("#!/bin/sh\nexit {status}\n"));
        unavailable();
    }
    for status in [131, 135, 150] {
        fake_runner(&resources, &format!("#!/bin/sh\nexit {status}\n"));
        assert!(
            matches!(check(), Err(Halt::Runtime(RuntimeFailure::Runner(message)))
            if message.contains(&format!("Mira/dotnet/{}", dotnet::PIN.version)))
        );
    }
    fake_runner(
        &resources,
        r#"#!/bin/sh
case "$1" in
    compile) printf '{"ok":{"assembly":"%s/%s/Entry.dll","class":"Example","options":{"fields":[]}}}\n' "$5" "$MIRA_SKUA_COMPILER_ID" ;;
    worker)
        echo "$0" >> "$MIRA_SKUA_DIR/workers"
        printf '\000\000\000\035{"type":"ready","protocol":1}' >&3
        exec /bin/cat <&3 >&3 ;;
    *) exit 1 ;;
esac
"#,
    );
    assert_eq!(check(), Ok(Described::Inputs(None)));
    let library = bundle.join("Microsoft.CodeAnalysis.CSharp.dll");
    fs::remove_file(&library).unwrap();
    unavailable();
    fs::write(&library, "runtime").unwrap();
    assert_eq!(check(), Ok(Described::Inputs(None)));

    let (inbox, events) = mpsc::channel();
    let attach = |runner, id| {
        worker::attach(
            runner,
            RunId(id),
            &inbox,
            &Clock::new(),
            &Startup::default(),
        )
    };
    let (runner, a, _) = compile(&entry, Discovery::Explicit, pending()).unwrap();
    let old = attach(runner.clone(), 1).unwrap();
    fs::write(bundle.join("Mira.Skua.Bot.dll"), "updated").unwrap();
    assert!(matches!(attach(runner, 4), Err(Halt::Failed(_))));
    let (runner, b, _) = compile(&entry, Discovery::Explicit, pending()).unwrap();
    assert_ne!(a.assembly, b.assembly);
    let new = attach(runner, 2).unwrap();
    fs::write(bundle.join(".DS_Store"), "created").unwrap();
    let sibling = attach(
        compile(&entry, Discovery::Explicit, pending()).unwrap().0,
        3,
    )
    .unwrap();
    let workers = fs::read_to_string(root.join("workers")).unwrap();
    assert_eq!(
        workers.lines().map(PathBuf::from).collect::<Vec<_>>(),
        [bundle.join(HOST), bundle.join(HOST)]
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
}
