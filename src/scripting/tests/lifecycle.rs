use super::*;
use crate::{
    bridge::BridgeError,
    scripting::{auth::Request as A, player::Request as P},
};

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
fn exit_rejects_invalid_flags_before_aborting_or_logging_out() {
    let folder = Folder::new(&[(
        "main.js",
        r#"import { Script } from "mira";

export default function* () {
  for (const options of [{ logout: "false" }, { logout: true, closeTab: 1 }, { closeTab: null }]) {
    try {
      yield* Script.exit(options);
    } catch (error) {
      console.log(error instanceof TypeError, Script.signal.aborted);
    }
  }
}
"#,
    )]);
    let player = FakePlayer::default();
    let finished = start(
        &folder,
        "main.js",
        Limits::default(),
        player.answering(|_, _| Some(Ok(json!(null)))),
    )
    .finish();
    assert_eq!(player.seen(), [Seen::Ended]);
    assert_eq!(finished.outcome, Outcome::Completed);
    assert_eq!(finished.logs, ["true false"; 3]);
}

#[test]
fn exit_fails_without_logging_out_when_cleanup_exceeds_its_grace() {
    let limits = Limits {
        stop_grace: Duration::from_millis(150),
        ..Limits::default()
    };
    for cleanup in ["yield* Script.sleep(500);", "for (;;) {}"] {
        let folder = Folder::new(&[(
            "main.js",
            &format!(
                r#"import {{ Script }} from "mira";

export default function* () {{
  try {{
    yield* Script.exit({{ logout: true, closeTab: true }});
  }} finally {{
    console.log("cleaning up");
    {cleanup}
    console.log("finished cleanup");
  }}
}}
"#
            ),
        )]);
        let player = FakePlayer::default();
        let finished = start(
            &folder,
            "main.js",
            limits,
            player.answering(|_, _| Some(Ok(json!(null)))),
        )
        .finish();
        assert_eq!(player.seen(), [Seen::Ended]);
        assert_eq!(finished.logs, ["cleaning up"]);
        assert!(failure(&finished.outcome).0.contains("cleanup"));
    }
}

#[test]
fn shutdown_waits_for_the_active_follow_when_a_previous_one_is_still_stopping() {
    use crate::scripting::follow::Request as F;

    enum Release {
        BeforeStop,
        DuringExit(std::ops::Range<usize>),
    }

    fn reply(calls: impl Iterator<Item = Call>) {
        for call in calls {
            call.reply.send(Ok(json!(null)));
        }
    }

    let folder = Folder::new(&[(
        "main.js",
        r#"import { Effect } from "effect";
import { Player, Script } from "mira";

export default function* () {
  const first = yield* Player.follow("Leader");
  yield* Effect.forkChild(first.stop(), { startImmediately: true });
  yield* Player.follow("Other");
  try {
    yield* Player.getMp();
    yield* Script.exit();
  } finally {
    console.log("cleanup");
  }
}
"#,
    )]);
    for release in [
        Release::BeforeStop,
        Release::DuringExit(0..2),
        Release::DuringExit(2..4),
    ] {
        let external = matches!(release, Release::BeforeStop);
        let player = FakePlayer::default();
        let (stopping, stopped) = mpsc::channel();
        let (queued, ready) = mpsc::channel();
        let (resume, paused) = mpsc::channel();
        let grace = Duration::from_millis(150);
        let started = start(
            &folder,
            "main.js",
            Limits {
                stop_grace: grace,
                ..Limits::default()
            },
            player.answering(move |request, held| match request {
                Request::Follow(F::Next) => None,
                Request::Follow(F::Stop) => {
                    stopping.send(()).unwrap();
                    None
                }
                Request::Player(P::Mp) if external => {
                    reply(held.drain(..2));
                    queued.send(()).unwrap();
                    paused.recv_timeout(Duration::from_secs(5)).unwrap();
                    Some(Ok(json!(50)))
                }
                _ => Some(Ok(json!(null))),
            }),
        );
        if external {
            ready.recv_timeout(Duration::from_secs(5)).unwrap();
            started.run.stop();
            resume.send(()).unwrap();
        }
        for _ in 0..2 {
            stopped.recv_timeout(Duration::from_secs(5)).unwrap();
        }
        if let Release::DuringExit(first) = release {
            reply(player.held.lock().unwrap().drain(first));
        }
        assert_eq!(
            started.outcome.recv_timeout(grace * 2),
            Err(mpsc::RecvTimeoutError::Timeout)
        );
        assert!(started.logs.lock().unwrap().is_empty());
        reply(player.held.lock().unwrap().drain(..));
        let finished = started.finish();
        if external {
            assert_eq!(finished.outcome, Outcome::Stopped);
        } else {
            assert!(matches!(finished.outcome, Outcome::Exited { .. }));
        }
        assert_eq!(finished.logs, ["cleanup"]);
    }
}

#[test]
fn exit_fails_when_logout_never_replies() {
    let folder = Folder::new(&[(
        "main.js",
        r#"import { Script } from "mira";
export default function* () {
  yield* Script.exit({ logout: true, closeTab: true });
}
"#,
    )]);
    let player = FakePlayer::default();
    let finished = start(
        &folder,
        "main.js",
        Limits {
            logout_grace: Duration::from_millis(150),
            ..Limits::default()
        },
        player.answering(|_, _| None),
    )
    .finish();
    assert_eq!(
        player.seen(),
        [Seen::Call(1, Request::Auth(A::Logout)), Seen::Ended]
    );
    assert!(failure(&finished.outcome).0.contains("logout"));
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
    use crate::scripting::feeds::Request as F;
    let folder = Folder::new(&[(
        "main.ts",
        r#"import { Effect } from "effect";
import { Auth, Events } from "mira";

export default function* () {
  yield* Events.on({ type: "logout" }, function* () {});
  try {
    yield* Effect.never.pipe(Effect.ensuring(Effect.ignoreCause(Auth.logout())));
  } finally {
    console.log("cleanup");
  }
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
    while player.held.lock().unwrap().is_empty() {
        assert!(Instant::now() < deadline, "the listener started");
        std::thread::sleep(Duration::from_millis(5));
    }
    started.run.refuse_game_calls();
    started.run.stop();
    let finished = started.finish();
    assert_eq!(finished.outcome, Outcome::Stopped);
    let [cleanup, error] = finished.logs.as_slice() else {
        panic!("logs were {:?}", finished.logs);
    };
    assert_eq!(cleanup, "cleanup");
    assert!(
        error.starts_with("error: the player has stopped"),
        "{error}"
    );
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
        Limits {
            stop_grace: Duration::from_millis(150),
            ..Limits::default()
        },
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
            ScriptExecution {
                launch: Launch {
                    entry: folder.0.join("main.js"),
                    inputs: Supplied::Values(Values::new()),
                },
                packages: folder.0.join("packages"),
                limits: Limits::default(),
                log: Box::new(move |_, _| {
                    entered.send(()).unwrap();
                    stalled.recv_timeout(Duration::from_secs(5)).unwrap();
                }),
                player: Box::new(drop),
                dialogs: Box::new(drop),
            },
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
fn a_run_publishes_whether_shutdown_ended_it() {
    let folder = Folder::new(&[
        (
            "waits.js",
            r#"import { Effect } from "effect";
export default function* () { console.log("ready"); yield* Effect.never; }
"#,
        ),
        ("done.js", "export default function* () {}\n"),
    ]);
    let waiting = start(&folder, "waits.js", Limits::default(), Box::new(drop));
    let deadline = Instant::now() + Duration::from_secs(5);
    while waiting.logs.lock().unwrap().is_empty() {
        assert!(Instant::now() < deadline, "the script started");
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(waiting.run.terminal().get(), None);
    assert_eq!(
        waiting.shut_down(),
        RunTerminal {
            outcome: Outcome::Stopped,
            shutdown: true
        }
    );

    let done = start(&folder, "done.js", Limits::default(), Box::new(drop));
    let outcome = done.outcome.recv_timeout(Duration::from_secs(5));
    assert_eq!(outcome, Ok(Outcome::Completed));
    assert_eq!(
        done.shut_down(),
        RunTerminal {
            outcome: Outcome::Completed,
            shutdown: false
        }
    );
}

#[test]
fn a_shutdown_during_an_abort_listener_keeps_the_script_completed() {
    let folder = Folder::new(&[(
        "main.ts",
        r#"import { Effect } from "effect";
import { Script } from "mira";

export default function* () {
  Script.signal.addEventListener("abort", () => {
    console.log("listening");
    for (;;) {}
  });
  yield* Effect.void;
}
"#,
    )]);
    let limits = Limits {
        turn: Duration::from_secs(60),
        ..Limits::default()
    };
    let started = start(&folder, "main.ts", limits, Box::new(drop));
    let deadline = Instant::now() + Duration::from_secs(5);
    while started.logs.lock().unwrap().is_empty() {
        assert!(Instant::now() < deadline, "the listener started");
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(
        started.shut_down(),
        RunTerminal {
            outcome: Outcome::Completed,
            shutdown: false
        }
    );
}

#[test]
fn a_shutdown_during_a_trailing_microtask_keeps_the_outcome_the_script_reached() {
    for (body, expected) in [
        ("", Outcome::Completed),
        (
            "yield* Script.exit();",
            Outcome::Exited {
                logout: false,
                close_tab: false,
            },
        ),
        ("yield* Effect.interrupt;", Outcome::Stopped),
    ] {
        let folder = Folder::new(&[(
            "main.ts",
            &format!(
                r#"import {{ Effect }} from "effect";
import {{ Script }} from "mira";

export default function* () {{
  Script.signal.addEventListener("abort", () => {{
    Promise.resolve().then(() => {{
      console.log("trailing");
      for (;;) {{}}
    }});
  }});
  yield* Effect.void;
  {body}
}}
"#
            ),
        )]);
        let limits = Limits {
            turn: Duration::from_secs(60),
            ..Limits::default()
        };
        let started = start(&folder, "main.ts", limits, Box::new(drop));
        let deadline = Instant::now() + Duration::from_secs(5);
        while started.logs.lock().unwrap().is_empty() {
            assert!(Instant::now() < deadline, "the microtask started");
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(
            started.shut_down(),
            RunTerminal {
                outcome: expected,
                shutdown: false
            },
            "{body}"
        );
    }
}

#[test]
fn an_error_the_script_raised_survives_a_shutdown_at_the_same_moment() {
    let folder = Folder::new(&[(
        "main.js",
        r#"console.log("ready"); throw new Error("broken");"#,
    )]);
    let (entered, ready) = mpsc::channel();
    let (resume, stalled) = mpsc::channel::<()>();
    let (run, _, worker) = Run::start(
        ScriptExecution {
            launch: Launch {
                entry: folder.0.join("main.js"),
                inputs: Supplied::Values(Values::new()),
            },
            packages: folder.0.join("packages"),
            limits: Limits::default(),
            log: Box::new(move |_, _| {
                entered.send(()).unwrap();
                let _ = stalled.recv_timeout(Duration::from_secs(5));
            }),
            player: Box::new(drop),
            dialogs: Box::new(drop),
        },
        drop,
    )
    .unwrap();
    ready.recv_timeout(Duration::from_secs(5)).unwrap();
    let terminal = run.terminal();
    drop(run);
    drop(resume);
    futures::executor::block_on(worker.join());
    let ended = terminal.get().unwrap();
    assert!(ended.shutdown);
    assert_eq!(failure(&ended.outcome).0, "broken");
}

#[test]
fn a_shutdown_during_exit_cleanup_reports_the_requested_exit() {
    for (request, logout, close_tab) in [
        ("{}", false, false),
        ("{ logout: true }", true, false),
        ("{ closeTab: true }", false, true),
    ] {
        let folder = Folder::new(&[(
            "main.ts",
            &format!(
                r#"import {{ Effect }} from "effect";
import {{ Auth, Script }} from "mira";

export default function* () {{
  yield* Script.exit({request}).pipe(Effect.ensuring(Auth.isLoggedIn()));
}}
"#
            ),
        )]);
        let player = FakePlayer::default();
        let started = start(
            &folder,
            "main.ts",
            Limits::default(),
            player.answering(|_, _| None),
        );
        let deadline = Instant::now() + Duration::from_secs(5);
        while player.held.lock().unwrap().is_empty() {
            assert!(Instant::now() < deadline, "cleanup started");
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(
            started.shut_down(),
            RunTerminal {
                outcome: Outcome::Exited { logout, close_tab },
                shutdown: true
            }
        );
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
            Some(Err(BridgeError::Threw {
                callback,
                message: "boom".into(),
            }
            .into()))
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
            Some(Err(BridgeError::Threw {
                callback: "army.sync",
                message: "boom".into(),
            }
            .into()))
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

#[test]
fn cleanup_refuses_background_work_before_registering_with_the_player() {
    let player = FakePlayer::default();
    let finished = start(
        &Folder::new(&[(
            "main.ts",
            r#"import { Army, Events, Packets, Player, Script, Session } from "mira";

export default function* () {
  try {
    yield* Script.exit();
  } finally {
    for (const start of [
      () => Player.follow("Leader"),
      () => Army.takeTurns("turns", { players: [1], turn: function* () {} }),
      () => Army.loopTaunt([[{ target: "Boss", players: [1], on: "focus" }]]),
      () => Events.on({ type: "message" }, function* () {}),
      () => Packets.on({}, function* () {}),
      () => Session.on("Leader", function* () {}),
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
    assert_eq!(finished.logs, ["true"; 6]);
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
