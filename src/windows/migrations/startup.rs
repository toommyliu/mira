use std::{path::PathBuf, time::Duration};

use gpui::{App, AppContext as _, AsyncApp, Entity, Global, Task};

use super::{Choice, Counts, State, close, open};
use crate::{
    script_inputs::{RecoveryProblem, ScriptInputStore},
    windows,
};

const SHOW_AFTER: Duration = Duration::from_millis(300);
const PROGRESS_INTERVAL: Duration = Duration::from_millis(33);

struct MigrationState(Option<Entity<State>>);

impl Global for MigrationState {}

pub(crate) fn reopen(cx: &mut App) {
    match cx.try_global::<MigrationState>() {
        Some(MigrationState(Some(state))) => open(&state.clone(), cx).detach(),
        Some(MigrationState(None)) => {}
        None => windows::open_launch_window(cx).detach(),
    }
}

pub(crate) fn start(
    legacy: PathBuf,
    folder: PathBuf,
    launch: impl FnOnce(ScriptInputStore, &mut App) -> Task<bool> + 'static,
    cx: &mut App,
) {
    cx.set_global(MigrationState(None));
    let task = cx.spawn(async move |cx| {
        let store = open_inputs(legacy, folder, None, cx).await;
        let launched = cx.update(|cx| {
            if store.open_error().is_none() {
                cx.global_mut::<MigrationState>().0 = None;
                close(cx);
            }
            launch(store, cx)
        });
        let opened = launched.await;
        cx.update(|cx| {
            let MigrationState(progress) = cx.remove_global::<MigrationState>();
            if !opened {
                cx.quit();
            } else if let Some(problem) = cx.global::<ScriptInputStore>().open_error() {
                show_failure(progress, problem_state(problem), cx);
            } else if progress.is_some() {
                close(cx);
            }
        });
    });
    let mut task = Some(task);
    cx.on_app_quit(move |_| {
        drop(task.take());
        async {}
    })
    .detach();
}

struct Step {
    id: &'static str,
    label: &'static str,
}

const INPUTS: Step = Step {
    id: "script-inputs-v1",
    label: "Restoring your saved inputs",
};

async fn open_inputs(
    legacy: PathBuf,
    folder: PathBuf,
    state: Option<Entity<State>>,
    cx: &mut AsyncApp,
) -> ScriptInputStore {
    let (send, updates) = async_channel::bounded(1);
    let job = cx.background_spawn(async move {
        let _span = tracing::info_span!("migration", step = INPUTS.id).entered();
        ScriptInputStore::open_with_progress(legacy, folder, move |completed, total| {
            let _ = send.force_send(Counts { completed, total });
        })
    });
    INPUTS.run(job, updates, state, cx).await
}

impl Step {
    fn working(&self, counts: Option<Counts>) -> State {
        State::Working {
            step: self.label.into(),
            counts,
        }
    }

    async fn run<T: Unpin + 'static>(
        &self,
        mut job: Task<T>,
        updates: async_channel::Receiver<Counts>,
        mut state: Option<Entity<State>>,
        cx: &mut AsyncApp,
    ) -> T {
        let progress = async {
            while let Ok(first) = updates.recv().await {
                let delay = if state.is_some() {
                    PROGRESS_INTERVAL
                } else {
                    SHOW_AFTER
                };
                cx.background_executor().timer(delay).await;
                let next = self.working(Some(updates.try_recv().unwrap_or(first)));
                cx.update(|cx| {
                    if let Some(state) = &state {
                        state.write(cx, next);
                    } else {
                        let shown = cx.new(|_| next);
                        cx.global_mut::<MigrationState>().0 = Some(shown.clone());
                        open(&shown, cx).detach();
                        cx.activate(true);
                        state = Some(shown);
                    }
                });
            }
        };
        tokio::select! {
            biased;
            result = &mut job => result,
            () = progress => job.await,
        }
    }
}

fn problem_state(problem: &RecoveryProblem) -> State {
    let title = match problem {
        RecoveryProblem::Corrupt(_) => "Damaged saved script inputs",
        RecoveryProblem::Unsupported => "Newer script input format",
        RecoveryProblem::Record(_) => "Damaged migration record",
        RecoveryProblem::Io(_) | RecoveryProblem::Adoption(_, _) => {
            "Saved script inputs unavailable"
        }
    };
    let message = match problem {
        RecoveryProblem::Unsupported => "Schedules are paused until Mira is updated.",
        _ => "Schedules are paused until saved inputs load.",
    };
    State::Failed {
        title: title.into(),
        message: message.into(),
        details: problem.to_string().into(),
    }
}

fn show_failure(progress: Option<Entity<State>>, failure: State, cx: &mut App) {
    let state = if let Some(state) = progress {
        state.write(cx, failure);
        state
    } else {
        cx.new(|_| failure)
    };
    state.update(cx, |_, cx| {
        cx.observe_global::<ScriptInputStore>(|state, cx| {
            let store = cx.global::<ScriptInputStore>();
            if let Some(problem) = store.open_error() {
                *state = if store.recovering() {
                    INPUTS.working(None)
                } else {
                    problem_state(problem)
                };
                cx.notify();
            } else {
                close(cx);
            }
        })
        .detach();
    });
    cx.subscribe(&state, |state, choice, cx| match choice {
        Choice::Continue => cx.defer(close),
        Choice::Retry => {
            let Some((legacy, folder)) = ScriptInputStore::begin_retry(cx) else {
                return;
            };
            cx.spawn(async move |cx| {
                let store = open_inputs(legacy, folder, Some(state), cx).await;
                cx.update(|cx| ScriptInputStore::finish_retry(store, cx));
            })
            .detach();
        }
    })
    .detach();
    open(&state, cx).detach();
}

#[cfg(test)]
mod tests {
    use std::{cell::Cell, fs, rc::Rc};

    use gpui::{TestAppContext, VisualTestContext};

    use super::*;
    use crate::{
        script_inputs,
        windows::migrations::{MigrationWindow, window_size},
    };

    fn launch(inputs: ScriptInputStore, cx: &mut App) -> Task<bool> {
        script_inputs::install(inputs, cx);
        Task::ready(true)
    }

    #[test]
    fn fresh_fast_and_already_imported_launches_skip_progress() {
        let dir = tempfile::tempdir().unwrap();
        let legacy = dir.path().join("script-inputs.json");
        let script = dir.path().join("hunt.ts");
        for expected in [None, Some(17), Some(17)] {
            let cx = TestAppContext::single();
            cx.update(|cx| {
                mira_ui::init(cx);
                cx.on_window_closed(|_, _| panic!("unexpected startup window"))
                    .detach();
                start(legacy.clone(), dir.path().join("inputs"), launch, cx);
            });
            cx.run_until_parked();
            cx.executor().advance_clock(Duration::from_secs(1));
            assert!(cx.windows().is_empty());
            let values = cx.read(|cx| script_inputs::values(&script, cx).unwrap());
            assert_eq!(values.get("kills").and_then(|v| v.as_u64()), expected);
            cx.quit();
            if expected.is_none() {
                fs::write(
                    &legacy,
                    serde_json::json!({(script.to_str().unwrap()): {"kills": 17}}).to_string(),
                )
                .unwrap();
            }
        }
    }

    #[test]
    fn quitting_during_startup_cancels_the_launch() {
        let dir = tempfile::tempdir().unwrap();
        let cx = TestAppContext::single();
        cx.update(|cx| {
            start(
                dir.path().join("script-inputs.json"),
                dir.path().join("inputs"),
                |_, _| panic!("launched after shutdown"),
                cx,
            );
        });
        cx.quit();
        cx.run_until_parked();
    }

    #[gpui::test]
    fn progress_waits_for_real_work_and_survives_closing_the_window(cx: &mut TestAppContext) {
        let (send, updates) = async_channel::bounded(1);
        let (finish, done) = futures::channel::oneshot::channel();
        cx.update(|cx| {
            mira_ui::init(cx);
            windows::bind_keys(cx);
            cx.set_global(MigrationState(None));
            let job = cx.background_spawn(async move { done.await.unwrap() });
            cx.spawn(async move |cx| {
                INPUTS.run(job, updates, None, cx).await;
                cx.update(close);
            })
            .detach();
        });
        cx.run_until_parked();
        cx.executor().advance_clock(Duration::from_secs(1));
        cx.update(reopen);
        assert!(cx.windows().is_empty());
        let report = |completed| {
            send.force_send(Counts {
                completed,
                total: 500,
            })
            .ok()
            .unwrap();
        };
        report(0);
        cx.run_until_parked();
        cx.executor().advance_clock(Duration::from_millis(299));
        for completed in 1..=427 {
            report(completed);
        }
        assert!(cx.windows().is_empty());
        cx.executor().advance_clock(Duration::from_millis(1));
        cx.run_until_parked();
        let [first] = cx.windows().try_into().unwrap();
        let mut window = VisualTestContext::from_window(first, cx);
        window.simulate_accessibility_activation();
        window.run_until_parked();
        assert!(
            window
                .update(|window, _| window.debug_a11y_tree_json())
                .unwrap()
                .contains("427 of 500")
        );
        window.simulate_keystrokes("cmd-w");
        cx.run_until_parked();
        report(500);
        cx.run_until_parked();
        cx.executor().advance_clock(Duration::from_millis(50));
        assert!(cx.windows().is_empty());
        cx.update(reopen);
        cx.update(reopen);
        cx.run_until_parked();
        let [second] = cx.windows().try_into().unwrap();
        assert_ne!(first, second);
        let mut window = VisualTestContext::from_window(second, cx);
        window.simulate_accessibility_activation();
        window.run_until_parked();
        assert!(
            window
                .update(|window, _| window.debug_a11y_tree_json())
                .unwrap()
                .contains("500 of 500")
        );
        finish.send(()).unwrap();
        cx.run_until_parked();
        assert!(cx.windows().is_empty());
    }

    #[gpui::test]
    fn failed_import_launches_once_and_retry_preserves_the_original(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let legacy = dir.path().join("script-inputs.json");
        let script = dir.path().join("hunt.ts");
        fs::write(&legacy, "{").unwrap();
        let launches = Rc::new(Cell::new(0));
        cx.update(|cx| {
            mira_ui::init(cx);
            let launches = launches.clone();
            start(
                legacy.clone(),
                dir.path().join("inputs"),
                move |inputs, cx| {
                    assert!(inputs.open_error().is_some());
                    launches.set(launches.get() + 1);
                    launch(inputs, cx)
                },
                cx,
            );
        });
        cx.run_until_parked();
        assert_eq!(launches.get(), 1);
        let [failure] = cx.windows().try_into().unwrap();
        cx.simulate_keystrokes(failure, "enter");
        cx.run_until_parked();
        assert_eq!(fs::read_to_string(&legacy).unwrap(), "{");
        assert_eq!(cx.windows(), [failure]);
        assert!(cx.read(|cx| script_inputs::values(&script, cx).is_err()));
        fs::write(
            &legacy,
            serde_json::json!({(script.to_str().unwrap()): {"kills": 17}}).to_string(),
        )
        .unwrap();
        cx.simulate_keystrokes(failure, "enter");
        cx.run_until_parked();
        assert_eq!(
            cx.read(|cx| script_inputs::values(&script, cx).unwrap()["kills"].clone()),
            17
        );
        assert!(cx.windows().is_empty());
        assert_eq!(launches.get(), 1);
    }

    #[gpui::test]
    fn continue_leaves_inputs_unavailable_until_scripts_recovers_them(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let legacy = dir.path().join("script-inputs.json");
        let script = dir.path().join("hunt.ts");
        fs::write(&legacy, "{").unwrap();
        cx.update(|cx| {
            mira_ui::init(cx);
            start(legacy.clone(), dir.path().join("inputs"), launch, cx);
        });
        cx.run_until_parked();
        let [failure] = cx.windows().try_into().unwrap();
        let mut window = VisualTestContext::from_window(failure, cx);
        window.update(|window, _| window.activate_window());
        for key in ["tab", "tab", "space"] {
            window.simulate_keystrokes(key);
            window.simulate_event(gpui::KeyUpEvent {
                keystroke: gpui::Keystroke::parse(key).unwrap(),
            });
            window.run_until_parked();
        }
        assert!(cx.windows().is_empty());
        assert!(cx.read(|cx| script_inputs::values(&script, cx).is_err()));
        fs::write(&legacy, "{}").unwrap();
        cx.update(|cx| script_inputs::Recovery::shown(&script, cx).run(&script, cx));
        cx.run_until_parked();
        assert!(cx.read(|cx| script_inputs::values(&script, cx).is_ok()));
    }

    #[test]
    fn snapshot_startup_migration_failure() {
        mira_ui::snapshot("startup-inputs-unavailable", window_size(), |_, cx| {
            let record = PathBuf::from(
                "/Users/long-account-name/Library/Application Support/Mira/script-inputs.migration.json",
            );
            let state = cx.new(|_| problem_state(&RecoveryProblem::Record(record)));
            cx.new(|cx| MigrationWindow::new(state, cx))
        });
    }
}
