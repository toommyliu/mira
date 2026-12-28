mod api;
mod dialogs;
mod events;
mod farm;
mod files;
mod inputs;
mod lifecycle;
mod limits;
mod modules;
mod reads;

use std::{
    cell::RefCell,
    fs,
    rc::Rc,
    sync::{Arc, Mutex, mpsc},
    time::{Duration, Instant},
};

use serde_json::json;

use super::{
    Calls, GameSession, Launch, Level, Limits, Outcome, Run, RunTerminal, ScriptExecution,
    ToPlayer, answer,
    calls::{Call, CallResult, ScriptRequest as Request},
    runtime::{Dialogs, Player},
};
use crate::{
    army::Armies,
    automation::settings::Automation,
    bridge::Loader,
    domain::roster::Roster,
    script_inputs::{Supplied, Values},
    session::Session,
    worker::LocalTasks,
};

struct Folder(tempfile::TempDir);

impl Folder {
    fn new(files: &[(&str, &str)]) -> Self {
        let root = tempfile::tempdir().unwrap();
        for (path, text) in files {
            crate::test_support::write(&root.path().join(path), text);
        }
        Self(root)
    }
}

struct Finished {
    outcome: Outcome,
    logs: Vec<String>,
    elapsed: Duration,
}

struct Started {
    run: Run,
    worker: crate::worker::Worker,
    outcome: mpsc::Receiver<Outcome>,
    logs: Arc<Mutex<Vec<String>>>,
    started: Instant,
}

impl Started {
    fn finish(self) -> Finished {
        let outcome = self
            .outcome
            .recv_timeout(Duration::from_secs(20))
            .expect("the script finished");
        let elapsed = self.started.elapsed();
        drop(self.run);
        futures::executor::block_on(self.worker.join());
        let logs = self.logs.lock().unwrap().clone();
        Finished {
            outcome,
            logs,
            elapsed,
        }
    }

    fn shut_down(self) -> RunTerminal {
        let terminal = self.run.terminal();
        drop(self.run);
        futures::executor::block_on(self.worker.join());
        terminal.get().cloned().expect("the run published its end")
    }
}

fn start(folder: &Folder, entry: &str, limits: Limits, player: Player) -> Started {
    start_with(
        folder,
        entry,
        Supplied::Values(Values::new()),
        limits,
        player,
        Box::new(|_| {}),
    )
}

fn start_forwarding(folder: &Folder) -> (Started, mpsc::Receiver<ToPlayer>) {
    let (send, messages) = mpsc::channel();
    let started = start(
        folder,
        "main.ts",
        Limits::default(),
        Box::new(move |message| {
            let _ = send.send(message);
        }),
    );
    (started, messages)
}

pub(super) fn player_with_loader(
    automation: Automation,
    loader: Rc<dyn Loader>,
) -> Rc<dyn Fn(ToPlayer)> {
    let session = Rc::new(GameSession {
        bridge: Session::with_loader(loader),
        logins: Default::default(),
        armies: Armies::new(Default::default()),
        roster: Roster::default().seat().viewer(),
        counter_attacks: Default::default(),
        cooldown: Default::default(),
        profiles: tokio::sync::watch::channel(Default::default()).1,
    });
    let local = LocalTasks::new(|task| {
        task.run();
    });
    let calls = RefCell::new(Calls::new(local, automation));
    Rc::new(move |message| {
        calls
            .borrow_mut()
            .handle(message, |call, state| answer(session.clone(), state, call));
    })
}

fn start_with(
    folder: &Folder,
    entry: &str,
    inputs: Supplied,
    limits: Limits,
    player: Player,
    dialogs: Dialogs,
) -> Started {
    let logs = Arc::new(Mutex::new(Vec::new()));
    let sink = logs.clone();
    let (finished, outcome) = mpsc::channel();
    let started = Instant::now();
    let (run, _, worker) = Run::start(
        ScriptExecution {
            launch: Launch {
                entry: folder.0.path().join(entry),
                inputs,
            },
            packages: folder.0.path().join("packages"),
            limits,
            log: Box::new(move |level, message| {
                let prefix = match level {
                    Level::Debug => "debug: ",
                    Level::Info => "",
                    Level::Warn => "warn: ",
                    Level::Error => "error: ",
                };
                sink.lock().unwrap().push(format!("{prefix}{message}"));
            }),
            player,
            dialogs,
        },
        move |outcome| {
            let _ = finished.send(outcome);
        },
    )
    .unwrap();
    Started {
        run,
        worker,
        outcome,
        logs,
        started,
    }
}

fn run_in(folder: &Folder, entry: &str, limits: Limits) -> Finished {
    start(folder, entry, limits, Box::new(|_| {})).finish()
}

#[derive(Debug, PartialEq)]
enum Seen {
    Call(u64, Request),
    Cancel(u64),
    Ended,
}

#[derive(Clone, Default)]
struct FakePlayer {
    seen: Arc<Mutex<Vec<Seen>>>,
    held: Arc<Mutex<Vec<Call>>>,
}

impl FakePlayer {
    fn answering(
        &self,
        answer: impl Fn(&Request, &mut Vec<Call>) -> Option<CallResult> + Send + 'static,
    ) -> Player {
        let fake = self.clone();
        Box::new(move |message| {
            let seen = match &message {
                ToPlayer::Call(call) => Seen::Call(call.id.0, call.request.clone()),
                ToPlayer::Cancel { id, .. } => Seen::Cancel(id.0),
                ToPlayer::Ended(_) => Seen::Ended,
            };
            fake.seen.lock().unwrap().push(seen);
            if let ToPlayer::Call(call) = message {
                let mut held = fake.held.lock().unwrap();
                match answer(&call.request, &mut held) {
                    Some(reply) => call.reply.send(reply),
                    None => held.push(call),
                }
            }
        })
    }

    fn seen(&self) -> Vec<Seen> {
        std::mem::take(&mut *self.seen.lock().unwrap())
    }

    fn requests(&self) -> Vec<Request> {
        self.seen()
            .into_iter()
            .filter_map(|seen| match seen {
                Seen::Call(_, request) => Some(request),
                _ => None,
            })
            .collect()
    }
}

fn run(files: &[(&str, &str)]) -> Finished {
    let folder = Folder::new(files);
    run_in(&folder, files[0].0, Limits::default())
}

fn play(source: &str, player: Player) -> Finished {
    let folder = Folder::new(&[("main.ts", source)]);
    start(&folder, "main.ts", Limits::default(), player).finish()
}

#[track_caller]
fn wait_for<T>(items: &Mutex<Vec<T>>, what: &str) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while items.lock().unwrap().is_empty() {
        assert!(Instant::now() < deadline, "{what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn failure(outcome: &Outcome) -> (&str, &str) {
    match outcome {
        Outcome::Failed { message, stack } => (message, stack.as_deref().unwrap_or("")),
        other => panic!("expected a failure, got {other:?}"),
    }
}

fn batch(items: serde_json::Value) -> Option<CallResult> {
    Some(Ok(json!({ "items": items, "lagged": false })))
}

fn server(packet: serde_json::Value) -> serde_json::Value {
    json!({ "from": "server", "packet": packet.to_string() })
}
