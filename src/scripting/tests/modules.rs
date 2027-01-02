use super::*;
use crate::scripting::{
    feeds::Request as F, inventory::Request as I, items::Request as Items, packets::Request as PK,
    player::Request as P, quests::Request as Q,
};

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
fn typescript_enums_keep_string_aliases_and_members_from_earlier_declarations() {
    let finished = run(&[(
        "main.ts",
        r#"
        enum Zone { Left = "r2", Start = Left }
        enum Difficulty { Normal = 1 }
        enum Difficulty { Default = Normal }
        export default function* () {
          console.log(Object.values(Zone).join(","), Difficulty.Default);
        }
        "#,
    )]);
    assert_eq!(finished.outcome, Outcome::Completed);
    assert_eq!(finished.logs, ["r2,r2 1"]);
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
fn cleanup_keywords_in_strings_leave_javascript_untouched() {
    let finished = run(&[(
        "main.js",
        r#"function words(){return "finally yield"}

export default function* () {
  console.log(words.toString());
  console.log("preserveThrow" in import.meta);
}
"#,
    )]);
    assert_eq!(finished.outcome, Outcome::Completed);
    assert_eq!(
        finished.logs,
        [r#"function words(){return "finally yield"}"#, "false"]
    );
}

#[test]
fn yielding_only_in_try_does_not_install_the_throw_helper() {
    let finished = run(&[(
        "main.ts",
        r#"import { Script } from "mira";

export default function* () {
  try {
    yield* Script.sleep(1);
  } finally {
    console.log("preserveThrow" in import.meta);
  }
}
"#,
    )]);
    assert_eq!(finished.outcome, Outcome::Completed);
    assert_eq!(finished.logs, ["false"]);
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
fn thrown_strings_and_errors_keep_the_text_around_a_lone_surrogate() {
    for thrown in ["text", "new Error(text)"] {
        let script = format!(
            r#"export default function* () {{
  const text = "No drop named " + "🐉".slice(0, 1) + " Scale 🐉";
  throw {thrown};
}}"#
        );
        let finished = run(&[("main.ts", &script)]);
        let (message, stack) = failure(&finished.outcome);
        assert_eq!(message, "No drop named � Scale 🐉");
        assert!(
            stack.contains(message) || stack.contains("main.ts"),
            "{stack}"
        );
    }
}

#[test]
fn utf8_round_trips_views_and_replaces_unpaired_surrogates() {
    let finished = run(&[(
        "main.ts",
        r#"export default function* () {
  const encoder = new TextEncoder();
  const decoder = new TextDecoder();
  const bytes = encoder.encode("!Aé水😀\u{10ffff}!");
  console.log(decoder.decode(new DataView(bytes.buffer, 1, bytes.length - 2)));
  console.log(Array.from(encoder.encode("\ud800A\udfff")));
}"#,
    )]);
    assert_eq!(finished.outcome, Outcome::Completed);
    assert_eq!(
        finished.logs,
        ["Aé水😀\u{10ffff}", "[239,191,189,65,239,191,189]"]
    );
}

#[test]
fn utf8_streams_handle_a_split_bom_invalid_sequences_and_truncated_input() {
    let finished = run(&[(
        "main.ts",
        r#"export default function* () {
  const valid = new TextEncoder().encode("\ufeffAé€😀\ufeff");
  const invalid = [0x80, 0xc0, 0x80, 0xe0, 0x9f, 0xed, 0xa0, 0xf0, 0x8f, 0xf4, 0x90, 0xff];
  const bytes = Uint8Array.of(...valid, ...invalid, 0xe2, 0x82, 0x41, 0xf0, 0x9f);
  for (const ignoreBOM of [false, true]) {
    const decoder = new TextDecoder("utf-8", { ignoreBOM });
    for (let i = 0; i <= bytes.length; i++) {
      const first = decoder.decode(bytes.subarray(0, i), { stream: true });
      const last = decoder.decode(bytes.subarray(i), { stream: true });
      const expected = (ignoreBOM ? "\ufeff" : "") + "Aé€😀\ufeff" + "�".repeat(invalid.length) + "�A";
      if (first + last !== expected || decoder.decode() !== "�") throw new Error("split " + i);
    }
  }
}"#,
    )]);
    assert_eq!(finished.outcome, Outcome::Completed);
}

#[test]
fn fatal_utf8_errors_reset_partial_characters_and_bom_handling() {
    let finished = run(&[(
        "main.ts",
        r#"export default function* () {
  const decoder = new TextDecoder("UTF8", { fatal: true });
  console.log(decoder.encoding, decoder.fatal, decoder.ignoreBOM);
  console.log(decoder.decode(Uint8Array.of(0x41, 0xe2), { stream: true }));
  try { decoder.decode(Uint8Array.of(0x41), { stream: true }); } catch (e) { console.log(e.name); }
  console.log(decoder.decode(Uint8Array.of(0xef, 0xbb, 0xbf, 0xc2), { stream: true }));
  try { decoder.decode(); } catch (e) { console.log(e.name); }
  console.log(decoder.decode(Uint8Array.of(0x41).buffer));
}"#,
    )]);
    assert_eq!(finished.outcome, Outcome::Completed);
    assert_eq!(
        finished.logs,
        ["utf-8 true false", "A", "TypeError", "", "TypeError", "A"]
    );
}

#[test]
fn effect_streams_decode_split_utf8_and_flush_incomplete_characters() {
    let finished = run(&[(
        "main.ts",
        r#"import { Stream } from "effect";

export default function* () {
  const chunks = Stream.make(Uint8Array.of(0xe2, 0x82), Uint8Array.of(0xac, 0xf0, 0x9f));
  const text = yield* chunks.pipe(Stream.decodeText, Stream.runCollect);
  console.log(text.join(""));
}
"#,
    )]);
    assert_eq!(finished.outcome, Outcome::Completed);
    assert_eq!(finished.logs, ["€�"]);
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
        packages.0.path().join("outside.ts"),
        packages.0.path().join("dailies/lib/link.ts"),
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
    assert_eq!(
        failure(&finished.outcome).0,
        "This package requires Mira 999.0.0 or newer. Update Mira to install it."
    );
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
            "Can't import broken from broken.ts: This package's manifest is invalid: \"main\" must be a string.",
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

fn read_tree(root: &std::path::Path, dir: &std::path::Path, files: &mut Vec<(String, String)>) {
    for item in fs::read_dir(dir).unwrap() {
        let path = item.unwrap().path();
        if path.is_dir() {
            read_tree(root, &path, files);
        } else {
            let relative = path.strip_prefix(root).unwrap().to_str().unwrap();
            files.push((
                format!("packages/{relative}"),
                fs::read_to_string(&path).unwrap(),
            ));
        }
    }
}

fn vendored_scripts() -> (Folder, Vec<String>) {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("script-packages");
    let mut files = Vec::new();
    read_tree(&root, &root, &mut files);
    let files: Vec<(&str, &str)> = files
        .iter()
        .map(|(path, text)| (path.as_str(), text.as_str()))
        .collect();
    let scripts = files
        .iter()
        .map(|(path, _)| *path)
        .filter(|path| path.split('/').nth(2) == Some("scripts") && crate::packages::runnable(path))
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
    let run = |script: &str, loaded: bool, gear: &'static str| {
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
            Request::Items(Items::Ensure {
                query: crate::domain::inventory::ItemQuery::ItemId { item_id: 45739 },
                quantity: Some(quantity),
            }) if quantity.needed() == Some(3) => Some(Ok(json!(gear))),
            Request::Inventory(I::Quantity { .. }) => Some(Ok(json!(0))),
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
        let failed = run(script, false, "held");
        assert_eq!(
            failure(&failed.outcome).0,
            format!("Quest {id} didn't load.")
        );
    }

    let elders = run("elders-blood", true, "held");
    assert_eq!(elders.outcome, Outcome::Completed);
    assert_eq!(elders.logs, ["You already have 5/5 Elders' Blood."]);

    let wheel = run("wheel-of-doom", true, "held");
    assert_eq!(wheel.outcome, Outcome::Completed);
    assert_eq!(
        wheel.logs,
        ["Daily spin: already spun.", "Weekly spin: won Prize."]
    );

    let stuck = run("wheel-of-doom", true, "stuck");
    assert_eq!(stuck.outcome, Outcome::Completed);
    assert!(stuck.logs[0].contains("couldn't be withdrawn"));
    assert_eq!(
        stuck.logs[2],
        "Weekly spin: needs 3 Gear of Doom, you have 0 in your bag."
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
        assert_eq!(player.requests(), [Request::Player(P::Ready)], "{script}");
    }
}
