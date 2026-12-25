use super::*;
use crate::windows::manager::{Noted, Same};

#[gpui::test]
fn a_manual_run_checks_live_work_after_reading_and_again_at_confirmation(
    cx: &mut gpui::TestAppContext,
) {
    let (manager, cx, dir) = open_manager("manual-conflicts", None, cx);
    init_client(&dir, cx);
    let hunt = dir.join("hunt.ts");
    let running = |script: &str, cx: &mut gpui::App| {
        let state = ScriptState::test(
            dir.join(script).to_str().unwrap(),
            ScriptPhase::Running,
            None,
        );
        set_presence(
            id("main"),
            online("main", "battleon", "Enter", Some(state)),
            cx,
        );
    };
    manager.update(cx, |manager, cx| {
        cx.default_global::<TabRegistry>().detached = true;
        account_settings::init(dir.join("characters"), cx);
        supply(HashMap::new(), cx);
        crate::script_inputs::save(&hunt, kills(500), cx);
        manager.run(accounts(cx, &["main"]), hunt.clone(), cx);
        running("daily.ts", cx);
    });
    cx.run_until_parked();
    let check_prompt = |cx: &mut gpui::VisualTestContext| {
        manager.read_with(cx, |manager, cx| {
            assert!(Client::clients(cx).is_empty());
            assert!(
                manager
                    .confirm
                    .as_ref()
                    .is_some_and(|c| c.open && matches!(c.ask, Ask::Run { .. }))
            );
        });
    };
    check_prompt(cx);
    cx.update(|_, cx| {
        crate::script_inputs::save(&hunt, kills(750), cx);
        running("warlord.ts", cx);
        manager.update(cx, |m, cx| m.confirm(cx));
    });
    cx.run_until_parked();
    check_prompt(cx);
    manager.update(cx, |m, cx| m.confirm(cx));
    cx.run_until_parked();
    let [client] = cx.update(|_, cx| Client::clients(cx)).try_into().unwrap();
    assert_eq!(listed_in(&client, cx), [(hunt, Some(kills(500)))]);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_script_changed_while_replacing_is_asked_about_leaves_the_running_one_alone() {
    let taking = |key: &str| {
        format!(
            r#"export const inputs = {{ {key}: {{type: "number", label: "Kills", default: 1}} }};"#
        )
    };
    for (change, changed, refused) in [
        (
            "broken",
            "export default function* ( {".to_owned(),
            "Mira couldn't read the script. Check it in Scripts.",
        ),
        (
            "renamed",
            taking("count"),
            "Check the script inputs or choose another preset.",
        ),
    ] {
        let mut app = gpui::TestAppContext::single();
        let name = format!("{change}-while-asking");
        let (manager, cx, dir) = open_manager(&name, None, &mut app);
        init_client(&dir, cx);
        let hunt = dir.join("hunt.ts");
        std::fs::write(&hunt, taking("kills")).unwrap();
        manager.update(cx, |manager, cx| {
            let noted = Noted {
                same: Same::Restart,
                values: None,
                typed: true,
            };
            let targets = accounts(cx, &["main"]);
            manager.run_with(targets, hunt.clone(), Some(kills(7)), Some(noted), cx);
            let daily = ended("daily.ts", ScriptPhase::Running, Instant::now());
            set_presence(
                id("main"),
                online("main", "yulgar", "Enter", Some(daily)),
                cx,
            );
        });
        cx.run_until_parked();
        assert_eq!(busy_in_prompt(&manager, cx).unwrap(), ["main"], "{change}");
        std::fs::write(&hunt, changed).unwrap();
        manager.update(cx, |manager, cx| manager.confirm(cx));
        cx.run_until_parked();
        assert!(
            cx.update(|_, cx| Client::clients(cx)).is_empty(),
            "{change}"
        );
        assert_eq!(notice(&manager, cx).as_deref(), Some(refused));
        app.quit();
        std::fs::remove_dir_all(dir).unwrap();
    }
}

#[gpui::test]
fn a_manual_run_matches_effective_inputs_and_asks_before_replacing_different_values(
    cx: &mut gpui::TestAppContext,
) {
    let (manager, cx, dir) = open_manager("manual-values", None, cx);
    init_client(&dir, cx);
    let hunt = dir.join("hunt.ts");
    std::fs::write(
        &hunt,
        r#"export const inputs = { kills: {type: "number", label: "Kills", default: 500} };"#,
    )
    .unwrap();
    manager.update(cx, |manager, cx| {
        let state = ScriptState::test(hunt.to_str().unwrap(), ScriptPhase::Running, None);
        let mut summary = Summary::test(Login::Online, Some(state));
        std::sync::Arc::make_mut(&mut summary.script).effective_inputs = Some(kills(500).into());
        set_presence(id("main"), Presence::Open(summary), cx);
        manager.run(accounts(cx, &["main"]), hunt.clone(), cx);
    });
    cx.run_until_parked();
    manager.update(cx, |manager, cx| {
        assert!(manager.confirm.is_none());
        crate::script_inputs::save(&hunt, kills(750), cx);
        manager.run(accounts(cx, &["main"]), hunt.clone(), cx);
    });
    cx.run_until_parked();
    manager.read_with(cx, |manager, cx| {
        assert!(Client::clients(cx).is_empty());
        assert!(
            manager
                .confirm
                .as_ref()
                .is_some_and(|c| c.open && matches!(c.ask, Ask::Run { .. }))
        );
    });
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_start_that_finds_a_busy_account_can_replace_wait_behind_or_leave_its_script() {
    for (conflicts, held) in [
        (Conflicts::Replace, [true, true]),
        (Conflicts::Enqueue, [true, true]),
        (Conflicts::Skip, [false, true]),
    ] {
        let mut app = gpui::TestAppContext::single();
        let (manager, cx, dir) = open_manager(
            &format!("start-{conflicts:?}"),
            Some("Warlord farm"),
            &mut app,
        );
        init_client(&dir, cx);
        manager.update(cx, |manager, cx| {
            cx.default_global::<TabRegistry>().detached = true;
            account_settings::init(dir.join("characters"), cx);
            let hunting = ended("hunt.ts", ScriptPhase::Running, Instant::now());
            supply(
                HashMap::from([(id("main"), online("main", "yulgar", "Enter", Some(hunting)))]),
                cx,
            );
            manager.start_current(cx);
        });
        cx.run_until_parked();
        manager.read_with(cx, |manager, cx| {
            let prompt = manager.confirm.as_ref().filter(|confirm| confirm.open);
            let Some(Ask::Start { name, busy, .. }) = prompt.map(|confirm| &confirm.ask) else {
                panic!("a start should ask about the account at work");
            };
            assert_eq!(
                (name.as_str(), busy.names()),
                ("Warlord farm", vec!["main".to_owned()])
            );
            assert!(Client::clients(cx).is_empty());
        });
        cx.update(|_, cx| {
            manager.update(cx, |manager, cx| match &conflicts {
                Conflicts::Replace => manager.confirm(cx),
                _ => manager.start_beside(conflicts.clone(), cx),
            })
        });
        cx.run_until_parked();
        let accounts = ["main", "alt2"].map(id);
        let holds = cx.read(|cx| accounts.map(|account| Client::holding(&account, cx).is_some()));
        assert_eq!(holds, held, "{conflicts:?}");
        app.quit();
        std::fs::remove_dir_all(dir).unwrap();
    }
}

fn busy_in_prompt(
    manager: &gpui::Entity<Manager>,
    cx: &mut gpui::VisualTestContext,
) -> Option<Vec<String>> {
    manager.read_with(cx, |manager, _| {
        match &manager.confirm.as_ref().filter(|confirm| confirm.open)?.ask {
            Ask::Start { busy, .. } => Some(busy.names()),
            Ask::Run { agreed, .. } => {
                let names = agreed.conflicts.iter().map(|found| found.name.clone());
                Some(names.collect())
            }
            _ => None,
        }
    })
}

#[test]
fn a_confirmed_replacement_asks_again_once_another_account_gets_busy() {
    for setup in [true, false] {
        let mut app = gpui::TestAppContext::single();
        let name = format!("confirmed-{setup}");
        let (manager, cx, dir) = open_manager(&name, Some("Warlord farm"), &mut app);
        init_client(&dir, cx);
        let work = |username: &str, script: &str, cx: &mut gpui::App| {
            let running = ended(script, ScriptPhase::Running, Instant::now());
            let presence = online(username, "yulgar", "Enter", Some(running));
            set_presence(id(username), presence, cx);
        };
        manager.update(cx, |manager, cx| {
            cx.default_global::<TabRegistry>().detached = true;
            account_settings::init(dir.join("characters"), cx);
            supply(HashMap::new(), cx);
            work("main", "hunt.ts", cx);
            if setup {
                manager.start_current(cx);
            } else {
                let members = accounts(cx, &["main", "alt2"]);
                manager.run(members, dir.join("warlord.ts"), cx);
            }
        });
        cx.run_until_parked();
        assert_eq!(busy_in_prompt(&manager, cx).unwrap(), ["main"]);

        cx.update(|_, cx| {
            if setup {
                manager.update(cx, |manager, cx| manager.confirm(cx));
                work("alt2", "daily.ts", cx);
            } else {
                work("alt2", "daily.ts", cx);
                manager.update(cx, |manager, cx| manager.confirm(cx));
            }
        });
        cx.run_until_parked();
        assert_eq!(busy_in_prompt(&manager, cx).unwrap(), ["main", "alt2"]);
        assert!(!cx.read(|cx| dispatched("main", cx) || dispatched("alt2", cx)));

        cx.update(|_, cx| work("main", "daily.ts", cx));
        manager.update(cx, |manager, cx| manager.confirm(cx));
        cx.run_until_parked();
        assert_eq!(
            busy_in_prompt(&manager, cx).unwrap(),
            ["main", "alt2"],
            "main started another script"
        );

        manager.update(cx, |manager, cx| manager.confirm(cx));
        cx.run_until_parked();
        assert_eq!(busy_in_prompt(&manager, cx), None);
        assert!(cx.read(|cx| dispatched("main", cx) && dispatched("alt2", cx)));
        app.quit();
        std::fs::remove_dir_all(dir).unwrap();
    }
}

fn waiting_to_open(username: &str, cx: &gpui::App) -> Option<(PathBuf, usize)> {
    let account = id(username);
    let states = Client::presences_across(&games(cx), [account.clone()], cx);
    let presence = &states[&account];
    match presence {
        Presence::Waiting(Waits::ToOpen(Some(launch))) => {
            Some((presence.queued()?.to_path_buf(), launch.waiting))
        }
        _ => None,
    }
}

#[test]
fn a_confirmed_replacement_asks_again_once_more_scripts_queue_behind_a_closed_account() {
    for appended in [false, true] {
        let mut app = gpui::TestAppContext::single();
        let name = format!("queued-behind-{appended}");
        let (manager, cx, dir) = open_manager(&name, None, &mut app);
        init_client(&dir, cx);
        let (daily, more) = cx.update(|_, cx| {
            cx.default_global::<TabRegistry>().detached = true;
            account_settings::init(dir.join("characters"), cx);
            start_one(&setup_named("Warlord farm", cx), cx);
            let daily = id_of("Daily", cx);
            let members = vec![id("alt2")];
            AccountsStore::edit_setup(daily, |setup| setup.members = members.clone(), cx).unwrap();
            let hunt = vec![Step::of(dir.join("hunt.ts"))];
            (daily, Setup::new("More".into(), members, hunt))
        });
        cx.run_until_parked();
        let warlord = dir.join("warlord.ts");
        assert_eq!(
            cx.read(|cx| waiting_to_open("alt2", cx)),
            Some((warlord.clone(), 1))
        );
        manager.update(cx, |manager, cx| {
            manager.start_setup(daily, Conflicts::Ask, cx);
        });
        cx.run_until_parked();
        assert_eq!(busy_in_prompt(&manager, cx).unwrap(), ["alt2"]);

        if appended {
            cx.update(|_, cx| {
                start_now(&more, Conflicts::Enqueue, Attention::Background, cx).detach();
            });
            cx.run_until_parked();
            manager.update(cx, |m, cx| m.confirm(cx));
            cx.run_until_parked();
            assert_eq!(busy_in_prompt(&manager, cx).unwrap(), ["alt2"]);
            assert_eq!(
                cx.read(|cx| waiting_to_open("alt2", cx)),
                Some((warlord, 2))
            );
        }
        manager.update(cx, |m, cx| m.confirm(cx));
        cx.run_until_parked();
        assert_eq!(busy_in_prompt(&manager, cx), None);
        assert_eq!(
            cx.read(|cx| waiting_to_open("alt2", cx)),
            Some((dir.join("daily.ts"), 1))
        );
        app.quit();
        std::fs::remove_dir_all(dir).unwrap();
    }
}

#[gpui::test]
fn a_manual_run_asks_before_replacing_scripts_a_closed_account_waits_to_open_with(
    cx: &mut gpui::TestAppContext,
) {
    let (manager, cx, dir) = open_manager("run-over-waiting", None, cx);
    init_client(&dir, cx);
    cx.update(|_, cx| {
        cx.default_global::<TabRegistry>().detached = true;
        account_settings::init(dir.join("characters"), cx);
        start_one(&setup_named("Warlord farm", cx), cx);
    });
    cx.run_until_parked();
    let [warlord, hunt] = ["warlord.ts", "hunt.ts"].map(|name| dir.join(name));
    manager.update(cx, |manager, cx| {
        manager.run(accounts(cx, &["alt2"]), hunt.clone(), cx);
    });
    cx.run_until_parked();
    assert_eq!(busy_in_prompt(&manager, cx).unwrap(), ["alt2"]);
    let waiting = |cx: &gpui::App| waiting_to_open("alt2", cx);
    assert_eq!(cx.read(waiting), Some((warlord, 1)));
    manager.update(cx, |manager, cx| manager.confirm(cx));
    cx.run_until_parked();
    assert_eq!(cx.read(waiting), Some((hunt.clone(), 1)));

    let game = cx.read(|cx| Client::holding(&id("alt2"), cx)).unwrap();
    game.update(cx, |client, window, cx| client.take_turn(window, cx))
        .unwrap();
    cx.run_until_parked();
    let opened = game
        .read_with(cx, |client, cx| {
            let tab = client.session_of(&id("alt2"), cx).expect("alt2 opened");
            let entries = client.sessions()[tab].view.read(cx).script.entries();
            entries
                .into_iter()
                .map(|entry| (entry.script, entry.values))
                .collect::<Vec<_>>()
        })
        .unwrap();
    assert_eq!(opened, [(hunt, Some(Default::default()))]);
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn confirming_a_manual_run_asks_about_a_setup_started_since(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_manager("run-then-setup", None, cx);
    init_client(&dir, cx);
    let hunts = vec![Step::of(dir.join("hunt.ts"))];
    cx.update(|_, cx| {
        cx.default_global::<TabRegistry>().detached = true;
        account_settings::init(dir.join("characters"), cx);
        start_one(&Setup::new("Hunts".into(), vec![id("main")], hunts), cx);
    });
    cx.run_until_parked();
    manager.update(cx, |manager, cx| {
        let targets = accounts(cx, &["main", "alt2"]);
        manager.run(targets, dir.join("daily.ts"), cx);
    });
    cx.run_until_parked();
    assert_eq!(busy_in_prompt(&manager, cx).unwrap(), ["main"]);

    cx.update(|_, cx| {
        let mut farm = setup_named("Warlord farm", cx);
        farm.members = vec![id("alt2")];
        start_one(&farm, cx);
        manager.update(cx, |manager, cx| manager.confirm(cx));
    });
    cx.run_until_parked();
    assert_eq!(busy_in_prompt(&manager, cx).unwrap(), ["main", "alt2"]);
    let waiting = cx.read(|cx| waiting_to_open("alt2", cx));
    assert_eq!(waiting, Some((dir.join("warlord.ts"), 1)));
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_manual_run_that_never_starts_leaves_a_setup_on_its_way_alone() {
    for ending in ["unreadable inputs", "dismissed", "manager closed"] {
        let mut app = gpui::TestAppContext::single();
        let name = format!("run-abandoned-{}", ending.replace(' ', "-"));
        let (manager, cx, dir) = open_manager(&name, None, &mut app);
        init_client(&dir, cx);
        cx.update(|_, cx| {
            cx.default_global::<TabRegistry>().detached = true;
            account_settings::init(dir.join("characters"), cx);
            if ending == "unreadable inputs" {
                let unreadable = dir.join("unreadable.json");
                std::fs::write(&unreadable, "{").unwrap();
                crate::script_inputs::init(unreadable, cx);
            }
            start_one(&setup_named("Warlord farm", cx), cx);
            manager.update(cx, |manager, cx| {
                manager.run(accounts(cx, &["alt2"]), dir.join("hunt.ts"), cx);
            });
            assert!(Client::clients(cx).is_empty());
        });
        match ending {
            "unreadable inputs" => {
                assert_eq!(notice(&manager, cx).as_deref(), Some(INPUTS_UNREADABLE));
            }
            "dismissed" => {
                while busy_in_prompt(&manager, cx).is_none() {
                    assert!(cx.executor().tick());
                }
                manager.update(cx, |manager, cx| manager.dismiss(cx));
            }
            _ => cx.update(|window, _| window.remove_window()),
        }
        drop(manager);
        cx.run_until_parked();
        assert_eq!(
            queued("alt2", &mut cx.cx).unwrap().1,
            dir.join("warlord.ts"),
            "{ending}"
        );
        app.quit();
        std::fs::remove_dir_all(dir).unwrap();
    }
}

#[gpui::test]
fn a_run_from_the_dialog_asks_about_a_setup_still_being_checked(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_manager("run-beside-check", None, cx);
    init_client(&dir, cx);
    let _checking = manager.update(cx, |manager, cx| {
        cx.default_global::<TabRegistry>().detached = true;
        account_settings::init(dir.join("characters"), cx);
        let pending = PendingRuns::edit(cx);
        let accepted = pending.accept();
        let checking = pending.validate(&id("alt2"), accepted);
        let noted = Noted {
            same: Same::Leave,
            values: None,
            typed: false,
        };
        let targets = accounts(cx, &["alt2"]);
        manager.run_with(targets, dir.join("hunt.ts"), None, Some(noted), cx);
        checking
    });
    cx.run_until_parked();
    assert_eq!(busy_in_prompt(&manager, cx).unwrap(), ["alt2"]);
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn a_start_that_finds_busy_accounts_can_be_cancelled(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_manager("start-cancelled", Some("Warlord farm"), cx);
    init_client(&dir, cx);
    cx.simulate_accessibility_activation();
    let busy = |names: &[&str]| {
        let hunting = ended("hunt.ts", ScriptPhase::Running, Instant::now());
        names
            .iter()
            .map(|name| {
                let presence = online(name, "yulgar", "Enter", Some(hunting.clone()));
                (id(name), presence)
            })
            .collect()
    };
    for (names, some_free) in [(&["main", "alt2"][..], false), (&["main"], true)] {
        manager.update(cx, |manager, cx| {
            supply(busy(names), cx);
            manager.start_current(cx);
        });
        cx.run_until_parked();
        assert_eq!(busy_in_prompt(&manager, cx).unwrap(), names);
        let screen = accessibility_tree(cx).to_string();
        for action in ["Cancel", "Add to queue", "Replace"] {
            assert!(screen.contains(action), "{action}");
        }
        assert_eq!(screen.contains("Skip busy"), some_free);
        manager.update(cx, |manager, cx| manager.dismiss(cx));
        cx.run_until_parked();
    }
    assert!(!cx.read(|cx| dispatched("main", cx) || dispatched("alt2", cx)));
    std::fs::remove_dir_all(dir).unwrap();
}

fn dashboard_farm(name: &str, cx: &mut gpui::TestAppContext) -> Scheduled {
    let scheduled = open_with_schedules(name, serde_json::json!({}), cx);
    cx.update(|cx| {
        Client::bind(cx);
        cx.default_global::<TabRegistry>().detached = true;
        account_settings::init(scheduled.dir.join("characters"), cx);
        let phone = [("Phone", "https://phone.test", 0)];
        crate::remote::fake(&scheduled.dir, &phone, None, None, cx);
    });
    cx.run_until_parked();
    scheduled
}

#[gpui::test]
fn a_dashboard_start_refuses_a_replacement_while_reading_inputs(cx: &mut gpui::TestAppContext) {
    let scheduled = dashboard_farm("dashboard-start-reuse", cx);
    let mut sent = cx.update(|cx| crate::remote::start_setup(scheduled.farm, "Warlord farm", cx));
    assert!(cx.executor().tick());
    assert_eq!(sent.reply(), None);
    let replacement = SetupId::numbered(41);
    scheduled.save_setups(&[(replacement, "Warlord farm", &scheduled.warlord, &["alt3"])]);
    cx.update(crate::accounts::AccountsStore::reload);
    cx.run_until_parked();
    assert_eq!(sent.reply(), Some(Err("Gone".into())));
    assert_warlord_farm_never_starts(&scheduled, cx);
    assert!(!cx.read(|cx| dispatched("alt3", cx)));
    std::fs::remove_dir_all(scheduled.dir).unwrap();
}

#[gpui::test]
fn a_dashboard_stop_for_a_deleted_setup_leaves_its_namesake_queued(cx: &mut gpui::TestAppContext) {
    let scheduled = dashboard_farm("dashboard-stop-reuse", cx);
    let replacement = SetupId::numbered(41);
    scheduled.save_setups(&[(
        replacement,
        "Warlord farm",
        &scheduled.warlord,
        &["main", "alt3"],
    )]);
    cx.update(crate::accounts::AccountsStore::reload);
    let mut start = cx.update(|cx| crate::remote::start_setup(replacement, "Warlord farm", cx));
    cx.run_until_parked();
    assert_eq!(start.reply(), Some(Ok(())));
    let pending = queued("alt3", cx).unwrap();
    assert_eq!(pending.1, scheduled.warlord);

    let mut stale = cx.update(|cx| crate::remote::stop_setup(scheduled.farm, "Warlord farm", cx));
    cx.run_until_parked();
    assert_eq!(stale.reply(), Some(Err("Gone".into())));
    assert_eq!(queued("alt3", cx), Some(pending));

    let mut current = cx.update(|cx| crate::remote::stop_setup(replacement, "Warlord farm", cx));
    cx.run_until_parked();
    assert_eq!(current.reply(), Some(Ok(())));
    assert_eq!(queued("alt3", cx), None);
    std::fs::remove_dir_all(scheduled.dir).unwrap();
}

#[gpui::test]
fn a_dashboard_stop_reaches_members_added_outside_mira(cx: &mut gpui::TestAppContext) {
    let scheduled = dashboard_farm("dashboard-stop-outside", cx);
    let alt3 = Setup::new(
        "Alone".into(),
        vec![id("alt3")],
        vec![Step::of(&scheduled.warlord)],
    );
    cx.update(|cx| start_one(&alt3, cx));
    cx.run_until_parked();
    assert!(cx.read(|cx| dispatched("alt3", cx)));

    let members = ["main", "alt2", "alt3"];
    scheduled.save_setups(&[(scheduled.farm, "Warlord farm", &scheduled.warlord, &members)]);
    let mut stop = cx.update(|cx| crate::remote::stop_setup(scheduled.farm, "Warlord farm", cx));
    cx.run_until_parked();
    assert_eq!(stop.reply(), Some(Ok(())));
    assert_eq!(queued("alt3", cx), None);
    std::fs::remove_dir_all(scheduled.dir).unwrap();
}

fn overlapping_setups(
    name: &str,
    cx: &mut gpui::TestAppContext,
    check: impl FnOnce(&[Setup; 2], &gpui::Entity<Manager>, &mut gpui::VisualTestContext),
) {
    let (manager, cx, dir) = open_manager(name, Some("Daily"), cx);
    init_client(&dir, cx);
    let setups = cx.update(|_, cx| {
        cx.default_global::<TabRegistry>().detached = true;
        account_settings::init(dir.join("characters"), cx);
        Client::open(Home::Shared, false, Attention::Front, cx).detach();
        ["Daily", "Warlord farm"].map(|name| {
            let edit = |setup: &mut Setup| {
                setup.members.truncate(1);
                setup.launch.new_window = false;
            };
            AccountsStore::edit_setup(id_of(name, cx), edit, cx).unwrap();
            setup_named(name, cx)
        })
    });
    cx.run_until_parked();
    check(&setups, &manager, cx);
    std::fs::remove_dir_all(dir).unwrap();
}

fn open_main(cx: &mut gpui::App) -> gpui::Entity<crate::windows::PlayerView> {
    Client::holding(&id("main"), cx)
        .unwrap()
        .update(cx, |client, _, _| {
            let [tab] = client.views().try_into().expect("one tab opened");
            tab
        })
        .unwrap()
}

#[gpui::test]
fn stopping_a_setup_stops_whatever_its_members_have_waiting(cx: &mut gpui::TestAppContext) {
    overlapping_setups("overlap", cx, |[daily, farm], _, cx| {
        cx.update(|_, cx| {
            start_one(farm, cx);
            assert_eq!(at_work(daily, cx), (0, 1));
            crate::fleet::commands::stop_setup(daily, cx);
            assert_eq!(at_work(farm, cx), (0, 0));
            assert!(!dispatched("main", cx));
        });
    });
}

#[gpui::test]
fn replacing_the_scripts_of_a_waiting_account_keeps_its_login_position(
    cx: &mut gpui::TestAppContext,
) {
    overlapping_setups("changed-script", cx, |[daily, farm], _, cx| {
        cx.update(|_, cx| {
            let main = id("main");
            start_one(daily, cx);
            let game = Client::holding(&main, cx).unwrap();
            let alt2 = accounts(cx, &["alt2"]).remove(0);
            game.update(cx, |client, window, cx| {
                client.launch(&alt2, Attention::Background, window, cx);
            })
            .unwrap();
            start_now(farm, Conflicts::Replace, Attention::Background, cx).detach();
            assert_eq!(game.read(cx).unwrap().waiting(&main), Some((1, 2)));
        });
        cx.run_until_parked();
        cx.update(|_, cx| {
            let entries = open_main(cx).read(cx).script.entries();
            assert_eq!(entries.len(), 1);
            assert_eq!(entries[0].script, farm.queue[0].script);
        });
    });
}

#[gpui::test]
fn confirming_a_stop_reaches_an_account_that_opened_while_it_asked(cx: &mut gpui::TestAppContext) {
    overlapping_setups("stop-after-transfer", cx, |[daily, _], manager, cx| {
        cx.update(|_, cx| {
            start_one(daily, cx);
            manager.update(cx, |manager, cx| manager.stop_setup(cx));
        });
        cx.run_until_parked();
        cx.update(|_, cx| {
            let tab = open_main(cx);
            assert!(tab.read(cx).script.status().playing);
            manager.update(cx, |manager, cx| manager.confirm(cx));
            assert!(!tab.read(cx).script.status().playing);
        });
    });
}

#[gpui::test]
fn a_tab_waiting_to_log_in_keeps_its_place_when_it_signs_in_as_another_character(
    cx: &mut gpui::TestAppContext,
) {
    use crate::{automation::sign_in::ConnectionStatus, domain::player::Identity};

    overlapping_setups("tab-login", cx, |[daily, _], _, cx| {
        cx.update(|_, cx| start_one(daily, cx));
        cx.run_until_parked();
        let game = cx.update(|_, cx| {
            let tab = open_main(cx);
            let game = Client::holding(&id("main"), cx).unwrap();
            tab.update(cx, |tab, cx| {
                tab.edit_queue(cx, |queue| queue.clear());
                tab.signed_in(ConnectionStatus::Disconnected(Relogin::Off), cx);
            });
            assert!(Client::log_in(&tab, cx));
            assert!(game.read(cx).unwrap().waiting(&id("main")).is_some());
            let player = Identity {
                name: "alt1".into(),
                guild: None,
                level: Some(100),
                class: None,
            };
            tab.update(cx, |tab, cx| {
                tab.signed_in(
                    ConnectionStatus::Online {
                        server: None,
                        player,
                    },
                    cx,
                );
            });
            game
        });
        game.update(cx, |client, window, cx| client.take_turn(window, cx))
            .unwrap();
        cx.run_until_parked();
        cx.update(|_, cx| {
            assert_eq!(Client::holding(&id("alt1"), cx), Some(game));
            assert_eq!(TabRegistry::open_tabs(cx), 1);
            assert!(Client::holding(&id("main"), cx).is_none());
        });
    });
}
