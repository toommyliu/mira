use super::*;
use crate::scripting::Limit;

#[test]
fn a_turn_that_never_yields_is_killed_at_the_limit() {
    let limits = Limits {
        turn: Duration::from_millis(100),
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
fn an_out_of_memory_message_is_a_script_failure() {
    for script in [
        r#"export default function* () { throw new Error("out of memory"); }"#,
        r#"export default function* () { throw "out of memory"; }"#,
        r#"throw new InternalError("out of memory");"#,
    ] {
        let finished = run(&[("main.js", script)]);
        assert_eq!(failure(&finished.outcome).0, "out of memory", "{script}");
    }
}

#[test]
fn a_dom_exception_keeps_its_message_and_stack() {
    let finished = run(&[("main.js", r#"export default function* () { atob("!"); }"#)]);
    let (message, stack) = failure(&finished.outcome);
    assert_eq!(message, "The string to be decoded is not correctly encoded");
    assert!(stack.contains("main.js"), "{stack}");
}

#[test]
fn only_the_original_allocation_error_counts_as_a_memory_kill() {
    let fail_with = |reason: &str| {
        let script = format!(
            r#"import {{ Effect }} from "effect";
            const error = await new Promise(() => new ArrayBuffer(128 << 20)).catch(e => e);
            export default Effect.fail({reason});"#
        );
        run(&[("main.js", &script)]).outcome
    };
    assert_eq!(fail_with("error"), Outcome::Killed(Limit::Memory));
    let copy = fail_with("new Error(error.message)");
    let (message, stack) = failure(&copy);
    assert_eq!(message, "out of memory");
    assert!(stack.contains("main.js"), "{stack}");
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
        r#"export default function* () { new TextEncoder().encode("水".repeat(5 << 20)); }"#,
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
    wait_for(&started.logs, "the script started");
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
fn large_file_calls_fit_the_script_heap() {
    let finished = play(
        r#"import * as Fs from "mira/fs";

export default function* () {
  const text = yield* Fs.read("log");
  console.log(text.length, text.startsWith("日"), text.endsWith("\0"));
  yield* Fs.write("log", text);
  yield* Fs.write("slashes", "\\".repeat(1 << 20) + "ud800\ud800");
}
"#,
        FakePlayer::default().answering(|request, _| {
            let value = match request {
                Request::Fs(crate::scripting::fs::Request::Read { .. }) => {
                    json!("日".to_owned() + &"\0".repeat((8 << 20) - 3))
                }
                Request::Fs(crate::scripting::fs::Request::Write { path, text }) => {
                    if path == "log" {
                        assert_eq!(*text, "日".to_owned() + &"\0".repeat((8 << 20) - 3));
                    } else {
                        assert_eq!(*text, "\\".repeat(1 << 20) + "ud800�");
                    }
                    json!(null)
                }
                _ => panic!("unexpected request"),
            };
            Some(Ok(json!({ "ok": true, "value": value })))
        }),
    );
    assert_eq!(finished.outcome, Outcome::Completed);
    assert_eq!(finished.logs, ["8388606 true true"]);
}
