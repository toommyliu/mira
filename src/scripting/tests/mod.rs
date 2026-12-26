mod api;
mod dialogs;
mod events;
mod inputs;
mod lifecycle;
mod limits;
mod modules;
mod reads;

use std::{
    fs,
    path::PathBuf,
    sync::{Arc, Mutex, mpsc},
    time::{Duration, Instant},
};

use serde_json::json;

use super::{
    Launch, Level, Limits, Outcome, Run, RunTerminal, ScriptExecution, ToPlayer,
    calls::{Call, CallResult, ScriptRequest as Request},
    runtime::{Dialogs, Player},
};
use crate::{
    ids::RunId,
    script_inputs::{Supplied, Values},
};

struct Folder(PathBuf);

impl Folder {
    fn new(files: &[(&str, &str)]) -> Self {
        let mut random = [0; 8];
        getrandom::getrandom(&mut random).unwrap();
        let root =
            std::env::temp_dir().join(format!("mira-script-{:x}", u64::from_ne_bytes(random)));
        for (path, text) in files {
            let path = root.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }
        Self(root)
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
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
                entry: folder.0.join(entry),
                inputs,
            },
            packages: folder.0.join("packages"),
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
    seen: Arc<Mutex<Vec<(RunId, Seen)>>>,
    held: Arc<Mutex<Vec<Call>>>,
}

impl FakePlayer {
    fn answering(
        &self,
        answer: impl Fn(&Request, &mut Vec<Call>) -> Option<CallResult> + Send + 'static,
    ) -> Player {
        let fake = self.clone();
        Box::new(move |message| {
            let (run, seen) = match &message {
                ToPlayer::Call(call) => (call.run, Seen::Call(call.id.0, call.request.clone())),
                ToPlayer::Cancel { run, id } => (*run, Seen::Cancel(id.0)),
                ToPlayer::Ended(run) => (*run, Seen::Ended),
            };
            fake.seen.lock().unwrap().push((run, seen));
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
        self.seen
            .lock()
            .unwrap()
            .drain(..)
            .map(|(_, seen)| seen)
            .collect()
    }
}

fn run(files: &[(&str, &str)]) -> Finished {
    let folder = Folder::new(files);
    run_in(&folder, files[0].0, Limits::default())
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
