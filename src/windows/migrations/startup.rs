use std::{path::PathBuf, time::Duration};

use gpui::{App, AppContext as _, AsyncApp, Entity, Global, Task};

use super::{Choice, Counts, State, close, open};
use crate::{
    accounts::AccountsStore,
    schedules::{self, ScheduleDriver},
    script_inputs::{RecoveryProblem, ScriptInputStore},
    windows,
};

const SHOW_AFTER: Duration = Duration::from_millis(300);
const PROGRESS_INTERVAL: Duration = Duration::from_millis(33);

struct MigrationState(Option<Entity<State>>);

impl Global for MigrationState {}

pub(crate) struct Stores {
    pub(crate) inputs: ScriptInputStore,
    pub(crate) accounts: AccountsStore,
    pub(crate) schedules: ScheduleDriver,
}

pub(crate) fn reopen(cx: &mut App) {
    match cx.try_global::<MigrationState>() {
        Some(MigrationState(Some(state))) => open(&state.clone(), cx).detach(),
        Some(MigrationState(None)) => {}
        None => windows::open_launch_window(cx).detach(),
    }
}

pub(crate) fn start(
    data: PathBuf,
    folder: PathBuf,
    launch: impl FnOnce(Stores, &mut App) -> Task<bool> + 'static,
    cx: &mut App,
) {
    cx.set_global(MigrationState(None));
    let task = cx.spawn(async move |cx| {
        let inputs = open_inputs(data.join("script-inputs.json"), folder, None, cx).await;
        let (accounts, schedules) = cx
            .background_spawn(async move { schedules::load_with_accounts(&data) })
            .await;
        let launched = cx.update(|cx| {
            if inputs.open_error().is_none() {
                cx.global_mut::<MigrationState>().0 = None;
                close(cx);
            }
            let stores = Stores {
                inputs,
                accounts: AccountsStore::from_loaded(accounts),
                schedules: ScheduleDriver::from_loaded(schedules, cx),
            };
            launch(stores, cx)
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

async fn open_inputs(
    legacy: PathBuf,
    folder: PathBuf,
    state: Option<Entity<State>>,
    cx: &mut AsyncApp,
) -> ScriptInputStore {
    let (send, updates) = async_channel::bounded(1);
    let job = cx.background_spawn(async move {
        let _span = tracing::info_span!("migration", step = "script-inputs-v1").entered();
        ScriptInputStore::open_with_progress(legacy, folder, move |completed, total| {
            let _ = send.force_send(Counts { completed, total });
        })
    });
    show_progress(job, updates, state, cx).await
}

fn working(counts: Option<Counts>) -> State {
    State::Working {
        step: "Restoring your saved inputs".into(),
        counts,
    }
}

async fn show_progress<T: Unpin + 'static>(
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
            let next = working(Some(updates.try_recv().unwrap_or(first)));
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
                    working(None)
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
    use std::{cell::Cell, fs, path::Path, rc::Rc};

    use gpui::{TestAppContext, VisualTestContext};

    use super::*;
    use crate::{
        data_file, script_inputs,
        windows::migrations::{MigrationWindow, window_size},
    };

    fn launch(stores: Stores, cx: &mut App) -> Task<bool> {
        script_inputs::install(stores.inputs, cx);
        stores.accounts.install(cx);
        cx.set_global(stores.schedules);
        Task::ready(true)
    }

    fn startup(data: &Path) -> TestAppContext {
        let cx = TestAppContext::single();
        cx.update(|cx| {
            mira_ui::init(cx);
            start(data.to_owned(), data.join("inputs"), launch, cx);
        });
        cx.run_until_parked();
        cx
    }

    fn fixture(release: &str) -> tempfile::TempDir {
        let fixtures =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("src/windows/migrations/fixtures");
        let source = fixtures.join(release);
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path();
        fs::copy(
            fixtures.join("0.5/script-inputs.json"),
            data.join("script-inputs.json"),
        )
        .unwrap();
        for name in [
            "accounts.json",
            "schedules.json",
            "script-inputs.migration.json",
        ] {
            if source.join(name).exists() {
                fs::copy(source.join(name), data.join(name)).unwrap();
            }
        }
        if source.join("inputs").exists() {
            fs::create_dir(data.join("inputs")).unwrap();
            for entry in fs::read_dir(source.join("inputs")).unwrap() {
                let entry = entry.unwrap();
                fs::copy(entry.path(), data.join("inputs").join(entry.file_name())).unwrap();
            }
        }
        dir
    }

    #[test]
    fn unnumbered_and_numbered_setups_open_with_their_saved_inputs() {
        for release in ["0.4", "0.5"] {
            let dir = fixture(release);
            let cx = startup(dir.path());
            cx.read(|cx| {
                let setup = &AccountsStore::read(cx).setups()[0];
                let script = &setup.queue[0].script;
                assert_eq!(script_inputs::values(script, cx).unwrap()["kills"], 17);
                let planned = schedules::planned(setup.id(), cx);
                if release == "0.4" {
                    assert!(planned.is_none());
                } else {
                    assert_eq!(planned.unwrap().trigger.at.to_string(), "03:00:00");
                }
            });
            cx.quit();
        }
    }

    #[test]
    fn split_setups_keep_their_presets_and_schedule_history_across_restarts() {
        let dir = fixture("0.6");
        let data = dir.path();
        let check = || {
            let cx = startup(data);
            cx.read(|cx| {
                let setups = AccountsStore::read(cx).setups();
                assert_eq!(setups.len(), 2);
                let step = &setups[1].queue[0];
                let inputs = script_inputs::inputs(&step.script, cx).unwrap();
                assert_eq!(inputs.current["kills"], 20);
                let selected = inputs.selected().unwrap();
                assert_eq!(Some(selected.id), step.preset);
                assert_eq!(selected.values["kills"], 30);
                for setup in setups {
                    let planned = schedules::planned(setup.id(), cx).unwrap();
                    assert_eq!(planned.last.unwrap().result, schedules::RunResult::Started);
                }
            });
            cx.quit();
            [
                "accounts.json",
                "schedules.json",
                "script-inputs.migration.json",
            ]
            .map(|file| fs::read(data.join(file)).unwrap())
        };
        let first = check();
        let schedules: serde_json::Value = serde_json::from_slice(&first[1]).unwrap();
        let entries = schedules["setups"].as_object().unwrap();
        assert_eq!(entries.len(), 2);
        assert!(
            entries
                .values()
                .all(|entry| entry["trigger"]["at"].is_string())
        );
        assert_eq!(check(), first);
    }

    #[test]
    fn a_locked_conversion_keeps_its_schedule_and_retries_the_save() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("schedules.json");
        let old = include_str!("fixtures/0.6/schedules.json")
            .replace("\"7\"", "\"00000000-0000-4000-8000-000000000001\"");
        fs::write(&path, &old).unwrap();
        let blocked = data_file::block_replacement(&path);
        let cx = startup(dir.path());
        assert!(cx.read(schedules::unsaved).is_some());
        assert_eq!(fs::read_to_string(&path).unwrap(), old);
        drop(blocked);
        cx.executor().advance_clock(Duration::from_secs(1));
        assert!(cx.read(schedules::unsaved).is_none());
        let saved: serde_json::Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
        assert!(
            saved["setups"]["00000000-0000-4000-8000-000000000001"]["trigger"]["at"].is_string()
        );
        cx.quit();
    }

    #[test]
    fn retry_leaves_newer_accounts_and_input_records_untouched() {
        let dir = fixture("0.5");
        let accounts = dir.path().join("accounts.json");
        let record = dir.path().join("script-inputs.migration.json");
        let future_accounts = r#"{"version":3,"accounts":[],"setups":[]}"#;
        let future_record = r#"{"version":2,"entries":[]}"#;
        fs::write(&accounts, future_accounts).unwrap();
        fs::write(&record, future_record).unwrap();
        let mut cx = startup(dir.path());
        let [failure] = cx.windows().try_into().unwrap();
        cx.simulate_keystrokes(failure, "enter");
        cx.run_until_parked();
        cx.update(|cx| {
            assert!(AccountsStore::save_setup(None, "New setup", |_| {}, cx).is_err());
            assert!(matches!(
                cx.global::<ScriptInputStore>().open_error(),
                Some(RecoveryProblem::Unsupported)
            ));
        });
        cx.quit();
        assert_eq!(fs::read_to_string(accounts).unwrap(), future_accounts);
        assert_eq!(fs::read_to_string(record).unwrap(), future_record);
        assert!(
            fs::read_dir(dir.path().join("inputs"))
                .unwrap()
                .next()
                .is_none()
        );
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
                start(dir.path().to_owned(), dir.path().join("inputs"), launch, cx);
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
                dir.path().to_owned(),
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
                show_progress(job, updates, None, cx).await;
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
                dir.path().to_owned(),
                dir.path().join("inputs"),
                move |stores, cx| {
                    assert!(stores.inputs.open_error().is_some());
                    launches.set(launches.get() + 1);
                    launch(stores, cx)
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
            start(dir.path().to_owned(), dir.path().join("inputs"), launch, cx);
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
