use super::*;
use crate::{data_file::FileRevision, schedules::ScheduleTrigger, windows::clock::Hours};
use schedule::{Part, last_text, next_text, schedule_text};

#[test]
fn a_schedule_records_that_a_script_is_broken_or_needs_inputs_and_starts_nothing() {
    for (name, source, result) in [
        ("broken", BROKEN, "scriptBroken"),
        ("needs-inputs", NEEDS_KILLS, "needsInputs"),
    ] {
        let mut cx = gpui::TestAppContext::single();
        let scheduled = open_with_due_schedules(&format!("unready-{name}"), &mut cx);
        std::fs::write(&scheduled.warlord, source).unwrap();
        assert_warlord_farm_never_starts(&scheduled, &mut cx);
        assert_eq!(
            scheduled.saved(scheduled.farm, "last"),
            serde_json::json!({ "at": "2026-12-10T05:02:00Z", "result": result })
        );
        cx.quit();
        std::fs::remove_dir_all(&scheduled.dir).unwrap();
    }
}

#[test]
fn unavailable_dotnet_blocks_scheduled_manager_and_remote_starts() {
    use std::{env, fs, process::Command, thread};

    // Skua's runtime and home are process-wide.
    const CHILD: &str = "MIRA_TEST_SETUP_DOTNET";
    if env::var_os(CHILD).is_none() {
        let status = Command::new(env::current_exe().unwrap())
            .args(["--exact", thread::current().name().unwrap()])
            .env(CHILD, "1")
            .status()
            .unwrap();
        assert!(status.success());
        return;
    }

    let mut cx = gpui::TestAppContext::single();
    let scheduled = open_with_due_schedules("dotnet", &mut cx);
    let dir = &scheduled.dir;
    let resources = dir.join("Resources");
    crate::scripting::fake_skua_runner(&resources, "#!/bin/sh\nexit 150\n");
    crate::scripting::init_skua_runner(
        crate::packages::dotnet::init(
            &resources,
            dir.join("private"),
            Default::default(),
            Default::default(),
        ),
        dir.clone(),
        dir.join("packages"),
        dir.join("cache"),
    );
    let runtime = dir.join("private");
    let saved = dir.join("saved-runtime");
    fs::rename(&runtime, &saved).unwrap();
    fs::write(&runtime, "blocked").unwrap();
    cx.update(|cx| {
        crate::windows::dotnet::init(cx);
        cx.set_reduce_motion(true);
    });
    let script = dir.join("Farm.cs");
    fs::write(&script, "public class Farm {}").unwrap();
    let farm = scheduled.farm;
    scheduled.save_setups(&[(farm, "Warlord farm", &script, &["main", "alt2"])]);
    cx.update(crate::accounts::AccountsStore::reload);
    assert_warlord_farm_never_starts(&scheduled, &mut cx);
    assert_eq!(scheduled.saved(farm, "through"), "2026-12-10T05:02:00Z");
    assert_eq!(scheduled.saved(farm, "last")["result"], "dotnetUnavailable");

    let handle = cx.add_window(|window, cx| {
        window.activate_window();
        let mut manager = Manager::new(cx);
        manager.dotnet = Some(crate::windows::dotnet::Notice::watch(
            window,
            cx,
            |manager| &mut manager.dotnet,
        ));
        manager
    });
    let manager = cx.update(|cx| handle.entity(cx).unwrap());
    let mut window = gpui::VisualTestContext::from_window(handle.into(), &cx);
    window.simulate_accessibility_activation();
    let launch = |setup: bool, cx: &mut gpui::TestAppContext| {
        manager.update(cx, |manager, cx| {
            if setup {
                manager.start_setup(farm, Conflicts::Ask, cx);
            } else {
                manager.run(accounts(cx, &["alt2"]), script.clone(), cx);
            }
        });
        assert_warlord_farm_never_starts(&scheduled, cx);
    };
    for setup in [true, false] {
        launch(setup, &mut cx);
        window.executor().advance_clock(Duration::from_secs(1));
        window.run_until_parked();
        assert!(
            accessibility_tree(&mut window)
                .to_string()
                .contains("Try again")
        );
        assert_eq!(notice(&manager, &mut window), None);
    }
    let host = dir.join("Resources/skua/Mira.Skua.dll");
    fs::rename(&host, dir.join("host")).unwrap();
    for key in ["f6", "tab", "enter"] {
        window.simulate_keystrokes(key);
        window.simulate_event(gpui::KeyUpEvent {
            keystroke: gpui::Keystroke::parse(key).unwrap(),
        });
    }
    window.run_until_parked();
    window.executor().advance_clock(Duration::from_secs(1));
    window.run_until_parked();
    let screen = accessibility_tree(&mut window).to_string();
    assert!(screen.contains("Reinstall Mira"), "{screen}");
    fs::rename(dir.join("host"), &host).unwrap();

    let focus = window.update(|window, cx| {
        let focus = manager.read(cx).focus.clone();
        window.focus(&focus, cx);
        focus
    });
    window.simulate_keystrokes("f6");
    assert!(!window.update(|window, _| focus.is_focused(window)));
    manager.update(&mut cx, |manager, cx| manager.refuse("Unrelated error", cx));
    fs::remove_file(&runtime).unwrap();
    fs::rename(&saved, &runtime).unwrap();
    futures::executor::block_on(crate::packages::dotnet::install_for_skua()).unwrap();
    window.executor().advance_clock(Duration::from_secs(1));
    assert_warlord_farm_never_starts(&scheduled, &mut cx);
    let screen = accessibility_tree(&mut window).to_string();
    assert!(!screen.contains("Try again"));
    assert!(screen.contains("Unrelated error"));
    assert!(window.update(|window, _| focus.is_focused(window)));

    // A later C# script can restore the runtime before Manager receives the first failure.
    manager.update(&mut cx, |manager, cx| {
        manager.runtime_failed(
            crate::scripting::RuntimeFailure::Setup("Offline".into()),
            None,
            cx,
        );
    });
    assert!(
        notice(&manager, &mut window)
            .unwrap()
            .contains("The launch stopped before .NET was ready")
    );
    assert_warlord_farm_never_starts(&scheduled, &mut cx);

    for setup in [true, false] {
        manager.update(&mut cx, |manager, _| manager.notice = None);
        launch(setup, &mut cx);
        let message = notice(&manager, &mut window).unwrap();
        assert!(message.contains("Mira/dotnet/"), "{message}");
    }

    let mut sent = cx.update(|cx| {
        let phone = [("Phone", "https://phone.test", 0)];
        crate::remote::fake(dir, &phone, None, None, cx);
        crate::remote::start_setup(farm, "Warlord farm", cx)
    });
    assert_warlord_farm_never_starts(&scheduled, &mut cx);
    assert_eq!(sent.reply(), Some(Err("DotnetUnavailable".into())));

    scheduled.save_setups(&[(farm, "Warlord farm", &scheduled.warlord, &["main", "alt2"])]);
    cx.update(crate::accounts::AccountsStore::reload);
    cx.update(|cx| {
        init_schedules(&scheduled.dir, fixed_now, cx);
    });
    assert_warlord_farm_never_starts(&scheduled, &mut cx);
    let last = cx.read(|cx| crate::schedules::planned(farm, cx).unwrap().last.unwrap());
    assert_eq!(last.result, crate::schedules::RunResult::DotnetUnavailable);
    cx.quit();
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_schedule_saved_as_switched_off_starts_nothing_and_shows_no_schedule() {
    let mut cx = gpui::TestAppContext::single();
    let mut off = due_schedule();
    off["enabled"] = serde_json::json!(false);
    let setups = serde_json::json!({ (schedule_key(SetupId::numbered(1))): off });
    let scheduled = open_with_schedules("switched-off", setups, &mut cx);
    let before = std::fs::read_to_string(&scheduled.schedules).unwrap();
    assert_warlord_farm_never_starts(&scheduled, &mut cx);
    assert_eq!(
        cx.read(|cx| crate::schedules::planned(scheduled.farm, cx)),
        None
    );
    assert_eq!(
        std::fs::read_to_string(&scheduled.schedules).unwrap(),
        before
    );
    cx.quit();
    std::fs::remove_dir_all(&scheduled.dir).unwrap();
}

fn edited_at_each_moment_before_its_scheduled_start(
    name: &str,
    arrange: impl Fn(&Scheduled),
    edit: impl Fn(&Scheduled, &mut gpui::App),
    check: impl Fn(&Scheduled, &mut gpui::TestAppContext),
) {
    for moment in 0.. {
        let mut cx = gpui::TestAppContext::single();
        let scheduled = open_with_due_schedules(&format!("{name}-{moment}"), &mut cx);
        arrange(&scheduled);
        cx.update(crate::accounts::AccountsStore::reload);
        scheduled.tick_until_taken(&mut cx);
        for _ in 0..moment {
            assert!(cx.executor().tick());
        }
        let started = cx.read(|cx| dispatched("alt2", cx));
        if !started {
            cx.update(|cx| {
                edit(&scheduled, cx);
                crate::accounts::AccountsStore::reload(cx);
            });
            check(&scheduled, &mut cx);
        }
        cx.quit();
        std::fs::remove_dir_all(&scheduled.dir).unwrap();
        if started {
            assert!(moment > 1);
            return;
        }
    }
}

fn retired_farm() -> SetupId {
    SetupId::numbered(2)
}

fn open_with_due_schedules(name: &str, cx: &mut gpui::TestAppContext) -> Scheduled {
    let due = [SetupId::numbered(1), retired_farm()];
    let setups = due.map(|setup| (schedule_key(setup), due_schedule()));
    let setups = serde_json::Value::Object(setups.into_iter().collect());
    open_with_schedules(name, setups, cx)
}

#[gpui::test]
fn due_schedules_wait_for_input_recovery_then_catch_up(cx: &mut gpui::TestAppContext) {
    let scheduled = open_with_due_schedules("input-recovery", cx);
    let before = std::fs::read(&scheduled.schedules).unwrap();
    let legacy = scheduled.dir.join("script-inputs.json");
    std::fs::write(&legacy, "{").unwrap();
    cx.update(|cx| crate::script_inputs::init(legacy.clone(), cx));

    assert_warlord_farm_never_starts(&scheduled, cx);
    assert_eq!(std::fs::read(&scheduled.schedules).unwrap(), before);

    struct RecoveryAlert;
    impl gpui::Render for RecoveryAlert {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl gpui::IntoElement {
            use gpui::ParentElement as _;
            gpui::div().children(crate::windows::inputs_form::global_alert(cx))
        }
    }
    let (_, recovery) = cx.add_window_view(|_, _| RecoveryAlert);
    recovery.simulate_accessibility_activation();
    recovery.run_until_parked();
    let alert = accessibility_tree(recovery).to_string();
    assert!(alert.contains("Start fresh"));
    assert!(alert.contains("missed runs start right away"));

    let (_manager, cx) = cx.add_window_view(|_, cx| Manager::new(cx));
    cx.simulate_accessibility_activation();
    cx.run_until_parked();
    let next = |cx: &mut gpui::VisualTestContext| {
        cx.read(|cx| {
            let planned = crate::schedules::planned(scheduled.farm, cx).unwrap();
            next_text(planned.next.unwrap(), crate::schedules::now(cx))
        })
    };
    let screen = accessibility_tree(cx).to_string();
    assert!(screen.contains("Schedules are paused"));
    assert!(screen.contains("Open Scripts to fix this."));
    assert!(screen.contains("missed runs start right away"));
    assert_eq!(next(cx), "Overdue");

    std::fs::write(&legacy, "{}").unwrap();
    cx.update(|_, cx| {
        crate::script_inputs::Recovery::shown(&scheduled.warlord, cx).run(&scheduled.warlord, cx);
    });
    cx.run_until_parked();
    assert!(
        !accessibility_tree(cx)
            .to_string()
            .contains("Schedules are paused")
    );
    assert!(next(cx).starts_with("Next run "));
    assert_eq!(
        scheduled.saved(scheduled.farm, "last"),
        serde_json::json!({
            "at": "2026-12-10T05:02:00Z", "result": "started"
        })
    );
    std::fs::remove_dir_all(&scheduled.dir).unwrap();
}

#[test]
fn a_schedule_records_why_a_later_step_could_not_start() {
    for (source, reason) in [
        (BROKEN, "scriptBroken"),
        (NEEDS_KILLS, "needsInputs"),
        (NEEDS_KILLS, "inputsUnreadable"),
    ] {
        let mut cx = gpui::TestAppContext::single();
        let scheduled = open_with_due_schedules(reason, &mut cx);
        let script = scheduled.dir.join("second.ts");
        std::fs::write(&script, source).unwrap();
        cx.update(|cx| {
            let edit = |setup: &mut Setup| setup.queue.push(Step::of(script));
            AccountsStore::edit_setup(scheduled.farm, edit, cx).unwrap()
        });
        if reason == "inputsUnreadable" {
            let legacy = scheduled.dir.join("script-inputs.json");
            let folder = legacy.with_extension("d");
            let script = scheduled.dir.join("second.ts");
            std::fs::write(
                &legacy,
                serde_json::json!({(script.to_str().unwrap()): {"kills": 5}}).to_string(),
            )
            .unwrap();
            cx.update(|cx| crate::script_inputs::init(legacy.clone(), cx));
            let file = std::fs::read_dir(folder)
                .unwrap()
                .next()
                .unwrap()
                .unwrap()
                .path();
            std::fs::write(file, "{").unwrap();
            cx.update(|cx| crate::script_inputs::init(legacy, cx));
        }
        assert_warlord_farm_never_starts(&scheduled, &mut cx);
        assert_eq!(scheduled.saved(scheduled.farm, "last")["result"], reason);
        cx.quit();
        std::fs::remove_dir_all(&scheduled.dir).unwrap();
    }
}

#[gpui::test]
fn a_due_schedule_starts_its_setup_with_no_manager_and_fires_again_when_next_due(
    cx: &mut gpui::TestAppContext,
) {
    let scheduled = open_with_due_schedules("scheduled", cx);
    let (dir, warlord, farm) = (
        scheduled.dir.clone(),
        scheduled.warlord.clone(),
        scheduled.farm,
    );
    let last = |setup: SetupId| scheduled.saved(setup, "last");
    let outcome = |at: &str, result: &str| serde_json::json!({ "at": at, "result": result });

    while queued("alt2", cx).is_none() {
        assert!(cx.executor().tick());
    }
    let home = cx
        .read(|cx| Client::home_window(&farm_home(&dir), cx))
        .unwrap();
    assert_eq!(queued("main", cx), Some((home, warlord.clone())));
    assert_eq!(queued("alt2", cx), Some((home, warlord)));
    cx.run_until_parked();
    assert_eq!(last(farm), outcome("2026-12-10T05:02:00Z", "started"));
    assert_eq!(
        last(retired_farm()),
        outcome("2026-12-10T05:02:00Z", "noSetup")
    );

    let to_next = Duration::from_secs(24 * 60 * 60 - 60);
    cx.executor()
        .advance_clock(to_next - Duration::from_secs(1));
    assert_eq!(last(farm), outcome("2026-12-10T05:02:00Z", "started"));
    cx.executor().advance_clock(Duration::from_secs(1));
    assert_eq!(last(farm), outcome("2026-12-11T05:02:00Z", "started"));
    assert_eq!(
        last(retired_farm()),
        outcome("2026-12-11T05:02:00Z", "noSetup")
    );
    std::fs::remove_dir_all(dir).unwrap();
}

fn queued_once_by_two_sources(
    name: &str,
    other: impl Fn(&Scheduled, &mut gpui::TestAppContext) -> Box<dyn FnMut() -> bool>,
) {
    let mut met = false;
    for ahead in 0.. {
        let mut cx = gpui::TestAppContext::single();
        let scheduled = open_with_due_schedules(&format!("{name}-{ahead}"), &mut cx);
        cx.update(|cx| {
            Client::bind(cx);
            cx.default_global::<TabRegistry>().detached = true;
            account_settings::init(scheduled.dir.join("characters"), cx);
        });
        for _ in 0..ahead {
            assert!(cx.executor().tick());
        }
        let landed = queued("alt2", &mut cx).is_some();
        met |= !landed && cx.read(|cx| dispatched("alt2", cx));
        let mut answered = other(&scheduled, &mut cx);
        cx.run_until_parked();
        assert!(answered(), "no answer {ahead} ticks in");
        let [client] = cx.read(Client::clients).try_into().unwrap();
        let listed = client.read_with(&cx, |client, cx| {
            let [tab] = client
                .views()
                .try_into()
                .expect("one account logs in first");
            tab.read(cx).script.entries()
        });
        assert_eq!(listed.len(), 1, "queued twice {ahead} ticks in");
        assert_eq!(listed[0].script, scheduled.warlord);
        assert!(queued("alt2", &mut cx).is_some());
        assert_eq!(
            scheduled.saved(scheduled.farm, "last"),
            serde_json::json!({ "at": "2026-12-10T05:02:00Z", "result": "started" })
        );
        cx.quit();
        std::fs::remove_dir_all(&scheduled.dir).unwrap();
        if landed {
            break;
        }
    }
    assert!(met, "the two starts never met");
}

#[test]
fn a_schedule_coming_due_as_the_manager_starts_the_same_setup_queues_it_once() {
    queued_once_by_two_sources("manager-and-schedule", |scheduled, cx| {
        let farm = scheduled.farm;
        let manager = cx.new(Manager::new);
        manager.update(cx, |manager, cx| {
            manager.start_setup(farm, Conflicts::Ask, cx);
        });
        let cx = cx.clone();
        Box::new(move || manager.read_with(&cx, |manager, _| manager.notice.is_none()))
    });
}

#[gpui::test]
fn player_failure_on_every_member_refuses_dashboard_and_scheduled_starts(
    cx: &mut gpui::TestAppContext,
) {
    let scheduled = open_with_due_schedules("failed-members", cx);
    let mut sent = cx.update(|cx| {
        for name in ["main", "alt2"] {
            set_presence(
                id(name),
                signing_in(Login::Broken("Player stopped".into())),
                cx,
            );
        }
        let phone = [("Phone", "https://phone.test", 0)];
        crate::remote::fake(&scheduled.dir, &phone, None, None, cx);
        crate::remote::start_setup(scheduled.farm, "Warlord farm", cx)
    });
    assert_warlord_farm_never_starts(&scheduled, cx);
    assert_eq!(sent.reply(), Some(Err("PlayersFailed".into())));
    assert_eq!(
        scheduled.saved(scheduled.farm, "last")["result"],
        "unavailable"
    );
    std::fs::remove_dir_all(scheduled.dir).unwrap();
}

#[gpui::test]
fn a_setup_whose_accounts_are_all_gone_refuses_every_start(cx: &mut gpui::TestAppContext) {
    let scheduled = open_with_due_schedules("missing-members", cx);
    let gone = &["gone", "also gone"];
    scheduled.save_setups(&[(scheduled.farm, "Warlord farm", &scheduled.warlord, gone)]);
    cx.update(crate::accounts::AccountsStore::reload);
    let mut sent = cx.update(|cx| {
        let phone = [("Phone", "https://phone.test", 0)];
        crate::remote::fake(&scheduled.dir, &phone, None, None, cx);
        crate::remote::start_setup(scheduled.farm, "Warlord farm", cx)
    });
    cx.run_until_parked();
    assert_eq!(sent.reply(), Some(Err("NoMembers".into())));
    assert_eq!(
        scheduled.saved(scheduled.farm, "last")["result"],
        "noMembers"
    );

    let (manager, cx) = cx.add_window_view(|_, cx| Manager::new(cx));
    manager.update(cx, |manager, cx| {
        manager.start_setup(scheduled.farm, Conflicts::Ask, cx)
    });
    cx.run_until_parked();
    assert_eq!(
        notice(&manager, cx).as_deref(),
        Some("Add at least one account to this setup first.")
    );
    std::fs::remove_dir_all(scheduled.dir).unwrap();
}

#[test]
fn a_schedule_coming_due_as_the_dashboard_starts_the_same_setup_queues_it_once() {
    queued_once_by_two_sources("dashboard-and-schedule", |scheduled, cx| {
        let mut sent = cx.update(|cx| {
            let phone = [("Phone", "https://phone.test", 0)];
            crate::remote::fake(&scheduled.dir, &phone, None, None, cx);
            crate::remote::start_setup(scheduled.farm, "Warlord farm", cx)
        });
        Box::new(move || match sent.reply() {
            Some(Ok(())) => true,
            Some(Err(refusal)) => refusal.starts_with("Conflicts"),
            None => false,
        })
    });
}

#[test]
fn a_manual_start_shows_the_window_a_scheduled_start_is_opening() {
    let mut met = false;
    for ahead in 0.. {
        let mut cx = gpui::TestAppContext::single();
        let scheduled = open_with_due_schedules(&format!("reveals-{ahead}"), &mut cx);
        cx.update(Client::bind);
        for _ in 0..ahead {
            assert!(cx.executor().tick());
        }
        let home = |cx: &mut gpui::TestAppContext| {
            cx.read(|cx| Client::home_window(&farm_home(&scheduled.dir), cx))
        };
        let landed = home(&mut cx).is_some();
        met |= !landed && cx.read(|cx| dispatched("alt2", cx));
        let manager = cx.new(Manager::new);
        manager.update(&mut cx, |manager, cx| {
            manager.start_setup(scheduled.farm, Conflicts::Replace, cx);
        });
        cx.run_until_parked();
        assert!(manager.read_with(&cx, |manager, _| manager.notice.is_none()));
        let home = home(&mut cx).unwrap();
        assert!(
            cx.read(|cx| TabRegistry::was_shown(home.window_id(), cx)),
            "left hidden by a start {ahead} ticks in"
        );
        cx.quit();
        std::fs::remove_dir_all(&scheduled.dir).unwrap();
        if landed {
            break;
        }
    }
    assert!(met, "the manual start never met the scheduled one");
}

#[gpui::test]
fn reopening_mira_shows_a_window_only_a_scheduled_start_opened(cx: &mut gpui::TestAppContext) {
    let Scheduled { dir, .. } = open_with_due_schedules("reopen-hidden", cx);
    while queued("alt2", cx).is_none() {
        assert!(cx.executor().tick());
    }
    cx.run_until_parked();
    let home = cx
        .read(|cx| Client::home_window(&farm_home(&dir), cx))
        .unwrap();
    assert_eq!(cx.update(|cx| cx.active_window()), None);

    let reopened = cx.update(client::open_launch_window);
    assert!(cx.foreground_executor().block_test(reopened));
    assert_eq!(cx.windows(), [home.into()]);
    assert_eq!(cx.update(|cx| cx.active_window()), Some(home.into()));
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_setup_deleted_before_its_scheduled_start_never_starts() {
    edited_at_each_moment_before_its_scheduled_start(
        "deleted",
        |_| {},
        |scheduled, cx| {
            scheduled.save_setups(&[]);
            crate::schedules::forget(scheduled.farm, cx).unwrap();
        },
        assert_warlord_farm_never_starts,
    );
}

#[test]
fn a_setup_renamed_before_its_scheduled_start_still_starts() {
    edited_at_each_moment_before_its_scheduled_start(
        "renamed",
        |_| {},
        |scheduled, _| {
            let members: &[&str] = &["main", "alt2"];
            scheduled.save_setups(&[(scheduled.farm, "Boss farm", &scheduled.warlord, members)]);
        },
        |scheduled, cx| {
            while queued("alt2", cx).is_none() {
                assert!(cx.executor().tick());
            }
            let warlord = Some(scheduled.warlord.clone());
            assert_eq!(queued("main", cx).map(|(_, script)| script), warlord);
            assert_eq!(queued("alt2", cx).map(|(_, script)| script), warlord);
            cx.run_until_parked();
            assert_eq!(
                scheduled.saved(scheduled.farm, "last"),
                serde_json::json!({ "at": "2026-12-10T05:02:00Z", "result": "started" })
            );
        },
    );
}

#[test]
fn a_deleted_setup_never_starts_when_a_scheduled_one_takes_its_name() {
    edited_at_each_moment_before_its_scheduled_start(
        "swapped",
        |scheduled| {
            scheduled.save_setups(&[
                (
                    scheduled.farm,
                    "Warlord farm",
                    &scheduled.warlord,
                    &["main", "alt2"],
                ),
                (
                    retired_farm(),
                    "Retired farm",
                    &scheduled.script("retired.ts"),
                    &["alt3"],
                ),
            ]);
        },
        |scheduled, cx| {
            scheduled.save_setups(&[(
                retired_farm(),
                "Warlord farm",
                &scheduled.script("retired.ts"),
                &["alt3"],
            )]);
            crate::schedules::forget(scheduled.farm, cx).unwrap();
        },
        assert_warlord_farm_never_starts,
    );
}

#[test]
fn a_setup_given_another_script_before_its_scheduled_start_runs_the_new_one() {
    edited_at_each_moment_before_its_scheduled_start(
        "rescripted",
        |_| {},
        |scheduled, _| {
            scheduled.save_setups(&[(
                scheduled.farm,
                "Warlord farm",
                &scheduled.script("legion.ts"),
                &["main", "alt2"],
            )]);
        },
        |scheduled, cx| {
            while queued("alt2", cx).is_none() {
                assert!(cx.executor().tick());
            }
            let legion = Some(scheduled.dir.join("legion.ts"));
            assert_eq!(queued("main", cx).map(|(_, script)| script), legion);
            assert_eq!(queued("alt2", cx).map(|(_, script)| script), legion);
        },
    );
}

fn schedules_file(dir: &std::path::Path) -> Option<String> {
    std::fs::read_to_string(dir.join("schedules.json")).ok()
}

fn save_shown(
    manager: &gpui::Entity<Manager>,
    cx: &mut gpui::VisualTestContext,
) -> (bool, Option<(Part, String)>) {
    manager.update(cx, |manager, cx| manager.save_schedule(cx));
    cx.run_until_parked();
    manager.read_with(cx, |manager, cx| {
        let error = manager.schedule.as_ref().and_then(|form| form.error(cx));
        (
            manager.schedule.is_some(),
            error.map(|(part, text)| (part, text.to_string())),
        )
    })
}

fn schedule_form<R>(
    manager: &gpui::Entity<Manager>,
    cx: &mut gpui::VisualTestContext,
    edit: impl FnOnce(&mut super::ScheduleForm, &mut gpui::App) -> R,
) -> R {
    manager.update(cx, |manager, cx| {
        edit(manager.schedule.as_mut().unwrap(), cx)
    })
}

#[gpui::test]
fn a_new_schedule_starts_five_minutes_after_refresh_and_saves_what_was_entered(
    cx: &mut gpui::TestAppContext,
) {
    let (manager, cx, dir) = open_manager("schedule-new", Some("Daily"), cx);
    cx.simulate_accessibility_activation();
    let daily = manager.update(cx, |manager, cx| {
        let daily = id_of("Daily", cx);
        manager.edit_schedule(daily, cx);
        daily
    });
    cx.run_until_parked();
    let hours = Hours::of_this_mac();
    let refresh = cx.read(crate::schedules::refresh_time);
    assert!(
        accessibility_tree(cx)
            .to_string()
            .contains(&format!("Dailies refresh at {}", hours.time(refresh)))
    );
    schedule_form(&manager, cx, |form, cx| {
        assert_eq!(form.days, chrono::WeekdaySet::ALL);
        assert_eq!(
            form.time.read(cx).text(),
            hours.time(refresh + chrono::TimeDelta::minutes(5))
        );
        set_text(&form.time, "18:30", cx);
        form.days = [chrono::Weekday::Mon, chrono::Weekday::Fri]
            .into_iter()
            .collect();
    });
    manager.update(cx, |manager, cx| manager.save_schedule(cx));
    cx.run_until_parked();
    let saved: serde_json::Value = serde_json::from_str(&schedules_file(&dir).unwrap()).unwrap();
    assert_eq!(
        saved["setups"][schedule_key(daily)],
        serde_json::json!({
            "trigger": { "at": "18:30:00", "days": ["Mon", "Fri"] },
            "through": NOW,
        })
    );
    assert!(manager.read_with(cx, |manager, _| !manager.dialog_open()));
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn editing_only_days_in_manager_keeps_saved_seconds_until_time_changes(
    cx: &mut gpui::TestAppContext,
) {
    let (manager, cx, dir) = open_manager("schedule-edit-seconds", None, cx);
    let with_seconds = ScheduleTrigger {
        at: chrono::NaiveTime::from_hms_opt(18, 30, 45).unwrap(),
        days: crate::schedules::Days::of([chrono::Weekday::Mon].into_iter().collect()).unwrap(),
    };
    let daily = manager.update(cx, |manager, cx| {
        let daily = id_of("Daily", cx);
        crate::schedules::save(daily, with_seconds, cx).unwrap();
        manager.edit_schedule(daily, cx);
        daily
    });
    schedule_form(&manager, cx, |form, _| {
        form.days = [chrono::Weekday::Mon, chrono::Weekday::Wed]
            .into_iter()
            .collect();
    });
    manager.update(cx, |manager, cx| manager.save_schedule(cx));
    cx.run_until_parked();
    assert_eq!(
        cx.read(|cx| crate::schedules::planned(daily, cx).unwrap().trigger.at),
        chrono::NaiveTime::from_hms_opt(18, 30, 45).unwrap()
    );

    manager.update(cx, |manager, cx| manager.edit_schedule(daily, cx));
    schedule_form(&manager, cx, |form, cx| set_text(&form.time, "19:15", cx));
    manager.update(cx, |manager, cx| manager.save_schedule(cx));
    cx.run_until_parked();
    assert_eq!(
        cx.read(|cx| crate::schedules::planned(daily, cx).unwrap().trigger.at),
        chrono::NaiveTime::from_hms_opt(19, 15, 0).unwrap()
    );
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn editing_an_existing_schedule_fills_its_saved_days_and_time_without_the_refresh_hint(
    cx: &mut gpui::TestAppContext,
) {
    let (manager, cx, dir) = open_manager("schedule-existing", Some("Daily"), cx);
    cx.simulate_accessibility_activation();
    let saturday = ScheduleTrigger {
        at: chrono::NaiveTime::from_hms_opt(21, 0, 0).unwrap(),
        days: crate::schedules::Days::of([chrono::Weekday::Sat].into_iter().collect()).unwrap(),
    };
    let daily = manager.update(cx, |manager, cx| {
        let daily = id_of("Daily", cx);
        crate::schedules::save(daily, saturday, cx).unwrap();
        manager.edit_schedule(daily, cx);
        daily
    });
    cx.run_until_parked();
    schedule_form(&manager, cx, |form, cx| {
        assert_eq!(form.days, saturday.days.set());
        assert_eq!(
            form.time.read(cx).text(),
            Hours::of_this_mac().time(saturday.at)
        );
    });
    assert!(
        !accessibility_tree(cx)
            .to_string()
            .contains("Dailies refresh")
    );
    let (when, next) = cx.read(|cx| {
        let planned = crate::schedules::planned(daily, cx).unwrap();
        (
            schedule_text(planned.trigger, Hours::Twelve),
            next_text(planned.next.unwrap(), crate::schedules::now(cx)),
        )
    });
    assert_eq!(when, "Saturdays at 9:00 PM");
    assert_eq!(next, "Next run Saturday");
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn a_setup_left_with_no_accounts_can_still_open_its_schedule(cx: &mut gpui::TestAppContext) {
    let (_, cx, dir) = open_manager("schedule-empty", Some("Daily"), cx);
    cx.simulate_resize(size(px(720.0), px(420.0)));
    cx.update(|_, cx| {
        crate::schedules::save(id_of("Daily", cx), due_trigger(), cx).unwrap();
        let daily = id_of("Daily", cx);
        AccountsStore::edit_setup(daily, |setup| setup.members.clear(), cx).unwrap();
    });
    cx.run_until_parked();

    click("schedule-control", cx);
    assert!(cx.debug_bounds("popover-panel").is_some());
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn the_schedule_popover_refuses_each_bad_time_and_leaves_the_file_alone(
    cx: &mut gpui::TestAppContext,
) {
    let (manager, cx, dir) = open_manager("schedule-refused", None, cx);
    cx.update(|_, cx| {
        crate::schedules::save(id_of("Daily", cx), due_trigger(), cx).unwrap();
    });
    let before = schedules_file(&dir).unwrap();
    for (case, time) in [
        ("a time with one minute digit", "6:3"),
        ("a time with a space for a minute digit", "6: 3"),
        ("an hour past 23", "25:00"),
        ("an afternoon hour past 12", "13pm"),
        ("an hour alone", "18"),
        ("no time", ""),
    ] {
        manager.update(cx, |manager, cx| {
            manager.edit_schedule(id_of("Daily", cx), cx)
        });
        schedule_form(&manager, cx, |form, cx| set_text(&form.time, time, cx));
        let message = "Enter a time like 18:30 or 6:30 PM".to_owned();
        let shown = save_shown(&manager, cx);
        assert_eq!(shown, (true, Some((Part::Time, message))), "{case}");
        assert_eq!(schedules_file(&dir).unwrap(), before, "{case}");
        manager.update(cx, |manager, cx| manager.close_schedule(cx));
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn any_text_in_the_time_field_is_taken_or_refused_and_save_never_crashes(
    cx: &mut gpui::TestAppContext,
) {
    let (manager, cx, dir) = open_manager("schedule-time-any-text", None, cx);
    let daily = cx.update(|_, cx| {
        let daily = id_of("Daily", cx);
        crate::schedules::save(daily, due_trigger(), cx).unwrap();
        daily
    });
    let before = schedules_file(&dir).unwrap();
    let long_digits = "1".repeat(10_000);
    let long_letters = "時".repeat(10_000);
    for written in [
        "6時",
        "🕕",
        "18時30分",
        "１８:３０",
        "18:３0",
        "6:30 ｐｍ",
        "6é",
        "1é30",
        "6:30\u{301}",
        "",
        " ",
        "\t ",
        ":",
        "pm",
        "\0",
        &long_digits,
        &long_letters,
    ] {
        manager.update(cx, |manager, cx| manager.edit_schedule(daily, cx));
        schedule_form(&manager, cx, |form, cx| {
            set_text(&form.time, written, cx);
        });
        let shown = save_shown(&manager, cx);
        assert_eq!(
            shown,
            (
                true,
                Some((Part::Time, "Enter a time like 18:30 or 6:30 PM".to_owned()))
            ),
            "{written:?}"
        );
        assert_eq!(schedules_file(&dir).unwrap(), before, "{written:?}");
        manager.update(cx, |manager, cx| manager.close_schedule(cx));
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn the_schedule_popover_takes_a_time_written_each_common_way(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_manager("schedule-time-forms", None, cx);
    let daily = cx.read(|cx| id_of("Daily", cx));
    for (written, saved) in [
        ("18:30", "18:30:00"),
        ("6:30", "06:30:00"),
        ("1830", "18:30:00"),
        ("6pm", "18:00:00"),
        ("6 pm", "18:00:00"),
        ("6:30pm", "18:30:00"),
        ("6:30 PM", "18:30:00"),
        ("6:30\u{202f}PM", "18:30:00"),
        ("6\u{a0}pm", "18:00:00"),
        ("12:15 am", "00:15:00"),
        ("12pm", "12:00:00"),
    ] {
        manager.update(cx, |manager, cx| manager.edit_schedule(daily, cx));
        schedule_form(&manager, cx, |form, cx| {
            set_text(&form.time, written, cx);
        });
        assert_eq!(save_shown(&manager, cx), (false, None), "{written}");
        let file: serde_json::Value = serde_json::from_str(&schedules_file(&dir).unwrap()).unwrap();
        assert_eq!(
            file["setups"][schedule_key(daily)]["trigger"]["at"],
            saved,
            "{written}"
        );
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn a_scheduled_time_reads_in_the_hour_cycle_the_mac_uses(cx: &mut gpui::TestAppContext) {
    let (_, cx, dir) = open_manager("schedule-hour-cycle", None, cx);
    let daily = cx.update(|_, cx| {
        let daily = id_of("Daily", cx);
        let at = chrono::NaiveTime::from_hms_opt(18, 30, 0).unwrap();
        let trigger = ScheduleTrigger::every_day(at);
        crate::schedules::save(daily, trigger, cx).unwrap();
        daily
    });
    let schedule = |hours, cx: &mut gpui::VisualTestContext| {
        cx.read(|cx| {
            let planned = crate::schedules::planned(daily, cx).unwrap();
            schedule_text(planned.trigger, hours)
        })
    };
    assert_eq!(schedule(Hours::Twelve, cx), "Daily at 6:30 PM");
    assert_eq!(schedule(Hours::TwentyFour, cx), "Daily at 18:30");
    std::fs::remove_dir_all(dir).unwrap();
}

fn refused_saving(
    name: &str,
    setup: &str,
    arrange: impl FnOnce(&std::path::Path, &mut gpui::App),
    cx: &mut gpui::TestAppContext,
) -> (bool, Option<(Part, String)>) {
    let (manager, cx, dir) = open_manager(name, None, cx);
    cx.update(|_, cx| arrange(&dir, cx));
    let before = schedules_file(&dir);
    manager.update(cx, |manager, cx| {
        manager.edit_schedule(id_of(setup, cx), cx)
    });
    let shown = save_shown(&manager, cx);
    assert_eq!(schedules_file(&dir), before);
    std::fs::remove_dir_all(dir).unwrap();
    shown
}

fn with_script(source: &'static str) -> impl FnOnce(&std::path::Path, &mut gpui::App) {
    move |dir, cx| {
        let script = dir.join("farm.ts");
        std::fs::write(&script, source).unwrap();
        set_script(id_of("Warlord farm", cx), Some(script), cx);
    }
}

#[gpui::test]
fn a_schedule_waits_for_its_setup_to_be_saved(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_manager("schedule-unsaved-setup", None, cx);
    let blocked = block_replacement(dir.join("accounts.json"));
    let hunt = dir.join("hunt.ts");
    manager.update(cx, |manager, cx| {
        let farm = id_of("Warlord farm", cx);
        set_script(farm, Some(hunt), cx);
        manager.edit_schedule(farm, cx);
    });
    let (open, error) = save_shown(&manager, cx);
    assert!(open);
    let (part, message) = error.unwrap();
    assert_eq!(part, Part::Setup);
    assert!(!message.contains(dir.to_str().unwrap()), "{message}");
    assert_eq!(schedules_file(&dir), None);
    drop(blocked);
    assert!(!save_shown(&manager, cx).0);
    assert!(schedules_file(&dir).is_some());
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn a_setup_changed_since_its_schedule_was_opened_takes_a_second_save(
    cx: &mut gpui::TestAppContext,
) {
    let (manager, cx, dir) = open_manager("schedule-changed-setup", None, cx);
    let daily = cx.update(|_, cx| id_of("Daily", cx));
    let before = schedules_file(&dir);
    manager.update(cx, |manager, cx| {
        manager.edit_schedule(daily, cx);
        let members = vec![id("alt7")];
        AccountsStore::edit_setup(daily, |setup| setup.members = members, cx).unwrap();
    });
    assert_eq!(
        save_shown(&manager, cx),
        (
            true,
            Some((
                Part::Setup,
                "The setup changed. Save the schedule again.".into()
            ))
        )
    );
    assert_eq!(schedules_file(&dir), before);
    assert!(!save_shown(&manager, cx).0);
    assert!(cx.read(|cx| crate::schedules::planned(daily, cx)).is_some());
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn saving_refuses_a_setup_with_no_script(cx: &mut gpui::TestAppContext) {
    let shown = refused_saving(
        "schedule-no-script",
        "Warlord farm",
        |_, cx| set_script(id_of("Warlord farm", cx), None, cx),
        cx,
    );
    assert_eq!(
        shown,
        (
            true,
            Some((Part::Setup, "Add a script to this setup first.".into()))
        )
    );
}

#[gpui::test]
fn saving_a_skua_schedule_defers_the_runner_check_until_start(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_manager("schedule-skua", None, cx);
    let script = dir.join("Farm.cs");
    std::fs::write(&script, "public class Farm {}").unwrap();
    let farm = manager.update(cx, |manager, cx| {
        let farm = id_of("Warlord farm", cx);
        set_script(farm, Some(script), cx);
        manager.edit_schedule(farm, cx);
        farm
    });
    assert!(!save_shown(&manager, cx).0);
    assert!(cx.read(|cx| crate::schedules::planned(farm, cx).is_some()));
    manager.update(cx, |manager, cx| {
        manager.start_setup(farm, Conflicts::Ask, cx)
    });
    cx.run_until_parked();
    assert_eq!(
        notice(&manager, cx).as_deref(),
        Some("Farm.cs: Mira couldn't read the script. Check it in Scripts.")
    );
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn saving_a_skua_schedule_checks_presets_without_inspecting_options(cx: &mut gpui::TestAppContext) {
    use crate::script_inputs;
    let (manager, cx, dir) = open_manager("schedule-skua-presets", None, cx);
    let script = dir.join("Farm.cs");
    std::fs::write(&script, "public class Farm {}").unwrap();
    let (farm, preset) = manager.update(cx, |manager, cx| {
        let farm = id_of("Warlord farm", cx);
        script_inputs::edit(&script, cx, |inputs| inputs.create("Daily", kills(500)));
        let preset = script_inputs::inputs(&script, cx)
            .unwrap()
            .selected_preset_id
            .unwrap();
        change_setup(farm, cx, |setup| {
            setup.queue = [preset, uuid::Uuid::new_v4()]
                .map(|preset| Step {
                    script: script.clone(),
                    preset: Some(preset),
                })
                .into();
        });
        manager.edit_schedule(farm, cx);
        (farm, preset)
    });
    let (open, error) = save_shown(&manager, cx);
    assert!(open);
    assert_eq!(
        error.unwrap().1,
        "Step 2 · Farm.cs: Missing preset. Choose another."
    );
    assert!(cx.read(|cx| crate::schedules::planned(farm, cx).is_none()));
    manager.update(cx, |manager, cx| {
        manager.close_schedule(cx);
        change_setup(farm, cx, |setup| {
            setup.queue[1].preset = Some(preset);
        });
        manager.edit_schedule(farm, cx);
    });
    assert!(!save_shown(&manager, cx).0);
    assert!(cx.read(|cx| crate::schedules::planned(farm, cx).is_some()));
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn saving_refuses_a_setup_whose_script_has_an_error(cx: &mut gpui::TestAppContext) {
    let shown = refused_saving("schedule-broken", "Warlord farm", with_script(BROKEN), cx);
    assert_eq!(
        shown,
        (
            true,
            Some((
                Part::Setup,
                "farm.ts: Mira couldn't read the script. Check it in Scripts.".into()
            ))
        )
    );
}

#[gpui::test]
fn saving_refuses_a_setup_whose_script_still_needs_inputs(cx: &mut gpui::TestAppContext) {
    let shown = refused_saving(
        "schedule-needs-inputs",
        "Warlord farm",
        with_script(NEEDS_KILLS),
        cx,
    );
    assert_eq!(
        shown,
        (
            true,
            Some((
                Part::Setup,
                "farm.ts needs inputs: Kills. Open Scripts to fill them in.".into()
            ))
        )
    );
}

#[gpui::test]
fn saving_refuses_a_setup_whose_saved_inputs_cannot_be_read(cx: &mut gpui::TestAppContext) {
    let shown = refused_saving(
        "schedule-inputs-unreadable",
        "Warlord farm",
        |dir, cx| {
            let saved = dir.join("unreadable-inputs.json");
            std::fs::write(&saved, "{ not json").unwrap();
            crate::script_inputs::init(saved, cx);
        },
        cx,
    );
    assert_eq!(
        shown,
        (
            true,
            Some((
                Part::Setup,
                "warlord.ts: Mira can't open your saved script inputs. Open Scripts to fix this."
                    .into()
            ))
        )
    );
}

#[gpui::test]
fn closing_the_popover_any_way_while_save_reads_the_script_saves_nothing(
    cx: &mut gpui::TestAppContext,
) {
    let (manager, cx, dir) = open_manager("schedule-closed-mid-save", Some("Daily"), cx);
    cx.simulate_accessibility_activation();
    cx.update(|window, _| window.activate_window());
    let daily = cx.read(|cx| id_of("Daily", cx));
    type Close = fn(&gpui::Entity<Manager>, &mut gpui::VisualTestContext);
    let ways: [(&str, &str, Close); 5] = [
        ("cancel", "Cancel", |_, cx| {
            let enter = gpui::Keystroke::parse("enter").unwrap();
            let down = gpui::KeyDownEvent {
                keystroke: enter.clone(),
                is_held: false,
                prefer_character_input: false,
            };
            let up = gpui::KeyUpEvent { keystroke: enter };
            cx.update(|window, cx| {
                window.dispatch_event(gpui::PlatformInput::KeyDown(down), cx);
                window.dispatch_event(gpui::PlatformInput::KeyUp(up), cx);
            })
        }),
        ("escape", "Days", |_, cx| keystroke("escape", cx)),
        ("trigger", "Days", |_, cx| {
            let trigger = cx.debug_bounds("schedule-control").unwrap().center();
            cx.simulate_click(trigger, gpui::Modifiers::none())
        }),
        ("outside", "Days", |_, cx| {
            cx.simulate_click(gpui::point(px(900.0), px(500.0)), gpui::Modifiers::none())
        }),
        ("remove", "Days", |manager, cx| {
            manager.update(cx, |manager, cx| manager.remove_schedule(cx))
        }),
    ];
    for (way, focus, close) in ways {
        cx.update(|_, cx| crate::schedules::save(daily, due_trigger(), cx).unwrap());
        let saved = schedules_file(&dir).unwrap();
        click("schedule-control", cx);
        schedule_form(&manager, cx, |form, cx| set_text(&form.time, "18:30", cx));
        cx.run_until_parked();
        tab_to(focus, cx);
        manager.update(cx, |manager, cx| manager.save_schedule(cx));
        close(&manager, cx);
        cx.run_until_parked();
        let expected = if way == "remove" {
            "{\n  \"setups\": {}\n}\n".to_owned()
        } else {
            saved
        };
        assert_eq!(schedules_file(&dir).unwrap(), expected, "{way}");
        assert!(
            manager.read_with(cx, |manager, _| !manager.dialog_open()),
            "{way}"
        );
        assert!(cx.debug_bounds("popover-panel").is_none(), "{way}");
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn looking_at_another_window_keeps_the_schedule_being_edited(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_manager("schedule-background", Some("Daily"), cx);
    cx.update(|window, _| window.activate_window());
    click("schedule-control", cx);
    schedule_form(&manager, cx, |form, cx| set_text(&form.time, "18:30", cx));
    manager.update(cx, |manager, cx| manager.save_schedule(cx));
    cx.deactivate_window();
    cx.run_until_parked();
    let saved = schedules_file(&dir).unwrap();
    assert!(saved.contains("18:30"), "{saved}");

    cx.update(|window, _| window.activate_window());
    click("schedule-control", cx);
    schedule_form(&manager, cx, |form, cx| set_text(&form.time, "19:45", cx));
    cx.deactivate_window();
    cx.run_until_parked();
    assert!(cx.debug_bounds("popover-panel").is_some());
    let time = schedule_form(&manager, cx, |form, cx| {
        form.time.read(cx).text().to_owned()
    });
    assert_eq!(time, "19:45");
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn the_popover_closes_itself_after_a_save_and_when_its_setup_goes_away(
    cx: &mut gpui::TestAppContext,
) {
    let (manager, cx, dir) = open_manager("schedule-closes-itself", Some("Daily"), cx);
    let daily = cx.read(|cx| id_of("Daily", cx));
    click("schedule-control", cx);
    assert!(cx.debug_bounds("popover-panel").is_some());
    assert_eq!(save_shown(&manager, cx), (false, None));
    assert!(cx.debug_bounds("popover-panel").is_none());

    click("schedule-control", cx);
    assert!(manager.read_with(cx, |manager, _| manager.dialog_open()));
    cx.update(|_, cx| AccountsStore::remove_setup(daily, cx).unwrap());
    cx.run_until_parked();
    assert!(manager.read_with(cx, |manager, _| !manager.dialog_open()));
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn a_schedule_needs_a_day_and_one_left_with_none_is_removed(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_manager("schedule-days", Some("Daily"), cx);
    cx.simulate_accessibility_activation();
    cx.update(|window, _| window.activate_window());
    let daily = cx.read(|cx| id_of("Daily", cx));
    let planned = |cx: &mut gpui::VisualTestContext| {
        cx.read(|cx| crate::schedules::planned(daily, cx).map(|planned| planned.trigger.days.set()))
    };
    let shown = |cx: &mut gpui::VisualTestContext| accessibility_tree(cx).to_string();
    click("schedule-control", cx);
    press("Clear days", cx);
    assert!(shown(cx).contains("Choose at least one day"));
    assert_eq!(save_shown(&manager, cx), (true, None));
    assert_eq!(schedules_file(&dir), None);

    press("All days", cx);
    assert!(!shown(cx).contains("Choose at least one day"));
    tab_to("Days", cx);
    for key in ["space", "right", "space"] {
        keystroke(key, cx);
    }
    press("Save", cx);
    let mut later = chrono::WeekdaySet::ALL;
    later.remove(chrono::Weekday::Mon);
    later.remove(chrono::Weekday::Tue);
    assert_eq!(planned(cx), Some(later));

    click("schedule-control", cx);
    press("Clear days", cx);
    assert!(!shown(cx).contains("Choose at least one day"));
    press("Remove schedule", cx);
    assert_eq!(planned(cx), None);
    assert!(shown(cx).contains("Add schedule"));
    assert!(cx.debug_bounds("popover-panel").is_none());
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn saving_refuses_a_start_another_setup_with_a_shared_account_makes_at_the_same_moment(
    cx: &mut gpui::TestAppContext,
) {
    let shown = refused_saving(
        "schedule-clash",
        "Warlord farm",
        |_, cx| {
            let mondays = ScheduleTrigger {
                at: crate::schedules::default_start(cx),
                days: crate::schedules::Days::of([chrono::Weekday::Mon].into_iter().collect())
                    .unwrap(),
            };
            crate::schedules::save(id_of("Daily", cx), mondays, cx).unwrap();
        },
        cx,
    );
    assert_eq!(
        shown,
        (
            true,
            Some((
                Part::Time,
                "main is also in Daily, which is scheduled to start at the same time.".into()
            ))
        )
    );
}

#[gpui::test]
fn saving_refuses_a_start_shared_with_a_setup_that_takes_the_account_in_outside_mira(
    cx: &mut gpui::TestAppContext,
) {
    let (manager, cx, dir) = open_manager("schedule-clash-outside", None, cx);
    let (daily, farm) = cx.update(|_, cx| (id_of("Daily", cx), id_of("Warlord farm", cx)));
    let with_daily_members = |members: &[&str]| {
        let saved = Accounts::open(dir.join("accounts.json")).unwrap();
        let mut setups = saved.setups().list().to_vec();
        let daily = setups.iter_mut().find(|setup| setup.id() == daily).unwrap();
        daily.members = members.iter().map(|username| id(username)).collect();
        crate::accounts::write_setups(&dir, setups);
    };
    with_daily_members(&["alt1"]);
    cx.update(|_, cx| {
        crate::accounts::AccountsStore::reload(cx);
        let default = ScheduleTrigger::every_day(crate::schedules::default_start(cx));
        crate::schedules::save(daily, default, cx).unwrap();
    });
    let before = schedules_file(&dir);
    manager.update(cx, |manager, cx| {
        manager.edit_schedule(farm, cx);
        manager.save_schedule(cx);
        assert_eq!(manager.schedule.as_ref().unwrap().error(cx), None);
    });
    with_daily_members(&["alt1", "alt2"]);
    cx.run_until_parked();
    schedule_form(&manager, cx, |form, cx| {
        assert_eq!(
            form.error(cx),
            Some((
                Part::Time,
                "alt2 is also in Daily, which is scheduled to start at the same time.".into()
            ))
        );
    });
    assert_eq!(schedules_file(&dir), before);
    assert_eq!(cx.read(|cx| crate::schedules::planned(farm, cx)), None);

    with_daily_members(&["alt1"]);
    cx.update(|_, cx| crate::accounts::AccountsStore::reload(cx));
    assert!(!save_shown(&manager, cx).0);
    assert!(cx.read(|cx| crate::schedules::planned(farm, cx)).is_some());
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
async fn saving_refuses_a_start_shared_with_a_schedule_that_could_not_be_read_at_startup(
    cx: &mut gpui::TestAppContext,
) {
    use std::os::unix::fs::PermissionsExt as _;

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("schedules.json");
    write_accounts(dir.path(), dir.path());
    let (daily, farm) = (SetupId::numbered(1), SetupId::numbered(2));
    let saved = serde_json::json!({ "setups": { (schedule_key(daily)): due_schedule() } });
    std::fs::write(&path, saved.to_string()).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o000)).unwrap();
    cx.update(|cx| {
        crate::accounts::install_from(dir.path(), cx);
        let before_the_run = || "2026-12-09T12:00:00Z".parse().unwrap();
        init_schedules(dir.path(), before_the_run, cx);
    });
    cx.run_until_parked();
    assert_eq!(cx.read(|cx| crate::schedules::planned(daily, cx)), None);

    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
    let checked = cx.read(|cx| AccountsStore::read(cx).setup(farm).unwrap().clone());
    let refused =
        crate::fleet::commands::set_schedule(&checked, due_trigger(), &mut cx.to_async()).await;
    assert!(matches!(
        refused,
        Err(crate::schedules::ScheduleError::Overlap(message)) if message.contains("Daily")
    ));
    assert_eq!(std::fs::read_to_string(&path).unwrap(), saved.to_string());
    assert!(cx.read(|cx| crate::schedules::planned(daily, cx)).is_some());
    assert_eq!(cx.read(|cx| crate::schedules::planned(farm, cx)), None);
}

#[gpui::test]
fn setups_sharing_an_account_can_start_at_different_moments(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_manager("schedule-no-clash", None, cx);
    let farm = manager.update(cx, |manager, cx| {
        crate::schedules::save(id_of("Daily", cx), due_trigger(), cx).unwrap();
        let farm = id_of("Warlord farm", cx);
        manager.edit_schedule(farm, cx);
        farm
    });
    schedule_form(&manager, cx, |form, cx| {
        set_text(&form.time, "18:30", cx);
    });
    assert!(!save_shown(&manager, cx).0);
    assert!(cx.read(|cx| crate::schedules::planned(farm, cx)).is_some());
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn renaming_a_setup_keeps_its_schedule_and_leaves_the_schedule_file_alone(
    cx: &mut gpui::TestAppContext,
) {
    let (_, cx, dir) = open_manager("schedule-renamed", None, cx);
    let daily = cx.update(|_, cx| {
        let daily = id_of("Daily", cx);
        let plan = due_trigger();
        crate::schedules::save(daily, plan, cx).unwrap();
        daily
    });
    let schedules = dir.join("schedules.json");
    let planned = cx.read(|cx| crate::schedules::planned(daily, cx));
    assert!(planned.is_some());
    let written = FileRevision::of(&schedules).unwrap();

    cx.update(|_, cx| rename(daily, "Dailies", cx));
    cx.run_until_parked();
    let unwritten = FileRevision::of(&schedules).unwrap() == written;
    assert!(unwritten, "a rename writes no schedule file");
    assert_eq!(cx.read(|cx| crate::schedules::planned(daily, cx)), planned);
    let saved = Accounts::open(dir.join("accounts.json")).unwrap();
    assert_eq!(saved.setups().get(daily).unwrap().name, "Dailies");
    std::fs::remove_dir_all(dir).unwrap();
}

fn schedule_warning(cx: &mut gpui::VisualTestContext) -> bool {
    cx.update(|window, _| window.debug_a11y_tree_json())
        .unwrap()
        .contains("unsaved")
}

#[gpui::test]
fn manager_warns_until_an_edited_schedule_is_saved(app: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_manager("schedule-edit-retry", None, app);
    cx.simulate_accessibility_activation();
    let daily = manager.update(cx, |manager, cx| {
        let daily = id_of("Daily", cx);
        crate::schedules::save(daily, due_trigger(), cx).unwrap();
        manager.edit_schedule(daily, cx);
        daily
    });
    let original = schedules_file(&dir).unwrap();
    let blocked = block_replacement(dir.join("schedules.json"));
    schedule_form(&manager, cx, |form, cx| {
        set_text(&form.time, "18:30", cx);
    });
    assert!(!save_shown(&manager, cx).0);
    assert!(schedule_warning(cx));
    assert_eq!(schedules_file(&dir).unwrap(), original);
    let planned = cx.read(|cx| crate::schedules::planned(daily, cx)).unwrap();
    assert_eq!(
        planned.trigger.at,
        chrono::NaiveTime::from_hms_opt(18, 30, 0).unwrap()
    );

    cx.update(|window, _| window.remove_window());
    drop(manager);
    let (_, cx) = app.add_window_view(|_, cx| Manager::new(cx));
    cx.simulate_accessibility_activation();
    cx.run_until_parked();
    assert!(schedule_warning(cx));
    drop(blocked);
    cx.executor().advance_clock(Duration::from_secs(1));
    let saved: serde_json::Value = serde_json::from_str(&schedules_file(&dir).unwrap()).unwrap();
    assert_eq!(
        saved["setups"][schedule_key(daily)]["trigger"]["at"],
        "18:30:00"
    );
    assert!(!schedule_warning(cx));
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn manager_warns_when_removing_a_schedule_or_its_setup_leaves_the_schedule_on_disk(
    cx: &mut gpui::TestAppContext,
) {
    let (manager, cx, dir) = open_manager("schedule-remove-retry", Some("Daily"), cx);
    cx.simulate_accessibility_activation();
    let daily = cx.read(|cx| id_of("Daily", cx));
    for delete_setup in [false, true] {
        let blocked = cx.update(|_, cx| {
            crate::schedules::save(daily, due_trigger(), cx).unwrap();
            let blocked = block_replacement(dir.join("schedules.json"));
            manager.update(cx, |manager, cx| {
                if delete_setup {
                    while let Some(account) = AccountsStore::read(cx).accounts().first() {
                        AccountsStore::remove_account(&account.id(), cx).unwrap();
                    }
                    manager
                        .delete_setup(daily, AccountsStore::read(cx).generation(), cx)
                        .unwrap();
                } else {
                    manager.edit_schedule(daily, cx);
                    manager.remove_schedule(cx);
                }
            });
            blocked
        });
        cx.run_until_parked();
        assert!(schedule_warning(cx), "delete setup: {delete_setup}");
        assert_eq!(cx.read(|cx| crate::schedules::planned(daily, cx)), None);
        manager.update(cx, |manager, cx| {
            manager.warn(super::Topic::Actions, super::UNAVAILABLE);
            cx.notify();
        });
        cx.run_until_parked();
        assert!(schedule_warning(cx));
        drop(blocked);
        cx.executor().advance_clock(Duration::from_secs(1));
        assert!(!schedule_warning(cx));
        assert_eq!(notice(&manager, cx).as_deref(), Some(super::UNAVAILABLE));
        let saved: serde_json::Value =
            serde_json::from_str(&schedules_file(&dir).unwrap()).unwrap();
        assert_eq!(saved["setups"], serde_json::json!({}));
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn removing_a_schedule_deletes_it_from_the_file(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_manager("schedule-removed", None, cx);
    let trigger = due_trigger();
    let farm = cx.update(|_, cx| {
        let farm = id_of("Warlord farm", cx);
        crate::schedules::save(id_of("Daily", cx), trigger, cx).unwrap();
        crate::schedules::save(farm, trigger, cx).unwrap();
        farm
    });
    manager.update(cx, |manager, cx| {
        manager.edit_schedule(id_of("Daily", cx), cx)
    });
    manager.update(cx, |manager, cx| manager.remove_schedule(cx));
    let saved: serde_json::Value = serde_json::from_str(&schedules_file(&dir).unwrap()).unwrap();
    assert_eq!(
        saved["setups"]
            .as_object()
            .unwrap()
            .keys()
            .collect::<Vec<_>>(),
        [&schedule_key(farm)]
    );
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn a_scheduled_run_updates_the_setup_page_on_its_own(cx: &mut gpui::TestAppContext) {
    let (_, cx, dir) = open_manager("schedule-page-updates", Some("Warlord farm"), cx);
    cx.simulate_accessibility_activation();
    let at = fixed_now() + chrono::TimeDelta::minutes(1);
    let daily = at.with_timezone(&chrono::Local).time();
    cx.update(|_, cx| {
        supply(HashMap::new(), cx);
        let farm = id_of("Warlord farm", cx);
        crate::schedules::save(farm, ScheduleTrigger::every_day(daily), cx).unwrap();
    });
    cx.run_until_parked();
    let time = Hours::of_this_mac().time(daily);
    let shown = |cx: &mut gpui::VisualTestContext| accessibility_tree(cx).to_string();
    assert!(shown(cx).contains(&format!("Daily at {time} · Next run today")));

    cx.executor().advance_clock(Duration::from_secs(60));
    cx.run_until_parked();
    assert!(shown(cx).contains(&format!("Daily at {time} · Next run tomorrow")));
    click("schedule-control", cx);
    assert!(shown(cx).contains(&format!("Last run: Unavailable today at {time}")));
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_schedule_names_its_days_and_runs_in_words() {
    use crate::schedules::{Days, NextRun, RunResult, ScheduleOutcome};
    use chrono::{TimeZone as _, Weekday::*};

    let at = chrono::NaiveTime::from_hms_opt(3, 0, 0).unwrap();
    for (days, words) in [
        (&[Mon][..], "Mondays"),
        (&[Sat, Sun], "Weekends"),
        (&[Mon, Tue, Wed, Thu, Fri], "Weekdays"),
        (&[Mon, Tue, Wed, Thu, Fri, Sat, Sun], "Daily"),
        (&[Mon, Tue, Wed, Thu], "Mon to Thu"),
        (&[Mon, Tue], "Mon, Tue"),
        (&[Mon, Wed, Fri], "Mon, Wed, Fri"),
        (&[Mon, Tue, Thu, Fri, Sat, Sun], "Daily except Wed"),
        (&[Tue, Wed, Thu, Fri, Sat, Sun], "Tue to Sun"),
    ] {
        let days = Days::of(days.iter().copied().collect()).unwrap();
        let trigger = ScheduleTrigger { at, days };
        let shown = schedule_text(trigger, Hours::Twelve);
        assert_eq!(shown, format!("{words} at 3:00 AM"));
    }

    let noon = |day| {
        let local = chrono::Local.with_ymd_and_hms(2026, 12, day, 12, 0, 0);
        local.unwrap().to_utc()
    };
    for (day, words) in [
        (9, "Next run today"),
        (10, "Next run tomorrow"),
        (15, "Next run Tuesday"),
        (16, "Next run Dec 16"),
    ] {
        assert_eq!(next_text(NextRun::At(noon(day)), noon(9)), words);
    }
    assert_eq!(next_text(NextRun::Paused, noon(9)), "Paused");
    assert_eq!(next_text(NextRun::Overdue, noon(9)), "Overdue");

    for (day, result, words) in [
        (9, RunResult::Started, "Last run: Started today at 12:00 PM"),
        (
            8,
            RunResult::NoMembers,
            "Last run: No accounts Tue, Dec 8 at 12:00 PM",
        ),
    ] {
        let last = ScheduleOutcome {
            at: noon(day),
            result,
        };
        assert_eq!(last_text(last, noon(9), Hours::Twelve), words);
    }
}
