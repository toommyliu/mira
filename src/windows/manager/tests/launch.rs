use super::*;

#[test]
fn reopening_mira_opens_the_configured_window_only_when_all_windows_are_closed() {
    let mut cx = gpui::TestAppContext::single();
    let dir = std::env::temp_dir().join(format!("mira-reopen-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let settings = dir.join("settings.json");
    std::fs::write(&settings, r#"{"start":"manager"}"#).unwrap();
    let client = cx.update(|cx| {
        mira_ui::init(cx);
        crate::settings::init(settings, cx);
        crate::packages::init_against(String::new(), dir.join("packages"), dir.join("skua"), cx);
        init_schedules(&dir, fixed_now, cx);
        client::init(
            dir.clone(),
            HeaderValue::from_static("test"),
            crate::army::Armies::new(dir.join("armies")),
            cx,
        );
        Client::open(Home::Shared, false, Attention::Front, cx)
    });
    let client = cx.foreground_executor().block_test(client).unwrap();
    let launched = cx.update(client::open_launch_window);
    assert!(cx.foreground_executor().block_test(launched));
    assert_eq!(cx.windows(), [client.into()]);
    cx.update(|cx| {
        crate::windows::packets::open(
            client.entity(cx).unwrap(),
            crate::windows::ToolTarget::Selected,
            cx,
        );
    });
    cx.run_until_parked();
    assert_eq!(cx.windows().len(), 2);
    client
        .update(&mut cx, |_, window, _| window.remove_window())
        .unwrap();
    assert!(cx.windows().is_empty());

    let launched = cx.update(client::open_launch_window);
    assert!(cx.foreground_executor().block_test(launched));
    let [manager] = cx.windows().try_into().unwrap();
    assert!(manager.downcast::<Manager>().is_some());
    let launched = cx.update(client::open_launch_window);
    assert!(cx.foreground_executor().block_test(launched));
    assert_eq!(cx.windows(), [manager]);
    cx.quit();
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn running_a_script_logs_in_a_signed_out_tab_that_waits_to_restart_it(
    cx: &mut gpui::TestAppContext,
) {
    let (manager, cx, dir) = open_manager("run-held", None, cx);
    init_client(&dir, cx);
    let damaged = dir.join("broken-inputs.json");
    std::fs::write(&damaged, "{ not json").unwrap();
    manager.update(cx, |manager, cx| {
        crate::script_inputs::init(damaged, cx);
        let hunt = script("hunt.ts");
        let held = ScriptState::test(hunt.to_str().unwrap(), ScriptPhase::Held, None);
        let dropped = Presence::Open(Summary::test(Login::Disconnected(Relogin::Off), Some(held)));
        set_presence(id("main"), dropped, cx);
        manager.run(accounts(cx, &["main"]), hunt, cx);
        assert!(manager.confirm.is_none());
    });
    cx.run_until_parked();
    let clients = cx.update(|_, cx| Client::clients(cx));
    let [client] = clients.as_slice() else {
        panic!("{} windows opened to log the account in", clients.len());
    };
    let main = id("main");
    let asked = client.read_with(cx, |client, cx| {
        client.holds(&main, cx) || TabRegistry::unopened(&main, cx).is_some()
    });
    assert!(asked, "the window was not asked to open the account");
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_run_and_a_setup_start_keep_the_inputs_saved_when_they_were_asked_for() {
    for start_setup in [false, true] {
        let mut app = gpui::TestAppContext::single();
        let (manager, cx, dir) = open_manager("asked-inputs", None, &mut app);
        init_client(&dir, cx);
        let hunt = dir.join("warlord.ts");
        cx.update(|_, cx| {
            cx.default_global::<TabRegistry>().detached = true;
            account_settings::init(dir.join("characters"), cx);
            crate::script_inputs::save(&hunt, kills(1), cx);
        });
        let farm = cx.read(|cx| id_of("Warlord farm", cx));
        manager.update(cx, |manager, cx| {
            if start_setup {
                manager.start_setup(farm, Conflicts::Ask, cx);
            } else {
                manager.run(accounts(cx, &["main"]), hunt.clone(), cx);
            }
        });
        while start_setup && !cx.read(|cx| dispatched("main", cx)) {
            assert!(cx.executor().tick());
        }
        cx.update(|_, cx| crate::script_inputs::save(&hunt, kills(2), cx));
        cx.run_until_parked();

        let [client] = cx.update(|_, cx| Client::clients(cx)).try_into().unwrap();
        assert_eq!(listed_in(&client, cx), [(hunt, Some(kills(1)))]);
        app.quit();
        std::fs::remove_dir_all(dir).unwrap();
    }
}

#[gpui::test]
fn a_manual_run_still_checking_inputs_is_cancelled_when_the_manager_closes(
    cx: &mut gpui::TestAppContext,
) {
    let (manager, cx, dir) = open_manager("manual-closed", None, cx);
    init_client(&dir, cx);
    cx.update(|window, cx| {
        manager.update(cx, |m, cx| {
            m.run(accounts(cx, &["main"]), dir.join("hunt.ts"), cx)
        });
        window.remove_window();
    });
    drop(manager);
    cx.cx.run_until_parked();
    assert!(cx.cx.read(|cx| Client::clients(cx).is_empty()));
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn closing_an_account_during_input_checks_cancels_only_its_manual_run(
    cx: &mut gpui::TestAppContext,
) {
    let (manager, cx, dir) = open_manager("manual-close-account", None, cx);
    init_client(&dir, cx);
    manager.update(cx, |manager, cx| {
        cx.default_global::<TabRegistry>().detached = true;
        account_settings::init(dir.join("characters"), cx);
        manager.launch(accounts(cx, &["main"]), cx);
    });
    cx.run_until_parked();

    let hunt = dir.join("hunt.ts");
    manager.update(cx, |manager, cx| {
        assert!(manager.presences(cx)[&id("main")].live().is_some());
        manager.run(accounts(cx, &["main", "alt2"]), hunt.clone(), cx);
        manager.close(accounts(cx, &["main"]), cx);
    });
    cx.run_until_parked();
    assert!(cx.update(|_, cx| Client::holding(&id("main"), cx).is_none()));
    assert_eq!(queued("alt2", &mut cx.cx).unwrap().1, hunt);
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn a_later_manual_run_supersedes_an_unfinished_check_for_the_same_account(
    cx: &mut gpui::TestAppContext,
) {
    let (manager, cx, dir) = open_manager("manual-order", None, cx);
    init_client(&dir, cx);
    manager.update(cx, |manager, cx| {
        cx.default_global::<TabRegistry>().detached = true;
        account_settings::init(dir.join("characters"), cx);
        for script in ["daily.ts", "hunt.ts"] {
            manager.run(accounts(cx, &["main"]), dir.join(script), cx);
        }
    });
    cx.run_until_parked();
    let [client] = cx.update(|_, cx| Client::clients(cx)).try_into().unwrap();
    assert_eq!(
        listed_in(&client, cx),
        [(dir.join("hunt.ts"), Some(Default::default()))]
    );
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn a_manual_run_asks_before_replacing_a_paused_job_missing_inputs(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_manager("manual-paused", None, cx);
    init_client(&dir, cx);
    manager.update(cx, |manager, cx| {
        cx.default_global::<TabRegistry>().detached = true;
        account_settings::init(dir.join("characters"), cx);
        manager.launch(accounts(cx, &["main"]), cx);
    });
    cx.run_until_parked();
    let [client] = cx.update(|_, cx| Client::clients(cx)).try_into().unwrap();
    let [tab] = client
        .read_with(cx, |client, _| client.views())
        .try_into()
        .unwrap();
    let daily = dir.join("daily.ts");
    let hunt = dir.join("hunt.ts");
    tab.update(cx, |tab, cx| {
        tab.edit_queue(cx, |queue| {
            let job = queue.add(daily.clone(), Default::default());
            queue.set_values(job, None);
        });
    });
    manager.update(cx, |m, cx| m.run(accounts(cx, &["main"]), hunt.clone(), cx));
    cx.run_until_parked();
    assert_eq!(listed_in(&client, cx), [(daily.clone(), None)]);
    assert!(manager.read_with(cx, |manager, _| {
        let prompt = manager.confirm.as_ref().filter(|confirm| confirm.open);
        prompt.is_some_and(|confirm| matches!(confirm.ask, Ask::Run { .. }))
    }));
    cx.update(|window, cx| manager.update(cx, |m, cx| m.confirm(window, cx)));
    cx.run_until_parked();
    assert_eq!(listed_in(&client, cx), [(hunt, Some(Default::default()))]);
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn a_manual_run_fills_in_the_defaults_left_untouched(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_manager("account-defaults", None, cx);
    init_client(&dir, cx);
    let hunt = dir.join("warlord.ts");
    std::fs::write(
        &hunt,
        r#"export const inputs = { kills: {type: "number", label: "Kills", default: 5} };"#,
    )
    .unwrap();
    manager.update(cx, |manager, cx| {
        cx.default_global::<TabRegistry>().detached = true;
        account_settings::init(dir.join("characters"), cx);
        manager.run(accounts(cx, &["main"]), hunt.clone(), cx);
    });
    cx.run_until_parked();
    let [client] = cx.update(|_, cx| Client::clients(cx)).try_into().unwrap();
    assert_eq!(listed_in(&client, cx), [(hunt, Some(kills(5)))]);
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn launches_before_a_window_opens_share_the_one_that_opens(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_manager("opening", None, cx);
    init_client(&dir, cx);
    manager.update(cx, |manager, cx| {
        let main = accounts(cx, &["main"]);
        manager.launch(main, cx);
        let alt8 = accounts(cx, &["alt8"]);
        manager.launch(alt8, cx);
    });
    cx.run_until_parked();
    let shared = cx.update(|_, cx| Client::home_window(&Home::Shared, cx));
    assert!(shared.is_some());
    assert_eq!(cx.update(|_, cx| Client::clients(cx).len()), 1);

    manager.update(cx, |manager, cx| {
        manager.start_setup(id_of("Warlord farm", cx), Conflicts::Ask, cx)
    });
    cx.run_until_parked();
    let setup = cx.update(|_, cx| Client::home_window(&farm_home(&dir), cx));
    assert!(setup.is_some());
    assert_ne!(setup, shared);
    assert_eq!(cx.update(|_, cx| Client::clients(cx).len()), 2);
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn an_account_sent_to_two_opening_windows_runs_in_the_one_that_holds_it(
    cx: &mut gpui::TestAppContext,
) {
    let (manager, cx, dir) = open_manager("two-homes", None, cx);
    init_client(&dir, cx);
    let calls = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    manager.update(cx, |manager, cx| {
        for home in [Home::Shared, farm_home(&dir)] {
            let main = accounts(cx, &["main"]);
            let calls = calls.clone();
            let acted = Client::act_on(
                main.into_iter().map(Into::into).collect(),
                Some(home),
                Attention::Front,
                |_, _| true,
                move |client, account, window, cx| {
                    calls.borrow_mut().push(window.window_handle().window_id());
                    client.launch(account, Attention::Front, window, cx);
                },
                cx,
            );
            manager.report(acted, cx);
        }
    });
    cx.run_until_parked();
    let calls = calls.borrow();
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[0], calls[1]);
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn a_setup_set_to_open_in_a_new_window_launches_there_and_leaves_open_accounts_where_they_are(
    cx: &mut gpui::TestAppContext,
) {
    let (manager, cx, dir) = open_manager("new-window", None, cx);
    init_client(&dir, cx);
    for home in [Home::Shared, farm_home(&dir)] {
        cx.update(|_, cx| Client::open(home, false, Attention::Front, cx).detach());
    }
    cx.run_until_parked();
    let window = |username: &str, cx: &mut gpui::VisualTestContext| {
        cx.update(|_, cx| Client::holding(&id(username), cx).map(|game| game.window_id()))
    };
    let start = |cx: &mut gpui::VisualTestContext| {
        cx.update(|_, cx| crate::accounts::AccountsStore::reload(cx));
        manager.update(cx, |manager, cx| {
            manager.start_setup(id_of("Warlord farm", cx), Conflicts::Skip, cx)
        });
        while window("alt2", cx).is_none() {
            assert!(cx.executor().tick());
        }
    };
    manager.update(cx, |manager, cx| {
        let alone = accounts(cx, &["alt8", "main"]);
        manager.launch(alone, cx);
    });
    start(cx);
    let shared = cx
        .update(|_, cx| Client::home_window(&Home::Shared, cx))
        .unwrap()
        .window_id();
    let setup = window("alt2", cx).unwrap();
    assert_ne!(setup, shared);
    assert_eq!(window("main", cx), Some(shared));
    manager.update(cx, |manager, cx| {
        let alt2 = accounts(cx, &["alt2"]);
        manager.close_now(alt2, cx);
    });
    assert_eq!(window("alt2", cx), None);
    start(cx);
    assert_eq!(window("alt2", cx), Some(setup));
    assert_eq!(cx.update(|_, cx| Client::clients(cx).len()), 2);

    cx.update(|window, _| window.remove_window());
    drop(manager);
    let app = &mut cx.cx;
    app.run_until_parked();
    let held = |username: &str, app: &mut gpui::TestAppContext| {
        app.update(|cx| Client::holding(&id(username), cx).map(|game| game.window_id()))
    };
    let farm = app.read(|cx| setup_named("Warlord farm", cx));
    app.update(|cx| crate::fleet::commands::stop_setup(&farm, cx));
    assert_eq!(held("alt2", app), None, "stopping drops the queued launch");
    let started = app.update(|cx| start_now(&farm, Conflicts::Ask, Attention::Front, cx));
    assert_eq!(
        app.foreground_executor().block_test(started),
        DispatchOutcome::Reached
    );
    assert_eq!(held("alt2", app), Some(setup), "starting needs no Manager");
    std::fs::remove_dir_all(dir).unwrap();
}

fn start_until_its_window_opens(
    manager: &gpui::Entity<Manager>,
    setup: SetupId,
    cx: &mut gpui::VisualTestContext,
) {
    manager.update(cx, |manager, cx| {
        manager.start_setup(setup, Conflicts::Ask, cx);
    });
    while !cx.read(|cx| dispatched("alt2", cx)) {
        assert!(cx.executor().tick());
    }
}

#[gpui::test]
fn a_setup_renamed_while_its_window_opens_starts_in_that_window_again(
    cx: &mut gpui::TestAppContext,
) {
    let (manager, cx, dir) = open_manager("rename-opening", None, cx);
    init_client(&dir, cx);
    let farm = cx.read(|cx| id_of("Warlord farm", cx));
    start_until_its_window_opens(&manager, farm, cx);
    assert_eq!(cx.update(|_, cx| Client::clients(cx).len()), 0);
    cx.update(|window, cx| {
        manager.update(cx, |manager, cx| {
            manager.rename(farm, "Boss farm", window, cx)
        })
    });
    cx.run_until_parked();
    let home = Home::Setup {
        id: farm,
        name: "Boss farm".into(),
    };
    let opened = cx.update(|_, cx| Client::home_window(&home, cx)).unwrap();

    manager.update(cx, |manager, cx| {
        let members = accounts(cx, &["main", "alt2"]);
        manager.close_now(members, cx);
        manager.start_setup(farm, Conflicts::Ask, cx);
    });
    cx.run_until_parked();
    assert_eq!(
        cx.update(|_, cx| Client::holding(&id("alt2"), cx)),
        Some(opened)
    );
    assert_eq!(cx.update(|_, cx| Client::clients(cx).len()), 1);
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn removing_a_member_or_deleting_the_setup_leaves_started_scripts_alone(
    cx: &mut gpui::TestAppContext,
) {
    let (manager, cx, dir) = open_manager("delete-started", None, cx);
    init_client(&dir, cx);
    let farm = cx.update(|_, cx| {
        cx.default_global::<TabRegistry>().detached = true;
        account_settings::init(dir.join("characters"), cx);
        id_of("Warlord farm", cx)
    });
    start_until_its_window_opens(&manager, farm, cx);
    cx.update(|window, cx| {
        manager.update(cx, |manager, cx| {
            manager.toggle_member(farm, &accounts(cx, &["main"])[0], cx);
            manager.delete_setup(farm, AccountsStore::read(cx).generation(), window, cx);
        })
    });
    cx.run_until_parked();
    assert!(cx.read(|cx| AccountsStore::read(cx).setup(farm).is_none()));
    let warlord = dir.join("warlord.ts");
    let [client] = cx.update(|_, cx| Client::clients(cx)).try_into().unwrap();
    assert_eq!(
        listed_in(&client, cx),
        [(warlord.clone(), Some(Default::default()))]
    );
    assert_eq!(queued("alt2", &mut cx.cx).unwrap().1, warlord);
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn a_new_setup_never_starts_in_the_window_of_a_deleted_one_with_its_name(
    cx: &mut gpui::TestAppContext,
) {
    let (manager, cx, dir) = open_manager("delete-recreate", None, cx);
    init_client(&dir, cx);
    let start = |setup: SetupId, cx: &mut gpui::VisualTestContext| {
        manager.update(cx, |manager, cx| {
            let members = accounts(cx, &["main", "alt2"]);
            manager.close_now(members, cx);
            manager.start_setup(setup, Conflicts::Ask, cx);
        });
        cx.run_until_parked();
        cx.update(|_, cx| Client::holding(&id("alt2"), cx)).unwrap()
    };
    let deleted = cx.read(|cx| id_of("Warlord farm", cx));
    let old = start(deleted, cx);
    let created = cx.update(|window, cx| {
        manager.update(cx, |manager, cx| {
            manager.delete_setup(deleted, AccountsStore::read(cx).generation(), window, cx);
            let members = ["main", "alt2"].map(id).into();
            let queue = vec![Step::of(dir.join("warlord.ts"))];
            manager.create_setup(members, queue, window, cx);
            let created = manager.editing.as_ref().unwrap().setup;
            manager.rename(created, "Warlord farm", window, cx);
            manager.set_launch(created, |launch| launch.new_window = true, cx);
            created
        })
    });
    assert_ne!(created, deleted);
    assert_ne!(start(created, cx), old);
    assert_eq!(cx.update(|_, cx| Client::clients(cx).len()), 2);
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn a_setup_with_eight_logins_never_rereads_the_library(cx: &mut gpui::TestAppContext) {
    use crate::accounts::READS;

    let (manager, cx, dir) = open_manager("launch-reads", None, cx);
    init_client(&dir, cx);
    cx.update(|_, cx| {
        cx.default_global::<TabRegistry>().detached = true;
        account_settings::init(dir.join("characters"), cx);
    });
    cx.run_until_parked();
    let before = READS.get();
    manager.update(cx, |manager, cx| {
        manager.start_setup(id_of("Daily", cx), Conflicts::Ask, cx)
    });
    cx.run_until_parked();
    let game = cx
        .update(|_, cx| Client::home_window(&Home::Shared, cx))
        .unwrap();
    for _ in 0..8 {
        cx.update(|_, cx| {
            game.update(cx, |client, window, cx| client.take_turn(window, cx))
                .unwrap()
        });
        cx.run_until_parked();
    }
    let tabs = cx.update(|_, cx| TabRegistry::open_tabs(cx));
    assert_eq!(tabs, 8);
    assert_eq!(READS.get() - before, 0);
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn the_manager_starts_a_setup_as_the_file_holds_it_and_says_when_it_cannot(
    cx: &mut gpui::TestAppContext,
) {
    let (manager, cx, dir) = open_manager("saved-file", None, cx);
    init_client(&dir, cx);
    let farm = cx.read(|cx| id_of("Warlord farm", cx));
    let start = |cx: &mut gpui::VisualTestContext| {
        cx.update(|_, cx| crate::accounts::AccountsStore::reload(cx));
        manager.update(cx, |manager, cx| {
            manager.start_setup(farm, Conflicts::Ask, cx);
        });
        cx.run_until_parked();
        (cx.read(|cx| dispatched("alt2", cx)), notice(&manager, cx))
    };
    let path = dir.join("accounts.json");
    let saved = std::fs::read(&path).unwrap();

    let mut without: serde_json::Value = serde_json::from_slice(&saved).unwrap();
    let setups = without["setups"].as_array_mut().unwrap();
    setups.retain(|setup| setup["name"] != "Warlord farm");
    std::fs::write(&path, without.to_string()).unwrap();
    let gone = "This setup is no longer in the saved setups.";
    assert_eq!(start(cx), (false, Some(gone.into())));

    std::fs::write(&path, "{").unwrap();
    let unreadable = "Couldn't read the saved setups.";
    assert_eq!(start(cx), (false, Some(unreadable.into())));

    std::fs::write(&path, saved).unwrap();
    assert_eq!(start(cx), (true, None));
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn the_manager_says_when_the_saved_setup_has_no_script(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_manager("no-script", None, cx);
    init_client(&dir, cx);
    let farm = cx.read(|cx| id_of("Warlord farm", cx));
    manager.update(cx, |manager, cx| {
        manager.set_script(farm, None, cx);
        manager.start_setup(farm, Conflicts::Ask, cx);
    });
    cx.run_until_parked();
    assert_eq!(
        notice(&manager, cx).as_deref(),
        Some("This setup has no script. Choose one, then start again.")
    );
    assert!(cx.read(|cx| Client::clients(cx).is_empty()));
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn the_manager_refuses_a_script_that_is_broken_or_needs_inputs_and_says_why(
    cx: &mut gpui::TestAppContext,
) {
    let (manager, cx, dir) = open_manager("unready", None, cx);
    init_client(&dir, cx);
    let farm = cx.read(|cx| id_of("Warlord farm", cx));
    let start_with = |source: &str, cx: &mut gpui::VisualTestContext| {
        let script = dir.join("farm.ts");
        std::fs::write(&script, source).unwrap();
        manager.update(cx, |manager, cx| {
            manager.set_script(farm, Some(script), cx);
            manager.start_setup(farm, Conflicts::Ask, cx);
        });
        cx.run_until_parked();
        (cx.read(|cx| dispatched("alt2", cx)), notice(&manager, cx))
    };

    let broken = "farm.ts — Check the script for errors in Scripts.";
    assert_eq!(start_with(BROKEN, cx), (false, Some(broken.into())));
    let unready = "farm.ts — Current inputs needs inputs: Kills. Open Scripts to fill them in.";
    assert_eq!(start_with(NEEDS_KILLS, cx), (false, Some(unready.into())));
    cx.update(|_, cx| {
        let kills = serde_json::json!({ "kills": 5 });
        crate::script_inputs::save(&dir.join("farm.ts"), kills.as_object().unwrap().clone(), cx);
    });
    assert_eq!(start_with(NEEDS_KILLS, cx), (true, None));
    std::fs::remove_dir_all(dir).unwrap();
}

fn start_farm(
    attention: Attention,
    dir: &std::path::Path,
    cx: &mut gpui::VisualTestContext,
) -> gpui::WindowHandle<client::Client> {
    let started = cx.update(|_, cx| {
        let farm = setup_named("Warlord farm", cx);
        start_now(&farm, Conflicts::Replace, attention, cx)
    });
    assert_eq!(
        cx.foreground_executor().block_test(started),
        DispatchOutcome::Reached
    );
    cx.run_until_parked();
    cx.update(|_, cx| Client::home_window(&farm_home(dir), cx))
        .unwrap()
}

#[gpui::test]
fn a_background_start_opens_its_window_behind_the_client_in_use(cx: &mut gpui::TestAppContext) {
    let (_, cx, dir) = open_manager("background-window", None, cx);
    init_client(&dir, cx);
    let shared = cx.update(|_, cx| Client::open(Home::Shared, false, Attention::Front, cx));
    let shared = cx.foreground_executor().block_test(shared).unwrap();
    shared
        .update(cx, |_, window, _| window.activate_window())
        .unwrap();
    cx.run_until_parked();
    let frontmost = |cx: &mut gpui::VisualTestContext| {
        cx.update(|_, cx| client::frontmost(cx).map(|client| client.entity_id()))
    };
    let shared_client = cx.update(|_, cx| shared.entity(cx).unwrap().entity_id());

    let farm = start_farm(Attention::Background, &dir, cx);
    assert_ne!(farm, shared);
    assert_eq!(
        cx.update(|_, cx| Client::holding(&id("alt2"), cx)),
        Some(farm)
    );
    assert_eq!(cx.update(|_, cx| cx.active_window()), Some(shared.into()));
    assert_eq!(frontmost(cx), Some(shared_client));

    farm.update(cx, |_, window, _| window.remove_window())
        .unwrap();
    cx.run_until_parked();
    let farm = start_farm(Attention::Front, &dir, cx);
    let farm_client = cx.update(|_, cx| farm.entity(cx).unwrap().entity_id());
    assert_eq!(frontmost(cx), Some(farm_client));
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn a_manual_start_shows_a_window_only_a_background_start_opened(cx: &mut gpui::TestAppContext) {
    let (_, cx, dir) = open_manager("reveal", None, cx);
    init_client(&dir, cx);
    cx.update(|window, _| window.activate_window());
    cx.run_until_parked();
    let active = |cx: &mut gpui::VisualTestContext| cx.update(|_, cx| cx.active_window());
    let manager = active(cx);
    assert!(manager.is_some());

    let farm = start_farm(Attention::Background, &dir, cx);
    assert_eq!(active(cx), manager);
    start_farm(Attention::Front, &dir, cx);
    assert_eq!(active(cx), Some(farm.into()));

    cx.update(|window, _| window.activate_window());
    cx.run_until_parked();
    start_farm(Attention::Front, &dir, cx);
    assert_eq!(
        active(cx),
        manager,
        "a window the user has seen stays where they left it"
    );
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn a_foreground_launch_reveals_a_hidden_window_that_took_the_account_while_opening(
    cx: &mut gpui::TestAppContext,
) {
    let (manager, cx, dir) = open_manager("launch-while-opening", None, cx);
    init_client(&dir, cx);
    let opening = cx.update(|_, cx| {
        cx.default_global::<TabRegistry>().detached = true;
        Client::open(farm_home(&dir), false, Attention::Background, cx)
    });
    let farm = cx.foreground_executor().block_test(opening).unwrap();
    manager.update(cx, |manager, cx| {
        let main = accounts(cx, &["main"]);
        manager.launch(main.clone(), cx);
        farm.update(cx, |client, window, cx| {
            client
                .open_account(
                    &main[0],
                    Default::default(),
                    Attention::Background,
                    window,
                    cx,
                )
                .unwrap();
        })
        .unwrap();
        assert!(!TabRegistry::was_shown(farm.window_id(), cx));
    });
    cx.run_until_parked();
    cx.update(|_, cx| {
        assert_eq!(Client::holding(&id("main"), cx), Some(farm));
        assert!(TabRegistry::was_shown(farm.window_id(), cx));
    });
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn closing_an_account_leaves_the_hidden_window_that_holds_it_hidden(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_manager("close-hidden", None, cx);
    init_client(&dir, cx);
    cx.update(|window, _| window.activate_window());
    cx.run_until_parked();
    let active = cx.update(|_, cx| cx.active_window());

    let farm = start_farm(Attention::Background, &dir, cx);
    manager.update(cx, |manager, cx| {
        let alt2 = accounts(cx, &["alt2"]);
        manager.close_now(alt2, cx);
    });
    cx.run_until_parked();
    assert_eq!(cx.update(|_, cx| Client::holding(&id("alt2"), cx)), None);
    assert_eq!(cx.update(|_, cx| cx.active_window()), active);
    assert!(!cx.update(|_, cx| TabRegistry::was_shown(farm.window_id(), cx)));
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn a_manual_start_shows_the_hidden_window_that_holds_its_account(cx: &mut gpui::TestAppContext) {
    let (_, cx, dir) = open_manager("reveal-holder", None, cx);
    init_client(&dir, cx);
    cx.update(|window, _| window.activate_window());
    cx.run_until_parked();
    let manager = cx.update(|_, cx| cx.active_window());

    let farm = start_farm(Attention::Background, &dir, cx);
    assert_eq!(cx.update(|_, cx| cx.active_window()), manager);
    let hunt = Setup::new(
        "Hunt".into(),
        vec![id("alt2")],
        vec![Step::of(script("hunt.ts"))],
    );
    let started = cx.update(|_, cx| start_now(&hunt, Conflicts::Replace, Attention::Front, cx));
    assert_eq!(
        cx.foreground_executor().block_test(started),
        DispatchOutcome::Reached
    );
    cx.run_until_parked();
    assert_eq!(
        cx.update(|_, cx| Client::holding(&id("alt2"), cx)),
        Some(farm),
        "the account stays in the window that holds it"
    );
    assert_eq!(cx.update(|_, cx| cx.active_window()), Some(farm.into()));
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn a_saved_setup_reports_whether_the_window_it_had_to_open_opened(cx: &mut gpui::TestAppContext) {
    let (_, cx, dir) = open_manager("saved-opening", None, cx);
    cx.update(|_, cx| Client::bind(cx));
    let farm = cx.read(|cx| setup_named("Warlord farm", cx));
    let start = |cx: &mut gpui::VisualTestContext| {
        let started = cx.update(|_, cx| start_now(&farm, Conflicts::Ask, Attention::Front, cx));
        cx.foreground_executor().block_test(started)
    };
    assert_eq!(
        start(cx),
        DispatchOutcome::Unreached,
        "no game window opens before the client is set up"
    );

    init_client(&dir, cx);
    assert_eq!(start(cx), DispatchOutcome::Reached);
    let held = cx.update(|_, cx| Client::holding(&id("alt2"), cx));
    assert!(held.is_some());
    let setup = cx.update(|_, cx| Client::home_window(&farm_home(&dir), cx));
    assert_eq!(held, setup);
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn a_watching_dashboard_hears_when_a_stop_cancels_launches_still_waiting(
    cx: &mut gpui::TestAppContext,
) {
    let (manager, cx, dir) = open_manager("cancel-launches", None, cx);
    cx.update(|_, cx| {
        client::init(
            dir.clone(),
            HeaderValue::from_static("test"),
            crate::army::Armies::new(dir.join("armies")),
            cx,
        )
    });
    manager.update(cx, |manager, cx| {
        manager.change_setup(id_of("Daily", cx), cx, |setup| {
            setup.members = vec![id("alt1")];
        });
        let first = accounts(cx, &["alt8"]);
        manager.launch(first, cx);
    });
    cx.update(|window, _| window.remove_window());
    drop(manager);
    let app = &mut cx.cx;
    app.update(|cx| crate::remote::watch(&dir, cx));
    let waiting = |app: &mut gpui::TestAppContext| {
        app.run_until_parked();
        app.executor().advance_clock(Duration::from_millis(100));
        app.run_until_parked();
        let published = app.update(|cx| crate::remote::published(cx));
        let setups = &published["setups"];
        assert_eq!(setups[0]["name"], "Daily");
        assert!(setups[0].get("waiting").is_none());
        assert_eq!(setups[1]["name"], "Warlord farm");
        setups[1].clone()
    };
    let farm = app.read(|cx| setup_named("Warlord farm", cx));
    app.update(|cx| start_one(&farm, cx));
    assert_eq!(waiting(app)["waiting"], 2);
    app.update(|cx| crate::fleet::commands::stop_setup(&farm, cx));
    assert!(waiting(app).get("waiting").is_none());
    std::fs::remove_dir_all(dir).unwrap();
}

fn opening_farm<'a>(
    name: &str,
    cx: &'a mut gpui::TestAppContext,
) -> (Setup, Setup, &'a mut gpui::VisualTestContext, PathBuf) {
    let (_, cx, dir) = open_manager(name, None, cx);
    init_client(&dir, cx);
    let (farm, hunt) = cx.update(|_, cx| {
        cx.default_global::<TabRegistry>().detached = true;
        account_settings::init(dir.join("characters"), cx);
        let farm = setup_named("Warlord farm", cx);
        start_one(&farm, cx);
        let mut hunt = farm.clone();
        hunt.queue = vec![Step::of(dir.join("hunt.ts"))];
        (farm, hunt)
    });
    assert!(cx.read(|cx| Client::clients(cx).is_empty()));
    (farm, hunt, cx, dir)
}

fn listed_first(cx: &mut gpui::VisualTestContext) -> Vec<PathBuf> {
    cx.run_until_parked();
    let [client] = cx.update(|_, cx| Client::clients(cx)).try_into().unwrap();
    let listed = listed_in(&client, cx);
    listed.into_iter().map(|(script, _)| script).collect()
}

#[gpui::test]
fn a_start_asks_about_members_whose_window_is_still_opening(cx: &mut gpui::TestAppContext) {
    let (farm, _, cx, dir) = opening_farm("opening-busy", cx);
    let again = cx.update(|_, cx| {
        let accepted = PendingRuns::edit(cx).accept();
        dispatch(
            &farm,
            Vec::new(),
            Conflicts::Ask,
            Attention::Front,
            accepted,
            cx,
        )
        .err()
    });
    let Some(crate::tabs::setup::Unstarted::Conflicts(busy)) = again else {
        panic!("a second start should ask first");
    };
    assert_eq!(busy.names().len(), 2);
    assert_eq!(listed_first(cx), [dir.join("warlord.ts")]);
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn replacing_a_start_whose_window_is_still_opening_runs_only_the_new_scripts(
    cx: &mut gpui::TestAppContext,
) {
    let (_, hunt, cx, dir) = opening_farm("opening-replaced", cx);
    cx.update(|_, cx| {
        start_now(&hunt, Conflicts::Replace, Attention::Background, cx).detach();
    });
    assert_eq!(listed_first(cx), [dir.join("hunt.ts")]);
    assert_eq!(queued("alt2", &mut cx.cx).unwrap().1, dir.join("hunt.ts"));
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn adding_to_a_start_whose_window_is_still_opening_queues_both(cx: &mut gpui::TestAppContext) {
    let (_, hunt, cx, dir) = opening_farm("opening-added", cx);
    cx.update(|_, cx| {
        start_now(&hunt, Conflicts::Enqueue, Attention::Background, cx).detach();
    });
    assert_eq!(
        listed_first(cx),
        [dir.join("warlord.ts"), dir.join("hunt.ts")]
    );
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn stopping_or_closing_while_the_window_opens_leaves_those_accounts_out(
    cx: &mut gpui::TestAppContext,
) {
    let (farm, hunt, cx, dir) = opening_farm("opening-stopped", cx);
    cx.update(|_, cx| {
        assert!(dispatched("main", cx) && dispatched("alt2", cx));
        crate::fleet::commands::stop_setup(&farm, cx);
        assert!(!dispatched("main", cx) && !dispatched("alt2", cx));
        start_one(&hunt, cx);
        crate::fleet::commands::close_account(&id("alt2"), cx)
            .unwrap()
            .detach();
    });
    assert_eq!(listed_first(cx), [dir.join("hunt.ts")]);
    assert!(!cx.read(|cx| dispatched("alt2", cx)));
    std::fs::remove_dir_all(dir).unwrap();
}

fn open_two_windows<'a>(
    name: &str,
    cx: &'a mut gpui::TestAppContext,
) -> (Setup, Setup, &'a mut gpui::VisualTestContext, PathBuf) {
    let (_, cx, dir) = open_manager(name, None, cx);
    init_client(&dir, cx);
    let (own, shared) = cx.update(|_, cx| {
        cx.default_global::<TabRegistry>().detached = true;
        account_settings::init(dir.join("characters"), cx);
        let own = setup_named("Warlord farm", cx);
        let hunt = vec![Step::of(dir.join("hunt.ts"))];
        let shared = Setup::new("Hunt".into(), own.members.clone(), hunt);
        (own, shared)
    });
    (own, shared, cx, dir)
}

#[gpui::test]
fn a_start_replaced_by_one_in_another_window_closes_the_window_it_opened(
    cx: &mut gpui::TestAppContext,
) {
    let (own, shared, cx, dir) = open_two_windows("replaced-elsewhere", cx);
    let [first, second] = cx.update(|_, cx| {
        [&own, &shared].map(|setup| start_now(setup, Conflicts::Replace, Attention::Background, cx))
    });
    let executor = cx.foreground_executor().clone();
    assert_eq!(executor.block_test(first), DispatchOutcome::Withdrawn);
    assert_eq!(executor.block_test(second), DispatchOutcome::Reached);
    assert_eq!(listed_first(cx), [dir.join("hunt.ts")]);
    assert!(
        cx.update(|_, cx| Client::home_window(&farm_home(&dir), cx))
            .is_none()
    );
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn stopping_the_only_account_a_window_opens_for_closes_it_and_leaves_open_accounts_running(
    cx: &mut gpui::TestAppContext,
) {
    let (own, mut shared, cx, dir) = open_two_windows("stopped-closed-member", cx);
    shared.members.truncate(1);
    cx.update(|_, cx| start_one(&shared, cx));
    assert_eq!(listed_first(cx), [dir.join("hunt.ts")]);
    let started = cx.update(|_, cx| {
        let started = start_now(&own, Conflicts::Enqueue, Attention::Background, cx);
        assert!(PendingRuns::pending_script(&id("main"), cx).is_none());
        assert!(PendingRuns::pending_script(&id("alt2"), cx).is_some());
        crate::tabs::access::stop_accounts(&[id("alt2")], cx);
        started
    });
    let outcome = cx.foreground_executor().block_test(started);
    assert_eq!(outcome, DispatchOutcome::Withdrawn);
    assert_eq!(
        listed_first(cx),
        [dir.join("hunt.ts"), dir.join("warlord.ts")]
    );
    assert!(!cx.read(|cx| dispatched("alt2", cx)));
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn accounts_deleted_while_the_window_opens_never_launch(cx: &mut gpui::TestAppContext) {
    for (deleted, outcome) in [
        (&["main"][..], DispatchOutcome::Reached),
        (&["main", "alt2"], DispatchOutcome::Withdrawn),
    ] {
        let (own, _, cx, dir) = open_two_windows("deleted-member", cx);
        let started = cx.update(|_, cx| {
            let started = start_now(&own, Conflicts::Ask, Attention::Background, cx);
            for account in deleted {
                AccountsStore::remove_account(&id(account), cx).unwrap();
            }
            started
        });
        assert_eq!(cx.foreground_executor().block_test(started), outcome);
        cx.run_until_parked();
        cx.read(|cx| {
            assert!(!dispatched("main", cx));
            assert_eq!(dispatched("alt2", cx), !deleted.contains(&"alt2"));
            assert_eq!(
                Client::clients(cx).len(),
                usize::from(outcome == DispatchOutcome::Reached)
            );
        });
        std::fs::remove_dir_all(dir).unwrap();
    }
}

#[test]
fn an_account_gets_two_starts_in_the_order_they_were_made_whichever_window_opens_first() {
    for first in [Conflicts::Replace, Conflicts::Enqueue] {
        for open_already in [false, true] {
            let mut app = gpui::TestAppContext::single();
            let name = format!("ordered-{first:?}-{open_already}");
            let (own, shared, cx, dir) = open_two_windows(&name, &mut app);
            if open_already {
                cx.update(|_, cx| {
                    Client::open(Home::Shared, false, Attention::Background, cx).detach();
                });
                cx.run_until_parked();
            }
            cx.update(|_, cx| {
                start_now(&own, first.clone(), Attention::Background, cx).detach();
                start_now(&shared, Conflicts::Enqueue, Attention::Background, cx).detach();
            });
            cx.run_until_parked();
            let holder = cx.update(|_, cx| Client::holding(&id("main"), cx)).unwrap();
            let client = cx.update(|_, cx| holder.entity(cx).unwrap());
            let listed: Vec<_> = listed_in(&client, cx)
                .into_iter()
                .map(|(script, _)| script)
                .collect();
            assert_eq!(
                listed,
                [dir.join("warlord.ts"), dir.join("hunt.ts")],
                "{first:?} {open_already}"
            );
            app.quit();
            std::fs::remove_dir_all(dir).unwrap();
        }
    }
}

#[test]
fn asking_twice_for_the_same_start_queues_it_once() {
    for conflicts in [Conflicts::Ask, Conflicts::Enqueue, Conflicts::Replace] {
        let mut app = gpui::TestAppContext::single();
        let name = format!("twice-{conflicts:?}");
        let (manager, cx, dir) = open_manager(&name, None, &mut app);
        init_client(&dir, cx);
        manager.update(cx, |manager, cx| {
            cx.default_global::<TabRegistry>().detached = true;
            account_settings::init(dir.join("characters"), cx);
            let farm = id_of("Warlord farm", cx);
            for _ in 0..2 {
                manager.start_setup(farm, conflicts.clone(), cx);
            }
        });
        assert_eq!(listed_first(cx), [dir.join("warlord.ts")], "{conflicts:?}");
        manager.read_with(cx, |manager, _| {
            assert!(manager.confirm.is_none() && manager.notice.is_none());
        });
        app.quit();
        std::fs::remove_dir_all(dir).unwrap();
    }
}

fn asked_to_stop(
    manager: &gpui::Entity<Manager>,
    cx: &mut gpui::VisualTestContext,
) -> Option<(Vec<AccountId>, String)> {
    manager.update(cx, |manager, cx| {
        manager.stop_setup(cx);
        match manager.confirm.as_ref().filter(|confirm| confirm.open) {
            Some(super::super::Confirming {
                ask: Ask::Stop { targets, prompt },
                ..
            }) => Some((targets.clone(), prompt.text(cx).1)),
            _ => None,
        }
    })
}

fn farm_waiting(manager: &gpui::Entity<Manager>, cx: &mut gpui::VisualTestContext) -> usize {
    let farm = cx.read(|cx| id_of("Warlord farm", cx));
    manager.read_with(cx, |manager, cx| {
        let fleet = manager.fleet.read(cx).snapshot();
        fleet.setup(farm).unwrap().waiting
    })
}

fn start_until_checking(
    manager: &gpui::Entity<Manager>,
    conflicts: Conflicts,
    cx: &mut gpui::VisualTestContext,
) {
    manager.update(cx, |manager, cx| {
        manager.start_setup(id_of("Warlord farm", cx), conflicts, cx);
    });
    let pending = |cx: &gpui::App| PendingRuns::pending_script(&id("alt2"), cx).is_some();
    while !cx.read(pending) {
        assert!(cx.executor().tick());
    }
    assert!(!cx.read(|cx| dispatched("alt2", cx)));
}

#[gpui::test]
fn members_count_as_waiting_while_their_setup_is_checked(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_manager("stop-checking", Some("Warlord farm"), cx);
    init_client(&dir, cx);
    start_until_checking(&manager, Conflicts::Replace, cx);
    assert_eq!(farm_waiting(&manager, cx), 2);
    let (targets, _) = asked_to_stop(&manager, cx).unwrap();
    assert_eq!(targets, [id("main"), id("alt2")]);
    cx.update(|window, cx| manager.update(cx, |manager, cx| manager.confirm(window, cx)));
    cx.run_until_parked();
    assert_eq!(farm_waiting(&manager, cx), 0);
    assert!(!cx.read(|cx| dispatched("main", cx) || dispatched("alt2", cx)));

    std::fs::write(dir.join("warlord.ts"), BROKEN).unwrap();
    start_until_checking(&manager, Conflicts::Replace, cx);
    assert_eq!(farm_waiting(&manager, cx), 2);
    cx.run_until_parked();
    assert!(notice(&manager, cx).is_some());
    assert_eq!(farm_waiting(&manager, cx), 0);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn stopping_an_account_in_a_client_withdraws_a_start_on_its_way_there() {
    #[derive(Debug)]
    enum Stop {
        TabWhileChecking,
        ClientWhileChecking,
        ClientWhileOpening,
    }
    for stop in [
        Stop::TabWhileChecking,
        Stop::ClientWhileChecking,
        Stop::ClientWhileOpening,
    ] {
        let mut app = gpui::TestAppContext::single();
        let name = format!("client-stop-{stop:?}");
        let (manager, cx, dir) = open_manager(&name, None, &mut app);
        init_client(&dir, cx);
        manager.update(cx, |manager, cx| {
            cx.default_global::<TabRegistry>().detached = true;
            account_settings::init(dir.join("characters"), cx);
            manager.launch(accounts(cx, &["main"]), cx);
        });
        cx.run_until_parked();
        let [client] = cx.update(|_, cx| Client::clients(cx)).try_into().unwrap();
        let [tab] = client
            .read_with(cx, |client, _| client.views())
            .try_into()
            .unwrap();

        start_until_checking(&manager, Conflicts::Enqueue, cx);
        match stop {
            Stop::TabWhileChecking => tab.update(cx, |tab, cx| tab.stop_script(cx)),
            Stop::ClientWhileChecking => {
                client.update(cx, |client, cx| client.stop_script(&id("main"), cx));
            }
            Stop::ClientWhileOpening => {
                while !cx.read(|cx| dispatched("alt2", cx)) {
                    assert!(cx.executor().tick());
                }
                assert!(cx.read(|cx| Client::holding(&id("alt2"), cx).is_none()));
                client.update(cx, |client, cx| client.stop_script(&id("alt2"), cx));
            }
        }
        cx.run_until_parked();
        let given = listed_in(&client, cx).len();
        let holds_alt = cx.read(|cx| Client::holding(&id("alt2"), cx).is_some());
        let expected = match stop {
            Stop::ClientWhileOpening => (1, false),
            _ => (0, true),
        };
        assert_eq!((given, holds_alt), expected, "{stop:?}");
        app.quit();
        std::fs::remove_dir_all(dir).unwrap();
    }
}

#[gpui::test]
fn a_setup_still_being_checked_starts_after_the_manager_closes(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_manager("close-while-checking", None, cx);
    init_client(&dir, cx);
    start_until_checking(&manager, Conflicts::Ask, cx);
    cx.update(|window, _| window.remove_window());
    drop(manager);
    cx.run_until_parked();
    assert_eq!(
        queued("alt2", &mut cx.cx).unwrap().1,
        dir.join("warlord.ts")
    );
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn stopping_every_start_a_window_opens_for_closes_it(cx: &mut gpui::TestAppContext) {
    let (own, _, cx, dir) = open_two_windows("stopped-queued-starts", cx);
    let started = cx.update(|_, cx| {
        let started = [Conflicts::Ask, Conflicts::Enqueue]
            .map(|conflicts| start_now(&own, conflicts, Attention::Background, cx));
        assert!(Client::clients(cx).is_empty());
        crate::tabs::access::stop_accounts(&own.members, cx);
        started
    });
    for start in started {
        assert_eq!(
            cx.foreground_executor().block_test(start),
            DispatchOutcome::Withdrawn
        );
    }
    cx.run_until_parked();
    assert!(cx.read(|cx| Client::clients(cx).is_empty()));
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn an_account_opened_just_before_its_setup_starts_gets_its_script_where_it_opened(
    cx: &mut gpui::TestAppContext,
) {
    let (manager, cx, dir) = open_manager("open-then-start", None, cx);
    init_client(&dir, cx);
    cx.update(|_, cx| {
        cx.default_global::<TabRegistry>().detached = true;
        account_settings::init(dir.join("characters"), cx);
        Client::open(farm_home(&dir), false, Attention::Front, cx).detach();
    });
    cx.run_until_parked();
    manager.update(cx, |manager, cx| {
        manager.launch(accounts(cx, &["alt2"]), cx);
        start_one(&setup_named("Warlord farm", cx), cx);
    });
    cx.run_until_parked();
    let holding: Vec<_> = cx.read(|cx| {
        let clients = Client::clients(cx).into_iter();
        clients
            .filter(|client| client.read(cx).holds(&id("alt2"), cx))
            .collect()
    });
    assert_eq!(holding.len(), 1);
    let shared = cx.read(|cx| Client::home_window(&Home::Shared, cx));
    let (window, script) = queued("alt2", &mut cx.cx).unwrap();
    assert_eq!((Some(window), script), (shared, dir.join("warlord.ts")));
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn closing_an_account_withdraws_a_launch_still_opening_its_window(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_manager("launch-then-close", None, cx);
    init_client(&dir, cx);
    manager.update(cx, |manager, cx| {
        cx.default_global::<TabRegistry>().detached = true;
        account_settings::init(dir.join("characters"), cx);
        manager.launch(accounts(cx, &["main", "alt2"]), cx);
        manager.close_now(accounts(cx, &["alt2"]), cx);
    });
    cx.run_until_parked();
    let held = ["main", "alt2"].map(id);
    let held = cx.read(|cx| held.map(|account| Client::holding(&account, cx).is_some()));
    assert_eq!(held, [true, false]);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_dotnet_failure_of_a_later_step_is_named_beside_the_dotnet_notice() {
    use std::{env, fs, process::Command, thread};

    // Skua's runtime and home are process-wide.
    const CHILD: &str = "MIRA_TEST_STEP_DOTNET";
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
    let (manager, cx, dir) = open_manager("step-dotnet", None, &mut cx);
    init_client(&dir, cx);
    let resources = dir.join("Resources");
    crate::scripting::fake_skua_runner(&resources, "#!/bin/sh\nexit 150\n");
    let runtime = dir.join("private");
    crate::scripting::init_skua_runner(
        crate::packages::dotnet::init(
            &resources,
            runtime.clone(),
            Default::default(),
            Default::default(),
        ),
        dir.clone(),
        dir.join("packages"),
        dir.join("cache"),
    );
    fs::rename(&runtime, dir.join("saved-runtime")).unwrap();
    fs::write(&runtime, "blocked").unwrap();
    let script = dir.join("Farm.cs");
    fs::write(&script, "public class Farm {}").unwrap();
    let farm = cx.update(|window, cx| {
        crate::windows::dotnet::init(cx);
        cx.set_reduce_motion(true);
        manager.update(cx, |manager, cx| {
            manager.dotnet =
                crate::windows::dotnet::Notice::watch(window, cx, |manager| &mut manager.dotnet);
            assert!(manager.dotnet.is_some());
        });
        id_of("Warlord farm", cx)
    });
    let mut failure = |queue: Vec<Step>| {
        manager.update(cx, |manager, cx| {
            manager.change_setup(farm, cx, |setup| setup.queue = queue);
            manager.start_setup(farm, Conflicts::Ask, cx);
        });
        cx.run_until_parked();
        let progress = crate::packages::dotnet::progress().unwrap();
        assert!(matches!(
            *progress.borrow(),
            crate::packages::dotnet::RuntimeState::Failed(_)
        ));
        assert!(cx.read(|cx| Client::clients(cx).is_empty()));
        notice(&manager, cx)
    };
    assert_eq!(failure(vec![Step::of(&script)]), None);
    let later = failure(vec![Step::of(dir.join("hunt.ts")), Step::of(&script)]).unwrap();
    assert!(later.starts_with("Step 2 · Farm.cs"), "{later}");
    fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn stopping_a_setup_reaches_every_member_whose_window_is_still_opening(
    cx: &mut gpui::TestAppContext,
) {
    let (manager, cx, dir) = open_manager("stop-opening", Some("Warlord farm"), cx);
    init_client(&dir, cx);
    cx.update(|_, cx| {
        let members = accounts(cx, &["main", "alt2"]);
        manager.update(cx, |manager, cx| manager.launch(members, cx));
    });
    assert_eq!(
        asked_to_stop(&manager, cx),
        None,
        "logging in runs no script"
    );
    cx.update(|_, cx| {
        let farm = setup_named("Warlord farm", cx);
        start_now(&farm, Conflicts::Replace, Attention::Background, cx).detach();
        assert!(Client::clients(cx).is_empty());
    });
    assert_eq!(farm_waiting(&manager, cx), 2);
    let (targets, description) = asked_to_stop(&manager, cx).unwrap();
    assert_eq!(targets, [id("main"), id("alt2")]);
    assert_eq!(description, "This stops 2 scripts waiting to start.");
    cx.update(|window, cx| manager.update(cx, |manager, cx| manager.confirm(window, cx)));
    cx.run_until_parked();
    assert_eq!(asked_to_stop(&manager, cx), None);
    assert_eq!(farm_waiting(&manager, cx), 0);
    assert!(
        cx.update(|_, cx| Client::home_window(&farm_home(&dir), cx))
            .is_none()
    );
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn stopping_a_setup_counts_running_members_and_those_whose_window_is_still_opening(
    cx: &mut gpui::TestAppContext,
) {
    let (manager, cx, dir) = open_manager("stop-partly-opening", Some("Warlord farm"), cx);
    init_client(&dir, cx);
    cx.update(|_, cx| {
        let hunting = ended("hunt.ts", ScriptPhase::Running, Instant::now());
        supply(
            HashMap::from([(id("main"), online("main", "yulgar", "Enter", Some(hunting)))]),
            cx,
        );
        let farm = setup_named("Warlord farm", cx);
        start_now(&farm, Conflicts::Enqueue, Attention::Background, cx).detach();
        assert!(Client::clients(cx).is_empty());
    });
    let (targets, description) = asked_to_stop(&manager, cx).unwrap();
    assert_eq!(targets, [id("main"), id("alt2")]);
    assert_eq!(
        description,
        "This stops 1 running script and 1 waiting to start. The accounts stay logged in."
    );
    cx.update(|window, cx| manager.update(cx, |manager, cx| manager.confirm(window, cx)));
    cx.run_until_parked();
    assert!(!cx.read(|cx| dispatched("main", cx) || dispatched("alt2", cx)));
    std::fs::remove_dir_all(dir).unwrap();
}
