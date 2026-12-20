use mira_ui::Tone;

use super::*;
use schedule::Part;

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
    assert_warlord_farm_never_starts(&scheduled, &mut cx);
    assert_eq!(scheduled.saved(farm, "through"), "2026-12-10T05:02:00Z");
    assert_eq!(scheduled.saved(farm, "last")["result"], "dotnetUnavailable");

    let handle = cx.add_window(|window, cx| {
        window.activate_window();
        let mut manager = Manager::new(
            dir.join("accounts.json"),
            HeaderValue::from_static("test"),
            cx,
        );
        manager.dotnet =
            crate::windows::dotnet::Notice::watch(window, cx, |manager| &mut manager.dotnet);
        manager
    });
    let manager = cx.update(|cx| handle.entity(cx).unwrap());
    let mut window = gpui::VisualTestContext::from_window(handle.into(), &cx);
    window.simulate_accessibility_activation();
    let launch = |setup: bool, cx: &mut gpui::TestAppContext| {
        manager.update(cx, |manager, cx| {
            if setup {
                manager.start_setup(farm, StartMode::Fresh, Conflicts::Ask, None, cx);
            } else {
                manager.run(accounts(manager, &["alt2"]), script.clone(), cx);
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
                .contains("Retry")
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

    let search = window.update(|window, cx| {
        let search = manager.read(cx).search.focus_handle(cx);
        window.focus(&search, cx);
        search
    });
    window.simulate_keystrokes("f6");
    assert!(!window.update(|window, _| search.is_focused(window)));
    manager.update(&mut cx, |manager, cx| manager.refuse("Unrelated error", cx));
    fs::remove_file(&runtime).unwrap();
    fs::rename(&saved, &runtime).unwrap();
    futures::executor::block_on(crate::packages::dotnet::install_for_skua()).unwrap();
    window.executor().advance_clock(Duration::from_secs(1));
    assert_warlord_farm_never_starts(&scheduled, &mut cx);
    let screen = accessibility_tree(&mut window).to_string();
    assert!(!screen.contains("Retry"));
    assert!(screen.contains("Unrelated error"));
    assert!(window.update(|window, _| search.is_focused(window)));

    // A later C# script can restore the runtime before Manager receives the first failure.
    manager.update(&mut cx, |manager, cx| {
        manager.runtime_failed(
            crate::scripting::RuntimeFailure::Setup("Offline".into()),
            cx,
        );
    });
    assert!(
        notice(&manager, &mut window)
            .unwrap()
            .contains("Try starting again")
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
        crate::remote::start_fresh(farm, "Warlord farm", cx)
    });
    assert_warlord_farm_never_starts(&scheduled, &mut cx);
    assert_eq!(sent.reply(), Some(Err("DotnetUnavailable".into())));

    scheduled.save_setups(&[(farm, "Warlord farm", &scheduled.warlord, &["main", "alt2"])]);
    cx.update(|cx| {
        crate::schedules::init(
            scheduled.schedules.clone(),
            dir.join("accounts.json"),
            fixed_now,
            cx,
        );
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
    let mut off = after_reset();
    off["enabled"] = serde_json::json!(false);
    let scheduled = open_with_schedules("switched-off", serde_json::json!({ "1": off }), &mut cx);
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
        scheduled.tick_until_taken(&mut cx);
        for _ in 0..moment {
            assert!(cx.executor().tick());
        }
        let started = cx.read(|cx| setup_started(scheduled.farm, cx).is_some());
        if !started {
            cx.update(|cx| edit(&scheduled, cx));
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
    let setups = serde_json::json!({ "1": after_reset(), "2": after_reset() });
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
    assert!(alert.contains("replace active work"));

    let (_manager, cx) = cx.add_window_view(|_, cx| {
        Manager::new(
            scheduled.dir.join("accounts.json"),
            HeaderValue::from_static("test"),
            cx,
        )
    });
    cx.simulate_accessibility_activation();
    cx.run_until_parked();
    let card = |cx: &mut gpui::VisualTestContext| {
        cx.read(|cx| {
            super::schedule::card_rows(
                &crate::schedules::planned(scheduled.farm, cx).unwrap(),
                crate::schedules::now(cx),
                crate::windows::clock::Hours::TwentyFour,
            )
        })
    };
    let screen = accessibility_tree(cx).to_string();
    assert!(screen.contains("Schedules paused"));
    assert!(screen.contains("View → Client, then View → Scripts"));
    assert!(screen.contains("Overdue runs"));
    assert_eq!(
        card(cx)[1],
        ("Next run", "Overdue · After recovery".into(), Tone::Warning)
    );

    std::fs::write(&legacy, "{}").unwrap();
    cx.update(|_, cx| {
        crate::script_inputs::Recovery::shown(&scheduled.warlord, cx).run(&scheduled.warlord, cx);
    });
    cx.run_until_parked();
    assert!(
        !accessibility_tree(cx)
            .to_string()
            .contains("Schedules paused")
    );
    assert_eq!(card(cx)[1].2, Tone::Neutral);
    assert_eq!(
        scheduled.saved(scheduled.farm, "last"),
        serde_json::json!({
            "at": "2026-12-10T05:02:00Z", "result": "started"
        })
    );
    std::fs::remove_dir_all(&scheduled.dir).unwrap();
}

#[test]
fn customized_schedules_keep_the_reason_a_member_could_not_start() {
    for (source, reason) in [
        (BROKEN, "scriptBroken"),
        (NEEDS_KILLS, "needsInputs"),
        (NEEDS_KILLS, "inputsUnreadable"),
    ] {
        let mut cx = gpui::TestAppContext::single();
        let scheduled = open_with_due_schedules(reason, &mut cx);
        let path = scheduled.dir.join("accounts.json");
        let mut accounts = Accounts::open(path).unwrap();
        let script = scheduled.dir.join("override.ts");
        std::fs::write(&script, source).unwrap();
        accounts
            .edit_setup(scheduled.farm, |setup| {
                setup.members[0].assignment = Some(Assignment {
                    script,
                    preset: None,
                });
            })
            .unwrap();
        if reason == "inputsUnreadable" {
            let legacy = scheduled.dir.join("script-inputs.json");
            let folder = legacy.with_extension("d");
            let script = scheduled.dir.join("override.ts");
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

fn started_once_by_two_sources(
    name: &str,
    other: impl Fn(&Scheduled, &mut gpui::TestAppContext) -> Box<dyn FnMut() -> bool>,
) {
    let mut together = 0;
    for ahead in 0.. {
        let mut cx = gpui::TestAppContext::single();
        let scheduled = open_with_due_schedules(&format!("{name}-{ahead}"), &mut cx);
        cx.update(unfake);
        for _ in 0..ahead {
            assert!(cx.executor().tick());
        }
        let started =
            |cx: &mut gpui::TestAppContext| cx.read(|cx| setup_started(scheduled.farm, cx));
        let late = started(&mut cx).is_some();
        let mut reached = other(&scheduled, &mut cx);
        let mut first = started(&mut cx);
        let mut landed = queued("alt2", &mut cx).is_some();
        while cx.executor().tick() {
            let now = started(&mut cx);
            assert!(
                first.is_none() || now == first || landed,
                "started again {ahead} ticks in, while its window was opening"
            );
            first = first.or(now);
            landed = queued("alt2", &mut cx).is_some();
        }
        assert!(landed && reached());
        assert!(cx.read(|cx| join_saved_setup(scheduled.farm, cx).is_none()));
        assert_eq!(
            scheduled.saved(scheduled.farm, "last"),
            serde_json::json!({ "at": "2026-12-10T05:02:00Z", "result": "started" })
        );
        together += usize::from(started(&mut cx) == first);
        cx.quit();
        std::fs::remove_dir_all(&scheduled.dir).unwrap();
        if late {
            break;
        }
    }
    assert!(together > 0, "the two starts never met");
}

#[test]
fn a_schedule_coming_due_as_the_manager_starts_the_same_setup_starts_it_once() {
    started_once_by_two_sources("manager-and-schedule", |scheduled, cx| {
        let path = scheduled.dir.join("accounts.json");
        let farm = scheduled.farm;
        let manager = cx.new(|cx| Manager::new(path, HeaderValue::from_static("test"), cx));
        manager.update(cx, |manager, cx| {
            manager.start_setup(farm, StartMode::Fresh, Conflicts::Ask, None, cx);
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
            cx.global_mut::<Fake>()
                .presences
                .insert(id(name), signing_in(Login::Broken("Player stopped".into())));
        }
        let phone = [("Phone", "https://phone.test", 0)];
        crate::remote::fake(&scheduled.dir, &phone, None, None, cx);
        crate::remote::start_fresh(scheduled.farm, "Warlord farm", cx)
    });
    assert_warlord_farm_never_starts(&scheduled, cx);
    assert_eq!(sent.reply(), Some(Err("PlayersFailed".into())));
    assert_eq!(
        scheduled.saved(scheduled.farm, "last")["result"],
        "unavailable"
    );
    std::fs::remove_dir_all(scheduled.dir).unwrap();
}

#[test]
fn a_dashboard_start_and_a_schedule_coming_due_start_the_same_setup_once() {
    started_once_by_two_sources("dashboard-and-schedule", |scheduled, cx| {
        let mut sent = cx.update(|cx| {
            let phone = [("Phone", "https://phone.test", 0)];
            crate::remote::fake(&scheduled.dir, &phone, None, None, cx);
            crate::remote::start_fresh(scheduled.farm, "Warlord farm", cx)
        });
        Box::new(move || sent.reply() == Some(Ok(())))
    });
}

fn shown_by_a_front_start_at_each_moment_of_a_scheduled_one(
    name: &str,
    front: impl Fn(&Scheduled, &mut gpui::TestAppContext) -> Box<dyn FnMut() -> bool>,
) {
    let mut joined = 0;
    for ahead in 0.. {
        let mut cx = gpui::TestAppContext::single();
        let scheduled = open_with_due_schedules(&format!("{name}-{ahead}"), &mut cx);
        cx.update(unfake);
        for _ in 0..ahead {
            assert!(cx.executor().tick());
        }
        let home = |cx: &mut gpui::TestAppContext| {
            cx.read(|cx| Client::home_window(&farm_home(&scheduled.dir), cx))
        };
        let late = home(&mut cx).is_some();
        let opening = cx.read(|cx| join_saved_setup(scheduled.farm, cx).is_some());
        joined += usize::from(opening);
        let mut reached = front(&scheduled, &mut cx);
        cx.run_until_parked();
        let home = home(&mut cx).unwrap();
        assert!(reached());
        assert!(
            cx.read(|cx| TabRegistry::was_shown(home.window_id(), cx)),
            "left hidden by a start {ahead} ticks in"
        );
        if opening || late {
            assert_eq!(cx.update(|cx| cx.active_window()), Some(home.into()));
        }
        cx.quit();
        std::fs::remove_dir_all(&scheduled.dir).unwrap();
        if late {
            break;
        }
    }
    assert!(joined > 0, "the front start never met the scheduled one");
    shown_after_a_window_change(name, front);
}

#[test]
fn a_manager_start_shows_the_window_a_scheduled_start_of_the_same_setup_is_opening() {
    shown_by_a_front_start_at_each_moment_of_a_scheduled_one("manager-reveals", |scheduled, cx| {
        let path = scheduled.dir.join("accounts.json");
        let farm = scheduled.farm;
        let manager = cx.new(|cx| Manager::new(path, HeaderValue::from_static("test"), cx));
        manager.update(cx, |manager, cx| {
            manager.start_setup(farm, StartMode::Fresh, Conflicts::Ask, None, cx);
        });
        let cx = cx.clone();
        Box::new(move || manager.read_with(&cx, |manager, _| manager.notice.is_none()))
    });
}

#[test]
fn a_dashboard_start_shows_the_window_a_scheduled_start_of_the_same_setup_is_opening() {
    shown_by_a_front_start_at_each_moment_of_a_scheduled_one(
        "dashboard-reveals",
        |scheduled, cx| {
            let mut sent = cx.update(|cx| {
                let phone = [("Phone", "https://phone.test", 0)];
                crate::remote::fake(&scheduled.dir, &phone, None, None, cx);
                crate::remote::start_fresh(scheduled.farm, "Warlord farm", cx)
            });
            Box::new(move || sent.reply() == Some(Ok(())))
        },
    );
}

fn shown_after_a_window_change(
    name: &str,
    front: impl Fn(&Scheduled, &mut gpui::TestAppContext) -> Box<dyn FnMut() -> bool>,
) {
    let mut cx = gpui::TestAppContext::single();
    let scheduled = open_with_schedules(name, serde_json::json!({}), &mut cx);
    cx.update(unfake);
    let shared = cx.update(|cx| Client::open(Home::Shared, false, Attention::Background, cx));
    let shared = cx.foreground_executor().block_test(shared).unwrap();
    let path = scheduled.dir.join("accounts.json");
    let mut saved = Accounts::open(path.clone()).unwrap();
    let farm = saved.setup(scheduled.farm).unwrap();
    let mut reached = front(&scheduled, &mut cx);
    let Ok(first) = cx.update(|cx| {
        super::start_saved_setup(
            farm,
            &saved,
            StartMode::Fresh,
            Conflicts::Ask,
            Attention::Background,
            cx,
        )
    }) else {
        panic!("the setup should start");
    };
    let started = cx.read(|cx| setup_started(scheduled.farm, cx));
    saved
        .edit_setup(scheduled.farm, |setup| setup.launch.new_window = false)
        .unwrap();
    let app = cx.to_async();
    let mut reading = std::pin::pin!(Accounts::for_launch(&path, &app));
    assert!(reading.as_mut().now_or_never().is_none());
    assert_eq!(
        cx.foreground_executor().block_test(first),
        DispatchOutcome::Reached
    );
    assert!(cx.read(|cx| join_saved_setup(scheduled.farm, cx).is_none()));
    cx.foreground_executor()
        .block_test(reading)
        .unwrap()
        .unwrap();
    cx.run_until_parked();
    assert!(reached());
    cx.read(|cx| {
        assert_eq!(setup_started(scheduled.farm, cx), started);
        let home = Client::home_window(&farm_home(&scheduled.dir), cx).unwrap();
        assert!(TabRegistry::was_shown(home.window_id(), cx));
        assert!(!TabRegistry::was_shown(shared.window_id(), cx));
    });
    cx.quit();
    std::fs::remove_dir_all(scheduled.dir).unwrap();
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

fn every_reset() -> crate::schedules::ScheduleTrigger {
    crate::schedules::ScheduleTrigger::Reset {
        days: crate::schedules::Days::default(),
    }
}

fn save_shown(
    manager: &gpui::Entity<Manager>,
    cx: &mut gpui::VisualTestContext,
) -> (bool, Option<(Part, String)>) {
    manager.update(cx, |manager, cx| manager.save_schedule(cx));
    cx.run_until_parked();
    schedule_form(manager, cx, |form, _| {
        (
            form.open,
            form.error
                .clone()
                .map(|(part, text)| (part, text.to_string())),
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
fn a_new_schedule_starts_at_the_reset_on_every_day_and_saves_what_was_entered(
    cx: &mut gpui::TestAppContext,
) {
    let (manager, cx, dir) = open_manager("schedule-new", None, cx);
    let daily = manager.update(cx, |manager, cx| {
        let daily = manager.id_of("Daily");
        manager.edit_schedule(daily, cx);
        daily
    });
    schedule_form(&manager, cx, |form, cx| {
        assert_eq!(form.kind, Kind::Reset);
        assert_eq!(form.days, chrono::WeekdaySet::ALL);
        assert_eq!(form.time.read(cx).text(), "");
        form.kind = Kind::Time;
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
            "trigger": { "kind": "daily", "at": "18:30:00", "days": ["Mon", "Fri"] },
            "through": NOW,
        })
    );
    assert!(manager.read_with(cx, |manager, _| !manager.dialog_open()));
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn first_reset_schedule_warns_when_inputs_are_unavailable(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_manager("schedule-first-paused", None, cx);
    let legacy = dir.join("script-inputs.json");
    std::fs::write(&legacy, "{").unwrap();
    manager.update(cx, |manager, cx| {
        crate::script_inputs::init(legacy, cx);
        manager.edit_schedule(manager.id_of("Daily"), cx);
    });
    let hint = schedule_form(&manager, cx, |form, cx| {
        form.next_reset(crate::windows::clock::Hours::Twelve, cx)
    });
    assert_eq!(
        hint.as_deref(),
        Some("Schedules paused until saved inputs are available.")
    );
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn the_reset_choice_names_the_next_run_on_the_chosen_days(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_manager("schedule-next-reset", None, cx);
    let daily = manager.update(cx, |manager, cx| {
        let daily = manager.id_of("Daily");
        let saturday = crate::schedules::ScheduleTrigger::Reset {
            days: crate::schedules::Days::of([chrono::Weekday::Sat].into_iter().collect()).unwrap(),
        };
        crate::schedules::save(daily, saturday, cx).unwrap();
        manager.edit_schedule(daily, cx);
        daily
    });
    let card = cx.read(|cx| {
        let planned = crate::schedules::planned(daily, cx).unwrap();
        super::schedule::card_rows(
            &planned,
            crate::schedules::now(cx),
            crate::windows::clock::Hours::Twelve,
        )[1]
        .clone()
    });
    assert_eq!(card.0, "Next run");
    let hint = schedule_form(&manager, cx, |form, cx| {
        form.next_reset(crate::windows::clock::Hours::Twelve, cx)
    });
    assert_eq!(hint, Some(format!("Next run {}", card.1)));
    assert!(card.1.starts_with("Dec 12 at "), "{}", card.1);

    let hint = schedule_form(&manager, cx, |form, cx| {
        form.days = chrono::WeekdaySet::EMPTY;
        form.next_reset(crate::windows::clock::Hours::Twelve, cx)
    });
    assert_eq!(hint, None);
    std::fs::remove_dir_all(dir).unwrap();
}

struct Refused {
    case: &'static str,
    kind: Kind,
    time: &'static str,
    no_days: bool,
    part: Part,
    message: &'static str,
}

#[gpui::test]
fn a_setup_left_with_no_accounts_can_still_open_its_schedule(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_manager("schedule-empty", Some("Daily"), cx);
    cx.simulate_resize(size(px(720.0), px(420.0)));
    manager.update(cx, |manager, cx| {
        crate::schedules::save(manager.id_of("Daily"), every_reset(), cx).unwrap();
        let daily = manager.id_of("Daily");
        let accounts = manager.accounts.as_mut().ok().unwrap();
        accounts
            .edit_setup(daily, |setup| setup.members.clear())
            .unwrap();
        cx.notify();
    });
    cx.run_until_parked();

    let trigger = gpui::point(px(705.0), px(62.0));
    cx.simulate_mouse_move(trigger, None, gpui::Modifiers::none());
    cx.simulate_click(trigger, gpui::Modifiers::none());
    cx.run_until_parked();

    assert!(cx.debug_bounds("menu-panel").is_some());
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn the_schedule_dialog_refuses_each_bad_entry_and_leaves_the_file_alone(
    cx: &mut gpui::TestAppContext,
) {
    let (manager, cx, dir) = open_manager("schedule-refused", None, cx);
    manager.update(cx, |manager, cx| {
        crate::schedules::save(manager.id_of("Daily"), every_reset(), cx).unwrap();
    });
    let before = schedules_file(&dir).unwrap();
    let time = |case, time| Refused {
        case,
        kind: Kind::Time,
        time,
        no_days: false,
        part: Part::Time,
        message: "Enter a time like 18:30 or 6:30 PM.",
    };
    let no_days = |case, kind| Refused {
        case,
        kind,
        time: "18:00",
        no_days: true,
        part: Part::Days,
        message: "Choose at least one day.",
    };
    let cases = [
        time("a time with one minute digit", "6:3"),
        time("a time with a space for a minute digit", "6: 3"),
        time("an hour past 23", "25:00"),
        time("an afternoon hour past 12", "13pm"),
        time("an hour alone", "18"),
        time("no time", ""),
        no_days("a time on no weekday", Kind::Time),
        no_days("a reset on no weekday", Kind::Reset),
    ];
    for Refused {
        case,
        kind,
        time,
        no_days,
        part,
        message,
    } in cases
    {
        manager.update(cx, |manager, cx| {
            manager.edit_schedule(manager.id_of("Daily"), cx)
        });
        schedule_form(&manager, cx, |form, cx| {
            form.kind = kind;
            if no_days {
                form.days = chrono::WeekdaySet::EMPTY;
            }
            set_text(&form.time, time, cx);
        });
        let shown = save_shown(&manager, cx);
        assert_eq!(shown, (true, Some((part, message.to_owned()))), "{case}");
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
    let daily = manager.update(cx, |manager, cx| {
        let daily = manager.id_of("Daily");
        crate::schedules::save(daily, every_reset(), cx).unwrap();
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
            form.kind = Kind::Time;
            set_text(&form.time, written, cx);
        });
        let shown = save_shown(&manager, cx);
        assert_eq!(
            shown,
            (
                true,
                Some((Part::Time, "Enter a time like 18:30 or 6:30 PM.".to_owned()))
            ),
            "{written:?}"
        );
        assert_eq!(schedules_file(&dir).unwrap(), before, "{written:?}");
        manager.update(cx, |manager, cx| manager.close_schedule(cx));
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn the_schedule_dialog_takes_a_time_written_each_common_way(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_manager("schedule-time-forms", None, cx);
    let daily = manager.read_with(cx, |manager, _| manager.id_of("Daily"));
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
            form.kind = Kind::Time;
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
    let (manager, cx, dir) = open_manager("schedule-hour-cycle", None, cx);
    let daily = manager.update(cx, |manager, cx| {
        let daily = manager.id_of("Daily");
        let at = chrono::NaiveTime::from_hms_opt(18, 30, 0).unwrap();
        let trigger = crate::schedules::ScheduleTrigger::Daily {
            at,
            days: crate::schedules::Days::default(),
        };
        crate::schedules::save(daily, trigger, cx).unwrap();
        daily
    });
    let schedule = |hours, cx: &mut gpui::VisualTestContext| {
        cx.read(|cx| {
            let planned = crate::schedules::planned(daily, cx).unwrap();
            super::schedule::card_rows(&planned, crate::schedules::now(cx), hours)[0]
                .1
                .clone()
        })
    };
    assert_eq!(
        schedule(crate::windows::clock::Hours::Twelve, cx),
        "Every day at 6:30 PM"
    );
    assert_eq!(
        schedule(crate::windows::clock::Hours::TwentyFour, cx),
        "Every day at 18:30"
    );
    std::fs::remove_dir_all(dir).unwrap();
}

fn refused_saving(
    name: &str,
    setup: &str,
    arrange: impl FnOnce(&mut Manager, &std::path::Path, &mut Context<Manager>),
    cx: &mut gpui::TestAppContext,
) -> (bool, Option<(Part, String)>) {
    let (manager, cx, dir) = open_manager(name, None, cx);
    manager.update(cx, |manager, cx| arrange(manager, &dir, cx));
    let before = schedules_file(&dir);
    manager.update(cx, |manager, cx| {
        manager.edit_schedule(manager.id_of(setup), cx)
    });
    let shown = save_shown(&manager, cx);
    assert_eq!(schedules_file(&dir), before);
    std::fs::remove_dir_all(dir).unwrap();
    shown
}

fn with_script(
    source: &'static str,
) -> impl FnOnce(&mut Manager, &std::path::Path, &mut Context<Manager>) {
    move |manager, dir, cx| {
        let script = dir.join("farm.ts");
        std::fs::write(&script, source).unwrap();
        manager.set_setup_script(manager.id_of("Warlord farm"), Some(script), cx);
    }
}

#[gpui::test]
fn saving_refuses_a_setup_with_no_script(cx: &mut gpui::TestAppContext) {
    let shown = refused_saving(
        "schedule-no-script",
        "Warlord farm",
        |manager, _, cx| manager.set_setup_script(manager.id_of("Warlord farm"), None, cx),
        cx,
    );
    assert_eq!(
        shown,
        (
            true,
            Some((
                Part::Setup,
                "Choose a script for this setup before scheduling it.".into()
            ))
        )
    );
}

#[gpui::test]
fn saving_a_skua_schedule_defers_the_runner_check_until_start(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_manager("schedule-skua", None, cx);
    let script = dir.join("Farm.cs");
    std::fs::write(&script, "public class Farm {}").unwrap();
    let farm = manager.update(cx, |manager, cx| {
        let farm = manager.id_of("Warlord farm");
        manager.set_setup_script(farm, Some(script), cx);
        manager.edit_schedule(farm, cx);
        farm
    });
    assert_eq!(save_shown(&manager, cx), (false, None));
    assert!(cx.read(|cx| crate::schedules::planned(farm, cx).is_some()));
    manager.update(cx, |manager, cx| {
        manager.start_setup(farm, StartMode::Fresh, Conflicts::Ask, None, cx)
    });
    cx.run_until_parked();
    assert_eq!(notice(&manager, cx).as_deref(), Some(super::SCRIPT_BROKEN));
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn saving_a_skua_schedule_checks_member_presets_without_inspecting_options(
    cx: &mut gpui::TestAppContext,
) {
    use crate::script_inputs;
    let (manager, cx, dir) = open_manager("schedule-skua-presets", None, cx);
    let script = dir.join("Farm.cs");
    std::fs::write(&script, "public class Farm {}").unwrap();
    let (farm, preset) = manager.update(cx, |manager, cx| {
        let farm = manager.id_of("Warlord farm");
        script_inputs::edit(&script, cx, |inputs| inputs.create("Daily", kills(500)));
        let preset = script_inputs::inputs(&script, cx)
            .unwrap()
            .selected_preset_id
            .unwrap();
        manager.change_setup(farm, cx, |setup| {
            setup.set_script(Some(script.clone()));
            setup.preset = Some(preset);
            setup.members[1].assignment = Some(Assignment {
                script,
                preset: Some(uuid::Uuid::new_v4()),
            });
        });
        manager.edit_schedule(farm, cx);
        (farm, preset)
    });
    let (open, error) = save_shown(&manager, cx);
    assert!(open);
    assert!(error.unwrap().1.contains("Preset missing"));
    assert!(cx.read(|cx| crate::schedules::planned(farm, cx).is_none()));
    manager.update(cx, |manager, cx| {
        manager.close_schedule(cx);
        manager.change_setup(farm, cx, |setup| {
            setup.members[1].assignment.as_mut().unwrap().preset = Some(preset);
        });
        manager.edit_schedule(farm, cx);
    });
    assert_eq!(save_shown(&manager, cx), (false, None));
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
                "This setup's script has an error, so a scheduled run couldn't start. Open it in Scripts to see it.".into()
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
                "This setup's script inputs aren't ready, so a scheduled run couldn't start. Set them in Scripts first.".into()
            ))
        )
    );
}

#[gpui::test]
fn saving_refuses_a_setup_whose_saved_inputs_cannot_be_read(cx: &mut gpui::TestAppContext) {
    let shown = refused_saving(
        "schedule-inputs-unreadable",
        "Warlord farm",
        |_, dir, cx| {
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
                "Saved script inputs can't be read, so a scheduled run couldn't start. Open Scripts to recover them.".into()
            ))
        )
    );
}

#[gpui::test]
fn closing_the_dialog_any_way_while_save_reads_the_script_saves_nothing(
    cx: &mut gpui::TestAppContext,
) {
    let (manager, cx, dir) = open_manager("schedule-closed-mid-save", None, cx);
    let daily = manager.read_with(cx, |manager, _| manager.id_of("Daily"));
    for (case, kept) in [("cancel", true), ("remove", false)] {
        manager.update(cx, |manager, cx| {
            crate::schedules::save(daily, every_reset(), cx).unwrap();
            manager.edit_schedule(daily, cx);
        });
        let saved = schedules_file(&dir).unwrap();
        schedule_form(&manager, cx, |form, cx| {
            form.kind = Kind::Time;
            set_text(&form.time, "18:30", cx);
        });
        manager.update(cx, |manager, cx| {
            manager.save_schedule(cx);
            if kept {
                manager.close_schedule(cx);
            } else {
                manager.remove_schedule(cx);
            }
        });
        cx.run_until_parked();
        let expected = if kept {
            saved
        } else {
            "{\n  \"setups\": {}\n}\n".to_owned()
        };
        assert_eq!(schedules_file(&dir).unwrap(), expected, "{case}");
        assert!(
            manager.read_with(cx, |manager, _| !manager.dialog_open()),
            "{case}"
        );
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn saving_refuses_a_start_another_setup_with_a_shared_account_makes_at_the_same_moment(
    cx: &mut gpui::TestAppContext,
) {
    let shown = refused_saving(
        "schedule-clash",
        "Warlord farm",
        |manager, _, cx| {
            let mondays = crate::schedules::ScheduleTrigger::Reset {
                days: crate::schedules::Days::of([chrono::Weekday::Mon].into_iter().collect())
                    .unwrap(),
            };
            crate::schedules::save(manager.id_of("Daily"), mondays, cx).unwrap();
        },
        cx,
    );
    assert_eq!(
        shown,
        (
            true,
            Some((
                Part::When,
                "main is also in Daily, which is scheduled to start at the same time.".into()
            ))
        )
    );
}

#[gpui::test]
fn setups_sharing_an_account_can_start_at_different_moments(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_manager("schedule-no-clash", None, cx);
    let farm = manager.update(cx, |manager, cx| {
        crate::schedules::save(manager.id_of("Daily"), every_reset(), cx).unwrap();
        let farm = manager.id_of("Warlord farm");
        manager.edit_schedule(farm, cx);
        farm
    });
    schedule_form(&manager, cx, |form, cx| {
        form.kind = Kind::Time;
        set_text(&form.time, "18:30", cx);
    });
    assert_eq!(save_shown(&manager, cx), (false, None));
    assert!(cx.read(|cx| crate::schedules::planned(farm, cx)).is_some());
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn renaming_a_setup_keeps_its_schedule_and_leaves_the_schedule_file_alone(
    cx: &mut gpui::TestAppContext,
) {
    let (manager, cx, dir) = open_manager("schedule-renamed", None, cx);
    let daily = manager.update(cx, |manager, cx| {
        let daily = manager.id_of("Daily");
        let plan = every_reset();
        crate::schedules::save(daily, plan, cx).unwrap();
        daily
    });
    let schedules = dir.join("schedules.json");
    let planned = cx.read(|cx| crate::schedules::planned(daily, cx));
    assert!(planned.is_some());
    std::fs::remove_file(&schedules).unwrap();

    cx.update(|window, cx| {
        manager.update(cx, |manager, cx| {
            manager.rename(daily, "Dailies", window, cx)
        })
    });
    assert!(!schedules.exists(), "a rename writes no schedule file");
    assert_eq!(cx.read(|cx| crate::schedules::planned(daily, cx)), planned);
    let saved = Accounts::open(dir.join("accounts.json")).unwrap();
    assert_eq!(saved.setup(daily).unwrap().name, "Dailies");
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn a_schedule_stays_with_its_setup_when_an_earlier_setup_leaves_the_file(
    cx: &mut gpui::TestAppContext,
) {
    let (manager, cx, dir) = open_manager("schedule-pinned", None, cx);
    let farm = manager.update(cx, |manager, cx| {
        let farm = manager.id_of("Warlord farm");
        let plan = every_reset();
        crate::schedules::save(farm, plan, cx).unwrap();
        farm
    });
    let path = dir.join("accounts.json");
    let mut saved: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    saved["setups"].as_array_mut().unwrap().remove(0);
    std::fs::write(&path, saved.to_string()).unwrap();

    let reopened = Accounts::open(path).unwrap();
    assert_eq!(
        reopened.setup(farm).map(|setup| setup.name.as_str()),
        Some("Warlord farm")
    );
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn accounts_whose_setup_ids_cannot_be_saved_still_load_and_start_but_take_no_schedule(
    cx: &mut gpui::TestAppContext,
) {
    use std::os::unix::fs::PermissionsExt as _;
    let dir = std::env::temp_dir().join(format!("mira-manager-unpinned-{}", std::process::id()));
    let locked = dir.join("locked");
    std::fs::create_dir_all(&locked).unwrap();
    write_scripts(&dir);
    let path = write_accounts(&locked, &dir);
    let before = std::fs::read(&path).unwrap();
    cx.update(|cx| {
        mira_ui::init(cx);
        crate::settings::init(dir.join("settings.json"), cx);
        crate::script_inputs::init(dir.join("script-inputs.json"), cx);
        crate::schedules::init(dir.join("schedules.json"), path.clone(), fixed_now, cx);
        client::init(
            dir.clone(),
            path.clone(),
            HeaderValue::from_static("test"),
            crate::army::Armies::new(dir.join("armies")),
            cx,
        );
    });
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o555)).unwrap();
    let (manager, cx) = cx
        .add_window_view(|_, cx| Manager::new(path.clone(), HeaderValue::from_static("test"), cx));
    let farm = manager.update(cx, |manager, cx| {
        let farm = manager.id_of("Warlord farm");
        manager.start_setup(farm, StartMode::Fresh, Conflicts::Ask, None, cx);
        farm
    });
    cx.run_until_parked();
    assert!(cx.update(|_, cx| Client::holding(&id("alt2"), cx).is_some()));

    let save_schedule = |cx: &mut gpui::VisualTestContext| {
        manager.update(cx, |manager, cx| manager.edit_schedule(farm, cx));
        schedule_form(&manager, cx, |form, cx| set_text(&form.time, "18:30", cx));
        manager.update(cx, |manager, cx| manager.save_schedule(cx));
        cx.run_until_parked();
        cx.read(|cx| crate::schedules::planned(farm, cx).is_some())
    };
    assert!(!save_schedule(cx));
    let refused = notice(&manager, cx).unwrap();
    assert!(
        refused.starts_with("couldn't save the schedule: couldn't save the setups' ids: "),
        "{refused}"
    );
    assert_eq!(std::fs::read(&path).unwrap(), before);
    assert!(!dir.join("schedules.json").exists());

    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert!(save_schedule(cx));
    assert_eq!(notice(&manager, cx), None);
    assert_eq!(
        Accounts::open(path).unwrap().setup(farm).unwrap().name,
        "Warlord farm"
    );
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
        let daily = manager.id_of("Daily");
        crate::schedules::save(daily, every_reset(), cx).unwrap();
        manager.edit_schedule(daily, cx);
        daily
    });
    let original = schedules_file(&dir).unwrap();
    let blocked = block_replacement(dir.join("schedules.json"));
    schedule_form(&manager, cx, |form, cx| {
        form.kind = Kind::Time;
        set_text(&form.time, "18:30", cx);
    });
    assert_eq!(save_shown(&manager, cx), (false, None));
    assert!(schedule_warning(cx));
    assert_eq!(schedules_file(&dir).unwrap(), original);
    let planned = cx.read(|cx| crate::schedules::planned(daily, cx)).unwrap();
    assert!(matches!(
        planned.trigger,
        crate::schedules::ScheduleTrigger::Daily { .. }
    ));

    cx.update(|window, _| window.remove_window());
    drop(manager);
    let (_, cx) = app.add_window_view(|_, cx| {
        Manager::new(
            dir.join("accounts.json"),
            HeaderValue::from_static("test"),
            cx,
        )
    });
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
    let daily = manager.read_with(cx, |manager, _| manager.id_of("Daily"));
    for delete_setup in [false, true] {
        let blocked = cx.update(|window, cx| {
            crate::schedules::save(daily, every_reset(), cx).unwrap();
            let blocked = block_replacement(dir.join("schedules.json"));
            manager.update(cx, |manager, cx| {
                if delete_setup {
                    let accounts = manager.accounts.as_mut().ok().unwrap();
                    while let Some(account) = accounts.list().first() {
                        accounts.remove(&account.id()).unwrap();
                    }
                    manager.delete_setup(daily, window, cx);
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
    let reset = every_reset();
    let farm = manager.update(cx, |manager, cx| {
        let farm = manager.id_of("Warlord farm");
        crate::schedules::save(manager.id_of("Daily"), reset, cx).unwrap();
        crate::schedules::save(farm, reset, cx).unwrap();
        farm
    });
    manager.update(cx, |manager, cx| {
        manager.edit_schedule(manager.id_of("Daily"), cx)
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
fn a_scheduled_run_updates_the_setup_card_and_glyph_on_its_own(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_manager("schedule-card-updates", None, cx);
    cx.update(|_, cx| {
        cx.set_global(Fake {
            presences: HashMap::new(),
            finished: HashMap::new(),
        });
    });
    let at = fixed_now() + chrono::TimeDelta::minutes(1);
    let local = |at: chrono::DateTime<chrono::Utc>| {
        at.with_timezone(&chrono::Local)
            .format("%b %-d at %H:%M")
            .to_string()
    };
    let daily = at.with_timezone(&chrono::Local).time();
    let farm = manager.update(cx, |manager, cx| {
        let farm = manager.id_of("Warlord farm");
        crate::schedules::save(
            farm,
            crate::schedules::ScheduleTrigger::Daily {
                at: daily,
                days: crate::schedules::Days::default(),
            },
            cx,
        )
        .unwrap();
        farm
    });
    cx.run_until_parked();
    let rows = |cx: &mut gpui::VisualTestContext| {
        cx.read(|cx| {
            let planned = crate::schedules::planned(farm, cx).unwrap();
            super::schedule::card_rows(
                &planned,
                crate::schedules::now(cx),
                crate::windows::clock::Hours::TwentyFour,
            )
        })
    };
    let schedule = format!("Every day at {}", daily.format("%H:%M"));
    assert_eq!(
        rows(cx),
        [
            ("Schedule", schedule.clone(), Tone::Neutral),
            ("Next run", local(at), Tone::Neutral),
        ]
    );
    assert!(cx.debug_bounds("scheduled-Warlord farm").is_some());

    cx.executor().advance_clock(Duration::from_secs(60));
    cx.run_until_parked();
    assert_eq!(
        rows(cx),
        [
            ("Schedule", schedule, Tone::Neutral),
            (
                "Next run",
                local(at + chrono::TimeDelta::days(1)),
                Tone::Neutral
            ),
            (
                "Last run",
                format!("Setup not found · {}", local(at)),
                Tone::Danger
            ),
        ]
    );
    std::fs::remove_dir_all(dir).unwrap();
}
