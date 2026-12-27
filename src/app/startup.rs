use std::path::PathBuf;

use gpui::{App, AppContext as _, Global, Task};

use crate::{
    accounts::{self, AccountsStore},
    schedules::{ScheduleDriver, ScheduleStore},
    script_inputs::{self, ScriptInputStore},
    windows,
};

struct Starting;

impl Global for Starting {}

pub(super) fn reopen(cx: &mut App) {
    if !cx.has_global::<Starting>() {
        windows::open_launch_window(cx).detach();
    }
}

pub(super) fn start(
    data: PathBuf,
    inputs: PathBuf,
    launch: impl FnOnce(ScheduleDriver, &mut App) -> Task<bool> + 'static,
    cx: &mut App,
) {
    cx.set_global(Starting);
    let task = cx.spawn(async move |cx| {
        let (inputs, accounts, schedules) = cx
            .background_spawn(async move {
                (
                    ScriptInputStore::open(inputs),
                    accounts::load(data.join("accounts.json")),
                    ScheduleStore::open(data.join("schedules.json")),
                )
            })
            .await;
        let opened = cx
            .update(|cx| {
                script_inputs::install(inputs, cx);
                AccountsStore::from_loaded(accounts).install(cx);
                launch(ScheduleDriver::new(schedules, chrono::Utc::now), cx)
            })
            .await;
        cx.update(|cx| {
            cx.remove_global::<Starting>();
            if !opened {
                cx.quit();
            } else if let Some(details) = cx.global::<ScriptInputStore>().open_error_details() {
                windows::startup::show_failure(details, cx);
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

#[cfg(test)]
mod tests {
    use std::{cell::Cell, fs, rc::Rc};

    use gpui::{TestAppContext, VisualTestContext};

    use super::*;
    use crate::test_support::press;

    fn launch(schedules: ScheduleDriver, cx: &mut App) -> Task<bool> {
        cx.set_global(schedules);
        Task::ready(true)
    }

    #[test]
    fn startup_opens_without_a_prompt_with_or_without_saved_inputs() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("inputs");
        let script = dir.path().join("hunt.ts");
        for expected in [None, Some(17)] {
            let cx = TestAppContext::single();
            cx.update(|cx| {
                mira_ui::init(cx);
                start(dir.path().to_owned(), folder.clone(), launch, cx);
                reopen(cx);
            });
            cx.run_until_parked();
            assert!(cx.windows().is_empty());
            let values = cx.read(|cx| script_inputs::values(&script, cx).unwrap());
            assert_eq!(values.get("kills").and_then(|v| v.as_u64()), expected);
            cx.quit();
            if expected.is_none() {
                script_inputs::write_inputs(&folder, &script, serde_json::json!({"kills": 17}));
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
    fn startup_launches_once_and_retry_reads_the_repaired_folder(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("inputs");
        let script = dir.path().join("hunt.ts");
        fs::write(&folder, "{").unwrap();
        let launches = Rc::new(Cell::new(0));
        cx.update(|cx| {
            mira_ui::init(cx);
            let launches = launches.clone();
            start(
                dir.path().to_owned(),
                dir.path().join("inputs"),
                move |schedules, cx| {
                    assert!(cx.global::<ScriptInputStore>().open_error().is_some());
                    launches.set(launches.get() + 1);
                    launch(schedules, cx)
                },
                cx,
            );
        });
        cx.run_until_parked();
        assert_eq!(launches.get(), 1);
        let [failure] = cx.windows().try_into().unwrap();
        cx.simulate_keystrokes(failure, "enter");
        cx.run_until_parked();
        assert_eq!(fs::read_to_string(&folder).unwrap(), "{");
        assert_eq!(cx.windows(), [failure]);
        assert!(cx.read(|cx| script_inputs::values(&script, cx).is_err()));
        fs::remove_file(&folder).unwrap();
        script_inputs::write_inputs(&folder, &script, serde_json::json!({"kills": 17}));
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
        let folder = dir.path().join("inputs");
        let script = dir.path().join("hunt.ts");
        fs::write(&folder, "{").unwrap();
        cx.update(|cx| {
            mira_ui::init(cx);
            start(dir.path().to_owned(), dir.path().join("inputs"), launch, cx);
        });
        cx.run_until_parked();
        let [failure] = cx.windows().try_into().unwrap();
        let mut window = VisualTestContext::from_window(failure, cx);
        window.update(|window, _| window.activate_window());
        press(&mut window, "tab tab space");
        assert!(cx.windows().is_empty());
        assert!(cx.read(|cx| script_inputs::values(&script, cx).is_err()));
        fs::remove_file(&folder).unwrap();
        cx.update(ScriptInputStore::retry);
        cx.run_until_parked();
        assert!(cx.read(|cx| script_inputs::values(&script, cx).is_ok()));
    }
}
