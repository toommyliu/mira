use std::{
    fs,
    path::PathBuf,
    sync::{Arc, Mutex, mpsc},
    time::{Duration, Instant},
};

use serde_json::json;

use super::{
    Launch, Level, Limit, Limits, Outcome, Run, Supplied, ToPlayer, Values,
    auth::Request as A,
    automation::{
        Change, ReloginRequest as AR, RulePatch, ScriptOptionsRequest as SO, SettingsRequest as GS,
    },
    bank::Request as B,
    calls::{Call, Reply, Request, RunId},
    combat::Request as C,
    dialog::{Dialog, Request as DG, ToDialogs},
    drops::Request as D,
    environment::{BoostRequest as BR, DropRequest as DR, QuestRequest as QR},
    feeds::{FeedId, Request as F},
    flash::Request as FL,
    house::Request as H,
    http::{Method as HM, Request as HR},
    inventory::{Request as I, TempRequest as T},
    items::Request as IT,
    packets::Request as PK,
    player::Request as P,
    players::Request as PL,
    quests::Request as Q,
    runtime::{Dialogs, Player},
    script::Request as SC,
    shops::Request as S,
    world::Request as W,
};
use crate::{
    automation::{
        config::{BoostPatch, DropPatch, QuestPatch, SettingsPatch},
        watchdog::Action,
    },
    bridge::{CallError, Event, Events, Value, packets::Sender},
    domain::{rooms::Rooms, testing::FakeLoader},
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
        Launch {
            entry: folder.0.join(entry),
            inputs,
        },
        folder.0.join("packages"),
        limits,
        Box::new(move |level, message| {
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
        answer: impl Fn(&Request, &mut Vec<Call>) -> Option<Reply> + Send + 'static,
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

fn run_with_inputs(files: &[(&str, &str)], inputs: Supplied) -> Finished {
    let folder = Folder::new(files);
    start_with(
        &folder,
        files[0].0,
        inputs,
        Limits::default(),
        Box::new(|_| {}),
        Box::new(|_| {}),
    )
    .finish()
}

fn supplied(values: serde_json::Value) -> Supplied {
    Supplied::Values(values.as_object().unwrap().clone())
}

const HUNT_INPUTS: &str = r#"import { Script, type Inputs } from "mira";
import { describe } from "./describe.ts";

export const inputs = {
  monster: { type: "string", label: "Monster", required: true, default: "Frogzard" },
  kills: { type: "number", label: "Kills", integer: true, min: 1 },
  rate: { type: "number", label: "Rate", default: 0.5 },
  potions: { type: "boolean", label: "Potions" },
  daily: { type: "select", label: "Daily", options: ["All", "Class"], default: "All" },
  buy: { type: "select", label: "Buy", options: ["A", "B", "C"], multiple: true },
} as const satisfies Inputs;

console.log(`top level ${describe()}`);

export default function* () {
  const values = Script.inputs<typeof inputs>();
  console.log(`run ${values.monster} ${values.kills} ${values.rate} ${values.potions} ${values.daily} ${values.buy.join("+")}`);
}
"#;

const DESCRIBE: &str = r#"import { Script } from "mira";

export const describe = (): string => JSON.stringify(Script.inputs());
"#;

fn failure(outcome: &Outcome) -> (&str, &str) {
    match outcome {
        Outcome::Failed { message, stack } => (message, stack.as_deref().unwrap_or("")),
        other => panic!("expected a failure, got {other:?}"),
    }
}

#[test]
fn a_typescript_generator_runs_with_its_imports() {
    let finished = run(&[
        (
            "main.ts",
            r#"import { Effect } from "effect";
import type { Name } from "./greet.ts";
import { greet } from "./greet.ts";

const name: Name = "player1";

export default function* () {
  yield* Effect.sleep("20 millis");
  console.log(greet(name));
}
"#,
        ),
        (
            "greet.ts",
            "export type Name = string;\nexport const greet = (name: Name): string => `hello ${name}`;\n",
        ),
    ]);
    assert_eq!(finished.outcome, Outcome::Completed);
    assert_eq!(finished.logs, ["hello player1"]);
}

#[test]
fn plain_javascript_modules_run_as_written() {
    let finished = run(&[
        (
            "main.mjs",
            "import { Effect } from \"effect\";\nimport { twice } from \"./util.js\";\nexport default Effect.sync(() => console.log(twice(21)));\n",
        ),
        ("util.js", "export const twice = (value) => value * 2;\n"),
    ]);
    assert_eq!(finished.outcome, Outcome::Completed);
    assert_eq!(finished.logs, ["42"]);
}

#[test]
fn effect_logs_reach_the_log_at_the_same_levels_as_console_calls() {
    let finished = run(&[(
        "main.ts",
        r#"import { Effect } from "effect";

export default function* () {
  console.log("plain");
  console.debug("details");
  console.warn("careful");
  yield* Effect.log("from effect");
  yield* Effect.logDebug("effect details");
  yield* Effect.logWarning("effect careful", 42);
  yield* Effect.logError("effect broke");
  yield* Effect.logTrace("effect trace");
  yield* Effect.log("annotated").pipe(Effect.annotateLogs({ cell: "Enter" }));
}
"#,
    )]);
    assert_eq!(finished.outcome, Outcome::Completed);
    assert_eq!(
        finished.logs,
        [
            "plain",
            "debug: details",
            "warn: careful",
            "from effect",
            "debug: effect details",
            "warn: effect careful 42",
            "error: effect broke",
            "debug: effect trace",
            r#"annotated {"cell":"Enter"}"#,
        ]
    );
}

#[test]
fn console_replaces_lone_surrogates_and_keeps_pairs() {
    let finished = run(&[(
        "main.ts",
        r#"export default function* () {
  const face = "😀";
  console.log(face.slice(0, 1));
  console.warn(face.slice(1), face);
}
"#,
    )]);
    assert_eq!(finished.outcome, Outcome::Completed);
    assert_eq!(finished.logs, ["�", "warn: � 😀"]);
}

#[test]
fn calls_and_dialogs_replace_lone_surrogates_and_keep_literal_escapes() {
    let folder = Folder::new(&[(
        "main.ts",
        r#"import { Flash, Script } from "mira";

export default function* () {
  const face = "😀";
  yield* Flash.set("world.questTree", {
    [face.slice(1)]: [face.slice(0, 1), face, "\\ud800", "\\" + face.slice(1)],
    raw: JSON.rawJSON('"\\ud83d\\ude00\\uD800"'),
  });
  yield* Script.alert(face.slice(0, 1));
}
"#,
    )]);
    let player = FakePlayer::default();
    let (dialogs, shown) = asking(|dialog, _| dialog.accept(""));
    let finished = start_with(
        &folder,
        "main.ts",
        Supplied::Values(Values::new()),
        Limits::default(),
        player.answering(|_, _| Some(Ok(json!(null)))),
        dialogs,
    )
    .finish();
    assert_eq!(finished.outcome, Outcome::Completed);
    assert_eq!(
        player.seen(),
        [
            Seen::Call(
                1,
                Request::Flash(FL::Set {
                    path: "world.questTree".into(),
                    value: json!({
                        "�": ["�", "😀", "\\ud800", "\\�"],
                        "raw": "😀�",
                    }),
                })
            ),
            Seen::Ended,
        ]
    );
    assert_eq!(
        *shown.lock().unwrap(),
        [Shown::Open(DG::Alert {
            message: "�".into(),
            title: None,
        })]
    );
}

#[test]
fn an_import_used_only_for_its_side_effect_still_runs() {
    let finished = run(&[
        (
            "main.ts",
            "import { value } from \"./side.ts\";\nexport default function* () {}\n",
        ),
        (
            "side.ts",
            "console.log(\"side effect\");\nexport const value: number = 1;\n",
        ),
    ]);
    assert_eq!(finished.outcome, Outcome::Completed);
    assert_eq!(finished.logs, ["side effect"]);
}

#[test]
fn a_failure_reports_the_typescript_line_that_threw() {
    let finished = run(&[(
        "scripts (local)/main (copy).ts",
        "type Quantity = number;\nconst needed: Quantity = 10;\n\nexport default function* () {\n  throw new Error(`need ${needed}`);\n}\n",
    )]);
    let (message, stack) = failure(&finished.outcome);
    assert_eq!(message, "need 10");
    assert!(
        stack.contains("scripts (local)/main (copy).ts:5:"),
        "stack was {stack}"
    );
}

#[test]
fn stack_mapping_preserves_method_names_that_look_like_locations() {
    let finished = run(&[(
        "main.ts",
        r#"type Count = number;

const tasks = {
  "farm (/join)"() {
    throw new Error("failed");
  },
  "farm (internal:/label)"() {
    this["farm (/join)"]();
  },
};

export default function* () {
  tasks["farm (internal:/label)"]();
}
"#,
    )]);
    let (_, stack) = failure(&finished.outcome);
    for (name, location) in [
        ("farm (/join)", "main.ts:5:"),
        ("farm (internal:/label)", "main.ts:8:"),
    ] {
        assert!(
            stack
                .lines()
                .any(|line| line.contains(name) && line.contains(location)),
            "stack was {stack}"
        );
    }
}

#[test]
fn a_syntax_error_names_the_file_and_position() {
    let finished = run(&[(
        "main.ts",
        "export default function* () {}\nconst broken: = 1;\n",
    )]);
    let (message, _) = failure(&finished.outcome);
    assert!(message.contains("main.ts:2:"), "message was {message}");
}

#[test]
fn the_default_export_must_be_runnable() {
    let finished = run(&[("main.js", "export default 42;\n")]);
    let (message, _) = failure(&finished.outcome);
    assert!(message.contains("generator function or an Effect"));
}

#[test]
fn a_script_reads_the_inputs_it_was_launched_with() {
    let finished = run_with_inputs(
        &[("hunt.ts", HUNT_INPUTS), ("describe.ts", DESCRIBE)],
        supplied(json!({ "kills": 12, "buy": ["C", "A"], "removed": true })),
    );
    assert_eq!(finished.outcome, Outcome::Completed);
    assert_eq!(
        finished.logs,
        [
            r#"top level {"monster":"Frogzard","kills":12,"rate":0.5,"potions":false,"daily":"All","buy":["A","C"]}"#,
            "run Frogzard 12 0.5 false All A+C",
        ]
    );
}

#[test]
fn inputs_cannot_be_changed_by_the_script() {
    let finished = run_with_inputs(
        &[(
            "main.ts",
            r#"import { Script } from "mira";

export const inputs = {
  kills: { type: "number", label: "Kills", default: 5 },
  buy: { type: "select", label: "Buy", options: ["A", "B"], multiple: true, default: ["A"] },
};

export default function* () {
  const values = Script.inputs() as { kills: number; buy: string[] };
  for (const change of [() => { values.kills = 1; }, () => { values.buy.push("B"); }]) {
    try {
      change();
    } catch (error) {
      console.log(String(error));
    }
  }
  console.log(`${values.kills} ${values.buy.join("+")}`);
}
"#,
        )],
        supplied(json!({})),
    );
    assert_eq!(finished.outcome, Outcome::Completed);
    assert_eq!(finished.logs.len(), 3, "{:?}", finished.logs);
    assert!(
        finished.logs[..2]
            .iter()
            .all(|log| log.starts_with("TypeError"))
    );
    assert_eq!(finished.logs[2], "5 A");
}

#[test]
fn bad_inputs_or_meta_stop_the_script_before_any_of_it_runs() {
    let files = [("hunt.ts", HUNT_INPUTS), ("describe.ts", DESCRIBE)];
    let missing = run_with_inputs(&files, supplied(json!({})));
    assert_eq!(
        failure(&missing.outcome).0,
        "hunt.ts needs inputs: Kills. Open Scripts to fill them in."
    );
    assert!(missing.logs.is_empty(), "{:?}", missing.logs);

    let invalid = run_with_inputs(&files, supplied(json!({ "kills": 0, "daily": "Gold" })));
    assert_eq!(
        failure(&invalid.outcome).0,
        r#"hunt.ts: Kills must be at least 1 (got 0); Daily isn't one of the options (got "Gold"). Open Scripts to review its inputs."#
    );
    assert!(invalid.logs.is_empty(), "{:?}", invalid.logs);

    let broken = run_with_inputs(
        &[(
            "hunt.ts",
            "console.log(\"ran\");\nexport const inputs = { kills: { type: \"number\", label: \"Kills\", min: 1, default: 0 } };\nexport default function* () {}\n",
        )],
        supplied(json!({})),
    );
    assert_eq!(
        failure(&broken.outcome).0,
        "hunt.ts:2:83: inputs.kills.default must be at least 1"
    );
    assert!(broken.logs.is_empty(), "{:?}", broken.logs);

    let unnamed = run_with_inputs(
        &[(
            "hunt.ts",
            "console.log(\"ran\");\nexport const meta = { name: \"\" };\nexport default function* () {}\n",
        )],
        supplied(json!({})),
    );
    assert_eq!(
        failure(&unnamed.outcome).0,
        "hunt.ts:2:29: meta.name can't be empty"
    );
    assert!(unnamed.logs.is_empty(), "{:?}", unnamed.logs);
}

#[test]
fn unreadable_saved_inputs_only_stop_scripts_that_declare_inputs() {
    let declared = run_with_inputs(
        &[("hunt.ts", HUNT_INPUTS), ("describe.ts", DESCRIBE)],
        Supplied::StoreUnreadable,
    );
    assert_eq!(
        failure(&declared.outcome).0,
        "hunt.ts didn't start: saved script inputs couldn't be read. Open Scripts to recover them."
    );
    let plain = run_with_inputs(
        &[(
            "main.ts",
            "import { Script } from \"mira\";\nexport default function* () { console.log(JSON.stringify(Script.inputs())); }\n",
        )],
        Supplied::StoreUnreadable,
    );
    assert_eq!(plain.outcome, Outcome::Completed);
    assert_eq!(plain.logs, ["{}"]);
}

#[test]
fn scripts_can_only_import_effect_and_their_own_folder() {
    let folder = Folder::new(&[
        ("outside.ts", "export const secret = 1;\n"),
        ("script/inside.ts", "export const ok = 1;\n"),
        (
            "script/parent.ts",
            "import \"../outside.ts\";\nexport default function* () {}\n",
        ),
        (
            "script/package.ts",
            "import \"lodash\";\nexport default function* () {}\n",
        ),
        (
            "script/internal.ts",
            "import \"internal:/mira/prelude.js\";\nexport default function* () {}\n",
        ),
        (
            "script/runtime.ts",
            "import \"mira/prelude\";\nexport default function* () {}\n",
        ),
        (
            "script/platform.ts",
            "import \"effect/http\";\nexport default function* () {}\n",
        ),
        (
            "script/guessed.ts",
            "import \"./inside\";\nexport default function* () {}\n",
        ),
        (
            "script/module.ts",
            "import * as Schema from \"effect/Schema\";\nexport default function* () { console.log(typeof Schema.decodeUnknownSync); }\n",
        ),
    ]);
    for entry in [
        "script/parent.ts",
        "script/package.ts",
        "script/internal.ts",
        "script/runtime.ts",
        "script/platform.ts",
        "script/guessed.ts",
    ] {
        let finished = run_in(&folder, entry, Limits::default());
        assert!(
            matches!(finished.outcome, Outcome::Failed { .. }),
            "{entry} should fail to import, got {:?}",
            finished.outcome
        );
    }
    let finished = run_in(&folder, "script/module.ts", Limits::default());
    assert_eq!(finished.outcome, Outcome::Completed);
    assert_eq!(finished.logs, ["function"]);

    let packages = Folder::new(&[
        ("outside.ts", "export const secret = 1;\n"),
        ("dailies/package.json", r#"{"name":"Dailies","mira":{}}"#),
        (
            "dailies/lib/prepare.ts",
            "export const prepared = \"ready\";\n",
        ),
        (
            "dailies/scripts/farming/hunt.ts",
            "import { prepared } from \"../../lib/prepare.ts\";\nexport default function* () { console.log(prepared); }\n",
        ),
        (
            "dailies/scripts/escape.ts",
            "import \"../../outside.ts\";\nexport default function* () {}\n",
        ),
        (
            "dailies/scripts/linked.ts",
            "import \"../lib/link.ts\";\nexport default function* () {}\n",
        ),
        ("npm/package.json", r#"{"name":"left-pad"}"#),
        ("npm/lib/pad.ts", "export const pad = 1;\n"),
        (
            "npm/scripts/pad.ts",
            "import \"../lib/pad.ts\";\nexport default function* () {}\n",
        ),
        (
            "future/package.json",
            r#"{"name":"Future","mira":{"requires":"999.0.0"}}"#,
        ),
        (
            "future/scripts/later.ts",
            "export default function* () {}\n",
        ),
    ]);
    std::os::unix::fs::symlink(
        packages.0.join("outside.ts"),
        packages.0.join("dailies/lib/link.ts"),
    )
    .unwrap();
    let finished = run_in(
        &packages,
        "dailies/scripts/farming/hunt.ts",
        Limits::default(),
    );
    assert_eq!(finished.outcome, Outcome::Completed);
    assert_eq!(finished.logs, ["ready"]);
    for entry in [
        "dailies/scripts/escape.ts",
        "dailies/scripts/linked.ts",
        "npm/scripts/pad.ts",
    ] {
        let finished = run_in(&packages, entry, Limits::default());
        assert!(
            matches!(finished.outcome, Outcome::Failed { .. }),
            "{entry} should fail to import, got {:?}",
            finished.outcome
        );
    }
    let finished = run_in(&packages, "future/scripts/later.ts", Limits::default());
    assert_eq!(failure(&finished.outcome).0, "Needs Mira 999.0.0 or newer.");
}

#[test]
fn scripts_import_installed_packages_by_name() {
    let long = "a".repeat(200);
    let manifest = |name: &str, main: Option<&str>| {
        let main = main.map_or(String::new(), |main| format!(r#""main":"{main}","#));
        format!(r#"{{"name":"{name}",{main}"mira":{{}}}}"#)
    };
    let importer = |name: &str| {
        format!(
            "import {{ Dailies }} from \"{name}\";\nexport default function* () {{ console.log(Dailies.run()); }}\n"
        )
    };
    let dailies = manifest("@mira/dailies", Some("index.ts"));
    let escape = manifest("escape", Some("index.ts"));
    let twin = manifest("twin", Some("index.ts"));
    let files = [
        ("outside.ts", "export const secret = 1;\n".to_owned()),
        ("packages/o-mira-dailies/package.json", dailies),
        (
            "packages/o-mira-dailies/index.ts",
            "import { ready } from \"./lib/ready.ts\";\nexport const Dailies = { run: (): string => ready };\n".into(),
        ),
        (
            "packages/o-mira-dailies/lib/ready.ts",
            "export const ready = \"ready\";\n".into(),
        ),
        ("scripts/dailies.ts", importer("@mira/dailies")),
        ("added/dailies.ts", importer("@mira/dailies")),
        (
            "packages/o-consumer/package.json",
            manifest("consumer", None),
        ),
        ("packages/o-consumer/scripts/dailies.ts", importer("@mira/dailies")),
        (&format!("packages/{long}/package.json"), escape),
        (
            &format!("packages/{long}/index.ts"),
            "import \"../../outside.ts\";\nexport const Dailies = {};\n".into(),
        ),
        ("scripts/escape.ts", importer("escape")),
        (
            "packages/o-outside/package.json",
            manifest("outside", Some("../../outside.ts")),
        ),
        ("scripts/outside.ts", importer("outside")),
        ("packages/o-none/package.json", manifest("none", None)),
        ("scripts/none.ts", importer("none")),
        ("packages/o-gone/package.json", manifest("gone", Some("index.ts"))),
        ("scripts/gone.ts", importer("gone")),
        (
            "packages/o-folder/package.json",
            manifest("folder", Some("lib")),
        ),
        ("packages/o-folder/lib/index.ts", String::new()),
        ("scripts/folder.ts", importer("folder")),
        (
            "packages/o-newer/package.json",
            r#"{"name":"twin","main":"index.ts","mira":{"requires":"999.0.0"}}"#.into(),
        ),
        ("packages/o-twin/package.json", twin.clone()),
        ("packages/o-twin/index.ts", String::new()),
        ("packages/p-twin/package.json", twin),
        ("packages/p-twin/index.ts", String::new()),
        ("scripts/twin.ts", importer("twin")),
        (
            "packages/o-broken/package.json",
            r#"{"name":"broken","main":5,"mira":{}}"#.into(),
        ),
        ("scripts/broken.ts", importer("broken")),
        ("scripts/missing.ts", importer("@mira/missing")),
    ];
    let files: Vec<(&str, &str)> = files
        .iter()
        .map(|(path, text)| (*path, text.as_str()))
        .collect();
    let folder = Folder::new(&files);

    for entry in [
        "scripts/dailies.ts",
        "added/dailies.ts",
        "packages/o-consumer/scripts/dailies.ts",
    ] {
        let finished = run_in(&folder, entry, Limits::default());
        assert_eq!(finished.outcome, Outcome::Completed, "{entry}");
        assert_eq!(finished.logs, ["ready"], "{entry}");
    }
    for (entry, message) in [
        (
            "scripts/escape.ts",
            "Can't import ../../outside.ts from escape/index.ts: it is outside the package's folder",
        ),
        (
            "scripts/outside.ts",
            "Can't import outside from outside.ts: its main, ../../outside.ts, is outside the package's folder",
        ),
        (
            "scripts/none.ts",
            "Can't import none from none.ts: the package has no \"main\" in its package.json",
        ),
        (
            "scripts/gone.ts",
            "Can't import gone from gone.ts: its main, index.ts, doesn't exist",
        ),
        (
            "scripts/folder.ts",
            "Can't import folder from folder.ts: its main, lib, isn't a .ts, .mts, .js or .mjs file",
        ),
        (
            "scripts/twin.ts",
            "Can't import twin from twin.ts: more than one installed package has that name: o-newer, o-twin, p-twin",
        ),
        (
            "scripts/broken.ts",
            "Can't import broken from broken.ts: Its package.json isn't valid: \"main\" must be a string.",
        ),
        (
            "scripts/missing.ts",
            "Can't import @mira/missing from missing.ts: no installed package has that name; scripts can import mira, mira/fs, mira/http, mira/schema, effect, effect/<Module>, installed packages and their own files",
        ),
    ] {
        let finished = run_in(&folder, entry, Limits::default());
        assert_eq!(failure(&finished.outcome).0, message, "{entry}");
    }
}

#[test]
fn every_run_starts_with_fresh_globals() {
    let folder = Folder::new(&[
        (
            "leak.js",
            "globalThis.leaked = 1;\nexport default function* () {}\n",
        ),
        (
            "check.js",
            "export default function* () { if (typeof leaked !== \"undefined\") throw new Error(\"leaked\"); }\n",
        ),
    ]);
    assert_eq!(
        run_in(&folder, "leak.js", Limits::default()).outcome,
        Outcome::Completed
    );
    assert_eq!(
        run_in(&folder, "check.js", Limits::default()).outcome,
        Outcome::Completed
    );
}

#[test]
fn effect_promises_get_a_signal_that_aborts_when_interrupted() {
    let finished = run(&[(
        "main.ts",
        r#"import { Effect } from "effect";

export default function* () {
  const aborted = yield* Effect.promise((signal) => Promise.resolve(signal.aborted));
  const timedOut = yield* Effect.promise(
    (signal) => new Promise<void>(() => signal.addEventListener("abort", () => console.log("aborted"))),
  ).pipe(Effect.timeoutOption("20 millis"));
  console.log(aborted, timedOut._tag);
}
"#,
    )]);
    assert_eq!(finished.outcome, Outcome::Completed);
    assert_eq!(finished.logs, ["aborted", "false None"]);
}

#[test]
fn an_abort_listener_removed_during_abort_does_not_run() {
    let finished = run(&[(
        "main.js",
        r#"export default function* () {
  const controller = new AbortController();
  const later = () => console.log("removed listener ran");
  controller.signal.addEventListener("abort", () => controller.signal.removeEventListener("abort", later));
  controller.signal.addEventListener("abort", later);
  controller.signal.onabort = () =>
    controller.signal.addEventListener("abort", () => console.log("added listener ran"));
  controller.abort();
  console.log(`aborted ${controller.signal.aborted}`);
}
"#,
    )]);
    assert_eq!(finished.outcome, Outcome::Completed);
    assert_eq!(finished.logs, ["aborted true"]);
}

#[test]
fn stopping_aborts_the_script_signal_before_cleanup() {
    let folder = Folder::new(&[(
        "main.ts",
        r#"import { Effect } from "effect";
import { Script } from "mira";

export default function* () {
  console.log(`running, aborted ${Script.signal.aborted}`);
  Script.signal.addEventListener("abort", () => {
    throw new Error("listener boom");
  });
  Script.signal.addEventListener("abort", () => console.log("abort event"));
  yield* Effect.never.pipe(
    Effect.ensuring(Effect.sync(() => console.log(`cleanup, aborted ${Script.signal.aborted}`))),
  );
}
"#,
    )]);
    let started = start(&folder, "main.ts", Limits::default(), Box::new(|_| {}));
    let deadline = Instant::now() + Duration::from_secs(5);
    while started.logs.lock().unwrap().is_empty() {
        assert!(Instant::now() < deadline, "the script started");
        std::thread::sleep(Duration::from_millis(5));
    }
    started.run.stop();
    let finished = started.finish();
    assert_eq!(finished.outcome, Outcome::Stopped);
    let [running, thrown, event, cleanup] = finished.logs.as_slice() else {
        panic!("logs were {:?}", finished.logs);
    };
    assert_eq!(running, "running, aborted false");
    assert!(
        thrown.starts_with("error: Error: listener boom"),
        "{thrown}"
    );
    assert_eq!(event, "abort event");
    assert_eq!(cleanup, "cleanup, aborted true");
}

#[test]
fn stopping_runs_finalizers_then_finally_blocks() {
    let folder = Folder::new(&[(
        "main.ts",
        r#"import { Effect } from "effect";
import { Script } from "mira";

export default function* () {
  try {
    console.log("waiting");
    yield* Effect.never.pipe(Effect.ensuring(Effect.sync(() => console.log("cleaned up"))));
  } catch {
    console.log("caught");
  } finally {
    yield* Script.sleep("1 millis");
    console.log(`finally, aborted ${Script.signal.aborted}`);
  }
}
"#,
    )]);
    let started = start(&folder, "main.ts", Limits::default(), Box::new(|_| {}));
    let deadline = Instant::now() + Duration::from_secs(5);
    while started.logs.lock().unwrap().is_empty() {
        assert!(Instant::now() < deadline, "the script started");
        std::thread::sleep(Duration::from_millis(5));
    }
    started.run.stop();
    let finished = started.finish();
    assert_eq!(finished.outcome, Outcome::Stopped);
    assert_eq!(
        finished.logs,
        ["waiting", "cleaned up", "finally, aborted true"]
    );
}

#[test]
fn a_script_that_throws_while_stopping_is_stopped_and_logs_the_error() {
    let folder = Folder::new(&[(
        "main.ts",
        r#"import { Effect } from "effect";

export default function* () {
  console.log("waiting");
  yield* Effect.never.pipe(
    Effect.ensuring(
      Effect.andThen(
        Effect.sync(() => setTimeout(() => {
          throw new Error("cleanup broke");
        })),
        Effect.sleep("1 second"),
      ),
    ),
  );
}
"#,
    )]);
    let started = start(&folder, "main.ts", Limits::default(), Box::new(|_| {}));
    let deadline = Instant::now() + Duration::from_secs(5);
    while started.logs.lock().unwrap().is_empty() {
        assert!(Instant::now() < deadline, "the script started");
        std::thread::sleep(Duration::from_millis(5));
    }
    started.run.stop();
    let finished = started.finish();
    assert_eq!(finished.outcome, Outcome::Stopped);
    assert_eq!(finished.logs.len(), 2, "{:?}", finished.logs);
    assert!(
        finished.logs[1].starts_with("error: cleanup broke"),
        "{:?}",
        finished.logs
    );
}

#[test]
fn exiting_runs_cleanup_and_cannot_be_caught() {
    let finished = run(&[(
        "main.ts",
        r#"import { Script } from "mira";

export default function* () {
  try {
    yield* Script.exit();
    console.log("after exit");
  } catch {
    console.log("caught");
  } finally {
    console.log(`cleanup, aborted ${Script.signal.aborted}`);
  }
}
"#,
    )]);
    assert_eq!(
        finished.outcome,
        Outcome::Exited {
            logout: false,
            close_tab: false
        }
    );
    assert_eq!(finished.logs, ["cleanup, aborted true"]);
}

#[test]
fn capturing_the_effect_result_cannot_resume_a_script_after_exit() {
    let finished = run(&[(
        "main.ts",
        r#"import { Effect } from "effect";
import { Script } from "mira";

export default function* () {
  try {
    yield* Effect.exit(Script.exit());
    console.log("after exit");
  } finally {
    console.log("cleanup");
  }
}
"#,
    )]);
    assert!(matches!(finished.outcome, Outcome::Exited { .. }));
    assert_eq!(finished.logs, ["cleanup"]);
}

#[test]
fn exiting_respects_an_explicit_return_from_a_cleanup_generator() {
    let finished = run(&[(
        "main.js",
        r#"import { Script } from "mira";

function* cleanup() {
  try {
    throw new Error("suppressed");
  } finally {
    yield* Script.sleep(1);
    return "recovered";
  }
}

export default function* () {
  try {
    yield* Script.exit();
  } finally {
    console.log(yield* cleanup());
  }
}
"#,
    )]);
    assert_eq!(finished.logs, ["recovered"]);
    assert!(
        matches!(finished.outcome, Outcome::Exited { .. }),
        "{:?}",
        finished.outcome
    );
}

#[test]
fn exiting_while_stopping_finishes_outer_cleanup_and_keeps_the_tab_open() {
    let folder = Folder::new(&[(
        "main.ts",
        r#"import { Effect } from "effect";
import { Script } from "mira";

export default function* () {
  try {
    try {
      console.log("waiting");
      yield* Effect.never;
    } finally {
      yield* Script.exit({ closeTab: true });
      console.log("after exit");
    }
  } finally {
    console.log("outer cleanup");
  }
}
"#,
    )]);
    let started = start(&folder, "main.ts", Limits::default(), Box::new(|_| {}));
    let deadline = Instant::now() + Duration::from_secs(5);
    while started.logs.lock().unwrap().is_empty() {
        assert!(Instant::now() < deadline, "the script started");
        std::thread::sleep(Duration::from_millis(5));
    }
    started.run.stop();
    let finished = started.finish();
    assert_eq!(finished.outcome, Outcome::Stopped);
    assert_eq!(finished.logs, ["waiting", "outer cleanup"]);
}

#[test]
fn exiting_fails_when_cleanup_throws() {
    let finished = run(&[(
        "main.ts",
        r#"import { Script } from "mira";

export default function* () {
  try {
    yield* Script.exit({ closeTab: true });
  } finally {
    yield* Script.sleep(1);
    throw new Error("cleanup failed");
  }
}
"#,
    )]);
    assert_eq!(failure(&finished.outcome).0, "cleanup failed");
}

#[test]
fn exiting_in_finally_preserves_the_error_and_skips_logout() {
    let folder = Folder::new(&[(
        "main.ts",
        r#"import { Script } from "mira";

export default function* () {
  const __pending0 = "script failed";
  try {
    throw new Error(__pending0);
  } finally {
    try {
      yield* Script.exit({ logout: true, closeTab: true });
    } finally {
      yield* Script.sleep(1);
      console.log("cleanup finished");
    }
  }
}
"#,
    )]);
    let player = FakePlayer::default();
    let finished = start(
        &folder,
        "main.ts",
        Limits::default(),
        player.answering(|_, _| Some(Ok(json!(null)))),
    )
    .finish();
    assert_eq!(finished.logs, ["cleanup finished"]);
    let (message, stack) = failure(&finished.outcome);
    assert_eq!(message, "script failed");
    assert!(stack.contains("main.ts:6:"), "{stack}");
    assert_eq!(player.seen(), [Seen::Ended]);
}

#[test]
fn exiting_again_preserves_an_error_raised_during_cleanup() {
    let finished = run(&[(
        "main.js",
        r#"import { Effect } from "effect";
import { Script } from "mira";

export default function* () {
  try {
    yield* Script.exit({ closeTab: true });
  } finally {
    try {
      throw new Error("cleanup failed");
    } finally {
      try {
        yield* Script.exit();
      } finally {
        yield* Script.sleep(1);
        try {
          yield* Effect.fail(new Error("recoverable"));
        } catch (error) {
          console.log(error.message);
        }
      }
    }
  }
}
"#,
    )]);
    assert_eq!(finished.logs, ["recoverable"]);
    assert_eq!(failure(&finished.outcome).0, "cleanup failed");
}

#[test]
fn exiting_does_not_override_a_catch_after_a_delegate_finishes_cleanup() {
    let finished = run(&[(
        "main.js",
        r#"import { Script } from "mira";

function* finish() {
  try {
    yield* Script.exit();
  } finally {
    yield* Script.sleep(1);
  }
}

export default function* () {
  try {
    try {
      throw new Error("handled");
    } finally {
      yield* finish();
    }
  } catch (error) {
    console.log(error.message);
  }
}
"#,
    )]);
    assert_eq!(finished.logs, ["handled"]);
    assert!(
        matches!(finished.outcome, Outcome::Exited { .. }),
        "{:?}",
        finished.outcome
    );
}

#[test]
fn exiting_ignores_errors_suppressed_by_independent_iterators() {
    let finished = run(&[(
        "main.js",
        r#"import { Script } from "mira";

function* other() {
  try {
    throw new Error("suppressed");
  } finally {
    yield 1;
    return 42;
  }
}

export default function* () {
  const iterator = other();
  const closed = other();
  console.log(iterator.next().value, closed.next().value);
  try {
    yield* Script.exit();
  } finally {
    console.log(iterator.next().value, closed.return(7).value);
  }
}
"#,
    )]);
    assert_eq!(finished.logs, ["1 1", "42 7"]);
    assert!(
        matches!(finished.outcome, Outcome::Exited { .. }),
        "{:?}",
        finished.outcome
    );
}

#[test]
fn exiting_from_a_fork_cannot_hide_a_root_cleanup_failure() {
    let finished = run(&[(
        "main.js",
        r#"import { Effect } from "effect";
import { Script } from "mira";

export default function* () {
  yield* Effect.forkChild(Script.exit({ closeTab: true }));
  try {
    yield* Effect.never;
  } finally {
    throw new Error("cleanup failed");
  }
}
"#,
    )]);
    assert_eq!(failure(&finished.outcome).0, "cleanup failed");
}

#[test]
fn exiting_still_closes_the_tab_when_cleanup_handles_an_error() {
    let finished = run(&[(
        "main.js",
        r#"import { Script } from "mira";

export default function* () {
  try {
    yield* Script.exit({ closeTab: true });
  } finally {
    try {
      try {
        throw new Error("handled");
      } finally {
        yield* Script.sleep(1);
      }
    } catch (error) {
      console.log(error.message);
    }
  }
}
"#,
    )]);
    assert_eq!(finished.logs, ["handled"]);
    assert_eq!(
        finished.outcome,
        Outcome::Exited {
            logout: false,
            close_tab: true
        }
    );
}

#[test]
fn exiting_from_a_fork_logs_out_after_cleanup() {
    let folder = Folder::new(&[(
        "main.ts",
        r#"import { Effect } from "effect";
import { Auth, Script } from "mira";

export default function* () {
  yield* Effect.forkChild(
    Effect.andThen(Effect.sleep("10 millis"), Script.exit({ logout: true, closeTab: true })),
  );
  yield* Effect.never.pipe(Effect.ensuring(Auth.isLoggedIn()));
}
"#,
    )]);
    let player = FakePlayer::default();
    let finished = start(
        &folder,
        "main.ts",
        Limits::default(),
        player.answering(|_, _| Some(Ok(json!(true)))),
    )
    .finish();
    assert_eq!(
        finished.outcome,
        Outcome::Exited {
            logout: true,
            close_tab: true
        }
    );
    assert!(
        finished.elapsed >= Duration::from_secs(1),
        "{:?}",
        finished.elapsed
    );
    let requests: Vec<Request> = player
        .seen()
        .into_iter()
        .filter_map(|seen| match seen {
            Seen::Call(_, request) => Some(request),
            _ => None,
        })
        .collect();
    assert_eq!(requests, [A::LoggedIn, A::Logout].map(Request::Auth));
}

#[test]
fn a_run_refusing_game_calls_stops_without_its_cleanup_reaching_the_game() {
    let folder = Folder::new(&[(
        "main.ts",
        r#"import { Effect } from "effect";
import { Auth } from "mira";

export default function* () {
  console.log("running");
  yield* Effect.never.pipe(Effect.ensuring(Effect.ignore(Auth.logout())));
}
"#,
    )]);
    let player = FakePlayer::default();
    let started = start(
        &folder,
        "main.ts",
        Limits::default(),
        player.answering(|_, _| Some(Ok(json!(null)))),
    );
    let deadline = Instant::now() + Duration::from_secs(5);
    while started.logs.lock().unwrap().is_empty() {
        assert!(Instant::now() < deadline, "the script started");
        std::thread::sleep(Duration::from_millis(5));
    }
    started.run.refuse_game_calls();
    started.run.stop();
    assert_eq!(started.finish().outcome, Outcome::Stopped);
    assert!(
        !player
            .seen()
            .iter()
            .any(|seen| matches!(seen, Seen::Call(_, Request::Auth(A::Logout)))),
        "the cleanup logged out"
    );
}

#[test]
fn stopping_during_the_exit_logout_still_reports_the_exit() {
    let folder = Folder::new(&[(
        "main.ts",
        r#"import { Script } from "mira";

export default function* () {
  yield* Script.exit({ logout: true, closeTab: true });
}
"#,
    )]);
    let player = FakePlayer::default();
    let started = start(
        &folder,
        "main.ts",
        Limits::default(),
        player.answering(|request, _| match request {
            Request::Auth(A::Logout) => None,
            _ => Some(Ok(json!(null))),
        }),
    );
    let deadline = Instant::now() + Duration::from_secs(5);
    while player.held.lock().unwrap().is_empty() {
        assert!(Instant::now() < deadline, "the logout was sent");
        std::thread::sleep(Duration::from_millis(5));
    }
    started.run.stop();
    for call in player.held.lock().unwrap().drain(..) {
        call.reply.send(Ok(json!(null)));
    }
    assert_eq!(
        started.finish().outcome,
        Outcome::Exited {
            logout: true,
            close_tab: true
        }
    );
}

#[test]
fn stopping_during_exit_cleanup_still_logs_out() {
    let folder = Folder::new(&[(
        "main.ts",
        r#"import { Effect } from "effect";
import { Auth, Script } from "mira";

export default function* () {
  yield* Effect.forkChild(
    Effect.andThen(Effect.sleep("10 millis"), Script.exit({ logout: true })),
  );
  yield* Effect.never.pipe(Effect.ensuring(Auth.isLoggedIn()));
}
"#,
    )]);
    let player = FakePlayer::default();
    let started = start(
        &folder,
        "main.ts",
        Limits::default(),
        player.answering(|request, _| match request {
            Request::Auth(A::LoggedIn) => None,
            _ => Some(Ok(json!(null))),
        }),
    );
    let deadline = Instant::now() + Duration::from_secs(5);
    while player.held.lock().unwrap().is_empty() {
        assert!(Instant::now() < deadline, "cleanup started");
        std::thread::sleep(Duration::from_millis(5));
    }
    started.run.stop();
    for call in player.held.lock().unwrap().drain(..) {
        call.reply.send(Ok(json!(true)));
    }
    assert_eq!(
        started.finish().outcome,
        Outcome::Exited {
            logout: true,
            close_tab: false
        }
    );
    assert!(
        player
            .seen()
            .iter()
            .any(|seen| matches!(seen, Seen::Call(_, Request::Auth(A::Logout)))),
        "logged out"
    );
}

#[test]
fn exiting_wins_over_a_root_the_abort_ends() {
    for resumed in ["Effect.void", r#"Effect.die(new Error("aborted"))"#] {
        let folder = Folder::new(&[(
            "main.ts",
            &format!(
                r#"import {{ Effect }} from "effect";
import {{ Script }} from "mira";

export default function* () {{
  yield* Effect.forkChild(
    Effect.andThen(Effect.sleep("10 millis"), Script.exit({{ logout: true, closeTab: true }})),
  );
  yield* Effect.callback<void>((resume) => {{
    Script.signal.addEventListener("abort", () => resume({resumed}));
  }});
}}
"#
            ),
        )]);
        let player = FakePlayer::default();
        let finished = start(
            &folder,
            "main.ts",
            Limits::default(),
            player.answering(|_, _| Some(Ok(json!(null)))),
        )
        .finish();
        assert_eq!(
            finished.outcome,
            Outcome::Exited {
                logout: true,
                close_tab: true
            },
            "{resumed}"
        );
        assert!(
            player
                .seen()
                .contains(&Seen::Call(1, Request::Auth(A::Logout))),
            "{resumed} logged out"
        );
    }
}

#[test]
fn dropping_a_run_cancels_it_without_waiting_for_a_blocked_script() {
    for script in [
        r#"import { Effect } from "effect";
        export default function* () {
            console.log("ready");
            yield* Effect.never;
        }"#,
        r#"for (;;) new Promise(() => { console.log("ready"); for (;;) {} });"#,
    ] {
        let folder = Folder::new(&[("main.js", script)]);
        let (entered, ready) = mpsc::channel();
        let (resume, stalled) = mpsc::channel();
        let (finished, outcome) = mpsc::channel();
        let (run, _, worker) = Run::start(
            Launch {
                entry: folder.0.join("main.js"),
                inputs: Supplied::Values(Values::new()),
            },
            folder.0.join("packages"),
            Limits::default(),
            Box::new(move |_, _| {
                entered.send(()).unwrap();
                stalled.recv_timeout(Duration::from_secs(5)).unwrap();
            }),
            Box::new(drop),
            Box::new(drop),
            move |result| finished.send(result).unwrap(),
        )
        .unwrap();
        ready.recv_timeout(Duration::from_secs(5)).unwrap();
        drop(run);
        resume.send(()).unwrap();
        assert_eq!(
            outcome.recv_timeout(Duration::from_secs(5)),
            Ok(Outcome::Stopped)
        );
        futures::executor::block_on(worker.join());
    }
}

#[test]
fn stopping_interrupts_a_loop_that_never_yields() {
    for script in [
        "export default function* () { console.log(\"looping\"); while (true) {} }\n",
        "console.log(\"looping\");\nwhile (true) {}\nexport default function* () {}\n",
        "console.log(\"looping\"); for (;;) new Promise(() => { for (;;) {} });",
    ] {
        let folder = Folder::new(&[("main.js", script)]);
        let started = start(&folder, "main.js", Limits::default(), Box::new(|_| {}));
        let deadline = Instant::now() + Duration::from_secs(5);
        while started.logs.lock().unwrap().is_empty() {
            assert!(Instant::now() < deadline, "the script started");
            std::thread::sleep(Duration::from_millis(5));
        }
        let stopped = Instant::now();
        started.run.stop();
        assert_eq!(started.finish().outcome, Outcome::Stopped, "{script}");
        assert!(
            stopped.elapsed() < Duration::from_millis(1500),
            "took {:?}",
            stopped.elapsed()
        );
    }
}

#[test]
fn a_turn_that_never_yields_is_killed_at_the_limit() {
    let limits = Limits {
        turn: Duration::from_millis(300),
        ..Limits::default()
    };
    for script in [
        "export default function* () { while (true) {} }",
        "export default function* () { for (;;) new Promise(() => { for (;;) {} }); }",
        "export default function* () { for (;;) Promise.resolve({ get then() { for (;;) {} } }); }",
    ] {
        let folder = Folder::new(&[("main.js", script)]);
        let finished = run_in(&folder, "main.js", limits);
        assert_eq!(finished.outcome, Outcome::Killed(Limit::Turn), "{script}");
        assert!(finished.elapsed >= limits.turn);
    }
}

#[test]
fn an_ordinary_executor_error_still_rejects_the_promise() {
    let finished = run(&[(
        "main.js",
        r#"const result = await new Promise(() => { throw new Error("interrupted"); })
            .catch(error => error.message);
        export default function* () { console.log(result); }"#,
    )]);
    assert_eq!(finished.outcome, Outcome::Completed);
    assert_eq!(finished.logs, ["interrupted"]);
}

#[test]
fn a_script_killed_while_searching_an_array_is_torn_down_cleanly() {
    let folder = Folder::new(&[(
        "main.js",
        "export default function* () {\n  const items = Array.from({ length: 20000 }, (_, i) => ({ i }));\n  while (true) items.find(Array.isArray);\n}\n",
    )]);
    let limits = Limits {
        turn: Duration::from_millis(100),
        ..Limits::default()
    };
    // About half of the kills land between two `find` iterations rather than inside the callback.
    for _ in 0..8 {
        assert_eq!(
            run_in(&folder, "main.js", limits).outcome,
            Outcome::Killed(Limit::Turn)
        );
    }
}

#[test]
fn a_script_that_waits_is_not_a_hang() {
    let folder = Folder::new(&[(
        "main.ts",
        "import { Effect } from \"effect\";\nexport default function* () { yield* Effect.sleep(\"1200 millis\"); }\n",
    )]);
    let limits = Limits {
        turn: Duration::from_secs(1),
        ..Limits::default()
    };
    assert_eq!(
        run_in(&folder, "main.ts", limits).outcome,
        Outcome::Completed
    );
}

#[test]
fn catching_an_allocation_failure_preserves_the_next_error_in_the_same_turn() {
    let finished = run(&[(
        "main.js",
        r#"await Promise.resolve();
        await new Promise(() => new ArrayBuffer(128 << 20)).catch(error => {
            throw new Error("failed after " + error.message);
        });"#,
    )]);
    let (message, stack) = failure(&finished.outcome);
    assert_eq!(message, "failed after out of memory");
    assert!(stack.contains("main.js"), "{stack}");
}

#[test]
fn throwing_null_after_a_rejected_allocation_is_a_script_failure() {
    let finished = run(&[(
        "main.js",
        "await new Promise(() => new ArrayBuffer(128 << 20)).catch(() => { throw null; });",
    )]);
    assert_eq!(failure(&finished.outcome).0, "the script threw null");
}

#[test]
fn mutating_a_caught_error_cannot_hide_the_next_memory_failure() {
    let finished = run(&[(
        "main.js",
        r#"function fill() {
            let head;
            while (true) head = { head };
        }
        await new Promise(fill).catch(error => {
            Reflect.set(error, "message", "changed");
            fill();
        });"#,
    )]);
    assert_eq!(finished.outcome, Outcome::Killed(Limit::Memory));
}

#[test]
fn a_stack_formatter_can_only_annotate_the_error_after_a_memory_failure() {
    let finished = run(&[(
        "main.js",
        r#"let previous;
        Error.prepareStackTrace = error => {
            error.message = "annotated after " + previous;
            return "";
        };
        await new Promise(() => new ArrayBuffer(128 << 20)).catch(error => {
            previous = error.message;
            null.missing;
        });"#,
    )]);
    assert_eq!(
        failure(&finished.outcome).0,
        "annotated after out of memory"
    );
}

#[test]
fn running_out_of_memory_ends_the_run() {
    let limits = Limits {
        memory: 32 << 20,
        ..Limits::default()
    };
    for script in [
        "export default function* () { const kept = []; while (true) kept.push(new Array(100000).fill(1)); }",
        "export default function* () { let head; while (true) head = { head }; }",
        r#"export default function* () {
            Error.stackTraceLimit = 0;
            const messages = new Array(300_000).fill(null);
            for (let i = 0; i < messages.length; i++) {
                try {
                    null.inventoryItemsByCharacterId;
                } catch (error) {
                    if (i && error.message !== messages[0]) throw error;
                    messages[i] = error.message;
                }
            }
        }"#,
        r#"export default function* () { "a".repeat(2_000_000).replace(/(a)+/g, ""); }"#,
    ] {
        let folder = Folder::new(&[("main.js", script)]);
        assert_eq!(
            run_in(&folder, "main.js", limits).outcome,
            Outcome::Killed(Limit::Memory),
            "{script}"
        );
    }
}

#[test]
fn copying_a_sliced_property_key_can_hit_the_memory_limit() {
    let finished = run(&[(
        "main.js",
        r#"await new Promise(resolve => setTimeout(() => {
            Error.prepareStackTrace = error => {
                Reflect.set(error, "message", "annotated");
                return "";
            };
            const key = "x".repeat(33 << 20).slice(1);
            globalThis[key] = 1;
            resolve();
        }, 10));"#,
    )]);
    assert_eq!(finished.outcome, Outcome::Killed(Limit::Memory));
}

#[test]
fn regexp_compilation_preserves_memory_and_syntax_errors() {
    let finished = run(&[(
        "main.js",
        r#"await new Promise(resolve => setTimeout(() => {
            Error.prepareStackTrace = error => {
                Reflect.set(error, "message", "annotated");
                return "";
            };
            new RegExp("a".repeat(20 << 20));
            resolve();
        }, 10));"#,
    )]);
    assert_eq!(finished.outcome, Outcome::Killed(Limit::Memory));

    let finished = run(&[(
        "main.js",
        r#"await new Promise(resolve => setTimeout(() => {
            Error.prepareStackTrace = error => {
                Reflect.set(error, "message", "annotated " + error.name);
                return "";
            };
            new RegExp("(");
            resolve();
        }, 10));"#,
    )]);
    assert_eq!(failure(&finished.outcome).0, "annotated SyntaxError");
}

#[test]
fn an_error_thrown_by_a_timer_ends_the_run() {
    let folder = Folder::new(&[
        (
            "throws.ts",
            "import { Effect } from \"effect\";\nsetTimeout(() => { throw new Error(\"timer boom\"); }, 10);\nexport default function* () { yield* Effect.never; }\n",
        ),
        (
            "null.js",
            "import { Effect } from \"effect\";\nsetTimeout(() => { throw null; }, 10);\nexport default function* () { yield* Effect.never; }\n",
        ),
        (
            "exhausts.js",
            "import { Effect } from \"effect\";\nsetTimeout(() => { const kept = []; while (true) kept.push(new Array(100000).fill(1)); }, 10);\nexport default function* () { yield* Effect.never; }\n",
        ),
    ]);
    let thrown = run_in(&folder, "throws.ts", Limits::default());
    assert_eq!(failure(&thrown.outcome).0, "timer boom");
    assert!(matches!(
        run_in(&folder, "null.js", Limits::default()).outcome,
        Outcome::Failed { .. }
    ));
    let limits = Limits {
        memory: 32 << 20,
        ..Limits::default()
    };
    assert_eq!(
        run_in(&folder, "exhausts.js", limits).outcome,
        Outcome::Killed(Limit::Memory)
    );
}

#[test]
fn a_timer_too_far_off_to_ever_fire_leaves_the_run_stoppable() {
    let folder = Folder::new(&[(
        "main.js",
        "import { Effect } from \"effect\";\nsetTimeout(() => console.log(\"fired\"), 1e23);\nexport default function* () { console.log(\"waiting\"); yield* Effect.never; }\n",
    )]);
    let started = start(&folder, "main.js", Limits::default(), Box::new(|_| {}));
    let deadline = Instant::now() + Duration::from_secs(5);
    while started.logs.lock().unwrap().is_empty() {
        assert!(Instant::now() < deadline, "the script started");
        std::thread::sleep(Duration::from_millis(5));
    }
    started.run.stop();
    let finished = started.finish();
    assert_eq!(finished.outcome, Outcome::Stopped);
    assert_eq!(finished.logs, ["waiting"]);
}

#[test]
fn an_endless_promise_chain_is_killed_at_the_turn_limit() {
    let folder = Folder::new(&[(
        "main.js",
        "import { Effect } from \"effect\";\nconst again = () => {\n  Promise.resolve().then(again);\n};\nagain();\nexport default function* () { yield* Effect.never; }\n",
    )]);
    let limits = Limits {
        turn: Duration::from_millis(300),
        ..Limits::default()
    };
    let finished = run_in(&folder, "main.js", limits);
    assert_eq!(finished.outcome, Outcome::Killed(Limit::Turn));
    assert!(finished.elapsed < Duration::from_secs(5));
}

#[test]
fn invalid_wait_callbacks_throw_a_catchable_type_error() {
    let finished = run(&[(
        "main.js",
        r#"import { Wait } from "mira";

export default function* () {
  for (const condition of [() => true, async () => true, async function* () {}]) {
    try {
      yield* Wait.until(condition);
    } catch (error) {
      console.log(error instanceof TypeError);
    }
  }
}
"#,
    )]);
    assert_eq!(finished.outcome, Outcome::Completed);
    assert_eq!(finished.logs, ["true", "true", "true"]);
}

#[test]
fn interrupting_an_inner_finally_still_runs_the_outer_finally() {
    let finished = run(&[(
        "main.ts",
        r#"import { Effect } from "effect";

export default function* () {
  try {
    try {
      yield* Effect.interrupt;
    } finally {
      console.log("inner");
      yield* Effect.interrupt;
    }
  } finally {
    console.log("outer");
  }
}
"#,
    )]);
    assert_eq!(finished.outcome, Outcome::Stopped);
    assert_eq!(finished.logs, ["inner", "outer"]);
}

#[test]
fn a_generator_that_throws_during_interruption_is_closed_only_once() {
    let finished = run(&[(
        "main.js",
        r#"import { Effect } from "effect";
import { Wait } from "mira";

export default function* () {
  const condition = (function* () { yield* Effect.interrupt; })();
  condition.return = () => {
    console.log("closing");
    throw new Error("cleanup failed");
  };
  yield* Wait.until(() => condition);
}
"#,
    )]);
    assert_eq!(failure(&finished.outcome).0, "cleanup failed");
    assert_eq!(finished.logs, ["closing"]);
}

#[test]
fn waiting_until_a_condition_holds_checks_it_right_away_and_then_on_each_interval() {
    let finished = run(&[(
        "main.ts",
        r#"import { Effect } from "effect";
import { Wait } from "mira";

export default function* () {
  const already = yield* Wait.until(() => Effect.succeed(true), { interval: "1 hour" });
  let checks = 0;
  const met = yield* Wait.until(function* () {
    return ++checks === 3;
  }, { interval: "10 millis" });
  const timedOut = yield* Wait.until(() => Effect.succeed(false), { interval: "10 millis", timeout: "50 millis" });
  console.log(already, met, checks, timedOut);
}
"#,
    )]);
    assert_eq!(finished.outcome, Outcome::Completed);
    assert_eq!(finished.logs, ["true true 3 false"]);
    assert!(finished.elapsed >= Duration::from_millis(70));
}

#[test]
fn a_bank_batch_moves_one_item_at_a_time_like_the_game() {
    let folder = Folder::new(&[(
        "main.ts",
        r#"import { Bank } from "mira";

export default function* () {
  console.log(JSON.stringify(yield* Bank.depositBatch(["Gem", "Ore", { itemId: 3 }])));
}
"#,
    )]);
    let player = FakePlayer::default();
    let sent = Arc::new(Mutex::new(Vec::new()));
    let sends = sent.clone();
    let started = start(
        &folder,
        "main.ts",
        Limits::default(),
        player.answering(move |request, _| match request {
            Request::Bank(B::Deposit { query }) => {
                let mut sent = sends.lock().unwrap();
                sent.push(Instant::now());
                (sent.len() > 1).then(|| {
                    Ok(json!(
                        *query != crate::domain::inventory::ItemQuery::Name("Ore".into())
                    ))
                })
            }
            _ => Some(Ok(json!(null))),
        }),
    );
    let deadline = Instant::now() + Duration::from_secs(10);
    while player.held.lock().unwrap().is_empty() {
        assert!(Instant::now() < deadline, "the first deposit never arrived");
        std::thread::sleep(Duration::from_millis(10));
    }
    std::thread::sleep(Duration::from_millis(300));
    let first = player.held.lock().unwrap().pop().unwrap();
    let answered = Instant::now();
    first.reply.send(Ok(json!(true)));
    let finished = started.finish();
    assert_eq!(finished.outcome, Outcome::Completed);
    assert_eq!(finished.logs, ["[true,false,true]"]);
    let sent = sent.lock().unwrap();
    let [_, second, third] = sent.as_slice() else {
        panic!("deposits were sent {} times", sent.len());
    };
    assert!(*second >= answered + Duration::from_millis(150));
    assert!(*third >= *second + Duration::from_millis(150));
}

fn batch(items: serde_json::Value) -> Option<Reply> {
    Some(Ok(json!({ "items": items, "lagged": false })))
}

fn server(packet: serde_json::Value) -> serde_json::Value {
    json!({ "from": "server", "packet": packet.to_string() })
}

#[test]
fn waiting_for_a_packet_subscribes_before_the_trigger_and_returns_the_first_match() {
    let folder = Folder::new(&[(
        "main.ts",
        r#"import { Packets, Wait } from "mira";

export default function* () {
  const reply = yield* Wait.forPacket(
    { from: "server", cmd: "loadShop" },
    { trigger: () => Packets.sendToServer("%xt%zm%loadShop%1%5%"), timeout: "5 seconds" },
  );
  console.log(JSON.stringify(reply));
}
"#,
    )]);
    let player = FakePlayer::default();
    let finished = start(
        &folder,
        "main.ts",
        Limits::default(),
        player.answering(|request, _| match request {
            Request::Feeds(F::Next { .. }) => batch(json!([
                server(json!({ "type": "json", "dataObj": { "cmd": "loadShops" } })),
                server(json!({ "type": "json", "dataObj": { "cmd": "loadShop", "shopId": 5 } })),
            ])),
            Request::Packets(PK::SendToServer { .. }) => Some(Ok(json!(true))),
            _ => Some(Ok(json!(null))),
        }),
    )
    .finish();
    assert_eq!(finished.outcome, Outcome::Completed);
    assert_eq!(
        finished.logs,
        [
            r#"{"from":"server","format":"json","cmd":"loadShop","data":{"cmd":"loadShop","shopId":5}}"#
        ]
    );
    assert_eq!(
        player.seen(),
        [
            Seen::Call(
                1,
                Request::Packets(PK::Subscribe {
                    id: FeedId(1),
                    from: Some(Sender::Server),
                    cmds: Some(vec!["loadShop".into()]),
                })
            ),
            Seen::Call(
                2,
                Request::Packets(PK::SendToServer {
                    packet: "%xt%zm%loadShop%1%5%".into()
                })
            ),
            Seen::Call(3, Request::Feeds(F::Next { id: FeedId(1) })),
            Seen::Call(4, Request::Feeds(F::Close { id: FeedId(1) })),
            Seen::Ended,
        ]
    );
}

#[test]
fn a_packet_wait_ends_empty_when_the_connection_drops_the_time_runs_out_or_the_trigger_fails() {
    let finished = start(
        &Folder::new(&[(
            "main.ts",
            r#"import { Effect } from "effect";
import { Wait } from "mira";

export default function* () {
  const client = yield* Wait.forPacket({ from: "client", cmd: "afk" });
  const str = yield* Wait.forPacket({ from: "server", cmd: "respawnMon" });
  const dropped = yield* Wait.forPacket({ cmd: "ct" });
  const late = yield* Wait.forPacket({ cmd: "ct" }, { timeout: "30 millis" });
  const skipped = yield* Wait.forPacket({ cmd: "ct" }, { trigger: () => Effect.succeed(false) });
  console.log(JSON.stringify([client, str, dropped, late, skipped]));
}
"#,
        )]),
        "main.ts",
        Limits::default(),
        FakePlayer::default().answering(|request, _| match request {
            Request::Feeds(F::Next { id: FeedId(1) }) => batch(json!([
                { "from": "client", "packet": "[Sending - STR]: %xt%zm%afk%1%true%, (len: 24)" },
            ])),
            Request::Feeds(F::Next { id: FeedId(2) }) => batch(json!([server(
                json!({ "type": "str", "dataObj": ["respawnMon", "-1", "2,3"] })
            ),])),
            Request::Feeds(F::Next { id: FeedId(3) }) => batch(json!([{ "lost": true }])),
            Request::Feeds(F::Next { .. }) => None,
            _ => Some(Ok(json!(null))),
        }),
    )
    .finish();
    assert_eq!(finished.outcome, Outcome::Completed);
    assert_eq!(
        finished.logs,
        [
            r#"[{"from":"client","cmd":"afk","args":["true"]},{"from":"server","format":"str","cmd":"respawnMon","args":["2,3"]},null,null,null]"#
        ]
    );
}

#[test]
fn a_failing_packet_handler_fails_the_script() {
    let finished = start(
        &Folder::new(&[(
            "main.ts",
            r#"import { Effect } from "effect";
import { Packets } from "mira";

export default function* () {
  yield* Packets.on({ from: "server", cmd: "ct" }, function* (packet) {
    console.log(packet.cmd);
    if (packet.format === "json" && packet.data["boom"]) {
      yield* Effect.fail(new Error("handler boom"));
    }
  });
  yield* Effect.never;
}
"#,
        )]),
        "main.ts",
        Limits::default(),
        FakePlayer::default().answering(|request, _| match request {
            Request::Feeds(F::Next { .. }) => Some(Ok(json!({ "lagged": true, "items": [
                server(json!({ "type": "json", "dataObj": { "cmd": "ct" } })),
                server(json!({ "type": "json", "dataObj": { "cmd": "ct", "boom": true } })),
            ] }))),
            _ => Some(Ok(json!(null))),
        }),
    )
    .finish();
    assert_eq!(failure(&finished.outcome).0, "handler boom");
    assert_eq!(
        finished.logs,
        [
            "warn: A subscription fell behind and dropped what it was holding.",
            "ct",
            "ct"
        ]
    );
}

#[test]
fn a_subscription_keeps_packets_that_arrive_after_a_wait_on_it_gives_up() {
    let folder = Folder::new(&[(
        "main.ts",
        r#"import { Effect } from "effect";
import { Packets } from "mira";

export default function* () {
  const subscription = yield* Packets.subscribe({ cmd: "ct" });
  console.log((yield* Effect.timeoutOption(subscription.take(), "30 millis"))._tag);
  console.log((yield* subscription.take()).cmd);
}
"#,
    )]);
    let player = FakePlayer::default();
    let started = start(
        &folder,
        "main.ts",
        Limits::default(),
        player.answering(|request, _| match request {
            Request::Feeds(F::Next { .. }) => None,
            _ => Some(Ok(json!(null))),
        }),
    );
    let deadline = Instant::now() + Duration::from_secs(5);
    while started.logs.lock().unwrap().is_empty() {
        assert!(Instant::now() < deadline, "the first wait gave up");
        std::thread::sleep(Duration::from_millis(5));
    }
    for held in player.held.lock().unwrap().drain(..) {
        held.reply.send(
            batch(json!([server(
                json!({ "type": "json", "dataObj": { "cmd": "ct" } })
            )]))
            .unwrap(),
        );
    }
    let finished = started.finish();
    assert_eq!(finished.outcome, Outcome::Completed);
    assert_eq!(finished.logs, ["None", "ct"]);
    let nexts = player
        .seen()
        .into_iter()
        .filter(|seen| matches!(seen, Seen::Call(_, Request::Feeds(F::Next { .. }))))
        .count();
    assert_eq!(nexts, 1);
}

#[test]
fn interrupting_a_take_as_it_starts_does_not_strand_the_next_take() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    let pulls = Arc::new(AtomicUsize::new(0));
    let count = pulls.clone();
    let finished = start(
        &Folder::new(&[(
            "main.ts",
            r#"import { Effect, Fiber, Scheduler } from "effect";
import { Events } from "mira";

export default function* () {
  const messages = yield* Events.subscribe({ type: "message" });
  for (let budget = 4; budget <= 32; budget++) {
    const take = messages.take().pipe(Effect.provideService(Scheduler.MaxOpsBeforeYield, budget));
    const first = yield* Effect.forkChild(take, { startImmediately: true });
    yield* Fiber.interrupt(first);
    console.log((yield* Effect.timeout(messages.take(), "5 seconds")).text);
  }
}
"#,
        )]),
        "main.ts",
        Limits::default(),
        FakePlayer::default().answering(move |request, _| match request {
            Request::Feeds(F::Next { .. }) => batch(json!([
                { "type": "message", "text": count.fetch_add(1, Ordering::Relaxed).to_string(), "monMapId": null }
            ])),
            _ => Some(Ok(json!(null))),
        }),
    )
    .finish();
    assert_eq!(finished.outcome, Outcome::Completed);
    assert_eq!(pulls.load(Ordering::Relaxed), 29);
    assert_eq!(
        finished.logs,
        (0..29).map(|i| i.to_string()).collect::<Vec<_>>()
    );
}

#[test]
fn closing_a_subscription_fails_its_takes_and_ends_the_feed_before_the_script_does() {
    use super::session::Request as SE;
    let player = FakePlayer::default();
    let finished = start(
        &Folder::new(&[(
            "main.ts",
            r#"import { Effect, Fiber } from "effect";
import { Packets, Session } from "mira";

export default function* () {
  for (const subscription of [yield* Packets.subscribe(), yield* Session.subscribe("Leader")]) {
    const closing = yield* Effect.forkChild(subscription.close());
    for (const take of ["waiting", "later"]) {
      try {
        yield* subscription.take();
      } catch (error) {
        console.log(`${take}: ${error}`);
      }
    }
    yield* Fiber.join(closing);
    yield* subscription.close();
  }
  yield* Packets.sendToServer("%xt%zm%afk%1%false%");
}
"#,
        )]),
        "main.ts",
        Limits::default(),
        player.answering(|request, _| match request {
            Request::Feeds(F::Next { .. }) | Request::Session(SE::Watch { .. }) => None,
            _ => Some(Ok(json!(null))),
        }),
    )
    .finish();
    assert_eq!(finished.outcome, Outcome::Completed);
    assert_eq!(
        finished.logs,
        [
            "waiting: Error: the subscription is closed",
            "later: Error: the subscription is closed",
            "waiting: Error: the subscription is closed",
            "later: Error: the subscription is closed",
        ]
    );
    let calls: Vec<_> = player
        .seen()
        .into_iter()
        .filter_map(|seen| match seen {
            Seen::Call(_, Request::Feeds(F::Close { .. })) => Some("close"),
            Seen::Call(_, Request::Session(SE::Watch { .. })) => Some("watch"),
            Seen::Call(_, Request::Packets(PK::SendToServer { .. })) => Some("send"),
            _ => None,
        })
        .collect();
    assert_eq!(calls, ["close", "watch", "send"]);
}

#[tokio::test]
async fn waiting_for_a_filtered_event_keeps_the_native_wait_pending_until_a_match() {
    let folder = Folder::new(&[(
        "main.ts",
        r#"import { Packets, Wait } from "mira";

export default function* () {
  const death = yield* Wait.forEvent(
    { type: "monsterDeath", monMapId: 4 },
    { trigger: () => Packets.sendToServer("%xt%zm%aggroMon%1%4%") },
  );
  console.log(JSON.stringify(death));
}
"#,
    )]);
    let (send, calls) = mpsc::channel();
    let started = start(
        &folder,
        "main.ts",
        Limits::default(),
        Box::new(move |message| {
            if let ToPlayer::Call(call) = message {
                let _ = send.send(call);
            }
        }),
    );
    let receive = || calls.recv_timeout(Duration::from_secs(5)).unwrap();
    let events = Events::default();
    let tab = super::feeds::Tab::default();
    let feeds = tab.feeds();
    let loader = std::rc::Rc::new(FakeLoader::new(|callback, _| {
        panic!("{callback} was called")
    }));

    let subscribe = receive();
    let Request::Events(request) = subscribe.request else {
        panic!(
            "expected an event subscription, got {:?}",
            subscribe.request
        );
    };
    subscribe.reply.send(super::events::serve(
        &loader,
        |wants| events.subscribe_unbounded(wants),
        &Default::default(),
        &feeds,
        request,
    ));
    tab.turn();
    let trigger = receive();
    assert_eq!(
        trigger.request,
        Request::Packets(PK::SendToServer {
            packet: "%xt%zm%aggroMon%1%4%".into(),
        })
    );
    trigger.reply.send(Ok(json!(true)));

    let call = receive();
    let Request::Feeds(request @ F::Next { .. }) = call.request else {
        panic!("expected a feed wait, got {:?}", call.request);
    };
    let mut next = std::pin::pin!(super::feeds::serve(&feeds, request));
    let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
    let fight = |monsters| {
        events.publish(&Event::ExtensionResponse {
            packet: json!({ "type": "json", "dataObj": { "cmd": "ct", "m": monsters } })
                .to_string()
                .into(),
        });
        tab.turn();
    };
    assert!(next.as_mut().poll(&mut cx).is_pending());
    fight(json!({ "4": { "intState": 2, "intHP": 50 } }));
    assert!(next.as_mut().poll(&mut cx).is_pending(), "no monster died");
    fight(json!({ "3": { "intState": 0 } }));
    assert!(
        next.as_mut().poll(&mut cx).is_pending(),
        "a different monster died"
    );
    fight(json!({ "4": { "intState": 0 }, "5": { "intState": 0 } }));
    let reply = tokio::time::timeout(Duration::from_secs(5), next)
        .await
        .unwrap();
    assert_eq!(
        reply,
        Ok(json!({ "items": [{ "type": "monsterDeath", "monMapId": 4 }], "lagged": false }))
    );
    call.reply.send(reply);

    let close = receive();
    let Request::Feeds(request @ F::Close { .. }) = close.request else {
        panic!("expected the feed to close, got {:?}", close.request);
    };
    close.reply.send(super::feeds::serve(&feeds, request).await);
    let finished = started.finish();
    assert_eq!(finished.outcome, Outcome::Completed);
    assert_eq!(finished.logs, [r#"{"type":"monsterDeath","monMapId":4}"#]);
}

#[test]
fn an_undefined_event_filter_field_does_not_constrain_the_subscription() {
    let player = FakePlayer::default();
    let finished = start(
        &Folder::new(&[(
            "main.ts",
            r#"import { Effect } from "effect";
import { Events, Packets } from "mira";

export default function* () {
  yield* Events.on({ type: "afk", self: true, afk: undefined }, () =>
    Packets.sendToServer("%xt%zm%afk%1%false%"),
  );
  yield* Effect.sleep("50 millis");
}
"#,
        )]),
        "main.ts",
        Limits::default(),
        player.answering(|request, _| match request {
            Request::Feeds(F::Next { .. }) => None,
            _ => Some(Ok(json!(null))),
        }),
    )
    .finish();
    assert_eq!(finished.outcome, Outcome::Completed);
    let subscribe: super::events::Request = serde_json::from_value(json!({
        "op": "subscribe", "id": 1, "filter": { "type": "afk", "fields": [["self", true]] }
    }))
    .unwrap();
    let seen = player.seen();
    assert!(
        seen.iter().any(
            |seen| matches!(seen, Seen::Call(_, Request::Events(request)) if *request == subscribe)
        ),
        "{seen:?}"
    );
}

#[test]
fn stopping_during_subscribe_cancels_the_call_and_runs_cleanup() {
    for listen in [
        r#"Events.on({ type: "message" }, function* () {})"#,
        "Packets.on({}, function* () {})",
    ] {
        let folder = Folder::new(&[(
            "main.ts",
            &format!(
                r#"import {{ Events, Packets }} from "mira";

export default function* () {{
  try {{
    yield* {listen};
  }} finally {{
    console.log("cleanup");
  }}
}}
"#,
            ),
        )]);
        let (send, messages) = mpsc::channel();
        let started = start(
            &folder,
            "main.ts",
            Limits::default(),
            Box::new(move |message| send.send(message).unwrap()),
        );
        let receive = || messages.recv_timeout(Duration::from_secs(5)).unwrap();
        let ToPlayer::Call(call) = receive() else {
            panic!("expected a subscription from {listen}");
        };
        started.run.stop();
        assert!(matches!(receive(), ToPlayer::Cancel { id, .. } if id == call.id));
        let finished = started.finish();
        assert_eq!(finished.outcome, Outcome::Stopped);
        assert_eq!(finished.logs, ["cleanup"], "{listen}");
        assert!(matches!(receive(), ToPlayer::Ended(_)));
    }
}

#[test]
fn interrupting_subscribe_closes_the_feed_before_the_script_continues() {
    let player = FakePlayer::default();
    let finished = start(
        &Folder::new(&[(
            "main.ts",
            r#"import { Effect, Fiber } from "effect";
import { Packets, Session } from "mira";

export default function* () {
  const pending = yield* Effect.forkChild(Packets.subscribe(), { startImmediately: true });
  yield* Fiber.interrupt(pending);
  yield* Session.getAll();
}
"#,
        )]),
        "main.ts",
        Limits::default(),
        player.answering(|request, _| match request {
            Request::Packets(PK::Subscribe { .. }) => None,
            _ => Some(Ok(json!(null))),
        }),
    )
    .finish();
    assert_eq!(finished.outcome, Outcome::Completed);
    let seen = player.seen();
    assert!(
        matches!(
            seen.as_slice(),
            [
                Seen::Call(call, Request::Packets(PK::Subscribe { id, .. })),
                Seen::Cancel(cancelled),
                Seen::Call(_, Request::Feeds(F::Close { id: closed })),
                Seen::Call(_, Request::Session(super::session::Request::All)),
                Seen::Ended,
            ] if call == cancelled && id == closed
        ),
        "{seen:?}"
    );
}

#[test]
fn stopping_immediately_after_on_closes_feeds_before_the_first_read() {
    let player = FakePlayer::default();
    let finished = start(
        &Folder::new(&[(
            "main.ts",
            r#"import { Events, Packets, Session } from "mira";

export default function* () {
  const messages = yield* Events.on({ type: "message" }, function* () {});
  yield* messages.stop();
  const packets = yield* Packets.on({}, function* () {});
  yield* packets.stop();
  const leader = yield* Session.on("Leader", function* () {});
  yield* leader.stop();
  yield* Session.getAll();
}
"#,
        )]),
        "main.ts",
        Limits::default(),
        player.answering(|_, _| Some(Ok(json!(null)))),
    )
    .finish();
    assert_eq!(finished.outcome, Outcome::Completed);
    let seen = player.seen();
    assert!(
        matches!(
            seen.as_slice(),
            [
                Seen::Call(_, Request::Events(_)),
                Seen::Call(_, Request::Feeds(F::Close { id: FeedId(1) })),
                Seen::Call(_, Request::Packets(PK::Subscribe { .. })),
                Seen::Call(_, Request::Feeds(F::Close { id: FeedId(2) })),
                Seen::Call(_, Request::Session(super::session::Request::All)),
                Seen::Ended,
            ]
        ),
        "{seen:?}"
    );
}

#[test]
fn a_plain_event_handler_fails_the_script_and_runs_cleanup() {
    let finished = start(
        &Folder::new(&[(
            "main.js",
            r#"import { Effect } from "effect";
import { Events } from "mira";

export default function* () {
  try {
    yield* Events.on({ type: "message" }, ({ text }) => console.log(text));
    yield* Effect.never;
  } finally {
    console.log("cleanup");
  }
}
"#,
        )]),
        "main.js",
        Limits::default(),
        FakePlayer::default().answering(|request, _| match request {
            Request::Feeds(F::Next { .. }) => batch(json!([
                { "type": "message", "text": "first", "monMapId": null },
                { "type": "message", "text": "queued", "monMapId": null },
            ])),
            _ => Some(Ok(json!(null))),
        }),
    )
    .finish();
    assert!(
        failure(&finished.outcome)
            .0
            .contains("generator or an Effect")
    );
    assert_eq!(finished.logs, ["first", "cleanup"]);
}

#[test]
fn a_handler_can_stop_its_own_listener_before_the_next_buffered_event() {
    let player = FakePlayer::default();
    let finished = start(
        &Folder::new(&[(
            "main.ts",
            r#"import { Deferred } from "effect";
import { Events } from "mira";

export default function* () {
  const ended = yield* Deferred.make();
  const messages = yield* Events.on({ type: "message" }, function* ({ text }, self) {
    console.log(text);
    try {
      yield* self.stop();
      console.log("still running");
    } finally {
      yield* Deferred.succeed(ended, self);
    }
  });
  console.log(messages === (yield* Deferred.await(ended)));
  yield* messages.stop();
}
"#,
        )]),
        "main.ts",
        Limits::default(),
        player.answering(|request, _| match request {
            Request::Feeds(F::Next { .. }) => batch(json!([
                { "type": "message", "text": "first", "monMapId": null },
                { "type": "message", "text": "queued", "monMapId": null },
            ])),
            _ => Some(Ok(json!(null))),
        }),
    )
    .finish();
    assert_eq!(finished.outcome, Outcome::Completed);
    assert_eq!(finished.logs, ["first", "true"]);
}

#[test]
fn stopping_listeners_releases_their_feeds_and_watch_while_the_script_continues() {
    use super::session::Request as SE;
    let player = FakePlayer::default();
    let finished = start(
        &Folder::new(&[(
            "main.ts",
            r#"import { Deferred, Effect } from "effect";
import { Events, Packets, Session } from "mira";

export default function* () {
  const session = yield* Session.on("Leader", function* () {});
  const packets = yield* Packets.on({}, function* () {});
  const started = yield* Deferred.make();
  const messages = yield* Events.on({ type: "message" }, function* ({ text }, self) {
    console.log(text);
    try {
      yield* Deferred.succeed(started, undefined);
      yield* Effect.never;
    } finally {
      console.log("cleaned up");
      yield* self.stop();
    }
  });
  yield* Deferred.await(started);
  yield* messages.stop();
  yield* messages.stop();
  console.log("messages stopped");
  yield* packets.stop();
  yield* session.stop();
  yield* Session.getAll();
}
"#,
        )]),
        "main.ts",
        Limits::default(),
        player.answering(|request, _| match request {
            Request::Session(SE::Watch { .. }) | Request::Feeds(F::Next { id: FeedId(1) }) => None,
            Request::Feeds(F::Next { id: FeedId(2) }) => batch(json!([
                { "type": "message", "text": "first", "monMapId": null },
                { "type": "message", "text": "queued", "monMapId": null },
            ])),
            _ => Some(Ok(json!(null))),
        }),
    )
    .finish();
    assert_eq!(finished.outcome, Outcome::Completed);
    assert_eq!(finished.logs, ["first", "cleaned up", "messages stopped"]);
    let calls: Vec<_> = player
        .seen()
        .into_iter()
        .filter_map(|message| match message {
            Seen::Call(_, Request::Feeds(F::Close { id: FeedId(2) })) => Some("close messages"),
            Seen::Call(_, Request::Feeds(F::Close { id: FeedId(1) })) => Some("close packets"),
            Seen::Cancel(_) => Some("cancel"),
            Seen::Call(_, Request::Session(SE::All)) => Some("continued"),
            _ => None,
        })
        .collect();
    assert_eq!(
        calls,
        [
            "close messages",
            "cancel",
            "close packets",
            "cancel",
            "continued"
        ]
    );
}

#[test]
fn event_handlers_run_until_the_script_returns() {
    let player = FakePlayer::default();
    let finished = start(
        &Folder::new(&[(
            "main.ts",
            r#"import { Effect } from "effect";
import { Events, Packets } from "mira";

export default function* () {
  yield* Events.on({ type: "afk", self: true, afk: true }, () =>
    Packets.sendToServer("%xt%zm%afk%1%false%"),
  );
  yield* Effect.sleep("50 millis");
}
"#,
        )]),
        "main.ts",
        Limits::default(),
        player.answering({
            let delivered = std::sync::atomic::AtomicBool::new(false);
            move |request, _| match request {
                Request::Feeds(F::Next { .. })
                    if !delivered.swap(true, std::sync::atomic::Ordering::SeqCst) =>
                {
                    batch(json!([
                        { "type": "afk", "username": "player1", "self": true, "afk": true },
                    ]))
                }
                Request::Feeds(F::Next { .. }) => None,
                Request::Packets(PK::SendToServer { .. }) => Some(Ok(json!(true))),
                _ => Some(Ok(json!(null))),
            }
        }),
    )
    .finish();
    assert_eq!(finished.outcome, Outcome::Completed);
    let seen = player.seen();
    let sent: Vec<_> = seen
        .iter()
        .filter(|seen| {
            matches!(
                seen,
                Seen::Call(_, Request::Packets(PK::SendToServer { .. }))
            )
        })
        .collect();
    assert_eq!(
        sent,
        [&Seen::Call(
            3,
            Request::Packets(PK::SendToServer {
                packet: "%xt%zm%afk%1%false%".into()
            })
        )]
    );
    assert!(
        seen.iter()
            .any(|seen| matches!(seen, Seen::Call(_, Request::Feeds(F::Close { .. })))),
        "{seen:?}"
    );
}

#[test]
fn a_script_drives_the_game_through_the_mira_module() {
    let folder = Folder::new(&[(
        "main.ts",
        r#"import { Player } from "mira";

export default function* () {
  yield* Player.joinMap("battleon", { cell: "r2" });
  console.log(`${yield* Player.getMap()} ${yield* Player.getHp()} ${yield* Player.getState()}`);
  console.log(`${yield* Player.getAcs()} ACs`);
}
"#,
    )]);
    let player = FakePlayer::default();
    let finished = start(
        &folder,
        "main.ts",
        Limits::default(),
        player.answering(|request, _| {
            Some(Ok(match request {
                Request::Player(P::JoinMap { .. }) => json!(true),
                Request::Player(P::Map) => json!("battleon"),
                Request::Player(P::Hp) => json!(1200),
                Request::Player(P::State) => json!("idle"),
                Request::Player(P::Acs) => json!(1250),
                other => panic!("unexpected {other:?}"),
            }))
        }),
    )
    .finish();
    assert_eq!(finished.outcome, Outcome::Completed);
    assert_eq!(finished.logs, ["battleon 1200 idle", "1250 ACs"]);
    assert_eq!(
        player.seen(),
        [
            Seen::Call(
                1,
                Request::Player(P::JoinMap {
                    map: "battleon".into(),
                    cell: Some("r2".into()),
                    pad: None,
                    rooms: None
                })
            ),
            Seen::Call(2, Request::Player(P::Map)),
            Seen::Call(3, Request::Player(P::Hp)),
            Seen::Call(4, Request::Player(P::State)),
            Seen::Call(5, Request::Player(P::Acs)),
            Seen::Ended,
        ]
    );
}

fn room_call(map: &str, room: u32, callback: &str, args: &[Value]) -> Value {
    use crate::domain::testing::{readiness, value};

    match callback {
        "player.getReadiness" => readiness(true, true, true),
        "player.getMap" => Value::String(map.into()),
        "flash.getGameObject" if args == ["world.strAreaName".into()] => {
            Value::String(format!(r#""{map}-{room}""#))
        }
        "player.getCell" => Value::String("Enter".into()),
        "world.isCellReady" | "world.isActionAvailable" => Value::Bool(true),
        "player.getHp" | "player.getLevel" => Value::Number(100.0),
        "player.getState" => Value::Number(1.0),
        "inventory.getItem" => value(json!({ "itemId": 5, "slot": "Weapon" })),
        "player.isMember" => Value::Bool(false),
        other => panic!("unexpected call {other} {args:?}"),
    }
}

fn in_private_room(map: &'static str, destination: &'static str) -> FakeLoader {
    FakeLoader::new(move |callback, args| {
        Ok(match callback {
            "player.joinMap" => {
                assert_eq!(args, [destination.into(), "Enter".into(), "Spawn".into()]);
                Value::Undefined
            }
            "shops.isOpen" => Value::Bool(true),
            "shops.getShop" => Value::Null,
            _ => room_call(map, 20000, callback, args),
        })
    })
}

#[tokio::test(start_paused = true)]
async fn joining_a_public_room_leaves_a_private_room_on_the_same_map() {
    let events = Events::default();
    let viewer = crate::roster::Roster::default().seat().viewer();
    for (settings, chosen, map, transfer) in [
        (Rooms::Public, None, "yulgar", true),
        (Rooms::default(), Some(Rooms::Public), "yulgar", true),
        (Rooms::Public, Some(Rooms::default()), "yulgar", false),
        (Rooms::Public, None, "yulgar-20000", false),
    ] {
        let loader = in_private_room("Yulgar", "yulgar");
        let result = super::player::serve(
            &loader,
            |wants| events.subscribe(wants),
            settings,
            &viewer,
            P::JoinMap {
                map: map.into(),
                cell: None,
                pad: None,
                rooms: chosen,
            },
        )
        .await;
        assert_eq!(loader.count("player.joinMap"), usize::from(transfer));
        assert_eq!(
            result,
            Ok(json!(!transfer)),
            "an unanswered transfer must fail"
        );
        assert_eq!(loader.count("player.getMap"), 1);
        assert_eq!(loader.count("flash.getGameObject"), 1);
    }
}

#[tokio::test(start_paused = true)]
async fn enhancements_follow_the_script_room_setting_on_the_same_map() {
    let events = Events::default();
    let pinned = Rooms::Private {
        room: Some(4242.try_into().unwrap()),
    };
    for (map, rooms, destination, enhancement, special) in [
        ("forge", pinned, Some("forge-4242"), "forge", None),
        ("forge", Rooms::default(), None, "forge", None),
        (
            "museum",
            Rooms::Public,
            Some("museum"),
            "lucky",
            Some("spiral carve"),
        ),
    ] {
        let loader = in_private_room(map, destination.unwrap_or_default());
        let result = super::shops::serve(
            &loader,
            |wants| events.subscribe(wants),
            rooms,
            S::EnhanceItem {
                query: crate::domain::inventory::ItemQuery::Name("Sword".into()),
                enhancement: enhancement.into(),
                special: special.map(str::to_owned),
            },
        )
        .await;
        assert_eq!(result, Ok(json!(false)), "{rooms:?}");
        assert_eq!(
            loader.count("player.joinMap"),
            usize::from(destination.is_some())
        );
        assert_eq!(
            loader.count("shops.isOpen"),
            usize::from(destination.is_none())
        );
        assert_eq!(loader.count("player.getMap"), 1);
        assert_eq!(loader.count("flash.getGameObject"), 1);
    }
}

#[tokio::test(start_paused = true)]
async fn a_script_enhances_after_changing_rooms_on_the_same_map() {
    use std::{cell::Cell, rc::Rc};

    use crate::{automation::settings::Automation, domain::testing::value};

    let folder = Folder::new(&[(
        "main.ts",
        r#"import { Script, Shops, World } from "mira";

export default function* () {
  yield* Script.options.update({ rooms: { kind: "private", room: 4242 } });
  const enhanced = yield* Shops.enhanceItem("Sword", { enhancement: "forge" });
  console.log(enhanced, yield* World.getRoomNumber());
}
"#,
    )]);
    let (send, messages) = mpsc::channel();
    let started = start(
        &folder,
        "main.ts",
        Limits::default(),
        Box::new(move |message| send.send(message).unwrap()),
    );
    let room = Rc::new(Cell::new(20000));
    let current = room.clone();
    let mut open = false;
    let loader = FakeLoader::new(move |callback, args| {
        Ok(match callback {
            "player.joinMap" => {
                assert_eq!(args, ["forge-4242".into(), "Enter".into(), "Spawn".into()]);
                Value::Undefined
            }
            "player.hasAvatar" => Value::Bool(true),
            "world.getCells" => value(json!(["Enter"])),
            "shops.isOpen" => Value::Bool(open),
            "shops.close" => Value::Bool(false),
            "shops.load" => {
                assert_eq!(args, [Value::Number(2142.0)]);
                open = true;
                Value::Undefined
            }
            "shops.getShop" if open => value(json!({
                "id": 2142,
                "items": [{
                    "shopItemId": 7, "itemId": 1007, "category": "Enhancement",
                    "slot": "Weapon", "patternId": 10, "level": 100
                }]
            })),
            "shops.canEnhance" => Value::Bool(true),
            "shops.enhance" => {
                assert_eq!(
                    args,
                    [value(json!({ "shopItemId": 7 })), Value::Number(5.0)]
                );
                Value::Bool(true)
            }
            _ => room_call("forge", current.get(), callback, args),
        })
    });
    let automation = Automation::default();
    let events = Events::default();
    let publish = |data: serde_json::Value| {
        events.publish(&Event::ExtensionResponse {
            packet: json!({ "type": "json", "dataObj": data })
                .to_string()
                .into(),
        });
    };
    while let ToPlayer::Call(call) = messages.recv_timeout(Duration::from_secs(5)).unwrap() {
        let subscribe = |wants| events.subscribe(wants);
        let reply = match call.request {
            Request::ScriptOptions(request) => {
                super::automation::serve_script_options(&automation, request)
            }
            Request::Shops(request) => {
                let mut enhance = std::pin::pin!(super::shops::serve(
                    &loader,
                    subscribe,
                    automation.scripts().rooms,
                    request
                ));
                assert!(futures::poll!(&mut enhance).is_pending());
                assert_eq!(loader.count("player.joinMap"), 1);
                assert!(!loader.calls().iter().any(|call| call.starts_with("shops.")));

                room.set(4242);
                publish(json!({
                    "cmd": "moveToArea", "strMapName": "forge", "areaName": "forge-4242"
                }));
                assert!(futures::poll!(&mut enhance).is_pending());
                assert_eq!(loader.count("shops.load"), 1);
                assert_eq!(loader.count("shops.enhance"), 1);

                publish(json!({
                    "cmd": "enhanceItemShop", "ItemIDs": [5], "EnhPID": 10, "ProcID": 0
                }));
                enhance.await
            }
            Request::World(request) => super::world::serve(&loader, subscribe, request).await,
            other => panic!("unexpected {other:?}"),
        };
        call.reply.send(reply);
    }
    let finished = started.finish();
    assert_eq!(finished.outcome, Outcome::Completed);
    assert_eq!(finished.logs, ["true 4242"]);
}

#[tokio::test]
async fn scripts_can_list_factions_read_one_and_check_rank_requirements() {
    use crate::{bridge::Value, domain::testing::value, roster::Roster};

    let folder = Folder::new(&[(
        "main.ts",
        r#"import { Player } from "mira";

export default function* () {
  const all = yield* Player.factions.getAll();
  const legacy = yield* Player.getFactions();
  console.log(all[0].factionId, legacy[0].id, legacy[0].name);
  const faction = yield* Player.factions.get("  ArCanGrove ");
  if (!faction) throw new Error("Expected Arcangrove");
  console.log(faction.factionId, faction.id, faction.name, faction.rank, faction.rep);
  const query = { factionId: faction.factionId };
  console.log(yield* Player.factions.getRank(query), yield* Player.factions.getRep(query));
  for (const rank of [6, 7, 8]) console.log(yield* Player.factions.hasRank(query, rank));
  console.log(yield* Player.factions.get("Missing"), yield* Player.factions.hasRank("Missing"));
}
"#,
    )]);
    let (send, messages) = mpsc::channel();
    let started = start(
        &folder,
        "main.ts",
        Limits::default(),
        Box::new(move |message| {
            let _ = send.send(message);
        }),
    );
    let loader = FakeLoader::new(|callback, args| {
        Ok(match (callback, args) {
            ("player.getFactions", []) => value(json!([{ "FactionID": 8, "sName": "Good" }])),
            ("player.getFaction", [Value::String(name)]) if name == "arcangrove" => value(json!({
                "FactionID": "20", "sName": "Arcangrove", "iRank": 7, "iRep": 80000
            })),
            ("player.getFactionRank", [Value::Number(20.0)]) => Value::Number(7.0),
            ("player.getFactionRep", [Value::Number(20.0)]) => Value::Number(80000.0),
            ("player.getFaction", [Value::String(name)]) if name == "missing" => Value::Null,
            ("player.getFactionRank", [Value::String(name)]) if name == "missing" => {
                Value::Number(0.0)
            }
            _ => panic!("unexpected {callback} {args:?}"),
        })
    });
    let events = Events::default();
    let viewer = Roster::default().seat().viewer();
    while let ToPlayer::Call(call) = messages.recv_timeout(Duration::from_secs(5)).unwrap() {
        let Request::Player(request) = call.request else {
            panic!("unexpected {:?}", call.request);
        };
        call.reply.send(
            super::player::serve(
                &loader,
                |wants| events.subscribe(wants),
                Rooms::Public,
                &viewer,
                request,
            )
            .await,
        );
    }
    let finished = started.finish();
    assert_eq!(finished.outcome, Outcome::Completed);
    assert_eq!(
        finished.logs,
        [
            "8 8 Good",
            "20 20 Arcangrove 7 80000",
            "7 80000",
            "true",
            "true",
            "false",
            "null false"
        ]
    );
    assert_eq!(loader.count("player.getFactions"), 2);
    assert_eq!(loader.total_calls(), 10);
}

#[test]
fn catch_sees_failed_calls_and_callbacks_and_an_uncaught_failure_runs_every_finally() {
    let folder = Folder::new(&[(
        "main.ts",
        r#"import { Player, Wait } from "mira";

export default function* () {
  try {
    yield* Wait.until(function* () {
      throw new Error("the condition threw");
    });
  } catch (error) {
    console.log(`caught ${(error as Error).message}`);
  }
  try {
    try {
      yield* Player.getHp();
    } catch (error) {
      console.log(`caught ${(error as Error).message}`);
    } finally {
      console.log("finally");
      yield* Player.getMp();
      console.log("after the failed cleanup call");
    }
  } finally {
    console.log("outer finally");
  }
}
"#,
    )]);
    let player = FakePlayer::default();
    let finished = start(
        &folder,
        "main.ts",
        Limits::default(),
        player.answering(|request, _| {
            let callback = match request {
                Request::Player(P::Hp) => "player.getHp",
                Request::Player(P::Mp) => "player.getMp",
                _ => return None,
            };
            Some(Err(CallError::Threw {
                callback,
                message: "boom".into(),
            }))
        }),
    )
    .finish();
    assert_eq!(
        finished.logs,
        [
            "caught the condition threw",
            "caught player.getHp threw: boom",
            "finally",
            "outer finally"
        ]
    );
    let (message, stack) = failure(&finished.outcome);
    assert_eq!(message, "player.getMp threw: boom");
    let main = fs::canonicalize(folder.0.join("main.ts")).unwrap();
    assert_eq!(stack, format!("    at default ({}:18:21)", main.display()));
}

#[test]
fn a_failed_call_with_no_script_frame_keeps_the_runtime_stack() {
    let folder = Folder::new(&[(
        "main.ts",
        r#"import { Army } from "mira";

export default function* () {
  yield* Army.joinMap("bossmap");
}
"#,
    )]);
    let player = FakePlayer::default();
    let finished = start(
        &folder,
        "main.ts",
        Limits::default(),
        player.answering(|_, _| {
            Some(Err(CallError::Threw {
                callback: "army.sync",
                message: "boom".into(),
            }))
        }),
    )
    .finish();
    let (message, stack) = failure(&finished.outcome);
    assert_eq!(message, "army.sync threw: boom");
    assert!(stack.contains("internal:/"), "stack was {stack}");
}

#[test]
fn interrupting_a_fiber_cancels_its_pending_call() {
    let folder = Folder::new(&[(
        "main.ts",
        r#"import { Effect } from "effect";
import { Player } from "mira";

export default function* () {
  const result = yield* Player.joinMap("yulgar").pipe(Effect.timeoutOption("50 millis"));
  console.log(result._tag);
}
"#,
    )]);
    let player = FakePlayer::default();
    let finished = start(
        &folder,
        "main.ts",
        Limits::default(),
        player.answering(|_, _| None),
    )
    .finish();
    assert_eq!(finished.outcome, Outcome::Completed);
    assert_eq!(finished.logs, ["None"]);
    assert_eq!(
        player.seen(),
        [
            Seen::Call(
                1,
                Request::Player(P::JoinMap {
                    map: "yulgar".into(),
                    cell: None,
                    pad: None,
                    rooms: None
                })
            ),
            Seen::Cancel(1),
            Seen::Ended,
        ]
    );
}

#[test]
fn a_canceled_read_does_not_spend_the_script_heap_on_its_late_reply() {
    let folder = Folder::new(&[(
        "main.ts",
        r#"import { Effect } from "effect";
import * as Fs from "mira/fs";

export default function* () {
  const kept = new Uint8Array(42 << 20);
  const result = yield* Fs.read("large").pipe(Effect.timeoutOption("50 millis"));
  const next = yield* Fs.read("next");
  console.log(result._tag, next, kept.length);
}
"#,
    )]);
    let finished = start(
        &folder,
        "main.ts",
        Limits::default(),
        FakePlayer::default().answering(|_, held| {
            let late = held.pop()?;
            let text = "日".to_owned() + &"x".repeat((8 << 20) - 3);
            late.reply.send(Ok(json!({ "ok": true, "value": text })));
            Some(Ok(json!({ "ok": true, "value": "done" })))
        }),
    )
    .finish();
    assert_eq!(finished.outcome, Outcome::Completed);
    assert_eq!(finished.logs, ["None done 44040192"]);
}

#[test]
fn a_reply_after_a_run_stops_never_reaches_the_next_run() {
    let folder = Folder::new(&[
        (
            "travel.ts",
            "import { Player } from \"mira\";\nexport default function* () { yield* Player.joinMap(\"yulgar\"); }\n",
        ),
        (
            "read.ts",
            "import { Player } from \"mira\";\nexport default function* () { console.log(yield* Player.getMap()); }\n",
        ),
    ]);
    let player = FakePlayer::default();
    let travelling = start(
        &folder,
        "travel.ts",
        Limits::default(),
        player.answering(|_, _| None),
    );
    let deadline = Instant::now() + Duration::from_secs(5);
    while player.held.lock().unwrap().is_empty() {
        assert!(Instant::now() < deadline, "the join reached the player");
        std::thread::sleep(Duration::from_millis(5));
    }
    travelling.run.stop();
    assert_eq!(travelling.finish().outcome, Outcome::Stopped);
    assert_eq!(player.seen().last(), Some(&Seen::Ended));
    let reading = start(
        &folder,
        "read.ts",
        Limits::default(),
        player.answering(|_, held| {
            for late in held.drain(..) {
                late.reply.send(Ok(json!("late")));
            }
            Some(Ok(json!("battleon")))
        }),
    )
    .finish();
    assert_eq!(reading.outcome, Outcome::Completed);
    assert_eq!(reading.logs, ["battleon"]);
}

#[derive(Debug, PartialEq)]
enum Shown {
    Open(DG),
    Close,
}

fn asking(
    answer: impl Fn(Dialog, &mut Vec<Dialog>) + Send + 'static,
) -> (Dialogs, Arc<Mutex<Vec<Shown>>>) {
    let shown = Arc::new(Mutex::new(Vec::new()));
    let seen = shown.clone();
    let held = Mutex::new(Vec::new());
    let dialogs: Dialogs = Box::new(move |message| match message {
        ToDialogs::Open(dialog) => {
            seen.lock()
                .unwrap()
                .push(Shown::Open(dialog.request.clone()));
            answer(dialog, &mut held.lock().unwrap());
        }
        ToDialogs::Close(id) => {
            held.lock().unwrap().retain(|dialog| dialog.id != id);
            seen.lock().unwrap().push(Shown::Close);
        }
    });
    (dialogs, shown)
}

#[test]
fn dialogs_answer_with_what_the_user_chose() {
    let folder = Folder::new(&[(
        "main.ts",
        r#"import { Script } from "mira";

export default function* () {
  console.log(String(yield* Script.alert("Bank is full")));
  console.log(String(yield* Script.confirm("Deposit?", { title: "Bank", confirm: "Deposit", cancel: "Skip" })));
  console.log(String(yield* Script.confirm("Sell?")));
  console.log(String(yield* Script.prompt("Monster?", { default: "Frogzard", placeholder: "Name" })));
  console.log(String(yield* Script.prompt("Kills?")));
  console.log(JSON.stringify(yield* Script.prompt("Note?")));
}
"#,
    )]);
    let (dialogs, shown) = asking(|dialog, _| match &dialog.request {
        DG::Confirm { message, .. } if message == "Sell?" => dialog.cancel(),
        DG::Prompt { message, .. } if message == "Kills?" => dialog.cancel(),
        DG::Prompt { message, .. } if message == "Note?" => dialog.accept(""),
        _ => dialog.accept("Frogzard"),
    });
    let finished = start_with(
        &folder,
        "main.ts",
        Supplied::Values(Values::new()),
        Limits::default(),
        Box::new(|_| {}),
        dialogs,
    )
    .finish();
    assert_eq!(finished.outcome, Outcome::Completed);
    assert_eq!(
        finished.logs,
        ["undefined", "true", "false", "Frogzard", "null", "\"\""]
    );
    let text = |text: &str| Some(text.to_owned());
    assert_eq!(
        shown.lock().unwrap()[..3],
        [
            Shown::Open(DG::Alert {
                message: "Bank is full".into(),
                title: None
            }),
            Shown::Open(DG::Confirm {
                message: "Deposit?".into(),
                title: text("Bank"),
                confirm: text("Deposit"),
                cancel: text("Skip")
            }),
            Shown::Open(DG::Confirm {
                message: "Sell?".into(),
                title: None,
                confirm: None,
                cancel: None
            }),
        ]
    );
    assert_eq!(
        shown.lock().unwrap()[3],
        Shown::Open(DG::Prompt {
            message: "Monster?".into(),
            title: None,
            default: text("Frogzard"),
            placeholder: text("Name")
        })
    );
}

#[test]
fn a_timeout_or_a_stop_closes_an_open_dialog() {
    let folder = Folder::new(&[
        (
            "timeout.ts",
            r#"import { Effect } from "effect";
import { Script } from "mira";

export default function* () {
  const answer = yield* Script.confirm("Keep going?").pipe(Effect.timeoutOption("50 millis"));
  console.log(answer._tag);
}
"#,
        ),
        (
            "stop.ts",
            "import { Script } from \"mira\";\nexport default function* () { yield* Script.prompt(\"Kills?\"); }\n",
        ),
    ]);
    let (dialogs, shown) = asking(|dialog, held| held.push(dialog));
    let finished = start_with(
        &folder,
        "timeout.ts",
        Supplied::Values(Values::new()),
        Limits::default(),
        Box::new(|_| {}),
        dialogs,
    )
    .finish();
    assert_eq!(finished.outcome, Outcome::Completed);
    assert_eq!(finished.logs, ["None"]);
    assert!(matches!(
        shown.lock().unwrap()[..],
        [Shown::Open(DG::Confirm { .. }), Shown::Close]
    ));

    let (dialogs, shown) = asking(|dialog, held| held.push(dialog));
    let started = start_with(
        &folder,
        "stop.ts",
        Supplied::Values(Values::new()),
        Limits::default(),
        Box::new(|_| {}),
        dialogs,
    );
    let deadline = Instant::now() + Duration::from_secs(5);
    while shown.lock().unwrap().is_empty() {
        assert!(Instant::now() < deadline, "the prompt opened");
        std::thread::sleep(Duration::from_millis(5));
    }
    started.run.stop();
    assert_eq!(started.finish().outcome, Outcome::Stopped);
    assert!(matches!(
        shown.lock().unwrap()[..],
        [Shown::Open(DG::Prompt { .. }), Shown::Close]
    ));
}

#[test]
fn auth_requests_reach_the_player_typed() {
    let folder = Folder::new(&[(
        "main.ts",
        r#"import { Auth } from "mira";

export default function* () {
  yield* Auth.isLoggedIn();
  yield* Auth.getUsername();
  yield* Auth.getServer();
  yield* Auth.getServers();
  yield* Auth.logout();
  yield* Auth.login();
  yield* Auth.connect("Twilly");
}
"#,
    )]);
    let player = FakePlayer::default();
    let finished = start(
        &folder,
        "main.ts",
        Limits::default(),
        player.answering(|_, _| Some(Ok(json!(null)))),
    )
    .finish();
    assert_eq!(finished.outcome, Outcome::Completed);
    let requests: Vec<Request> = player
        .seen()
        .into_iter()
        .filter_map(|seen| match seen {
            Seen::Call(_, request) => Some(request),
            _ => None,
        })
        .collect();
    assert_eq!(
        requests,
        [
            A::LoggedIn,
            A::Username,
            A::Server,
            A::Servers,
            A::Logout,
            A::Login,
            A::Connect {
                server: "Twilly".into()
            },
        ]
        .map(Request::Auth)
    );
}

#[test]
fn automation_requests_reach_the_player_typed() {
    let folder = Folder::new(&[(
        "main.ts",
        r#"import { AutoRelogin, Script, Settings } from "mira";

export default function* () {
  yield* Script.options.get();
  yield* Script.options.update({ safeStartStop: false, rooms: { kind: "private", room: 4242 } });
  yield* Script.options.update({ stalled: { action: "relogin" }, every: { action: null, minutes: 30 } });
  yield* AutoRelogin.get();
  yield* AutoRelogin.update({ enabled: true, server: null, delaySeconds: 10 });
  yield* Settings.get();
  yield* Settings.update({ hidePlayers: true, walkSpeed: 12, customGuild: null, antiCounter: false, antiAfk: true, autoZone: true });
}
"#,
    )]);
    let player = FakePlayer::default();
    let finished = start(
        &folder,
        "main.ts",
        Limits::default(),
        player.answering(|_, _| Some(Ok(json!(null)))),
    )
    .finish();
    assert_eq!(finished.outcome, Outcome::Completed);
    let requests: Vec<Request> = player
        .seen()
        .into_iter()
        .filter_map(|seen| match seen {
            Seen::Call(_, request) => Some(request),
            _ => None,
        })
        .collect();
    assert_eq!(
        requests,
        [
            Request::ScriptOptions(SO::Get),
            Request::ScriptOptions(SO::Update {
                safe_start_stop: Some(false),
                restart_after_reconnect: None,
                rooms: Some(Rooms::Private {
                    room: Some(4242.try_into().unwrap()),
                }),
                stalled: None,
                every: None,
            }),
            Request::ScriptOptions(SO::Update {
                safe_start_stop: None,
                restart_after_reconnect: None,
                rooms: None,
                stalled: Some(RulePatch {
                    action: Some(Some(Action::Relogin)),
                    minutes: None,
                }),
                every: Some(RulePatch {
                    action: Some(None),
                    minutes: Some(30),
                }),
            }),
            Request::AutoRelogin(AR::Get),
            Request::AutoRelogin(AR::Update {
                enabled: Some(true),
                server: Some(None),
                delay_seconds: Some(10),
                retries: None,
                backoff_seconds: None,
                backoff_cap_seconds: None,
            }),
            Request::Settings(GS::Get),
            Request::Settings(GS::Update(Change {
                temporary: false,
                patch: SettingsPatch {
                    hide_players: Some(true),
                    walk_speed: Some(12),
                    custom_guild: Some(None),
                    anti_counter: Some(false),
                    anti_afk: Some(true),
                    auto_zone: Some(true),
                    ..Default::default()
                }
            })),
        ]
    );
}

#[test]
fn http_requests_reach_the_player_typed_and_fail_with_tagged_errors() {
    let folder = Folder::new(&[(
        "main.ts",
        r#"import * as Http from "mira/http";

function* fetchJson(url: string) {
  return yield* Http.json(yield* Http.request(url));
}

export default function* () {
  const response = yield* Http.request("https://example.com/item", { method: "POST", json: { a: 1 }, timeout: "5 seconds" });
  const item = yield* Http.json(response);
  console.log(`${response.ok} ${response.headers["x-a"]} ${JSON.stringify(item)}`);
  for (const path of ["missing", "html"]) {
    try {
      yield* fetchJson(`https://example.com/${path}`);
    } catch (error) {
      if (!(error instanceof Http.ResponseError)) throw error;
      console.log(`${error._tag} ${error.reason} ${error.response.status}`);
    }
  }
  try {
    yield* Http.request("https://example.com/down", { headers: { "Content-Type": "text/plain" }, body: "x" });
  } catch (error) {
    if (!(error instanceof Http.RequestError)) throw error;
    console.log(`${error._tag} ${error.reason} ${error.url} ${error.message}`);
  }
  const cyclic: { self?: unknown } = {};
  cyclic.self = cyclic;
  for (const options of [{ json: 1n }, { json: cyclic }, { timeout: -1 }]) {
    try {
      yield* Http.request("https://example.com/invalid", options);
    } catch (error) {
      if (!(error instanceof Http.RequestError)) throw error;
      console.log(`${error._tag} ${error.reason}`);
    }
  }
}
"#,
    )]);
    let player = FakePlayer::default();
    let finished = start(
        &folder,
        "main.ts",
        Limits::default(),
        player.answering(|request, _| {
            let Request::Http(request) = request else {
                return None;
            };
            let (status, text) = match request.url.rsplit('/').next().unwrap() {
                "item" => (200, r#"{"id":7}"#),
                "missing" => (404, ""),
                "html" => (200, "<html>"),
                _ => {
                    return Some(Ok(
                        json!({ "ok": false, "reason": "network", "message": "connection refused" }),
                    ));
                }
            };
            Some(Ok(json!({
                "ok": true,
                "status": status,
                "url": request.url,
                "headers": { "x-a": "b" },
                "text": text,
            })))
        }),
    )
    .finish();
    assert_eq!(finished.outcome, Outcome::Completed);
    assert_eq!(
        finished.logs,
        [
            r#"true b {"id":7}"#,
            "ResponseError status 404",
            "ResponseError invalidJson 200",
            "RequestError network https://example.com/down connection refused",
            "RequestError invalidRequest",
            "RequestError invalidRequest",
            "RequestError invalidRequest",
        ]
    );
    let requests: Vec<Request> = player
        .seen()
        .into_iter()
        .filter_map(|seen| match seen {
            Seen::Call(_, request) => Some(request),
            _ => None,
        })
        .collect();
    let get = |path: &str| HR {
        url: format!("https://example.com/{path}"),
        method: HM::Get,
        headers: Default::default(),
        body: None,
        timeout_ms: None,
    };
    assert_eq!(
        requests,
        [
            HR {
                method: HM::Post,
                headers: [("content-type".into(), "application/json".into())].into(),
                body: Some(r#"{"a":1}"#.into()),
                timeout_ms: Some(5000),
                ..get("item")
            },
            get("missing"),
            get("html"),
            HR {
                headers: [("Content-Type".into(), "text/plain".into())].into(),
                body: Some("x".into()),
                ..get("down")
            },
        ]
        .map(Request::Http)
    );
}

#[test]
fn concurrent_save_increments_survive_creation_and_replacement() {
    let folder = Folder::new(&[(
        "main.ts",
        r#"import * as Fs from "mira/fs";
import * as S from "mira/schema";

const Save = S.object({ runs: S.number() });
export default function* () {
  const save = yield* Fs.updateJson("save.json", Save, (previous) => ({
    runs: (previous?.runs ?? 0) + 1,
  }));
  console.log(save.runs);
}
"#,
    )]);
    let root = folder.0.join("data");
    let tab = || {
        let root = root.clone();
        let (tx, rx) = mpsc::channel();
        let first = std::cell::Cell::new(true);
        let script = start(
            &folder,
            "main.ts",
            Limits::default(),
            Box::new(move |message| {
                if let ToPlayer::Call(call) = message {
                    let Request::Fs(request) = call.request else {
                        panic!()
                    };
                    let result = super::fs::serve_now(&root, request);
                    if first.replace(false) {
                        tx.send((call.reply, result)).unwrap();
                    } else {
                        call.reply.send(Ok(result));
                    }
                }
            }),
        );
        let (reply, read) = rx.recv_timeout(Duration::from_secs(5)).unwrap();
        move || {
            reply.send(Ok(read));
            let finished = script.finish();
            assert_eq!(finished.outcome, Outcome::Completed);
            finished.logs
        }
    };
    for (first, second) in [("1", "2"), ("3", "4")] {
        let a = tab();
        let b = tab();
        assert_eq!(a(), [first]);
        assert_eq!(b(), [second]);
    }
    assert_eq!(
        fs::read_to_string(root.join("save.json")).unwrap(),
        "{\n  \"runs\": 4\n}\n"
    );
}

#[test]
fn oversized_updates_fail_without_creating_or_overwriting_the_file() {
    let folder = Folder::new(&[(
        "main.ts",
        r#"import * as Fs from "mira/fs";
import * as S from "mira/schema";

export default function* () {
  const limit = 1024 * 1024;
  const save = (path, update) => Fs.updateJson(path, S.string(), update);
  yield* save("exact", () => "🌍" + "a".repeat(limit - 7));
  console.log((yield* save("exact", (s) => s)).length);
  const slashes = "\\".repeat(524285) + "ud8";
  yield* save("escapes", () => slashes);
  console.log((yield* save("escapes", (s) => s)) === slashes);
  for (const [path, update] of [
    ["missing", () => "Ā" + "a".repeat(8 * limit - 5)],
    ["exact", (s) => s + "a"],
    ["large", () => { throw new Error("read an oversized file"); }],
  ]) {
    try {
      yield* save(path, update);
    } catch (error) {
      if (!(error instanceof Fs.FileError)) throw error;
      console.log(error.path, error.reason);
    }
  }
}
"#,
    )]);
    let data = folder.0.join("data");
    fs::create_dir(&data).unwrap();
    let oversized = format!("\"{}\"\n", "b".repeat((1 << 20) - 2));
    fs::write(data.join("large"), &oversized).unwrap();
    let root = data.clone();
    let finished = start(
        &folder,
        "main.ts",
        Limits::default(),
        FakePlayer::default().answering(move |request, _| match request {
            Request::Fs(request) => Some(Ok(super::fs::serve_now(&root, request.clone()))),
            _ => None,
        }),
    )
    .finish();
    assert_eq!(finished.outcome, Outcome::Completed);
    assert_eq!(
        finished.logs,
        [
            "1048571",
            "true",
            "missing tooLarge",
            "exact tooLarge",
            "large tooLarge"
        ]
    );
    assert!(!data.join("missing").exists());
    assert_eq!(fs::metadata(data.join("exact")).unwrap().len(), 1 << 20);
    assert_eq!(fs::read_to_string(data.join("large")).unwrap(), oversized);
}

#[test]
fn a_contended_update_fails_without_overwriting_the_other_writer() {
    let folder = Folder::new(&[
        (
            "main.ts",
            r#"import * as Fs from "mira/fs";
import * as S from "mira/schema";

export default function* () {
  try {
    yield* Fs.updateJson("count.json", S.number(), () => -1);
  } catch (error) {
    if (!(error instanceof Fs.FileError)) throw error;
    console.log(error.reason);
  }
}
"#,
        ),
        ("data/count.json", "0"),
    ]);
    let data = folder.0.join("data");
    let path = data.join("count.json");
    let finished = start(
        &folder,
        "main.ts",
        Limits::default(),
        FakePlayer::default().answering(move |request, _| {
            let Request::Fs(request) = request else {
                panic!()
            };
            let reply = super::fs::serve_now(&data, request.clone());
            if matches!(request, super::fs::Request::ReadVersioned { .. }) {
                crate::data_file::write(&data.join("count.json"), b"1").unwrap();
            }
            Some(Ok(reply))
        }),
    )
    .finish();
    assert_eq!(finished.outcome, Outcome::Completed);
    assert_eq!(finished.logs, ["conflict"]);
    assert_eq!(fs::read_to_string(path).unwrap(), "1");
}

#[test]
fn a_script_reads_back_the_files_it_writes_and_fails_with_tagged_errors() {
    let folder = Folder::new(&[
        (
            "main.ts",
            r#"import * as Fs from "mira/fs";
import * as S from "mira/schema";

const Save = S.object({ runs: S.number() });

export default function* () {
  const fresh = yield* Fs.readJson("farm/save.json", Save);
  yield* Fs.writeJson("farm/save.json", { runs: (fresh?.runs ?? 2) + 1 });
  const save = yield* Fs.readJson("farm/save.json", Save);
  console.log(`${fresh} ${save?.runs} ${JSON.stringify(yield* Fs.readJson("farm/save.json"))}`);
  yield* Fs.write("farm/note.txt", "hi");
  console.log(yield* Fs.create("farm/log.txt", "one\n"), yield* Fs.create("farm/log.txt", "lost"));
  yield* Fs.append("farm/log.txt", "two\n");
  console.log(JSON.stringify(yield* Fs.read("farm/log.txt")));
  const entries = yield* Fs.list("farm");
  console.log(entries.map((entry) => `${entry.name} ${entry.kind} ${entry.size}`).join(", "));
  const top = (yield* Fs.list()).map((entry) => `${entry.name} ${entry.kind}`).join(", ");
  const note = yield* Fs.stat("farm/note.txt");
  console.log(`${top}; ${note?.name} ${note?.size} ${Math.abs(Date.now() - (note?.modified ?? 0)) < 60_000}`);
  yield* Fs.remove("farm/log.txt");
  console.log(`${yield* Fs.exists("farm/note.txt")} ${yield* Fs.exists("farm/log.txt")} ${yield* Fs.read("farm/log.txt")}`);
  for (const attempt of [
    () => Fs.readJson("farm/broken.json"),
    () => Fs.readJson("farm/old.json", Save),
    () => Fs.read("../main.ts"),
    () => Fs.read("farm"),
    () => Fs.writeJson("farm/save.json", 1n),
    () => Fs.writeJson("farm/save.json", undefined),
    () => Fs.updateJson("farm/broken.json", Save, () => ({ runs: 1 })),
    () => Fs.updateJson("farm/old.json", Save, () => ({ runs: 1 })),
    () => Fs.updateJson("farm/save.json", Save, () => ({ runs: 4, toJSON: () => ({}) })),
    () => Fs.updateJson("farm/save.json", Save, () => ({ runs: 1n })),
  ]) {
    try {
      yield* attempt();
    } catch (error) {
      if (!(error instanceof Fs.FileError)) throw error;
      console.log(`${error._tag} ${error.reason} ${error.path}`);
    }
  }
}
"#,
        ),
        ("data/farm/broken.json", "{"),
        ("data/farm/old.json", r#"{"count":2}"#),
    ]);
    let data = folder.0.join("data");
    let root = data.clone();
    let finished = start(
        &folder,
        "main.ts",
        Limits::default(),
        FakePlayer::default().answering(move |request, _| match request {
            Request::Fs(request) => Some(Ok(super::fs::serve_now(&root, request.clone()))),
            _ => None,
        }),
    )
    .finish();
    assert_eq!(finished.outcome, Outcome::Completed);
    assert_eq!(
        finished.logs,
        [
            r#"undefined 3 {"runs":3}"#,
            "true false",
            r#""one\ntwo\n""#,
            "broken.json file 1, log.txt file 8, note.txt file 2, old.json file 11, save.json file 16",
            "farm folder; note.txt 2 true",
            "true false undefined",
            "FileError invalidJson farm/broken.json",
            "FileError invalidShape farm/old.json",
            "FileError invalidPath ../main.ts",
            "FileError notFile farm",
            "FileError invalidJson farm/save.json",
            "FileError invalidJson farm/save.json",
            "FileError invalidJson farm/broken.json",
            "FileError invalidShape farm/old.json",
            "FileError invalidShape farm/save.json",
            "FileError invalidJson farm/save.json",
        ]
    );
    assert_eq!(
        fs::read_to_string(data.join("farm/save.json")).unwrap(),
        "{\n  \"runs\": 3\n}\n"
    );
}

#[test]
fn a_script_can_read_a_whole_file_that_expands_when_escaped() {
    let folder = Folder::new(&[(
        "main.ts",
        r#"import * as Fs from "mira/fs";

export default function* () {
  const text = yield* Fs.read("log");
  console.log(text.length, text.startsWith("日"), text.endsWith("\n"));
}
"#,
    )]);
    let root = folder.0.join("data");
    fs::create_dir(&root).unwrap();
    fs::write(
        root.join("log"),
        "日".to_owned() + &"\n".repeat((8 << 20) - 3),
    )
    .unwrap();
    let finished = start(
        &folder,
        "main.ts",
        Limits::default(),
        FakePlayer::default().answering(move |request, _| match request {
            Request::Fs(request) => Some(Ok(super::fs::serve_now(&root, request.clone()))),
            _ => None,
        }),
    )
    .finish();
    assert_eq!(finished.outcome, Outcome::Completed);
    assert_eq!(finished.logs, ["8388606 true true"]);
}

#[test]
fn a_script_reads_escape_heavy_text_within_its_memory_limit() {
    let folder = Folder::new(&[(
        "main.ts",
        r#"import * as Fs from "mira/fs";

export default function* () {
  let offset = 0;
  let count = 0;
  for (;;) {
    const chunk = yield* Fs.read("log", { offset, maxBytes: 8 * 1024 * 1024 });
    if (offset === 0 && !chunk.text.startsWith("日")) throw new Error("missing prefix");
    count += chunk.text.length;
    offset = chunk.nextOffset;
    if (chunk.eof) break;
  }
  console.log(count, offset);
}
"#,
    )]);
    let root = folder.0.join("data");
    fs::create_dir(&root).unwrap();
    fs::write(root.join("log"), "日".to_owned() + &"\0".repeat(8 << 20)).unwrap();
    let finished = start(
        &folder,
        "main.ts",
        Limits::default(),
        FakePlayer::default().answering(move |request, _| match request {
            Request::Fs(request) => Some(Ok(super::fs::serve_now(&root, request.clone()))),
            _ => None,
        }),
    )
    .finish();
    assert_eq!(finished.outcome, Outcome::Completed);
    assert_eq!(finished.logs, ["8388609 8388611"]);
}

#[test]
fn a_script_resumes_text_reads_at_byte_offsets_even_after_eof() {
    let folder = Folder::new(&[(
        "main.ts",
        r#"import * as Fs from "mira/fs";

export default function* () {
  const path = "log.txt";
  console.log(String(yield* Fs.read(path, {})));
  yield* Fs.write(path, "");
  const show = (chunk) => console.log(`${JSON.stringify(chunk.text)} ${chunk.nextOffset} ${chunk.eof}`);
  show(yield* Fs.read(path, {}));
  yield* Fs.append(path, "aå🌍日!");
  for (const read of [path].map(Fs.read)) console.log(yield* read);
  let offset = 0;
  for (;;) {
    const chunk = yield* Fs.read(path, { offset, maxBytes: 4 });
    show(chunk);
    offset = chunk.nextOffset;
    if (chunk.eof) break;
  }
  show(yield* Fs.read(path, { offset }));
  show(yield* Fs.read(path, { offset: 2 ** 32 }));
  yield* Fs.append(path, "more");
  show(yield* Fs.read(path, { offset }));

  for (const options of [
    { offset: -1 }, { offset: 0.5 }, { offset: 2 ** 53 }, { offset: NaN },
    { maxBytes: 0 }, { maxBytes: 3 }, { maxBytes: 4.5 }, { maxBytes: 8 * 1024 * 1024 + 1 },
  ]) {
    try {
      yield* Fs.read(path, options);
      throw new Error("accepted an invalid range");
    } catch (error) {
      if (!(error instanceof Fs.FileError) || error.reason !== "invalidRange" || error.path !== path)
        throw error;
    }
  }
}
"#,
    )]);
    let root = folder.0.join("data");
    let finished = start(
        &folder,
        "main.ts",
        Limits::default(),
        FakePlayer::default().answering(move |request, _| match request {
            Request::Fs(request) => Some(Ok(super::fs::serve_now(&root, request.clone()))),
            _ => None,
        }),
    )
    .finish();
    assert_eq!(finished.outcome, Outcome::Completed);
    assert_eq!(
        finished.logs,
        [
            "undefined",
            r#""" 0 true"#,
            "aå🌍日!",
            r#""aå" 3 false"#,
            r#""🌍" 7 false"#,
            r#""日!" 11 true"#,
            r#""" 11 true"#,
            r#""" 4294967296 true"#,
            r#""more" 15 true"#,
        ]
    );
}

#[test]
fn script_edits_take_one_call_each_and_only_temporary_changes_end_with_the_run() {
    use crate::automation::settings::Automation;

    let temporary = "{ temporary: true }";
    for (options, end) in [
        ("undefined", "return"),
        ("{}", "return"),
        ("{ temporary: false }", "return"),
        (temporary, "return"),
        (temporary, "yield* Script.exit()"),
        (temporary, "throw new Error('failed')"),
        (temporary, "yield* Script.sleep('1 minute')"),
        (temporary, "while (true) {}"),
    ] {
        let automation = Automation::default();
        let mut calls = super::Calls::new(
            Arc::new(|task| {
                task.run();
            }),
            automation.clone(),
        );
        let source = r#"import { Settings, Drops, Quests, Player, Script } from "mira";

export default function* () {
  const options = OPTIONS;
  const settings = yield* Settings.update({ hidePlayers: true, frameRate: 75 }, options);
  const dropResult = yield* Drops.register(["Gem"], options);
  const drops = yield* Drops.configure({ rejectOthers: true }, options);
  const questResult = yield* Quests.register([7, { questId: 8, rewardItemId: 50 }], options);
  const quests = yield* Quests.configure({ acceptRewards: true }, options);
  const boostResult = yield* Player.boosts.register(["XP Boost"], options);
  const boosts = yield* Player.boosts.configure({ enabled: false }, options);
  if (dropResult !== undefined || questResult !== undefined || boostResult !== undefined) {
    throw new Error(`register returned drops=${dropResult} quests=${questResult} boosts=${boostResult}`);
  }
  if (settings.frameRate !== 60 || settings.walkSpeed !== 8 || !settings.hidePlayers ||
      !drops.enabled || !drops.rejectOthers || !quests.enabled || !quests.acceptRewards ||
      boosts.enabled !== false) throw new Error("unexpected config");
  END
}
"#
        .replace("OPTIONS", options)
        .replace("END", end);
        let folder = Folder::new(&[("main.ts", &source)]);
        let (player, messages) = mpsc::channel();
        let started = start(
            &folder,
            "main.ts",
            Limits::default(),
            Box::new(move |msg| player.send(msg).unwrap()),
        );
        let next = || messages.recv_timeout(Duration::from_secs(10)).unwrap();
        for _ in 0..7 {
            let tab = automation.clone();
            calls.handle(next(), |call, _| async move {
                let reply = match call.request {
                    Request::Settings(r) => super::automation::serve_settings(&tab, call.run, r),
                    Request::QuestRegistry(r) => {
                        super::environment::serve_quests(&tab, call.run, r)
                    }
                    Request::DropRegistry(r) => super::environment::serve_drops(&tab, call.run, r),
                    Request::BoostRegistry(r) => {
                        super::environment::serve_boosts(&tab, call.run, r)
                    }
                    request => panic!("unexpected request {request:?}"),
                };
                call.reply.send(reply);
            });
        }
        let check_edits = || {
            let game = automation.game_settings();
            assert!(game.hide_players);
            assert_eq!(automation.effective_frame_rate(&game), Some(60));
            assert!(automation.drops().config.reject_others);
            assert_eq!(json!(automation.drops().items), json!(["Gem"]));
            assert_eq!(
                json!(automation.quests().quests),
                json!([
                    { "questId": 7, "rewardItemId": null },
                    { "questId": 8, "rewardItemId": 50 }
                ])
            );
            assert!(automation.quests().config.accept_rewards);
            assert!(!automation.boosts().config.enabled);
            assert_eq!(json!(automation.boosts().items), json!(["XP Boost"]));
        };
        check_edits();
        match end {
            "return" => assert_eq!(started.finish().outcome, Outcome::Completed),
            "yield* Script.exit()" => {
                assert!(matches!(started.finish().outcome, Outcome::Exited { .. }))
            }
            "throw new Error('failed')" => {
                assert_eq!(failure(&started.finish().outcome).0, "failed")
            }
            "yield* Script.sleep('1 minute')" => {
                started.run.stop();
                assert_eq!(started.finish().outcome, Outcome::Stopped);
            }
            _ => drop(started.run),
        }
        let ended = next();
        assert!(matches!(ended, ToPlayer::Ended(_)));
        calls.handle(ended, |_, _| async { unreachable!() });
        if options == temporary {
            assert_eq!(automation.game_settings(), Default::default());
            assert_eq!(automation.frame_rate(), None);
            assert_eq!(automation.drops(), Default::default());
            assert_eq!(automation.quests(), Default::default());
            assert_eq!(automation.boosts(), Default::default());
        } else {
            check_edits();
        }
    }
}

#[test]
fn script_status_replaces_one_line_without_game_calls_or_log_entries() {
    for (last, expected) in [
        (
            r#""  18/50\n Bone\tDust  ""#,
            Some("18/50 Bone Dust".to_owned()),
        ),
        (r#""🌙".repeat(100)"#, Some("🌙".repeat(96))),
        (r#""🌙".slice(1)"#, Some("�".to_owned())),
        ("18", Some("18".to_owned())),
        (r#"" \t ""#, None),
        ("null", None),
    ] {
        let script = format!(
            r#"import {{ Script }} from "mira";
export default function* () {{
  yield* Script.status("Starting");
  yield* Script.status({last});
  Script.status("Not yielded");
}}"#
        );
        let folder = Folder::new(&[("main.ts", &script)]);
        let player = FakePlayer::default();
        let started = start(
            &folder,
            "main.ts",
            Limits::default(),
            player.answering(|_, _| Some(Ok(json!(null)))),
        );
        let activity = started.run.activity.clone();
        let finished = started.finish();
        assert_eq!(finished.outcome, Outcome::Completed);
        assert_eq!(*activity.borrow(), expected);
        assert!(finished.logs.is_empty());
        assert_eq!(player.seen(), [Seen::Ended]);
    }
}

#[test]
fn a_beep_reaches_the_player_with_how_many_times_to_chime() {
    let folder = Folder::new(&[(
        "main.ts",
        r#"import { Script } from "mira";

export default function* () {
  yield* Script.beep();
  yield* Script.beep(3);
}
"#,
    )]);
    let player = FakePlayer::default();
    let finished = start(
        &folder,
        "main.ts",
        Limits::default(),
        player.answering(|_, _| Some(Ok(json!(null)))),
    )
    .finish();
    assert_eq!(finished.outcome, Outcome::Completed);
    let requests: Vec<Request> = player
        .seen()
        .into_iter()
        .filter_map(|seen| match seen {
            Seen::Call(_, request) => Some(request),
            _ => None,
        })
        .collect();
    assert_eq!(
        requests,
        [1, 3].map(|times| Request::Script(SC::Beep {
            times: times.try_into().unwrap()
        }))
    );
}

#[test]
fn schemas_parse_values_and_fail_with_every_problem() {
    let finished = run(&[(
        "main.ts",
        r#"import * as S from "mira/schema";

const Farm = S.object({
  map: S.string().min(1),
  kills: S.number().int().min(1).default(10),
  mode: S.literal("solo", "party"),
  drops: S.array(S.string()).optional(),
});

export default function* () {
  const farm = yield* Farm.parse({ map: "battleunderb", mode: "solo", extra: true });
  console.log(JSON.stringify(farm));
  console.log(`${Farm.is(farm)} ${Farm.is({ map: "" })}`);
  try {
    yield* Farm.parse({ map: "", kills: 2.5, mode: "raid", drops: ["Bone", 3] });
  } catch (error) {
    if (!(error instanceof S.ParseError)) throw error;
    console.log(`${error._tag} ${JSON.stringify(error.issues.map((issue) => issue.path))}`);
  }
  yield* S.object({ quests: S.array(S.object({ id: S.number() })) }).parse({ quests: [{ id: "7" }] });
}
"#,
    )]);
    assert_eq!(
        finished.logs,
        [
            r#"{"map":"battleunderb","kills":10,"mode":"solo"}"#,
            "true false",
            r#"ParseError [["map"],["kills"],["mode"],["drops",1]]"#,
        ]
    );
    assert_eq!(
        failure(&finished.outcome).0,
        r#"quests[0].id: Expected number, got "7""#
    );
}

#[test]
fn environment_requests_reach_the_player_typed() {
    use crate::{automation::quests::Registered, domain::inventory::ItemQuery};

    let folder = Folder::new(&[(
        "main.ts",
        r#"import { Drops, Player, Quests } from "mira";

export default function* () {
  yield* Quests.register([4432, { questId: 4433, rewardItemId: 50 }]);
  yield* Quests.unregister([4432]);
  yield* Quests.unregisterAll();
  yield* Quests.getRegistered();
  yield* Quests.getConfig();
  yield* Quests.configure({ acceptRewards: true }, {});
  yield* Drops.register(["Gem", { itemId: 5 }], { temporary: false });
  yield* Drops.unregister(["Gem"]);
  yield* Drops.unregisterAll();
  yield* Drops.getRegistered();
  yield* Drops.getConfig();
  yield* Drops.configure({ acceptAc: true, rejectOthers: true });
  yield* Player.boosts.isActive("xp");
  yield* Player.boosts.register(["XP Boost"]);
  yield* Player.boosts.unregister(["XP Boost"]);
  yield* Player.boosts.unregisterAll();
  yield* Player.boosts.getRegistered();
  yield* Player.boosts.getConfig();
  yield* Player.boosts.configure({ enabled: false }, { temporary: false });
}
"#,
    )]);
    let player = FakePlayer::default();
    let finished = start(
        &folder,
        "main.ts",
        Limits::default(),
        player.answering(|_, _| Some(Ok(json!(null)))),
    )
    .finish();
    assert_eq!(finished.outcome, Outcome::Completed);
    let requests: Vec<Request> = player
        .seen()
        .into_iter()
        .filter_map(|seen| match seen {
            Seen::Call(_, request) => Some(request),
            _ => None,
        })
        .collect();
    let gem = || ItemQuery::Name("Gem".into());
    let boost = || vec![ItemQuery::Name("XP Boost".into())];
    assert_eq!(
        requests,
        [
            Request::QuestRegistry(QR::Register {
                temporary: false,
                quests: vec![
                    Registered {
                        quest_id: 4432,
                        reward_item_id: None,
                    },
                    Registered {
                        quest_id: 4433,
                        reward_item_id: Some(50),
                    },
                ],
            }),
            Request::QuestRegistry(QR::Unregister {
                quest_ids: vec![4432],
            }),
            Request::QuestRegistry(QR::UnregisterAll),
            Request::QuestRegistry(QR::Registered),
            Request::QuestRegistry(QR::Config),
            Request::QuestRegistry(QR::Configure(Change {
                temporary: false,
                patch: QuestPatch {
                    accept_rewards: Some(true),
                    ..Default::default()
                }
            })),
            Request::DropRegistry(DR::Register {
                temporary: false,
                items: vec![gem(), ItemQuery::ItemId { item_id: 5 }],
            }),
            Request::DropRegistry(DR::Unregister { items: vec![gem()] }),
            Request::DropRegistry(DR::UnregisterAll),
            Request::DropRegistry(DR::Registered),
            Request::DropRegistry(DR::Config),
            Request::DropRegistry(DR::Configure(Change {
                temporary: false,
                patch: DropPatch {
                    accept_ac: Some(true),
                    reject_others: Some(true),
                    ..Default::default()
                }
            })),
            Request::Player(P::HasBoost {
                kind: crate::domain::player::Boost::Xp,
            }),
            Request::BoostRegistry(BR::Register {
                items: boost(),
                temporary: false
            }),
            Request::BoostRegistry(BR::Unregister { items: boost() }),
            Request::BoostRegistry(BR::UnregisterAll),
            Request::BoostRegistry(BR::Registered),
            Request::BoostRegistry(BR::Config),
            Request::BoostRegistry(BR::Configure(Change {
                temporary: false,
                patch: BoostPatch {
                    enabled: Some(false),
                }
            })),
        ]
    );
}

#[test]
fn world_requests_reach_the_player_typed() {
    use crate::domain::world::MonsterQuery;

    let folder = Folder::new(&[(
        "main.ts",
        r#"import { World } from "mira";

export default function* () {
  yield* World.getAreaId();
  yield* World.getRoomNumber();
  yield* World.getCells();
  yield* World.getCellPads();
  yield* World.getMonsters({ cell: "r2" });
  yield* World.getMonster("Frogzard");
  yield* World.isMonsterAvailable({ monMapId: 5 });
  yield* World.getMonsterDrops({ monMapId: 5 });
  yield* World.setSpawnPoint({ pad: "Left" });
  yield* World.getMapItem(3);
  yield* World.loadSwf("town.swf");
  yield* World.reload();
}
"#,
    )]);
    let player = FakePlayer::default();
    let finished = start(
        &folder,
        "main.ts",
        Limits::default(),
        player.answering(|_, _| Some(Ok(json!(null)))),
    )
    .finish();
    assert_eq!(finished.outcome, Outcome::Completed);
    let requests: Vec<Request> = player
        .seen()
        .into_iter()
        .filter_map(|seen| match seen {
            Seen::Call(_, request) => Some(request),
            _ => None,
        })
        .collect();
    let five = || MonsterQuery::MonMapId { mon_map_id: 5.0 };
    assert_eq!(
        requests,
        [
            W::AreaId,
            W::RoomNumber,
            W::Cells,
            W::CellPads,
            W::Monsters {
                cell: Some("r2".into())
            },
            W::Monster {
                query: MonsterQuery::Name("Frogzard".into())
            },
            W::MonsterAvailable { query: five() },
            W::MonsterDrops { query: five() },
            W::SetSpawnPoint {
                cell: None,
                pad: Some("Left".into())
            },
            W::MapItem { item_id: 3 },
            W::LoadSwf {
                swf: "town.swf".into()
            },
            W::Reload,
        ]
        .map(Request::World)
    );
}

#[test]
fn flash_requests_reach_the_player_typed() {
    let folder = Folder::new(&[(
        "main.ts",
        r#"import { Flash } from "mira";

export default function* () {
  const hp = yield* Flash.get<number>("world.myAvatar.dataLeaf.intHP");
  console.log(`hp ${hp}`);
  yield* Flash.getStatic("loginInfo.strUsername");
  yield* Flash.isNull("world.myAvatar.pMC");
  yield* Flash.set("world.questTree", {});
  yield* Flash.call("world.moveToCell", "Enter", "Spawn");
  yield* Flash.call("world.rest");
}
"#,
    )]);
    let player = FakePlayer::default();
    let finished = start(
        &folder,
        "main.ts",
        Limits::default(),
        player.answering(|request, _| {
            Some(Ok(match request {
                Request::Flash(FL::Get { .. }) => json!(2500),
                _ => json!(null),
            }))
        }),
    )
    .finish();
    assert_eq!(finished.outcome, Outcome::Completed);
    assert_eq!(finished.logs, ["hp 2500"]);
    let requests: Vec<Request> = player
        .seen()
        .into_iter()
        .filter_map(|seen| match seen {
            Seen::Call(_, request) => Some(request),
            _ => None,
        })
        .collect();
    assert_eq!(
        requests,
        [
            FL::Get {
                path: "world.myAvatar.dataLeaf.intHP".into()
            },
            FL::GetStatic {
                path: "loginInfo.strUsername".into()
            },
            FL::IsNull {
                path: "world.myAvatar.pMC".into()
            },
            FL::Set {
                path: "world.questTree".into(),
                value: json!({})
            },
            FL::Call {
                path: "world.moveToCell".into(),
                args: vec![json!("Enter"), json!("Spawn")]
            },
            FL::Call {
                path: "world.rest".into(),
                args: vec![]
            },
        ]
        .map(Request::Flash)
    );
}

#[test]
fn combat_player_and_aura_requests_reach_the_player_typed() {
    use super::combat::Farm;
    use crate::domain::{inventory::ItemQuery, profiles::ProfileChoice, world::MonsterQuery};

    let folder = Folder::new(&[(
        "main.ts",
        r#"import { Combat, Player, Players } from "mira";

export default function* () {
  yield* Combat.getTarget();
  yield* Combat.hasTarget();
  yield* Combat.attack("Frogzard");
  yield* Combat.useSkill(2, { target: { monMapId: 5 }, waitUntilReady: true });
  yield* Combat.canUseSkill(0);
  yield* Combat.getSkillCooldown(5);
  yield* Combat.cancelTarget();
  yield* Combat.cancelAutoAttack();
  yield* Combat.exit();
  yield* Combat.kill("*");
  yield* Combat.kill("Boss", { skills: [3, 1, 5], targetPriority: [{ monMapId: 1 }, "Orb"] });
  yield* Combat.kill("Boss", { skillInterval: "1.5 seconds" });
  yield* Combat.kill("Boss", { profile: "Boss healer" });
  yield* Combat.kill("Boss", {
    profile: {
      onCooldown: "wait",
      triggers: [{ includes: "prepares", skill: 3 }],
      priority: [{ skill: 2, pauseAfter: "0.5 seconds" }],
      steps: [{ skill: 1, when: [{ type: "hp", of: "anyAlly", atMost: "60%" }] }, { skill: 4 }],
    },
  });
  yield* Combat.hunt("Frogzard");
  yield* Combat.hunt({ monMapId: 4 }, { preferMostMatches: true });
  yield* Combat.farm("Frogzard", "Frogzard Tooth");
  yield* Combat.farm("Frogzard", { name: "Frogzard Tooth", quantity: 5 }, { preferMostMatches: true });
  yield* Combat.farm({ monMapId: 3 }, { itemId: 12, name: "Gem", quantity: 2 }, {
    stayInCell: true,
    profile: "Boss healer",
  });
  yield* Player.getAuras();
  yield* Player.getAura("Spirit Power");
  yield* Player.hasAura("Spirit Power");
  yield* Player.goToPlayer("player2");
  yield* Players.getAll();
  yield* Players.get("player1");
}
"#,
    )]);
    let player = FakePlayer::default();
    let finished = start(
        &folder,
        "main.ts",
        Limits::default(),
        player.answering(|_, _| Some(Ok(json!(null)))),
    )
    .finish();
    assert_eq!(finished.outcome, Outcome::Completed);
    let requests: Vec<Request> = player
        .seen()
        .into_iter()
        .filter_map(|seen| match seen {
            Seen::Call(_, request) => Some(request),
            _ => None,
        })
        .collect();
    let skill = |slot: u8| serde_json::from_value(json!(slot)).unwrap();
    let mut expected: Vec<Request> = [
        C::Target,
        C::HasTarget,
        C::Attack {
            query: MonsterQuery::Name("Frogzard".into()),
        },
        C::UseSkill {
            skill: skill(2),
            target: Some(MonsterQuery::MonMapId { mon_map_id: 5.0 }),
            force: None,
            wait_until_ready: Some(true),
        },
        C::CanUseSkill { skill: skill(0) },
        C::SkillCooldown { skill: skill(5) },
        C::CancelTarget,
        C::CancelAutoAttack,
        C::Exit,
        C::Kill {
            query: MonsterQuery::Name("*".into()),
            skills: None,
            skill_interval_ms: None,
            target_priority: None,
            profile: None,
        },
        C::Kill {
            query: MonsterQuery::Name("Boss".into()),
            skills: Some(vec![skill(3), skill(1), skill(5)]),
            skill_interval_ms: None,
            target_priority: Some(vec![
                MonsterQuery::MonMapId { mon_map_id: 1.0 },
                MonsterQuery::Name("Orb".into()),
            ]),
            profile: None,
        },
        C::Kill {
            query: MonsterQuery::Name("Boss".into()),
            skills: None,
            skill_interval_ms: Some(1500),
            target_priority: None,
            profile: None,
        },
        C::Kill {
            query: MonsterQuery::Name("Boss".into()),
            skills: None,
            skill_interval_ms: None,
            target_priority: None,
            profile: Some(ProfileChoice::Named("Boss healer".into())),
        },
        C::Kill {
            query: MonsterQuery::Name("Boss".into()),
            skills: None,
            skill_interval_ms: None,
            target_priority: None,
            profile: Some(ProfileChoice::Inline(
                serde_json::from_value(serde_json::json!({
                    "onCooldown": "wait",
                    "triggers": [{ "includes": "prepares", "skill": 3 }],
                    "priority": [{ "skill": 2, "pauseAfter": 500 }],
                    "steps": [
                        { "skill": 1, "when": [{ "type": "hp", "of": "anyAlly", "atMost": "60%" }] },
                        { "skill": 4 }
                    ]
                }))
                .unwrap(),
            )),
        },
        C::Hunt {
            query: MonsterQuery::Name("Frogzard".into()),
            prefer_most_matches: None,
        },
        C::Hunt {
            query: MonsterQuery::MonMapId { mon_map_id: 4.0 },
            prefer_most_matches: Some(true),
        },
        C::Farm(Box::new(Farm {
            monster: MonsterQuery::Name("Frogzard".into()),
            item: ItemQuery::Name("Frogzard Tooth".into()),
            quantity: Some(1),
            stay_in_cell: None,
            prefer_most_matches: None,
            skills: None,
            skill_interval_ms: None,
            target_priority: None,
            profile: None,
        })),
        C::Farm(Box::new(Farm {
            monster: MonsterQuery::Name("Frogzard".into()),
            item: ItemQuery::Name("Frogzard Tooth".into()),
            quantity: Some(5),
            stay_in_cell: None,
            prefer_most_matches: Some(true),
            skills: None,
            skill_interval_ms: None,
            target_priority: None,
            profile: None,
        })),
        C::Farm(Box::new(Farm {
            monster: MonsterQuery::MonMapId { mon_map_id: 3.0 },
            item: ItemQuery::ItemId { item_id: 12 },
            quantity: Some(2),
            stay_in_cell: Some(true),
            prefer_most_matches: None,
            skills: None,
            skill_interval_ms: None,
            target_priority: None,
            profile: Some(ProfileChoice::Named("Boss healer".into())),
        })),
    ]
    .map(Request::Combat)
    .into();
    expected.extend(
        [
            P::Auras,
            P::Aura {
                name: "Spirit Power".into(),
            },
            P::HasAura {
                name: "Spirit Power".into(),
            },
            P::GoToPlayer {
                username: "player2".into(),
            },
        ]
        .map(Request::Player),
    );
    expected.extend([
        Request::Players(PL::All),
        Request::Players(PL::Get {
            username: "player1".into(),
        }),
    ]);
    assert_eq!(requests, expected);
}

#[test]
fn invalid_ids_and_counts_never_reach_the_player() {
    let folder = Folder::new(&[
        (
            "count.ts",
            "import { Bank } from \"mira\";\nexport default function* () { yield* Bank.contains(\"Gem\", 2.5); }\n",
        ),
        (
            "id.ts",
            "import { House } from \"mira\";\nexport default function* () { yield* House.getItem({ itemId: 3.5 }); }\n",
        ),
        (
            "faction.ts",
            "import { Player } from \"mira\";\nexport default function* () { yield* Player.factions.get(20); }\n",
        ),
        (
            "faction-id.ts",
            "import { Player } from \"mira\";\nexport default function* () { yield* Player.factions.get({ factionId: 3.5 }); }\n",
        ),
        (
            "beep.ts",
            "import { Script } from \"mira\";\nexport default function* () { yield* Script.beep(1.5); }\n",
        ),
        (
            "silent.ts",
            "import { Script } from \"mira\";\nexport default function* () { yield* Script.beep(0); }\n",
        ),
    ]);
    for entry in [
        "count.ts",
        "id.ts",
        "faction.ts",
        "faction-id.ts",
        "beep.ts",
        "silent.ts",
    ] {
        let player = FakePlayer::default();
        let finished = start(
            &folder,
            entry,
            Limits::default(),
            player.answering(|_, _| Some(Ok(json!(null)))),
        )
        .finish();
        assert!(
            matches!(finished.outcome, Outcome::Failed { .. }),
            "{entry}: {:?}",
            finished.outcome
        );
        assert!(
            !player
                .seen()
                .iter()
                .any(|seen| matches!(seen, Seen::Call(..))),
            "{entry}"
        );
    }
}

#[test]
fn item_requests_reach_the_player_typed() {
    use crate::domain::{
        enhancements::Slot,
        inventory::{ItemQuery, Pool},
        shops::ShopItemQuery,
    };

    let folder = Folder::new(&[(
        "main.ts",
        r#"import { Bank, Drops, House, Inventory, Items, Shops, TempInventory } from "mira";

export default function* () {
  const requirement = { itemId: 3, name: "Gem", quantity: 50 };
  yield* Inventory.getItems();
  yield* Inventory.getItem("Potion");
  yield* Inventory.getQuantity({ itemId: 7 });
  yield* Inventory.contains("Potion");
  yield* Inventory.contains("Potion", 5);
  yield* Inventory.contains(requirement);
  yield* Inventory.isEquipped("Helm");
  yield* Inventory.getSlots();
  yield* Inventory.getUsedSlots();
  yield* Inventory.getAvailableSlots("misc");
  yield* Inventory.equip("Armor");
  yield* Inventory.equip("Armor", { wear: true });
  yield* Inventory.equipByEnhancement({ enhancement: "forge", slot: "helm" }, { wear: true });
  yield* Inventory.unequip("Helm");
  yield* Inventory.wear({ itemId: 8 });
  yield* Inventory.use("Tonic");
  yield* TempInventory.getItems();
  yield* TempInventory.getItem("Scale");
  yield* TempInventory.getQuantity("Scale");
  yield* TempInventory.contains({ name: "Scale", quantity: 10 });
  yield* Bank.load();
  yield* Bank.getItems();
  yield* Bank.getItem("Gem");
  yield* Bank.getQuantity({ itemId: 3 });
  yield* Bank.contains({ itemId: 3, quantity: 2 });
  yield* Bank.getSlots();
  yield* Bank.getUsedSlots();
  yield* Bank.getAvailableSlots();
  yield* Bank.isOpen();
  yield* Bank.open();
  yield* Bank.deposit("Gem");
  yield* Bank.withdraw({ itemId: 3 });
  yield* Bank.swap("Gem", "Ore");
  yield* Bank.depositBatch(["Gem", { itemId: 3 }]);
  yield* Bank.withdrawBatch(["Ore"]);
  yield* House.getItems();
  yield* House.getItem("Chair");
  yield* House.getQuantity({ itemId: 4 });
  yield* House.contains({ name: "Chair", quantity: 2 });
  yield* House.getSlots();
  yield* House.getUsedSlots();
  yield* House.getAvailableSlots();
  yield* Items.contains("Gem");
  yield* Items.contains({ itemId: 3 }, 2);
  yield* Items.contains(requirement);
  yield* Items.contains(requirement, 1);
  yield* Items.ensure(requirement);
  yield* Items.ensure("Scale", 10);
  yield* Drops.getItems();
  yield* Drops.getItem({ itemId: 45230 });
  yield* Drops.contains({ name: "Gem", quantity: 2 });
  yield* Drops.accept("Gem");
  yield* Drops.reject({ itemId: 45230 });
  yield* Shops.load(2114);
  yield* Shops.getCurrent();
  yield* Shops.getItems();
  yield* Shops.getItem({ shopItemId: 9740 });
  yield* Shops.isOpen();
  yield* Shops.close(2114);
  yield* Shops.canBuy("Gem", { quantity: 10 });
  yield* Shops.getMaxBuyQuantity({ itemId: 11482 });
  yield* Shops.buy({ shopItemId: 9740 });
  yield* Shops.sell("Gem");
  yield* Shops.sell({ itemId: 3 }, { quantity: 2 });
  yield* Shops.enhanceItem("Sword", { enhancement: "lucky", special: "spiral carve" });
}
"#,
    )]);
    let player = FakePlayer::default();
    let finished = start(
        &folder,
        "main.ts",
        Limits::default(),
        player.answering(|_, _| Some(Ok(json!(null)))),
    )
    .finish();
    assert_eq!(finished.outcome, Outcome::Completed);
    let requests: Vec<Request> = player
        .seen()
        .into_iter()
        .filter_map(|seen| match seen {
            Seen::Call(_, request) => Some(request),
            _ => None,
        })
        .collect();
    let name = |name: &str| ItemQuery::Name(name.into());
    let id = |item_id: i32| ItemQuery::ItemId { item_id };
    let mut expected: Vec<Request> = [
        I::Items,
        I::Item {
            query: name("Potion"),
        },
        I::Quantity { query: id(7) },
        I::Contains {
            query: name("Potion"),
            quantity: None,
        },
        I::Contains {
            query: name("Potion"),
            quantity: Some(5),
        },
        I::Contains {
            query: id(3),
            quantity: Some(50),
        },
        I::Equipped {
            query: name("Helm"),
        },
        I::Slots,
        I::UsedSlots {
            pool: Some(Pool::Bag),
        },
        I::AvailableSlots {
            pool: Some(Pool::Misc),
        },
        I::Equip {
            query: name("Armor"),
            wear: None,
        },
        I::Equip {
            query: name("Armor"),
            wear: Some(true),
        },
        I::EquipByEnhancement {
            enhancement: "forge".into(),
            special: None,
            slot: Some(Slot::Helm),
            wear: Some(true),
        },
        I::Unequip {
            query: name("Helm"),
        },
        I::Wear { query: id(8) },
        I::Use {
            query: name("Tonic"),
        },
    ]
    .map(Request::Inventory)
    .to_vec();
    expected.extend(
        [
            T::Items,
            T::Item {
                query: name("Scale"),
            },
            T::Quantity {
                query: name("Scale"),
            },
            T::Contains {
                query: name("Scale"),
                quantity: Some(10),
            },
        ]
        .map(Request::TempInventory),
    );
    expected.extend(
        [
            B::Load,
            B::Items,
            B::Item { query: name("Gem") },
            B::Quantity { query: id(3) },
            B::Contains {
                query: id(3),
                quantity: Some(2),
            },
            B::Slots,
            B::UsedSlots,
            B::AvailableSlots,
            B::IsOpen,
            B::Open,
            B::Deposit { query: name("Gem") },
            B::Withdraw { query: id(3) },
            B::Swap {
                inventory_query: name("Gem"),
                bank_query: name("Ore"),
            },
            B::Deposit { query: name("Gem") },
            B::Deposit { query: id(3) },
            B::Withdraw { query: name("Ore") },
        ]
        .map(Request::Bank),
    );
    expected.extend(
        [
            H::Items,
            H::Item {
                query: name("Chair"),
            },
            H::Quantity { query: id(4) },
            H::Contains {
                query: name("Chair"),
                quantity: Some(2),
            },
            H::Slots,
            H::UsedSlots,
            H::AvailableSlots,
        ]
        .map(Request::House),
    );
    expected.extend(
        [
            IT::Contains {
                query: name("Gem"),
                quantity: None,
            },
            IT::Contains {
                query: id(3),
                quantity: Some(2),
            },
            IT::Contains {
                query: id(3),
                quantity: Some(50),
            },
            IT::Contains {
                query: id(3),
                quantity: Some(1),
            },
            IT::Ensure {
                query: id(3),
                quantity: Some(50),
            },
            IT::Ensure {
                query: name("Scale"),
                quantity: Some(10),
            },
        ]
        .map(Request::Items),
    );
    expected.extend(
        [
            D::Items,
            D::Item { query: id(45230) },
            D::Contains {
                query: name("Gem"),
                quantity: Some(2),
            },
            D::Accept { query: name("Gem") },
            D::Reject { query: id(45230) },
        ]
        .map(Request::Drops),
    );
    let listing = ShopItemQuery::ShopItemId { shop_item_id: 9740 };
    expected.extend(
        [
            S::Load { shop_id: 2114 },
            S::Current,
            S::Items,
            S::Item {
                query: listing.clone(),
            },
            S::IsOpen { shop_id: None },
            S::Close {
                shop_id: Some(2114),
            },
            S::CanBuy {
                query: ShopItemQuery::Item(name("Gem")),
                quantity: Some(10),
            },
            S::MaxBuyQuantity {
                query: ShopItemQuery::Item(id(11482)),
            },
            S::Buy {
                query: listing,
                quantity: None,
            },
            S::Sell {
                query: name("Gem"),
                quantity: None,
            },
            S::Sell {
                query: id(3),
                quantity: Some(2),
            },
            S::EnhanceItem {
                query: name("Sword"),
                enhancement: "lucky".into(),
                special: Some("spiral carve".into()),
            },
        ]
        .map(Request::Shops),
    );
    assert_eq!(requests, expected);
}

#[test]
fn ensure_warns_when_a_banked_stack_cant_be_withdrawn() {
    use crate::domain::inventory::ItemQuery;

    let folder = Folder::new(&[(
        "main.ts",
        r#"import { Items } from "mira";

export default function* () {
  console.log(`${yield* Items.ensure("Gem")}`);
  console.log(`${yield* Items.ensure({ itemId: 3 }, 2)}`);
  console.log(`${yield* Items.ensure("Ore")}`);
}
"#,
    )]);
    let finished = start(
        &folder,
        "main.ts",
        Limits::default(),
        FakePlayer::default().answering(|request, _| match request {
            Request::Items(IT::Ensure { query, .. }) => Some(Ok(match query {
                ItemQuery::Name(name) if name == "Ore" => json!("missing"),
                ItemQuery::Name(_) => json!("held"),
                ItemQuery::ItemId { .. } => json!("stuck"),
            })),
            _ => None,
        }),
    )
    .finish();
    assert_eq!(finished.outcome, Outcome::Completed);
    assert_eq!(
        finished.logs,
        [
            "true",
            "warn: Item 3 is in the bank, but it couldn't be withdrawn. Check that there's room for it.",
            "false",
            "false",
        ]
    );
}

#[test]
fn installed_scripts_can_still_load_a_single_quest() {
    let folder = Folder::new(&[(
        "main.ts",
        r#"import { Quests } from "mira";

export default function* () {
  const loaded = yield* Quests.load(802, { silent: true });
  const missing = yield* Quests.load(3075);
  console.log(loaded === true, missing === false);
}
"#,
    )]);
    let finished = start(
        &folder,
        "main.ts",
        Limits::default(),
        FakePlayer::default().answering(|request, _| {
            let Request::Quests(Q::LoadBatch { quest_ids, silent }) = request else {
                panic!("unexpected {request:?}");
            };
            Some(Ok(match (quest_ids.as_slice(), silent) {
                ([802], Some(true)) => json!([true]),
                ([3075], None) => json!([false]),
                _ => panic!("unexpected {request:?}"),
            }))
        }),
    )
    .finish();
    assert_eq!(finished.outcome, Outcome::Completed);
    assert_eq!(finished.logs, ["true true"]);
}

#[test]
fn quest_requests_reach_the_player_typed() {
    use crate::domain::quests::TurnIns;

    let folder = Folder::new(&[(
        "main.ts",
        r#"import { Quests } from "mira";

export default function* () {
  const quest = yield* Quests.get(6552);
  const missing = yield* Quests.get(6553, { silent: false });
  console.log(`${quest?.status} ${missing === null}`);
  yield* Quests.loadBatch([8152, 8153], { silent: true });
  yield* Quests.getAccepted();
  yield* Quests.isInProgress(6552);
  yield* Quests.isAvailable(6552);
  yield* Quests.canComplete(6552);
  yield* Quests.getMaxTurnIns(6552);
  yield* Quests.accept(6552);
  yield* Quests.accept(6553, { silent: true });
  yield* Quests.acceptBatch([8152, 8153]);
  yield* Quests.complete(6552);
  yield* Quests.complete(6552, { turnIns: 3, rewardItemId: 45230 });
  yield* Quests.complete(6552, { rewardItemId: 45230 });
  yield* Quests.abandon(6552);
  const done = yield* Quests.hasCompleted(6552);
  const onCooldown = yield* Quests.isOnCooldown(6552, { silent: true });
  console.log(`${done} ${onCooldown} ${yield* Quests.hasCompleted(6553)}`);
  yield* Quests.fakeComplete(6552, { silent: true });
}
"#,
    )]);
    let player = FakePlayer::default();
    let finished = start(
        &folder,
        "main.ts",
        Limits::default(),
        player.answering(|request, _| {
            Some(Ok(match request {
                Request::Quests(Q::Get { quest_id: 6552, .. }) => {
                    json!({ "id": 6552, "status": "waitingForReset" })
                }
                Request::Quests(Q::History { quest_id: 6552, .. }) => {
                    json!({ "completed": true, "onCooldown": false })
                }
                _ => json!(null),
            }))
        }),
    )
    .finish();
    assert_eq!(finished.outcome, Outcome::Completed);
    assert_eq!(finished.logs, ["waitingForReset true", "true false false"]);
    let requests: Vec<Request> = player
        .seen()
        .into_iter()
        .filter_map(|seen| match seen {
            Seen::Call(_, request) => Some(request),
            _ => None,
        })
        .collect();
    assert_eq!(
        requests,
        [
            Q::Get {
                quest_id: 6552,
                silent: None,
            },
            Q::Get {
                quest_id: 6553,
                silent: Some(false),
            },
            Q::LoadBatch {
                quest_ids: vec![8152, 8153],
                silent: Some(true),
            },
            Q::Accepted,
            Q::InProgress { quest_id: 6552 },
            Q::Available { quest_id: 6552 },
            Q::CanComplete { quest_id: 6552 },
            Q::MaxTurnIns { quest_id: 6552 },
            Q::Accept {
                quest_id: 6552,
                silent: None,
            },
            Q::Accept {
                quest_id: 6553,
                silent: Some(true),
            },
            Q::AcceptBatch {
                quest_ids: vec![8152, 8153],
                silent: None,
            },
            Q::Complete {
                quest_id: 6552,
                turn_ins: TurnIns::Maximum,
                reward_item_id: None,
            },
            Q::Complete {
                quest_id: 6552,
                turn_ins: TurnIns::Exact(3),
                reward_item_id: Some(45230),
            },
            Q::Complete {
                quest_id: 6552,
                turn_ins: TurnIns::Maximum,
                reward_item_id: Some(45230),
            },
            Q::Abandon { quest_id: 6552 },
            Q::History {
                quest_id: 6552,
                silent: None,
            },
            Q::History {
                quest_id: 6552,
                silent: Some(true),
            },
            Q::History {
                quest_id: 6553,
                silent: None,
            },
            Q::FakeComplete {
                quest_id: 6552,
                silent: Some(true),
            },
        ]
        .map(Request::Quests)
    );
}

#[test]
fn session_subscriptions_pick_up_after_the_version_they_last_saw() {
    use super::session::Request as SE;
    let player = FakePlayer::default();
    let leader = json!({
        "username": "Leader", "self": false, "script": null,
        "place": { "server": "Twilly", "map": "battleon", "room": 1234, "cell": "r2", "pad": "Left" },
    });
    let reply = leader.clone();
    let finished = start(
        &Folder::new(&[(
            "main.ts",
            r#"import { Script, Session } from "mira";

export default function* () {
  console.log((yield* Session.getAll()).map((tab) => tab.username).join(","));
  console.log(`${(yield* Session.get("leader"))?.place?.map}`);
  const leader = yield* Session.subscribe("Leader");
  console.log(`${(yield* leader.take())?.username}`);
  const place = (yield* leader.take())?.place;
  console.log(`${place?.map}-${place?.room} ${place?.cell}`);
  yield* Session.on("Other", function* (status) {
    console.log(`on ${status?.username ?? "none"}`);
  });
  yield* Script.sleep("100 millis");
}
"#,
        )]),
        "main.ts",
        Limits::default(),
        player.answering(move |request, _| {
            Some(Ok(match request {
                Request::Session(SE::All) => json!([reply]),
                Request::Session(SE::Get { .. }) => reply.clone(),
                Request::Session(SE::Watch { username, after }) => match (username.as_str(), after)
                {
                    ("Leader", None) => json!({ "version": 3, "status": null }),
                    ("Leader", Some(3)) => json!({ "version": 5, "status": reply }),
                    ("Other", None) => json!({ "version": 7, "status": null }),
                    ("Other", Some(7)) => return None,
                    other => panic!("unexpected watch {other:?}"),
                },
                other => panic!("unexpected {other:?}"),
            }))
        }),
    )
    .finish();
    assert_eq!(finished.outcome, Outcome::Completed);
    assert_eq!(
        finished.logs,
        [
            "Leader",
            "battleon",
            "undefined",
            "battleon-1234 r2",
            "on none"
        ]
    );
    let watches: Vec<_> = player
        .seen()
        .into_iter()
        .filter_map(|seen| match seen {
            Seen::Call(_, Request::Session(watch @ SE::Watch { .. })) => Some(watch),
            _ => None,
        })
        .collect();
    assert_eq!(
        watches,
        [
            ("Leader", None),
            ("Leader", Some(3)),
            ("Other", None),
            ("Other", Some(7))
        ]
        .map(|(username, after)| SE::Watch {
            username: username.into(),
            after
        })
    );
}

fn army_info() -> serde_json::Value {
    json!({ "name": "ultras", "number": 2, "size": 2, "room": 4321, "players": ["player1", "player2"] })
}

fn army_requests(seen: Vec<Seen>) -> Vec<super::army::Request> {
    seen.into_iter()
        .filter_map(|seen| match seen {
            Seen::Call(_, Request::Army(request)) => Some(request),
            _ => None,
        })
        .collect()
}

#[test]
fn army_requests_reach_the_player_typed() {
    use super::army::Request as AY;
    let player = FakePlayer::default();
    let finished = start(
        &Folder::new(&[(
            "main.ts",
            r#"import { Army } from "mira";

export default function* () {
  const army = yield* Army.start("ultras", { timeout: "2 seconds" });
  console.log(`${army?.number} of ${army?.size} in ${army?.room}`);
  yield* Army.sync("ready");
  console.log(JSON.stringify(yield* Army.gather("count", { kills: 2 }, { timeout: "1.5 millis" })));
}
"#,
        )]),
        "main.ts",
        Limits::default(),
        player.answering(|request, _| {
            Some(Ok(match request {
                Request::Army(AY::Start { .. }) => army_info(),
                Request::Army(AY::Sync { .. }) => json!(null),
                Request::Army(AY::Gather { .. }) => json!([{ "kills": 1 }, { "kills": 2 }]),
                other => panic!("unexpected {other:?}"),
            }))
        }),
    )
    .finish();
    assert_eq!(finished.outcome, Outcome::Completed);
    assert_eq!(
        finished.logs,
        ["2 of 2 in 4321", r#"[{"kills":1},{"kills":2}]"#]
    );
    assert_eq!(
        army_requests(player.seen()),
        [
            AY::Start {
                name: "ultras".into(),
                timeout_ms: Some(2000)
            },
            AY::Sync {
                label: "ready".into(),
                timeout_ms: None
            },
            AY::Gather {
                label: "count".into(),
                value: json!({ "kills": 2 }),
                timeout_ms: Some(2)
            },
        ]
    );
}

#[test]
fn until_works_in_rounds_and_reports_done_until_the_army_settles() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::army::Request as AY;
    let player = FakePlayer::default();
    let kills = Arc::new(AtomicUsize::new(0));
    let counted = kills.clone();
    let finished = start(
        &Folder::new(&[(
            "main.ts",
            r#"import { Army, Combat, Inventory } from "mira";

export default function* () {
  yield* Army.start("ultras");
  yield* Army.until(
    "trophy",
    {
      done: () => Inventory.contains("Trophy"),
      work: function* () {
        yield* Combat.kill("Boss");
      },
    },
    { interval: "1 millis", timeout: "1 minute" },
  );
  console.log("settled");
}
"#,
        )]),
        "main.ts",
        Limits::default(),
        player.answering(move |request, held| {
            Some(Ok(match request {
                Request::Army(AY::Start { .. }) => army_info(),
                Request::Army(AY::Until { .. }) => json!(false),
                Request::Army(AY::Settle { .. }) => return None,
                Request::Army(AY::Report { .. }) => {
                    let settle = held
                        .iter()
                        .position(|call| matches!(call.request, Request::Army(AY::Settle { .. })))
                        .expect("settle is waiting");
                    held.remove(settle).reply.send(Ok(json!(null)));
                    json!(true)
                }
                Request::Combat(C::Kill { .. }) => {
                    counted.fetch_add(1, Ordering::SeqCst);
                    json!(true)
                }
                Request::Inventory(I::Contains { .. }) => {
                    json!(counted.load(Ordering::SeqCst) >= 2)
                }
                other => panic!("unexpected {other:?}"),
            }))
        }),
    )
    .finish();
    assert_eq!(finished.outcome, Outcome::Completed);
    assert_eq!(finished.logs, ["settled"]);
    let seen = player.seen();
    let position = |wanted: fn(&Request) -> bool| {
        seen.iter()
            .position(|seen| matches!(seen, Seen::Call(_, request) if wanted(request)))
            .unwrap()
    };
    let until = position(|request| matches!(request, Request::Army(AY::Until { .. })));
    let first_kill = position(|request| matches!(request, Request::Combat(C::Kill { .. })));
    let report = position(|request| matches!(request, Request::Army(AY::Report { .. })));
    assert!(until < first_kill && first_kill < report, "{seen:?}");
    let kills_before_report = seen[..report]
        .iter()
        .filter(|seen| matches!(seen, Seen::Call(_, Request::Combat(C::Kill { .. }))))
        .count();
    assert_eq!(kills_before_report, 2);
    assert_eq!(
        army_requests(seen),
        [
            AY::Start {
                name: "ultras".into(),
                timeout_ms: None
            },
            AY::Until {
                label: "trophy".into(),
                done: false
            },
            AY::Settle {
                timeout_ms: Some(60_000)
            },
            AY::Report { done: true },
        ]
    );
}

#[test]
fn loop_taunt_sends_the_plan_asks_skip_when_on_each_turn_and_leaves_on_stop() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::army::Request as AY;
    let player = FakePlayer::default();
    let checks = Arc::new(AtomicUsize::new(0));
    let hp = checks.clone();
    let release = |held: &mut Vec<Call>, wanted: fn(&Request) -> bool| {
        let position = held.iter().position(|call| wanted(&call.request))?;
        held.remove(position).reply.send(Ok(json!(null)));
        Some(())
    };
    let finished = start(
        &Folder::new(&[(
            "main.ts",
            r#"import { Army, Player } from "mira";

export default function* () {
  yield* Army.start("ultras");
  const taunt = yield* Army.loopTaunt(
    [
      [{ target: "Left Boss", players: [1], on: "focus" }],
      [
        {
          target: { monMapId: 3 },
          players: [2, 1],
          on: { includes: "prepares" },
          skipWhen: function* () {
            return (yield* Player.getHp()) < 50;
          },
        },
      ],
    ],
    { timeout: "5 seconds" },
  );
  yield* Army.sync("done");
  yield* taunt.stop();
  console.log("done");
}
"#,
        )]),
        "main.ts",
        Limits::default(),
        player.answering(move |request, held| {
            let last_turn =
                |request: &Request| matches!(request, Request::Army(AY::TauntTurn { .. }));
            let sync = |request: &Request| matches!(request, Request::Army(AY::Sync { .. }));
            Some(Ok(match request {
                Request::Army(AY::Start { .. }) => army_info(),
                Request::Army(AY::LoopTaunt { .. } | AY::TauntLeave) => json!(null),
                Request::Army(AY::TauntTurn { answered }) => {
                    match serde_json::to_value(answered.map(|answered| answered.cast)).unwrap() {
                        serde_json::Value::Null => json!({ "lease": 4, "assignment": 1 }),
                        serde_json::Value::Bool(false) => json!({ "lease": 5, "assignment": 1 }),
                        _ => {
                            let _ = release(held, sync);
                            return None;
                        }
                    }
                }
                Request::Army(AY::Sync { .. })
                    if held.iter().any(|call| last_turn(&call.request)) =>
                {
                    json!(null)
                }
                Request::Army(AY::Sync { .. }) => return None,
                Request::Player(P::Hp) => json!(if hp.fetch_add(1, Ordering::SeqCst) == 0 {
                    10
                } else {
                    90
                }),
                other => panic!("unexpected {other:?}"),
            }))
        }),
    )
    .finish();
    assert_eq!(finished.outcome, Outcome::Completed);
    assert_eq!(finished.logs, ["done"]);
    assert_eq!(checks.load(Ordering::SeqCst), 2);
    let requests = army_requests(player.seen());
    let plan = json!([
        [{ "target": "Left Boss", "players": [1], "on": { "type": "focus" }, "skips": false }],
        [{
            "target": { "monMapId": 3.0 },
            "players": [2, 1],
            "on": { "type": "message", "includes": "prepares" },
            "skips": true,
        }],
    ]);
    assert_eq!(
        requests[1],
        AY::LoopTaunt {
            plan: serde_json::from_value(plan).unwrap(),
            timeout_ms: Some(5000),
        }
    );
    let answers: Vec<_> = requests
        .iter()
        .filter_map(|request| match request {
            AY::TauntTurn { answered } => Some(answered.map(|answered| answered.cast)),
            _ => None,
        })
        .collect();
    assert_eq!(answers, [None, Some(false), Some(true)]);
    assert_eq!(requests.last(), Some(&AY::TauntLeave));
}

#[test]
fn until_skips_the_work_when_the_army_is_already_done() {
    use super::army::Request as AY;
    let player = FakePlayer::default();
    let finished = start(
        &Folder::new(&[(
            "main.ts",
            r#"import { Army, Combat, Inventory } from "mira";

export default function* () {
  yield* Army.start("ultras");
  yield* Army.until("trophy", {
    done: () => Inventory.contains("Trophy"),
    work: () => Combat.kill("Boss"),
  });
}
"#,
        )]),
        "main.ts",
        Limits::default(),
        player.answering(|request, _| {
            Some(Ok(match request {
                Request::Army(AY::Start { .. }) => army_info(),
                Request::Army(AY::Until { .. }) => json!(true),
                Request::Inventory(I::Contains { .. }) => json!(true),
                other => panic!("unexpected {other:?}"),
            }))
        }),
    )
    .finish();
    assert_eq!(finished.outcome, Outcome::Completed);
    assert_eq!(
        army_requests(player.seen()),
        [
            AY::Start {
                name: "ultras".into(),
                timeout_ms: None
            },
            AY::Until {
                label: "trophy".into(),
                done: true
            },
        ]
    );
}

#[test]
fn join_map_joins_the_army_room_and_agrees_on_the_result() {
    use super::army::Request as AY;
    let player = FakePlayer::default();
    let finished = start(
        &Folder::new(&[(
            "main.ts",
            r#"import { Army } from "mira";

export default function* () {
  yield* Army.start("ultras");
  console.log(yield* Army.joinMap("bossmap", { cell: "Enter", timeout: "1 second" }));
}
"#,
        )]),
        "main.ts",
        Limits::default(),
        player.answering(|request, _| {
            Some(Ok(match request {
                Request::Army(AY::Start { .. }) => army_info(),
                Request::Army(AY::Sync { .. }) => json!(null),
                Request::Player(P::JoinMap { .. }) => json!(true),
                Request::World(W::RoomNumber) => json!(4321),
                Request::Army(AY::Gather { .. }) => json!([true, false]),
                other => panic!("unexpected {other:?}"),
            }))
        }),
    )
    .finish();
    assert_eq!(finished.outcome, Outcome::Completed);
    assert_eq!(finished.logs, ["false"]);
    let requests: Vec<Request> = player
        .seen()
        .into_iter()
        .filter_map(|seen| match seen {
            Seen::Call(_, request) => Some(request),
            _ => None,
        })
        .collect();
    assert_eq!(
        requests,
        [
            Request::Army(AY::Start {
                name: "ultras".into(),
                timeout_ms: None
            }),
            Request::Army(AY::Sync {
                label: "joinMap bossmap".into(),
                timeout_ms: Some(1000)
            }),
            Request::Player(P::JoinMap {
                map: "bossmap-4321".into(),
                cell: Some("Enter".into()),
                pad: None,
                rooms: None
            }),
            Request::World(W::RoomNumber),
            Request::Army(AY::Gather {
                label: "joinMap bossmap".into(),
                value: json!(true),
                timeout_ms: Some(1000)
            }),
        ]
    );
}

#[test]
fn equip_set_puts_on_the_gear_in_order_and_drinks_the_pots() {
    use super::army::Request as AY;
    use crate::domain::inventory::ItemQuery;
    let player = FakePlayer::default();
    let finished = start(
        &Folder::new(&[(
            "main.ts",
            r#"import { Army } from "mira";

export default function* () {
  yield* Army.start("ultras");
  console.log(yield* Army.equipSet("boss"));
}
"#,
        )]),
        "main.ts",
        Limits::default(),
        player.answering(|request, _| {
            let item = |name: &str| ItemQuery::Name(name.into());
            Some(Ok(match request {
                Request::Army(AY::Start { .. }) => army_info(),
                Request::Army(AY::Gear { .. }) => json!({
                    "safeClass": "Safe Class",
                    "safePot": "Safe Pot",
                    "class": "Main Class",
                    "weapon": "Sword",
                    "cape": null,
                    "helm": null,
                    "armor": null,
                    "pet": null,
                    "pots": ["Potion", "Elixir"],
                    "scroll": "Scroll",
                }),
                Request::Inventory(I::Equip { .. }) => json!(true),
                Request::Inventory(I::Item { query }) if *query == item("Potion") => {
                    json!({ "itemId": 1, "name": "Potion", "quantity": 3, "link": "" })
                }
                Request::Inventory(I::Item { query }) if *query == item("Elixir") => {
                    json!({ "itemId": 2, "name": "Elixir", "quantity": 1, "link": "Elixir" })
                }
                Request::Combat(C::UseSkill { .. }) => json!(true),
                Request::Inventory(I::Quantity { .. }) => json!(2),
                Request::Inventory(I::Use { .. }) => json!(true),
                Request::Army(AY::Gather { .. }) => json!([true, true]),
                other => panic!("unexpected {other:?}"),
            }))
        }),
    )
    .finish();
    assert_eq!(finished.outcome, Outcome::Completed);
    assert_eq!(finished.logs, ["true"]);
    let requests: Vec<Request> = player
        .seen()
        .into_iter()
        .filter_map(|seen| match seen {
            Seen::Call(_, request) => Some(request),
            _ => None,
        })
        .collect();
    let item = |name: &str| ItemQuery::Name(name.into());
    let equip = |name: &str| {
        Request::Inventory(I::Equip {
            query: item(name),
            wear: None,
        })
    };
    assert_eq!(
        requests,
        [
            Request::Army(AY::Start {
                name: "ultras".into(),
                timeout_ms: None
            }),
            Request::Army(AY::Gear {
                name: "boss".into()
            }),
            equip("Safe Class"),
            equip("Safe Pot"),
            equip("Main Class"),
            equip("Safe Pot"),
            equip("Sword"),
            Request::Inventory(I::Item {
                query: item("Potion")
            }),
            equip("Potion"),
            Request::Combat(C::UseSkill {
                skill: serde_json::from_value(json!(5)).unwrap(),
                target: None,
                force: Some(true),
                wait_until_ready: Some(true),
            }),
            Request::Inventory(I::Quantity {
                query: item("Potion")
            }),
            Request::Inventory(I::Item {
                query: item("Elixir")
            }),
            Request::Inventory(I::Use {
                query: item("Elixir")
            }),
            equip("Scroll"),
            Request::Army(AY::Gather {
                label: "equipSet boss".into(),
                value: json!(true),
                timeout_ms: None
            }),
        ]
    );
}

#[test]
fn take_turns_passes_each_turn_on_and_leaves_when_stopped() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::army::Request as AY;
    let player = FakePlayer::default();
    let turns = AtomicUsize::new(0);
    let finished = start(
        &Folder::new(&[(
            "main.ts",
            r#"import { Army, Script } from "mira";

export default function* () {
  yield* Army.start("ultras");
  let turns = 0;
  const rotation = yield* Army.takeTurns("taunt", {
    players: [2, 1],
    turn: function* () {
      turns += 1;
      if (turns === 1) return false;
      if (turns === 2) return true;
    },
  });
  yield* Script.sleep("50 millis");
  yield* rotation.stop();
  console.log(turns);
}
"#,
        )]),
        "main.ts",
        Limits::default(),
        player.answering(move |request, _| {
            Some(Ok(match request {
                Request::Army(AY::Start { .. }) => army_info(),
                Request::Army(AY::Rotate { .. }) => json!(true),
                Request::Army(AY::Turn { .. }) if turns.fetch_add(1, Ordering::SeqCst) < 3 => {
                    json!(null)
                }
                Request::Army(AY::Turn { .. }) => return None,
                Request::Army(AY::Leave { .. }) => json!(null),
                other => panic!("unexpected {other:?}"),
            }))
        }),
    )
    .finish();
    assert_eq!(finished.outcome, Outcome::Completed);
    assert_eq!(finished.logs, ["3"]);
    let seen = player.seen();
    let held = seen
        .iter()
        .rev()
        .find_map(|seen| match seen {
            Seen::Call(id, Request::Army(AY::Turn { .. })) => Some(*id),
            _ => None,
        })
        .unwrap();
    assert!(seen.contains(&Seen::Cancel(held)), "{seen:?}");
    let turn = |acted: Option<bool>| AY::Turn {
        label: "taunt".into(),
        acted,
    };
    assert_eq!(
        army_requests(seen),
        [
            AY::Start {
                name: "ultras".into(),
                timeout_ms: None
            },
            AY::Rotate {
                label: "taunt".into(),
                players: vec![2, 1]
            },
            turn(None),
            turn(Some(false)),
            turn(Some(true)),
            turn(Some(false)),
            AY::Leave {
                label: "taunt".into()
            },
        ]
    );
}

#[test]
fn cleanup_refuses_background_work_before_registering_with_the_player() {
    let player = FakePlayer::default();
    let finished = start(
        &Folder::new(&[(
            "main.ts",
            r#"import { Army, Player, Script } from "mira";

export default function* () {
  try {
    yield* Script.exit();
  } finally {
    for (const start of [
      () => Player.follow("Leader"),
      () => Army.takeTurns("turns", { players: [1], turn: function* () {} }),
      () => Army.loopTaunt([[{ target: "Boss", players: [1], on: "focus" }]]),
    ]) {
      try {
        yield* start();
      } catch (error) {
        console.log(error instanceof Error);
      }
    }
  }
}
"#,
        )]),
        "main.ts",
        Limits::default(),
        player.answering(|_, _| Some(Ok(json!(true)))),
    )
    .finish();
    assert!(matches!(finished.outcome, Outcome::Exited { .. }));
    assert_eq!(player.seen(), [Seen::Ended]);
    assert_eq!(finished.logs, ["true"; 3]);
}

#[test]
fn exiting_stops_both_rotations_before_script_cleanup() {
    use super::army::Request as AY;
    let player = FakePlayer::default();
    let finished = start(
        &Folder::new(&[(
            "main.ts",
            r#"import { Effect } from "effect";
import { Army, Player, Script } from "mira";

export default function* () {
  yield* Army.start("ultras");
  let cleaning = false;
  function* act() {
    if (cleaning) console.log("acted during cleanup");
    yield* Script.sleep("40 millis");
    return true;
  }
  try {
    yield* Army.takeTurns("turns", { players: [1], turn: act });
    yield* Army.loopTaunt([[{ target: "Boss", players: [1], on: "focus", skipWhen: act }]]);
    yield* Script.exit().pipe(Effect.ensuring(Player.getHp()));
  } finally {
    cleaning = true;
    yield* Player.joinMap("battleon");
    yield* Script.sleep("200 millis");
  }
}
"#,
        )]),
        "main.ts",
        Limits::default(),
        player.answering(|request, _| {
            Some(Ok(match request {
                Request::Player(P::Hp) => json!(100),
                Request::Army(AY::Start { .. }) => army_info(),
                Request::Army(AY::Rotate { .. }) | Request::Player(P::JoinMap { .. }) => {
                    json!(true)
                }
                Request::Army(AY::TauntTurn { .. }) => json!({ "lease": 1, "assignment": 0 }),
                Request::Army(
                    AY::Turn { .. } | AY::Leave { .. } | AY::LoopTaunt { .. } | AY::TauntLeave,
                ) => json!(null),
                other => panic!("unexpected {other:?}"),
            }))
        }),
    )
    .finish();
    assert!(matches!(finished.outcome, Outcome::Exited { .. }));
    assert!(finished.logs.is_empty(), "{:?}", finished.logs);
    let seen = player.seen();
    let cleanup = seen
        .iter()
        .position(|event| matches!(event, Seen::Call(_, Request::Player(P::JoinMap { .. }))))
        .unwrap();
    let finalizer = seen
        .iter()
        .position(|event| matches!(event, Seen::Call(_, Request::Player(P::Hp))))
        .unwrap();
    assert!(finalizer < cleanup);
    let before = army_requests(seen.into_iter().take(finalizer).collect());
    assert!(before.contains(&AY::Leave {
        label: "turns".into()
    }));
    assert!(before.contains(&AY::TauntLeave));
}

#[test]
fn exiting_from_a_rotation_preserves_callback_cleanup_failures() {
    use super::army::Request as AY;
    for rotation in [
        r#"Army.takeTurns("turns", { players: [1], turn: act })"#,
        r#"Army.loopTaunt([[{ target: "Boss", players: [1], on: "focus", skipWhen: act }]])"#,
    ] {
        let finished = start(
            &Folder::new(&[(
                "main.ts",
                &format!(
                    r#"import {{ Army, Script }} from "mira";

export default function* () {{
  yield* Army.start("ultras");
  function* act() {{
    try {{
      yield* Script.exit();
    }} finally {{
      throw new Error("rotation cleanup failed");
    }}
  }}
  yield* {rotation};
  yield* Script.sleep(Infinity);
}}
"#
                ),
            )]),
            "main.ts",
            Limits::default(),
            FakePlayer::default().answering(|request, _| {
                Some(Ok(match request {
                    Request::Army(AY::Start { .. }) => army_info(),
                    Request::Army(AY::Rotate { .. }) => json!(true),
                    Request::Army(AY::TauntTurn { .. }) => json!({ "lease": 1, "assignment": 0 }),
                    Request::Army(
                        AY::Turn { .. } | AY::Leave { .. } | AY::LoopTaunt { .. } | AY::TauntLeave,
                    ) => json!(null),
                    other => panic!("unexpected {other:?}"),
                }))
            }),
        )
        .finish();
        assert_eq!(
            failure(&finished.outcome).0,
            "rotation cleanup failed",
            "{rotation}"
        );
    }
}

#[test]
fn a_turn_that_fails_fails_the_script_and_leaves_the_rotation() {
    use super::army::Request as AY;
    let player = FakePlayer::default();
    let finished = start(
        &Folder::new(&[(
            "main.ts",
            r#"import { Army, Script } from "mira";

export default function* () {
  yield* Army.start("ultras");
  yield* Army.takeTurns("taunt", {
    players: [1, 2],
    turn: function* () {
      throw new Error("no scroll");
    },
  });
  yield* Script.sleep("1 minute");
}
"#,
        )]),
        "main.ts",
        Limits::default(),
        player.answering(|request, _| {
            Some(Ok(match request {
                Request::Army(AY::Start { .. }) => army_info(),
                Request::Army(AY::Rotate { .. }) => json!(true),
                Request::Army(AY::Turn { .. } | AY::Leave { .. }) => json!(null),
                other => panic!("unexpected {other:?}"),
            }))
        }),
    )
    .finish();
    assert_eq!(failure(&finished.outcome).0, "no scroll");
    assert!(army_requests(player.seen()).contains(&AY::Leave {
        label: "taunt".into()
    }));
}

fn run_asking(folder: &Folder, entry: &str, limits: Limits, dialogs: Dialogs) -> Started {
    start_with(
        folder,
        entry,
        Supplied::Values(Values::new()),
        limits,
        Box::new(|_| {}),
        dialogs,
    )
}

#[test]
fn a_runaway_loop_of_dialogs_fails_the_script_instead_of_flooding_the_ui() {
    let folder = Folder::new(&[(
        "main.ts",
        r#"import { Effect } from "effect";
import { Script } from "mira";

export default function* () {
  yield* Effect.all(
    Array.from({ length: 1_000 }, (_, i) => Script.alert(`spam ${i}`)),
    { concurrency: "unbounded" },
  );
}
"#,
    )]);
    let (dialogs, shown) = asking(|dialog, held| held.push(dialog));
    let finished = run_asking(&folder, "main.ts", Limits::default(), dialogs).finish();
    let (message, stack) = failure(&finished.outcome);
    assert_eq!(
        message,
        "A script can have at most 100 dialogs open at once"
    );
    assert!(stack.contains("main.ts:6"), "{stack}");
    let shown = shown.lock().unwrap();
    let opened = shown
        .iter()
        .filter(|shown| matches!(shown, Shown::Open(_)))
        .count();
    let closed = shown.iter().filter(|shown| **shown == Shown::Close).count();
    assert_eq!((opened, closed), (100, 100));
}

#[test]
fn a_dialog_slot_frees_up_once_it_is_answered_or_closed() {
    let folder = Folder::new(&[(
        "main.ts",
        r#"import { Effect } from "effect";
import { Script } from "mira";

export default function* () {
  for (let i = 0; i < 250; i++) yield* Script.confirm(`answered ${i}`);
  for (let i = 0; i < 250; i++) yield* Script.confirm(`closed ${i}`).pipe(Effect.timeoutOption("0 millis"));
  const all = yield* Effect.all(
    Array.from({ length: 100 }, (_, i) => Script.prompt(String(i))),
    { concurrency: "unbounded" },
  );
  console.log(all.join(","));
}
"#,
    )]);
    let (dialogs, _) = asking(|dialog, held| match &dialog.request {
        DG::Prompt { message, .. } => {
            let message = message.clone();
            dialog.accept(&message);
        }
        DG::Confirm { message, .. } if message.starts_with("closed") => held.push(dialog),
        _ => dialog.accept(""),
    });
    let finished = run_asking(&folder, "main.ts", Limits::default(), dialogs).finish();
    assert_eq!(finished.outcome, Outcome::Completed);
    let expected: Vec<String> = (0..100).map(|i| i.to_string()).collect();
    assert_eq!(finished.logs, [expected.join(",")]);
}

#[test]
fn answers_racing_a_timeout_settle_each_dialog_exactly_once() {
    let folder = Folder::new(&[(
        "main.ts",
        r#"import { Effect, Option } from "effect";
import { Script } from "mira";

export default function* () {
  let answered = 0;
  let timedOut = 0;
  for (let i = 0; i < 300; i++) {
    const result = yield* Script.confirm(String(i)).pipe(Effect.timeoutOption("1 millis"));
    if (Option.isSome(result)) answered++;
    else timedOut++;
  }
  console.log(`${answered + timedOut}`);
}
"#,
    )]);
    let (dialogs, shown) = asking(|dialog, _| {
        std::thread::spawn(move || {
            let mut random = [0; 1];
            getrandom::getrandom(&mut random).unwrap();
            std::thread::sleep(Duration::from_micros(u64::from(random[0]) * 8));
            dialog.accept("");
        });
    });
    let finished = run_asking(&folder, "main.ts", Limits::default(), dialogs).finish();
    assert_eq!(finished.outcome, Outcome::Completed);
    assert_eq!(finished.logs, ["300"]);
    let opened = shown
        .lock()
        .unwrap()
        .iter()
        .filter(|shown| matches!(shown, Shown::Open(_)))
        .count();
    assert_eq!(opened, 300);
}

#[test]
fn malformed_dialog_arguments_fail_the_script_at_the_call() {
    for (call, expected) in [
        ("Script.confirm(42 as any)", "Mira can't show"),
        (
            "Script.prompt(\"Kills?\", { default: 100 as any })",
            "Mira can't show",
        ),
        (
            "Script.alert(\"x\", { title: { nested: true } as any })",
            "Mira can't show",
        ),
    ] {
        let folder = Folder::new(&[(
            "main.ts",
            &format!(
                "import {{ Script }} from \"mira\";\nexport default function* () {{\n  yield* {call};\n}}\n"
            ),
        )]);
        let (dialogs, shown) = asking(|dialog, _| dialog.accept(""));
        let finished = run_asking(&folder, "main.ts", Limits::default(), dialogs).finish();
        let (message, stack) = failure(&finished.outcome);
        assert!(message.starts_with(expected), "{call}: {message}");
        assert!(stack.contains("main.ts:3"), "{call}: {stack}");
        assert!(shown.lock().unwrap().is_empty());
    }
}

#[test]
fn a_dialog_the_script_will_not_let_go_of_still_ends_on_stop() {
    let folder = Folder::new(&[(
        "main.ts",
        r#"import { Effect } from "effect";
import { Script } from "mira";

export default function* () {
  yield* Effect.uninterruptible(Script.confirm("Can't interrupt me"));
}
"#,
    )]);
    let (dialogs, shown) = asking(|dialog, held| held.push(dialog));
    let limits = Limits {
        stop_grace: Duration::from_millis(200),
        ..Limits::default()
    };
    let started = run_asking(&folder, "main.ts", limits, dialogs);
    let deadline = Instant::now() + Duration::from_secs(5);
    while shown.lock().unwrap().is_empty() {
        assert!(Instant::now() < deadline, "the confirm opened");
        std::thread::sleep(Duration::from_millis(5));
    }
    started.run.stop();
    let finished = started.finish();
    assert_eq!(finished.outcome, Outcome::Stopped);
    assert!(finished.elapsed < Duration::from_secs(3));
}

#[test]
fn a_detached_dialog_does_not_keep_the_script_running() {
    let folder = Folder::new(&[(
        "main.ts",
        r#"import { Effect } from "effect";
import { Script } from "mira";

export default function* () {
  yield* Effect.forkDetach(Script.alert("Still open after the script ends"));
  console.log("done");
}
"#,
    )]);
    let (dialogs, shown) = asking(|dialog, held| held.push(dialog));
    let finished = run_asking(&folder, "main.ts", Limits::default(), dialogs).finish();
    assert_eq!(finished.outcome, Outcome::Completed);
    assert_eq!(finished.logs, ["done"]);
    assert!(finished.elapsed < Duration::from_secs(3));
    assert!(shown.lock().unwrap().len() <= 1);
}

fn read_tree(
    root: &std::path::Path,
    dir: &std::path::Path,
    into: &str,
    files: &mut Vec<(String, String)>,
) {
    for item in fs::read_dir(dir).unwrap() {
        let path = item.unwrap().path();
        if path.is_dir() {
            read_tree(root, &path, into, files);
        } else {
            let relative = path.strip_prefix(root).unwrap().to_str().unwrap();
            files.push((
                format!("{into}/{relative}"),
                fs::read_to_string(&path).unwrap(),
            ));
        }
    }
}

fn vendored_scripts() -> (Folder, Vec<String>) {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("script-packages");
    let mut files = Vec::new();
    read_tree(&root, &root, "packages", &mut files);
    let files: Vec<(&str, &str)> = files
        .iter()
        .map(|(path, text)| (path.as_str(), text.as_str()))
        .collect();
    let scripts = files
        .iter()
        .map(|(path, _)| *path)
        .filter(|path| path.split('/').nth(2) == Some("scripts") && super::runnable(path))
        .map(str::to_owned)
        .collect();
    for (path, text) in &files {
        if path.ends_with("/package.json") {
            crate::packages::Manifest::parse(text.as_bytes()).unwrap();
        }
    }
    (Folder::new(&files), scripts)
}

#[test]
fn dailies_report_load_failures_maxed_rewards_and_each_spin_separately() {
    let (folder, _) = vendored_scripts();
    let run = |script: &str, loaded: bool| {
        let player = FakePlayer::default().answering(move |request, _| match request {
            Request::Player(P::Ready | P::Member | P::JoinMap { .. }) => Some(Ok(json!(true))),
            Request::Quests(Q::LoadBatch {
                silent: Some(true), ..
            }) => Some(Ok(json!([loaded]))),
            Request::Quests(Q::Get { quest_id: 802, .. }) => Some(Ok(json!({
                "id": 802,
                "status": "waitingForReset",
                "requirements": [{ "itemId": 5574, "quantity": 12 }],
                "rewards": [{ "itemId": 5586, "maxStack": 5 }]
            }))),
            Request::Inventory(I::Item { .. }) => Some(Ok(json!({ "quantity": 5 }))),
            Request::Inventory(I::Contains { .. }) => Some(Ok(json!(true))),
            Request::Quests(Q::Available {
                quest_id: 3075 | 3076,
            }) => Some(Ok(json!(false))),
            Request::Quests(Q::InProgress { quest_id }) => Some(Ok(json!(*quest_id == 3076))),
            Request::Quests(
                Q::Accept { quest_id: 3076, .. }
                | Q::CanComplete { quest_id: 3076 }
                | Q::Complete { quest_id: 3076, .. },
            ) => Some(Ok(json!(true))),
            Request::Packets(PK::Subscribe { .. }) | Request::Feeds(F::Close { .. }) => {
                Some(Ok(json!(null)))
            }
            Request::Feeds(F::Next { .. }) => batch(json!([server(json!({
                "type": "json", "dataObj": { "cmd": "Wheel", "Item": { "sName": "Prize" } }
            }))])),
            _ => panic!("unexpected {request:?}"),
        });
        let entry = format!("packages/dailies/scripts/{script}.ts");
        start(&folder, &entry, Limits::default(), player).finish()
    };

    for (script, id) in [("elders-blood", 802), ("wheel-of-doom", 3075)] {
        let failed = run(script, false);
        assert_eq!(
            failure(&failed.outcome).0,
            format!("Quest {id} didn't load.")
        );
    }

    let elders = run("elders-blood", true);
    assert_eq!(elders.outcome, Outcome::Completed);
    assert_eq!(elders.logs, ["You already have 5/5 Elders' Blood."]);

    let wheel = run("wheel-of-doom", true);
    assert_eq!(wheel.outcome, Outcome::Completed);
    assert_eq!(
        wheel.logs,
        ["Daily spin: already spun.", "Weekly spin: won Prize."]
    );
}

#[test]
fn vendored_scripts_load_and_stop_at_the_ready_check_while_logged_out() {
    let (folder, scripts) = vendored_scripts();
    assert!(!scripts.is_empty());
    for script in &scripts {
        let player = FakePlayer::default();
        let finished = start(
            &folder,
            script,
            Limits::default(),
            player.answering(|request, _| match request {
                Request::Player(P::Ready) => Some(Ok(json!(false))),
                _ => Some(Ok(json!(null))),
            }),
        )
        .finish();
        assert_eq!(finished.outcome, Outcome::Completed, "{script}");
        let calls: Vec<Request> = player
            .seen()
            .into_iter()
            .filter_map(|seen| match seen {
                Seen::Call(_, request) => Some(request),
                _ => None,
            })
            .collect();
        assert_eq!(calls, [Request::Player(P::Ready)], "{script}");
    }
}

#[test]
fn stopping_a_follow_again_leaves_a_later_follow_running() {
    use super::follow::Request as FO;
    let player = FakePlayer::default();
    let finished = start(
        &Folder::new(&[(
            "main.ts",
            r#"import { Player } from "mira";

export default function* () {
  const first = yield* Player.follow("Leader");
  yield* first.stop();
  yield* Player.follow("Other");
  yield* first.stop();
  yield* Player.getHp();
}
"#,
        )]),
        "main.ts",
        Limits::default(),
        player.answering(|request, held| match request {
            Request::Follow(FO::Start { .. }) => Some(Ok(json!(null))),
            Request::Follow(FO::Next) => None,
            Request::Follow(FO::Stop) => {
                held.pop().unwrap().reply.send(Ok(json!(null)));
                Some(Ok(json!(null)))
            }
            Request::Player(P::Hp) => Some(Ok(json!(100))),
            other => panic!("unexpected {other:?}"),
        }),
    )
    .finish();
    assert_eq!(finished.outcome, Outcome::Completed);
    let seen = player.seen();
    assert!(
        matches!(
            seen.as_slice(),
            [
                Seen::Call(_, Request::Follow(FO::Start { .. })),
                Seen::Call(_, Request::Follow(FO::Next)),
                Seen::Call(_, Request::Follow(FO::Stop)),
                Seen::Call(_, Request::Follow(FO::Start { .. })),
                Seen::Call(_, Request::Follow(FO::Next)),
                Seen::Call(_, Request::Player(P::Hp)),
                Seen::Call(_, Request::Follow(FO::Stop)),
                Seen::Ended,
            ]
        ),
        "{seen:?}"
    );
}

#[test]
fn a_move_that_fails_while_stopping_a_follow_fails_the_script() {
    use super::follow::Request as FO;
    let finished = start(
        &Folder::new(&[(
            "main.ts",
            r#"import { Player } from "mira";

export default function* () {
  const following = yield* Player.follow("Leader");
  yield* following.stop();
}
"#,
        )]),
        "main.ts",
        Limits::default(),
        FakePlayer::default().answering(|request, held| match request {
            Request::Follow(FO::Start { .. }) => Some(Ok(json!(null))),
            Request::Follow(FO::Next) => None,
            Request::Follow(FO::Stop) => {
                held.pop()
                    .unwrap()
                    .reply
                    .send(Err(CallError::Refused("move failed")));
                Some(Ok(json!(null)))
            }
            other => panic!("unexpected {other:?}"),
        }),
    )
    .finish();
    assert!(failure(&finished.outcome).0.contains("move failed"));
}

#[test]
fn a_stop_whose_caller_gives_up_is_not_cancelled() {
    use super::follow::Request as FO;
    let player = FakePlayer::default();
    let folder = Folder::new(&[(
        "main.ts",
        r#"import { Player, Wait } from "mira";

export default function* () {
  const following = yield* Player.follow("Leader");
  const stopped = yield* Wait.until(
    function* () {
      yield* following.stop();
      return true;
    },
    { timeout: "20 millis" },
  );
  console.log(`stopped ${stopped}`);
}
"#,
    )]);
    let started = start(
        &folder,
        "main.ts",
        Limits::default(),
        player.answering(|request, _| match request {
            Request::Follow(FO::Start { .. }) => Some(Ok(json!(null))),
            Request::Follow(FO::Next | FO::Stop) => None,
            other => panic!("unexpected {other:?}"),
        }),
    );
    let deadline = Instant::now() + Duration::from_secs(5);
    while started.logs.lock().unwrap().is_empty() {
        assert!(Instant::now() < deadline, "the caller timed out");
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(
        started
            .outcome
            .recv_timeout(Duration::from_millis(50))
            .is_err()
    );
    for call in player.held.lock().unwrap().drain(..) {
        call.reply.send(Ok(json!(null)));
    }
    let finished = started.finish();
    assert_eq!(finished.outcome, Outcome::Completed);
    assert_eq!(finished.logs, ["stopped false"]);
    let seen = player.seen();
    assert!(
        matches!(
            seen.as_slice(),
            [
                Seen::Call(_, Request::Follow(FO::Start { .. })),
                Seen::Call(_, Request::Follow(FO::Next)),
                Seen::Call(_, Request::Follow(FO::Stop)),
                Seen::Ended,
            ]
        ),
        "{seen:?}"
    );
}

#[test]
fn following_logs_why_it_is_stuck_and_stop_waits_for_it_to_end() {
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    use super::follow::Request as FO;
    let player = FakePlayer::default();
    let nexts = AtomicUsize::new(0);
    let released = Arc::new(AtomicBool::new(false));
    let checked = released.clone();
    let release = |held: &mut Vec<Call>, wanted: fn(&Request) -> bool| {
        let position = held.iter().position(|call| wanted(&call.request))?;
        Some(held.remove(position))
    };
    let finished = start(
        &Folder::new(&[(
            "main.ts",
            r#"import { Player } from "mira";

export default function* () {
  const following = yield* Player.follow(" Leader ");
  yield* Player.getHp();
  yield* following.stop();
  yield* Player.getMp();
  yield* following.stop();
  console.log("done");
}
"#,
        )]),
        "main.ts",
        Limits::default(),
        player.answering(move |request, held| {
            let hp = |request: &Request| matches!(request, Request::Player(P::Hp));
            let next = |request: &Request| matches!(request, Request::Follow(FO::Next));
            Some(Ok(match request {
                Request::Follow(FO::Start { .. }) => json!(null),
                Request::Follow(FO::Next) => match nexts.fetch_add(1, Ordering::SeqCst) {
                    0 => json!({ "reason": "lockedZone" }),
                    1 => json!({ "reason": "server", "server": "Yorumi", "message": "Server is full." }),
                    _ => {
                        if let Some(call) = release(held, hp) {
                            call.reply.send(Ok(json!(100)));
                        }
                        return None;
                    }
                },
                Request::Player(P::Hp) if held.iter().any(|call| next(&call.request)) => json!(100),
                Request::Player(P::Hp) => return None,
                Request::Follow(FO::Stop) => {
                    if let Some(call) = release(held, next) {
                        let released = released.clone();
                        std::thread::spawn(move || {
                            std::thread::sleep(Duration::from_millis(200));
                            released.store(true, Ordering::SeqCst);
                            call.reply.send(Ok(json!(null)));
                        });
                    }
                    json!(null)
                }
                Request::Player(P::Mp) => {
                    assert!(checked.load(Ordering::SeqCst), "stop returned before next did");
                    json!(50)
                }
                other => panic!("unexpected {other:?}"),
            }))
        }),
    )
    .finish();
    assert_eq!(finished.outcome, Outcome::Completed);
    assert_eq!(
        finished.logs,
        [
            "warn: Leader is in a locked zone. Still trying.",
            "warn: Couldn't switch to Yorumi: Server is full. Still trying.",
            "done",
        ]
    );
    let follows: Vec<_> = player
        .seen()
        .into_iter()
        .filter_map(|seen| match seen {
            Seen::Call(_, Request::Follow(request)) => Some(request),
            _ => None,
        })
        .collect();
    assert_eq!(
        follows,
        [
            FO::Start {
                username: " Leader ".into()
            },
            FO::Next,
            FO::Next,
            FO::Next,
            FO::Stop,
        ]
    );
}

#[test]
fn stopping_a_script_waits_for_follow_before_joining_a_map_in_cleanup() {
    use super::follow::Request as FO;
    let player = FakePlayer::default();
    let (stopping, stopped) = mpsc::channel();
    let grace = Duration::from_millis(150);
    let folder = Folder::new(&[(
        "main.ts",
        r#"import { Player, Script } from "mira";

export default function* () {
  yield* Player.follow("Leader");
  try {
    console.log("following");
    yield* Script.sleep(Infinity);
  } finally {
    yield* Player.joinMap("battleon");
  }
}
"#,
    )]);
    let started = start(
        &folder,
        "main.ts",
        Limits {
            stop_grace: grace,
            ..Limits::default()
        },
        player.answering(move |request, _| match request {
            Request::Follow(FO::Start { .. }) => Some(Ok(json!(null))),
            Request::Follow(FO::Next) => None,
            Request::Follow(FO::Stop) => {
                stopping.send(()).unwrap();
                None
            }
            Request::Player(P::JoinMap { .. }) => Some(Ok(json!(true))),
            other => panic!("unexpected {other:?}"),
        }),
    );
    let deadline = Instant::now() + Duration::from_secs(5);
    while started.logs.lock().unwrap().is_empty() {
        assert!(Instant::now() < deadline, "the script started following");
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(
        started
            .outcome
            .recv_timeout(Duration::from_secs(2))
            .is_err(),
        "the script ended while sleeping forever"
    );
    started.run.stop();
    stopped.recv_timeout(Duration::from_secs(5)).unwrap();
    assert!(started.outcome.recv_timeout(grace * 2).is_err());
    let seen = player.seen();
    assert!(
        matches!(
            seen.as_slice(),
            [
                Seen::Call(_, Request::Follow(FO::Start { .. })),
                Seen::Call(_, Request::Follow(FO::Next)),
                Seen::Call(_, Request::Follow(FO::Stop)),
            ]
        ),
        "{seen:?}"
    );
    for call in player.held.lock().unwrap().drain(..) {
        let value = match call.request {
            Request::Follow(FO::Next) => json!({ "reason": "room" }),
            Request::Follow(FO::Stop) => json!(null),
            other => panic!("unexpected {other:?}"),
        };
        call.reply.send(Ok(value));
    }
    let finished = started.finish();
    assert_eq!(finished.outcome, Outcome::Stopped);
    assert_eq!(finished.logs, ["following"]);
    assert!(matches!(
        player.seen().as_slice(),
        [
            Seen::Call(_, Request::Player(P::JoinMap { .. })),
            Seen::Ended
        ]
    ));
}

#[test]
fn a_panic_on_the_script_thread_fails_the_run_and_ends_it_on_the_player() {
    let folder = Folder::new(&[(
        "main.ts",
        r#"import { Auth } from "mira";

export default function* () {
  yield* Auth.isLoggedIn();
}
"#,
    )]);
    let player = FakePlayer::default();
    let finished = start(
        &folder,
        "main.ts",
        Limits::default(),
        player.answering(|_, _| panic!("the player broke")),
    )
    .finish();
    let (message, _) = failure(&finished.outcome);
    assert!(message.contains("the player broke"), "{message}");
    let seen = player.seen();
    assert!(
        matches!(
            seen.as_slice(),
            [Seen::Call(_, Request::Auth(A::LoggedIn)), Seen::Ended]
        ),
        "{seen:?}"
    );
}
