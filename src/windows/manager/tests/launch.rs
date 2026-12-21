use super::*;
use crate::tabs::setup::{DispatchFuture, home_of};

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
            dir.join("accounts.json"),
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
        let dropped = Presence::Open(Summary::test(Login::Disconnected, Some(held)));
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

#[gpui::test]
fn logging_in_a_held_tab_does_not_need_its_script_to_load(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_manager("run-held-broken", None, cx);
    init_client(&dir, cx);
    let hunt = dir.join("hunt.ts");
    std::fs::write(&hunt, BROKEN).unwrap();
    manager.update(cx, |manager, cx| {
        let held = ScriptState::test(hunt.to_str().unwrap(), ScriptPhase::Held, None);
        let dropped = Presence::Open(Summary::test(Login::Disconnected, Some(held)));
        set_presence(id("main"), dropped, cx);
        manager.run(accounts(cx, &["main"]), hunt, cx);
    });
    cx.run_until_parked();
    assert_eq!(notice(&manager, cx), None);
    assert_eq!(cx.update(|_, cx| Client::clients(cx).len()), 1);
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
                manager.start_setup(farm, StartMode::Fresh, Conflicts::Ask, None, cx);
            } else {
                manager.run(accounts(cx, &["main"]), hunt.clone(), cx);
            }
        });
        while start_setup && cx.update(|_, cx| setup_started(farm, cx).is_none()) {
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
fn closing_manager_cancels_start_with_before_saving_the_script(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_manager("start-with-closed", None, cx);
    init_client(&dir, cx);
    let farm = cx.read(|cx| id_of("Warlord farm", cx));
    cx.update(|window, cx| {
        manager.update(cx, |m, cx| m.start_with(farm, dir.join("hunt.ts"), cx));
        window.remove_window();
    });
    drop(manager);
    cx.cx.run_until_parked();
    assert!(cx.cx.read(|cx| Client::clients(cx).is_empty()));
    let saved = Accounts::open(dir.join("accounts.json")).unwrap();
    assert_eq!(
        saved.setup(farm).unwrap().script,
        Some(dir.join("warlord.ts"))
    );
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
fn logging_in_several_accounts_opens_one_window_holding_all_of_them(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_manager("log-in-several", None, cx);
    init_client(&dir, cx);
    manager.update(cx, |manager, cx| {
        cx.default_global::<TabRegistry>().detached = true;
        account_settings::init(dir.join("characters"), cx);
        manager.launch(accounts(cx, &["main", "alt2", "alt5"]), cx);
    });
    cx.run_until_parked();
    assert_eq!(cx.update(|_, cx| Client::clients(cx).len()), 1);
    let held: Vec<_> = ["main", "alt2", "alt5"]
        .map(|username| cx.update(|_, cx| Client::holding(&id(username), cx)))
        .into_iter()
        .collect();
    assert!(held[0].is_some());
    assert!(held.iter().all(|game| *game == held[0]), "{held:?}");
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
fn a_manual_run_on_an_idle_tab_goes_before_a_paused_job_missing_inputs(
    cx: &mut gpui::TestAppContext,
) {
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
    assert_eq!(
        listed_in(&client, cx),
        [(hunt, Some(Default::default())), (daily, None)]
    );
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn a_manual_account_queue_freezes_untouched_defaults_before_a_setup_joins(
    cx: &mut gpui::TestAppContext,
) {
    let (manager, cx, dir) = open_manager("account-defaults", Some("Warlord farm"), cx);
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
        let setup = id_of("Warlord farm", cx);
        AccountsStore::edit_setup(setup, |s| s.members.truncate(1), cx).unwrap();
        manager.run(accounts(cx, &["main"]), hunt.clone(), cx);
    });
    cx.run_until_parked();
    let [client] = cx.update(|_, cx| Client::clients(cx)).try_into().unwrap();
    assert_eq!(listed_in(&client, cx), [(hunt.clone(), Some(kills(5)))]);
    manager.update(cx, |manager, cx| manager.start_current(cx));
    cx.run_until_parked();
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
        manager.start_setup(
            id_of("Warlord farm", cx),
            StartMode::Fresh,
            Conflicts::Ask,
            None,
            cx,
        )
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
            manager.act(
                main,
                Some(home),
                Attention::Front,
                cx,
                move |client, account, window, cx| {
                    calls.borrow_mut().push(window.window_handle().window_id());
                    client.launch(account, Attention::Front, window, cx);
                },
            );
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
        cx.update(|_, cx| AccountsStore::reload(cx));
        manager.update(cx, |manager, cx| {
            manager.start_setup(
                id_of("Warlord farm", cx),
                StartMode::Fresh,
                Conflicts::Ask,
                None,
                cx,
            )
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
    let saved = Accounts::open(dir.join("accounts.json")).unwrap();
    let farm = saved.setup_named("Warlord farm").unwrap();
    app.update(|cx| crate::fleet::commands::stop_setup(farm, cx));
    assert_eq!(held("alt2", app), None, "stopping drops the queued launch");
    let Ok(started) = app.update(|cx| {
        super::start_saved_setup(
            farm,
            StartMode::Continue,
            Conflicts::Ask,
            Attention::Front,
            cx,
        )
    }) else {
        panic!("the setup should start");
    };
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
        manager.start_setup(setup, StartMode::Fresh, Conflicts::Ask, None, cx);
    });
    while cx.update(|_, cx| setup_started(setup, cx).is_none()) {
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
    manager.update(cx, |manager, cx| manager.rename(farm, "Boss farm", cx));
    cx.run_until_parked();
    let home = Home::Setup {
        id: farm,
        name: "Boss farm".into(),
    };
    let opened = cx.update(|_, cx| Client::home_window(&home, cx)).unwrap();

    manager.update(cx, |manager, cx| {
        let members = accounts(cx, &["main", "alt2"]);
        manager.close_now(members, cx);
        manager.start_setup(farm, StartMode::Fresh, Conflicts::Ask, None, cx);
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
fn a_setup_deleted_while_a_window_opens_for_it_never_starts(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_manager("delete-opening", None, cx);
    init_client(&dir, cx);
    let mut start_then_delete = |name: &str| {
        let setup = cx.read(|cx| id_of(name, cx));
        start_until_its_window_opens(&manager, setup, cx);
        manager.update(cx, |manager, cx| {
            manager.ask_delete(setup, cx);
            manager.confirm(true, cx);
        });
        cx.run_until_parked();
        assert_ne!(notice(&manager, cx).as_deref(), Some(super::UNAVAILABLE));
        cx.update(|_, cx| {
            let held = ROSTER
                .iter()
                .filter(|(username, ..)| Client::holding(&id(username), cx).is_some())
                .count();
            (held, Client::clients(cx).len())
        })
    };
    assert_eq!(start_then_delete("Warlord farm"), (0, 0));
    assert_eq!(start_then_delete("Daily"), (0, 1));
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
            manager.start_setup(setup, StartMode::Fresh, Conflicts::Ask, None, cx);
        });
        cx.run_until_parked();
        cx.update(|_, cx| Client::holding(&id("alt2"), cx)).unwrap()
    };
    let deleted = cx.read(|cx| id_of("Warlord farm", cx));
    let old = start(deleted, cx);
    manager.update(cx, |manager, cx| {
        manager.ask_delete(deleted, cx);
        manager.confirm(true, cx);
        manager.marked.ids = [id("main"), id("alt2")].into();
        manager.new_setup(cx);
        let form = manager.setup_form.as_mut().unwrap();
        form.launch.new_window = true;
        form.script = Some(dir.join("warlord.ts"));
        let name = form.name.clone();
        set_text(&name, "Warlord farm", cx);
        manager.save_setup_form(cx);
    });
    cx.run_until_parked();
    let created = manager.read_with(cx, |manager, _| match manager.page {
        Page::Overview(Scope::Setup(id)) => id,
        _ => panic!("creating a setup shows it"),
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
        manager.start_setup(
            id_of("Daily", cx),
            StartMode::Fresh,
            Conflicts::Ask,
            None,
            cx,
        )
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
        cx.update(|_, cx| AccountsStore::reload(cx));
        manager.update(cx, |manager, cx| {
            manager.start_setup(farm, StartMode::Fresh, Conflicts::Ask, None, cx);
        });
        cx.run_until_parked();
        let started = cx.update(|_, cx| setup_started(farm, cx).is_some());
        (started, notice(&manager, cx))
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
    let path = dir.join("accounts.json");
    let mut saved: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    for setup in saved["setups"].as_array_mut().unwrap() {
        if setup["name"] == "Warlord farm" {
            setup.as_object_mut().unwrap().remove("script");
        }
    }
    std::fs::write(&path, saved.to_string()).unwrap();
    cx.update(|_, cx| AccountsStore::reload(cx));

    manager.update(cx, |manager, cx| {
        manager.start_setup(farm, StartMode::Fresh, Conflicts::Ask, None, cx);
    });
    cx.run_until_parked();
    assert_eq!(
        notice(&manager, cx).as_deref(),
        Some("This setup has no script. Choose one, then start again.")
    );
    assert_eq!(cx.update(|_, cx| setup_started(farm, cx)), None);
    assert_eq!(cx.update(|_, cx| Client::clients(cx).len()), 0);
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
            manager.choose_setup_script(farm, script, cx)
        });
        cx.run_until_parked();
        manager.update(cx, |manager, cx| {
            manager.start_setup(farm, StartMode::Fresh, Conflicts::Ask, None, cx);
        });
        cx.run_until_parked();
        let started = cx.update(|_, cx| setup_started(farm, cx).is_some());
        let windows = cx.update(|_, cx| Client::clients(cx).len());
        (started, windows, notice(&manager, cx))
    };

    assert_eq!(
        start_with(BROKEN, cx),
        (
            false,
            0,
            Some(
                "This setup's script has an error, so it can't start. Open it in Scripts to see it."
                    .into()
            )
        )
    );
    assert_eq!(
        start_with(NEEDS_KILLS, cx),
        (
            false,
            0,
            Some("This setup's script inputs aren't ready. Set or recover them in Scripts, then start again.".into())
        )
    );
    cx.update(|_, cx| {
        let kills = serde_json::json!({ "kills": 5 });
        crate::script_inputs::save(&dir.join("farm.ts"), kills.as_object().unwrap().clone(), cx);
    });
    assert_eq!(start_with(NEEDS_KILLS, cx), (true, 1, None));
    std::fs::remove_dir_all(dir).unwrap();
}

fn start_farm(
    start: StartMode,
    attention: Attention,
    dir: &std::path::Path,
    cx: &mut gpui::VisualTestContext,
) -> gpui::WindowHandle<client::Client> {
    let saved = Accounts::open(dir.join("accounts.json")).unwrap();
    let farm = saved.setup_named("Warlord farm").unwrap();
    let Ok(started) =
        cx.update(|_, cx| super::start_saved_setup(farm, start, Conflicts::Ask, attention, cx))
    else {
        panic!("the setup should start");
    };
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

    let farm = start_farm(StartMode::Fresh, Attention::Background, &dir, cx);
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
    let farm = start_farm(StartMode::Fresh, Attention::Front, &dir, cx);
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

    let farm = start_farm(StartMode::Fresh, Attention::Background, &dir, cx);
    assert_eq!(active(cx), manager);
    start_farm(StartMode::Continue, Attention::Front, &dir, cx);
    assert_eq!(active(cx), Some(farm.into()));

    cx.update(|window, _| window.activate_window());
    cx.run_until_parked();
    start_farm(StartMode::Continue, Attention::Front, &dir, cx);
    assert_eq!(
        active(cx),
        manager,
        "a window the user has seen stays where they left it"
    );
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn closing_an_account_leaves_the_hidden_window_that_holds_it_hidden(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_manager("close-hidden", None, cx);
    init_client(&dir, cx);
    cx.update(|window, _| window.activate_window());
    cx.run_until_parked();
    let active = cx.update(|_, cx| cx.active_window());

    let farm = start_farm(StartMode::Fresh, Attention::Background, &dir, cx);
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
    let path = dir.join("accounts.json");
    let mut saved: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    saved["setups"]
        .as_array_mut()
        .unwrap()
        .push(serde_json::json!({
            "name": "Hunt",
            "script": script("hunt.ts"),
            "members": [{ "username": "alt2" }],
        }));
    std::fs::write(&path, saved.to_string()).unwrap();
    cx.update(|window, _| window.activate_window());
    cx.run_until_parked();
    let manager = cx.update(|_, cx| cx.active_window());

    let farm = start_farm(StartMode::Fresh, Attention::Background, &dir, cx);
    assert_eq!(cx.update(|_, cx| cx.active_window()), manager);
    let saved = Accounts::open(path).unwrap();
    let Ok(started) = cx.update(|_, cx| {
        super::start_saved_setup(
            saved.setup_named("Hunt").unwrap(),
            StartMode::Fresh,
            Conflicts::Replace,
            Attention::Front,
            cx,
        )
    }) else {
        panic!("the setup should start");
    };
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
    let saved = Accounts::open(dir.join("accounts.json")).unwrap();
    let farm = saved.setup_named("Warlord farm").unwrap();
    let start = |cx: &mut gpui::VisualTestContext| {
        let Ok(started) = cx.update(|_, cx| {
            super::start_saved_setup(farm, StartMode::Fresh, Conflicts::Ask, Attention::Front, cx)
        }) else {
            panic!("the setup should start");
        };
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
            dir.join("accounts.json"),
            HeaderValue::from_static("test"),
            crate::army::Armies::new(dir.join("armies")),
            cx,
        )
    });
    manager.update(cx, |manager, cx| {
        AccountsStore::edit_setup(
            id_of("Daily", cx),
            |setup| setup.members.retain(|member| member.id() != id("alt2")),
            cx,
        )
        .unwrap();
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
        assert_eq!(setups[0]["waiting"], 0);
        assert_eq!(setups[1]["name"], "Warlord farm");
        setups[1].clone()
    };
    let saved = Accounts::open(dir.join("accounts.json")).unwrap();
    let farm = saved.setup_named("Warlord farm").unwrap();

    let Ok(started) = app.update(|cx| {
        super::start_saved_setup(
            farm,
            StartMode::Continue,
            Conflicts::Ask,
            Attention::Front,
            cx,
        )
    }) else {
        panic!("the setup should start");
    };
    assert_eq!(
        app.foreground_executor().block_test(started),
        DispatchOutcome::Reached
    );
    let first = waiting(app);
    assert_eq!(first["waiting"], 2);
    assert!(first["revision"].is_string());
    app.update(|cx| start_one(farm, cx));
    let restarted = waiting(app);
    assert_eq!(restarted["waiting"], 2);
    assert!(restarted["revision"].is_string());
    assert_ne!(first["revision"], restarted["revision"]);
    app.update(|cx| crate::fleet::commands::stop_setup(farm, cx));
    let stopped = waiting(app);
    assert_eq!(stopped["waiting"], 0);
    assert!(stopped["revision"].is_null());
    std::fs::remove_dir_all(dir).unwrap();
}

fn join_start(
    id: SetupId,
    attention: Attention,
    first: DispatchFuture,
    cx: &mut gpui::VisualTestContext,
) -> Result<DispatchFuture, Unstarted> {
    use crate::fleet::commands::{SavedSetup, SetupLaunchRequest, start_setup};

    let request = SetupLaunchRequest {
        setup: SavedSetup::Id(id),
        start: StartMode::Fresh,
        conflicts: Conflicts::Replace,
        attention,
        script: None,
    };
    let mut app = cx.to_async();
    let mut joining = std::pin::pin!(start_setup(request, |_| true, &mut app));
    let early = joining.as_mut().now_or_never();
    assert_eq!(
        cx.foreground_executor().block_test(first),
        DispatchOutcome::Reached
    );
    assert!(cx.update(|_, cx| join_saved_setup(id, cx).is_none()));
    early.unwrap_or_else(|| cx.foreground_executor().block_test(joining))
}

#[gpui::test]
fn joining_an_opening_window_still_requires_a_saved_setup(cx: &mut gpui::TestAppContext) {
    let (_, cx, dir) = open_manager("join-missing", None, cx);
    init_client(&dir, cx);
    let path = dir.join("accounts.json");
    let saved = Accounts::open(path.clone()).unwrap();
    let farm = saved.setup_named("Warlord farm").unwrap();
    let original = std::fs::read(&path).unwrap();
    for (contents, unreadable) in [("{", true), (r#"{"accounts":[],"setups":[]}"#, false)] {
        let Ok(first) = cx.update(|_, cx| {
            super::start_saved_setup(
                farm,
                StartMode::Fresh,
                Conflicts::Ask,
                Attention::Background,
                cx,
            )
        }) else {
            panic!("the setup should start");
        };
        assert!(cx.update(|_, cx| join_saved_setup(farm.id(), cx).is_some()));
        std::fs::write(&path, contents).unwrap();
        cx.update(|_, cx| AccountsStore::reload(cx));
        let joined = join_start(farm.id(), Attention::Front, first, cx);
        assert!(matches!(
            (unreadable, joined),
            (true, Err(Unstarted::Unreadable)) | (false, Err(Unstarted::Gone))
        ));
        cx.run_until_parked();
        let home = cx
            .update(|_, cx| Client::home_window(&home_of(farm), cx))
            .unwrap();
        assert!(!cx.update(|_, cx| TabRegistry::was_shown(home.window_id(), cx)));
        cx.update(|_, cx| home.update(cx, |_, window, _| window.remove_window()).ok());
        std::fs::write(&path, &original).unwrap();
        cx.update(|_, cx| AccountsStore::reload(cx));
        cx.run_until_parked();
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn joining_an_opening_setup_rechecks_the_saved_preset(cx: &mut gpui::TestAppContext) {
    let (_, cx, dir) = open_manager("join-invalid-preset", None, cx);
    init_client(&dir, cx);
    let path = dir.join("accounts.json");
    let saved = Accounts::open(path).unwrap();
    let farm = saved.setup_named("Warlord farm").unwrap();
    let first = cx.update(|_, cx| {
        start_one(farm, cx);
        join_saved_setup(farm.id(), cx).unwrap().reached
    });
    let id = farm.id();
    cx.update(|_, cx| {
        AccountsStore::edit_setup(id, |setup| setup.preset = Some(uuid::Uuid::new_v4()), cx)
            .unwrap()
    });
    assert!(matches!(
        join_start(id, Attention::Front, first, cx),
        Err(Unstarted::NeedsInputs(_))
    ));
    cx.run_until_parked();
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn swapping_member_scripts_while_opening_starts_the_new_assignments(cx: &mut gpui::TestAppContext) {
    let (_, cx, dir) = open_manager("join-swap", None, cx);
    init_client(&dir, cx);
    let path = dir.join("accounts.json");
    let saved = Accounts::open(path).unwrap();
    let farm = saved.setup_named("Warlord farm").unwrap().id();
    let (original, first) = cx.update(|_, cx| {
        cx.default_global::<TabRegistry>().detached = true;
        account_settings::init(dir.join("characters"), cx);
        AccountsStore::edit_setup(
            farm,
            |setup| {
                setup.members[0].assignment = Some(Assignment {
                    script: dir.join("hunt.ts"),
                    preset: None,
                });
            },
            cx,
        )
        .unwrap();
        let original = AccountsStore::read(cx).setup(farm).unwrap().clone();
        start_one(&original, cx);
        let first = join_saved_setup(farm, cx).unwrap();
        AccountsStore::edit_setup(
            farm,
            |setup| {
                setup.members[1].assignment = setup.members[0].assignment.take();
            },
            cx,
        )
        .unwrap();
        (original, first)
    });
    let Ok(next) = join_start(farm, Attention::Background, first.reached.clone(), cx) else {
        panic!("the edited setup should start");
    };
    assert!(!next.ptr_eq(&first.reached));
    assert_eq!(
        cx.foreground_executor().block_test(next),
        DispatchOutcome::Reached
    );
    assert_eq!(
        queued("main", &mut cx.cx).unwrap().1,
        dir.join("warlord.ts")
    );
    assert_eq!(queued("alt2", &mut cx.cx).unwrap().1, dir.join("hunt.ts"));
    // A request still reading the original assignments must not join the superseded opening.
    cx.update(|_, cx| {
        let Ok(work) =
            super::prepare_saved_setup(&original, StartMode::Fresh, Conflicts::Replace, cx)
        else {
            panic!("the original assignments should still be valid");
        };
        assert!(!first.matches(&work, cx));
    });
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn a_preset_edit_during_opening_does_not_reuse_the_old_inputs(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_manager("join-preset-edit", None, cx);
    init_client(&dir, cx);
    let script = dir.join("warlord.ts");
    std::fs::write(&script, NEEDS_KILLS).unwrap();
    let farm = cx.update(|_, cx| {
        cx.default_global::<TabRegistry>().detached = true;
        account_settings::init(dir.join("characters"), cx);
        crate::script_inputs::edit(&script, cx, |i| i.create("Daily", kills(500)));
        let preset = crate::script_inputs::inputs(&script, cx)
            .unwrap()
            .selected_preset_id;
        let farm = id_of("Warlord farm", cx);
        AccountsStore::edit_setup(
            farm,
            |s| {
                s.preset = preset;
                s.members.truncate(1);
            },
            cx,
        )
        .unwrap();
        farm
    });
    start_until_its_window_opens(&manager, farm, cx);
    let first = cx.update(|_, cx| {
        crate::script_inputs::edit(&script, cx, |i| i.presets[0].values = kills(750));
        join_saved_setup(farm, cx).unwrap().reached
    });
    let Ok(next) = join_start(farm, Attention::Background, first.clone(), cx) else {
        panic!("the edited setup should start");
    };
    assert!(!next.ptr_eq(&first));
    assert_eq!(
        cx.foreground_executor().block_test(next),
        DispatchOutcome::Reached
    );
    cx.run_until_parked();
    let [client] = cx.update(|_, cx| Client::clients(cx)).try_into().unwrap();
    assert_eq!(listed_in(&client, cx), [(script, Some(kills(750)))]);
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn a_superseded_opening_does_not_launch_a_removed_member(cx: &mut gpui::TestAppContext) {
    let (_, cx, dir) = open_manager("opening-removed", None, cx);
    init_client(&dir, cx);
    let saved = Accounts::open(dir.join("accounts.json")).unwrap();
    let mut farm = saved.setup_named("Warlord farm").unwrap().clone();
    let first = cx.update(|_, cx| {
        cx.default_global::<TabRegistry>().detached = true;
        account_settings::init(dir.join("characters"), cx);
        start_one(&farm, cx);
        let first = join_saved_setup(farm.id(), cx).unwrap().reached;
        farm.members.truncate(1);
        assert!(
            super::start_saved_setup(
                &farm,
                StartMode::Continue,
                Conflicts::Ask,
                Attention::Background,
                cx
            )
            .is_ok()
        );
        first
    });
    assert_eq!(
        cx.foreground_executor().block_test(first),
        DispatchOutcome::Reached
    );
    cx.run_until_parked();
    assert!(queued("main", &mut cx.cx).is_some());
    assert!(queued("alt2", &mut cx.cx).is_none());
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn a_background_start_joins_the_window_that_opens_during_input_checks(
    cx: &mut gpui::TestAppContext,
) {
    let (_, cx, dir) = open_manager("background-join", None, cx);
    init_client(&dir, cx);
    let path = dir.join("accounts.json");
    let saved = Accounts::open(path.clone()).unwrap();
    let farm = saved.setup_named("Warlord farm").unwrap();
    let Ok(first) = cx.update(|_, cx| {
        super::start_saved_setup(
            farm,
            StartMode::Fresh,
            Conflicts::Ask,
            Attention::Background,
            cx,
        )
    }) else {
        panic!("the setup should start");
    };
    let Ok(joined) = join_start(farm.id(), Attention::Background, first.clone(), cx) else {
        panic!("the second start should join the opening window");
    };
    assert!(joined.ptr_eq(&first));
    assert_eq!(
        cx.foreground_executor().block_test(joined),
        DispatchOutcome::Reached
    );
    cx.run_until_parked();
    let home = cx.update(|_, cx| Client::home_window(&farm_home(&dir), cx));
    assert!(!cx.update(|_, cx| TabRegistry::was_shown(home.unwrap().window_id(), cx)));
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn setup_stop_before_a_second_start_does_not_cancel_the_new_run(cx: &mut gpui::TestAppContext) {
    let (_, cx, dir) = open_manager("restart-opening", None, cx);
    init_client(&dir, cx);
    let path = dir.join("accounts.json");
    let saved = Accounts::open(path.clone()).unwrap();
    let farm = saved.setup_named("Warlord farm").unwrap();
    let first = cx.update(|_, cx| {
        cx.default_global::<TabRegistry>().detached = true;
        account_settings::init(dir.join("characters"), cx);
        start_one(farm, cx);
        let first = join_saved_setup(farm.id(), cx).unwrap().reached;
        crate::fleet::commands::stop_setup(farm, cx);
        first
    });
    let Ok(restarted) = join_start(farm.id(), Attention::Background, first.clone(), cx) else {
        panic!("the setup should start again");
    };
    assert!(!restarted.ptr_eq(&first));
    assert_eq!(
        cx.foreground_executor().block_test(restarted),
        DispatchOutcome::Reached
    );
    cx.run_until_parked();
    cx.update(|_, cx| {
        assert_eq!(super::setup_at_work(farm, cx), (0, 2));
        crate::fleet::commands::stop_setup(farm, cx);
        assert_eq!(super::setup_at_work(farm, cx), (0, 0));
    });
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn setup_stop_while_the_window_opens_withdraws_the_launch(cx: &mut gpui::TestAppContext) {
    let (_manager, cx, dir) = open_manager("withdraw-opening", None, cx);
    init_client(&dir, cx);
    let saved = Accounts::open(dir.join("accounts.json")).unwrap();
    let setup = saved.setup_named("Warlord farm").unwrap();
    cx.update(|_, cx| {
        start_one(setup, cx);
        assert_eq!(super::setup_at_work(setup, cx), (0, 2));
        crate::fleet::commands::stop_setup(setup, cx);
        assert!(join_saved_setup(setup.id(), cx).is_none());
    });
    cx.run_until_parked();
    cx.update(|_, cx| {
        assert_eq!(super::setup_at_work(setup, cx), (0, 0));
        assert!(Client::holding(&id("main"), cx).is_none());
        assert!(Client::holding(&id("alt2"), cx).is_none());
    });
    std::fs::remove_dir_all(dir).unwrap();
}
