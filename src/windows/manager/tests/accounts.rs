use super::super::run::{Inputs, Submit};
use super::*;
use crate::tabs::script_catalog::ScriptCatalog;

#[gpui::test]
fn stopping_a_script_names_it_by_its_meta(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_manager("meta-name", None, cx);
    cx.update(|_, cx| cx.set_global(ScriptCatalog::default()));
    let hunt = dir.join("hunt.ts");
    std::fs::write(&hunt, "export const meta = { name: \"Hunt\" };").unwrap();
    cx.update(|_, cx| {
        let mut running = ScriptState::queued(&hunt, cx);
        running.shown.phase = ScriptPhase::Running;
        set_presence(
            id("main"),
            online("main", "yulgar", "Enter", Some(running)),
            cx,
        );
    });
    cx.run_until_parked();
    let title = manager.update(cx, |manager, cx| {
        let targets = accounts(cx, &["main"]);
        manager.stop(targets, cx);
        match &manager.confirm.as_ref().unwrap().ask {
            Ask::Stop { title, .. } => title.clone(),
            _ => panic!("stopping asks first"),
        }
    });
    assert_eq!(title, "Stop Hunt on main?");
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn closing_a_running_account_asks_only_while_the_setting_is_on(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_manager("close-running", None, cx);
    let asks = |cx: &mut gpui::VisualTestContext| {
        manager.update(cx, |manager, cx| {
            manager.confirm = None;
            let targets = accounts(cx, &["alt2"]);
            manager.close(targets, cx);
            manager
                .confirm
                .as_ref()
                .is_some_and(|confirm| matches!(confirm.ask, Ask::Close { .. }))
        })
    };
    assert!(asks(cx));
    cx.update(|_, cx| crate::settings::set_confirm_close(false, cx));
    assert!(!asks(cx));
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn select_all_marks_every_account_and_escape_clears_the_marks(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_manager("select-all", None, cx);
    cx.update(|window, cx| {
        let focus = manager.read(cx).focus.clone();
        window.focus(&focus, cx);
    });
    cx.run_until_parked();
    let select_all = mira_ui::primitives::text_field::SelectAll;
    assert!(cx.update(|window, cx| window.is_action_available(&select_all, cx)));
    cx.dispatch_action(select_all);
    manager.read_with(cx, |manager, cx| {
        assert_eq!(
            manager.marked.ids.len(),
            AccountsStore::read(cx).accounts().len()
        );
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("bulk-bar").is_some());
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    manager.read_with(cx, |manager, _| {
        assert!(manager.marked.ids.is_empty());
        assert_eq!(manager.page, Page::Overview(Scope::All));
    });
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn clicking_a_card_opens_the_account_and_modifier_clicks_mark_it_instead(
    cx: &mut gpui::TestAppContext,
) {
    let (manager, cx, dir) = open_manager("card-clicks", None, cx);
    cx.simulate_resize(size(px(1100.0), px(700.0)));
    cx.run_until_parked();
    let card = |username: &str, cx: &mut gpui::VisualTestContext| {
        bounds(format!("card-{username}"), cx).unwrap().center()
    };
    let marked = |cx: &mut gpui::VisualTestContext| {
        manager.read_with(cx, |manager, _| manager.marked.ids.clone())
    };
    let command = gpui::Modifiers::command();
    let shift = gpui::Modifiers::shift();
    let at = card("main", cx);
    cx.simulate_click(at, command);
    assert_eq!(marked(cx), [id("main")].into());
    let at = card("alt4", cx);
    cx.simulate_click(at, shift);
    cx.run_until_parked();
    assert!(marked(cx).len() > 2, "shift marks the run between the two");
    let at = card("main", cx);
    cx.simulate_click(at, command);
    assert!(!marked(cx).contains(&id("main")));

    let at = card("alt8", cx);
    cx.simulate_click(at, gpui::Modifiers::none());
    cx.run_until_parked();
    manager.read_with(cx, |manager, _| {
        assert_eq!(
            manager.page,
            Page::Account {
                id: id("alt8"),
                back: Scope::All
            }
        );
        assert!(manager.marked.ids.is_empty());
    });
    cx.update(|window, cx| {
        let focus = manager.read(cx).focus.clone();
        window.focus(&focus, cx);
    });
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(manager.read_with(cx, |manager, _| manager.page == Page::Overview(Scope::All)));
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn every_account_shows_once_with_blocked_ones_in_needs_you(cx: &mut gpui::TestAppContext) {
    let (_manager, cx, dir) = open_manager("needs-you-once", None, cx);
    cx.simulate_resize(size(px(1100.0), px(900.0)));
    cx.run_until_parked();
    let blocked = ["alt6", "alt1", "alt5"];
    for (username, ..) in ROSTER {
        let username = username.replace(' ', "");
        let card = bounds(format!("card-{username}"), cx).is_some();
        let row = bounds(format!("needs-{username}"), cx).is_some();
        assert_eq!(
            (row, card),
            (
                blocked.contains(&username.as_str()),
                !blocked.contains(&username.as_str())
            ),
            "{username}"
        );
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn the_overview_header_keeps_its_title_and_commands_inside_the_pane_at_every_width(
    cx: &mut gpui::TestAppContext,
) {
    let long = "legion-revenant-fealty-and-exalted-crown-farm-with-every-quest.ts";
    for (name, view, script) in [
        ("header-all", None, None),
        ("header-setup", Some("Daily"), None),
        ("header-long-script", Some("Daily"), Some(long)),
    ] {
        let (_manager, cx, dir) = open_manager(name, view, cx);
        if let Some(script) = script {
            let daily = cx.read(|cx| id_of("Daily", cx));
            cx.update(|_, cx| {
                AccountsStore::edit_setup(daily, |setup| setup.script = Some(dir.join(script)), cx)
            })
            .unwrap();
        }
        for width in 720..=1100 {
            cx.simulate_resize(size(px(width as f32), px(600.0)));
            cx.run_until_parked();
            let actions = cx.debug_bounds("overview-actions").unwrap();
            let title = cx.debug_bounds("overview-title").unwrap();
            assert!(
                actions.right() <= px(width as f32 - 12.0),
                "{name} at {width}: the commands end at {:?}",
                actions.right()
            );
            assert!(
                title.size.width >= px(140.0),
                "{name} at {width}: the title is {:?} wide",
                title.size.width
            );
        }
        std::fs::remove_dir_all(dir).unwrap();
    }
}

#[gpui::test]
fn trying_again_loads_accounts_once_the_file_is_fixed(cx: &mut gpui::TestAppContext) {
    let dir = std::env::temp_dir().join(format!("mira-manager-retry-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("accounts.json");
    std::fs::write(&path, r#"{ "accounts": [], "setups": [], }"#).unwrap();
    cx.update(|cx| {
        mira_ui::init(cx);
        crate::settings::init(dir.join("settings.json"), cx);
        cx.set_global(AccountsStore::open(path));
        init_schedules(&dir, fixed_now, cx);
    });
    let (manager, cx) = cx.add_window_view(|window, cx| {
        let manager = Manager::new(cx);
        window.focus(&manager.focus, cx);
        manager
    });
    cx.update(|_, cx| AccountsStore::reload(cx));
    assert!(cx.read(|cx| AccountsStore::read(cx).open_error().is_some()));
    cx.run_until_parked();
    assert!(!cx.update(|window, cx| window.is_action_available(&AddAccount, cx)));

    write_accounts(&dir, &dir);
    cx.update(|_, cx| AccountsStore::reload(cx));
    assert_eq!(
        cx.read(|cx| AccountsStore::read(cx).accounts().len()),
        ROSTER.len()
    );
    cx.run_until_parked();
    assert!(cx.update(|window, cx| window.is_action_available(&AddAccount, cx)));
    cx.dispatch_action(AddAccount);
    assert!(manager.read_with(cx, |manager, _| {
        manager.form.as_ref().is_some_and(|form| form.open)
    }));
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn running_on_marked_accounts_skips_one_whose_player_stopped(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_manager("failed-selection", None, cx);
    manager.update(cx, |manager, cx| {
        let (mut state, _) = scene_state(Scene::MidRun, Instant::now(), &dir);
        state.presences.insert(
            id("main"),
            signing_in(Login::Broken("Player stopped".into())),
        );
        supply(state.presences, cx);
        manager.marked.ids = [id("main"), id("alt2")].into();
        manager.run(manager.marked_accounts(cx), dir.join("hunt.ts"), cx);
    });
    cx.run_until_parked();
    manager.read_with(cx, |manager, _| {
        let Ask::Run { targets, .. } = &manager.confirm.as_ref().unwrap().ask else {
            panic!("replacing the healthy account's script should ask first");
        };
        assert_eq!(targets, &[id("alt2")]);
    });
    std::fs::remove_dir_all(dir).unwrap();
}

fn announced(cx: &mut gpui::VisualTestContext) -> Option<String> {
    let tree = accessibility_tree(cx);
    let node = tree["active_descendant_focus"].as_str()?;
    tree["nodes"][node]["aria"]["label"]
        .as_str()
        .map(str::to_owned)
}

#[gpui::test]
fn a_screen_reader_hears_only_the_tab_strip_that_holds_focus(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_manager("a11y-active-descendant", None, cx);
    cx.simulate_resize(size(px(1100.0), px(600.0)));
    cx.update(|window, cx| {
        let focus = manager.read(cx).focus.clone();
        window.focus(&focus, cx);
    });
    cx.simulate_accessibility_activation();
    cx.run_until_parked();
    assert_eq!(announced(cx), None);

    let daily = cx.debug_bounds("setup-0").unwrap().center();
    cx.simulate_mouse_move(daily, None, gpui::Modifiers::none());
    cx.simulate_click(daily, gpui::Modifiers::none());
    cx.run_until_parked();
    assert!(manager.read_with(cx, |m, cx| {
        m.page == Page::Overview(Scope::Setup(id_of("Daily", cx)))
    }));
    assert_eq!(announced(cx).as_deref(), Some("Daily"));
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn an_action_that_finishes_fine_keeps_an_error_shown_while_it_ran(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_manager("notice-while-acting", None, cx);
    std::fs::write(dir.join("broken-inputs.json"), "{ not json").unwrap();
    cx.update(|_, cx| crate::script_inputs::init(dir.join("broken-inputs.json"), cx));
    manager.update(cx, |manager, cx| {
        manager.launch(Vec::new(), cx);
        let alt8 = accounts(cx, &["alt8"]);
        manager.run(alt8, script("hunt.ts"), cx);
    });
    cx.run_until_parked();
    assert_eq!(
        notice(&manager, cx).as_deref(),
        Some(super::INPUTS_UNREADABLE)
    );
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn an_older_action_finishing_fine_keeps_a_newer_ones_failure_until_the_next_action(
    cx: &mut gpui::TestAppContext,
) {
    let (manager, cx, dir) = open_manager("notice-out-of-order", None, cx);
    let (older, older_done) = futures::channel::oneshot::channel();
    let (newer, newer_done) = futures::channel::oneshot::channel();
    manager.update(cx, |manager, cx| {
        let older_done =
            cx.background_spawn(
                async move { older_done.await.unwrap_or(DispatchOutcome::Unreached) },
            );
        let newer_done =
            cx.background_spawn(
                async move { newer_done.await.unwrap_or(DispatchOutcome::Unreached) },
            );
        manager.report(older_done, cx);
        manager.report(newer_done, cx);
    });
    newer.send(DispatchOutcome::Unreached).unwrap();
    cx.run_until_parked();
    assert_eq!(notice(&manager, cx).as_deref(), Some(super::UNAVAILABLE));
    older.send(DispatchOutcome::Reached).unwrap();
    cx.run_until_parked();
    assert_eq!(notice(&manager, cx).as_deref(), Some(super::UNAVAILABLE));
    manager.update(cx, |manager, cx| manager.launch(Vec::new(), cx));
    cx.run_until_parked();
    assert_eq!(notice(&manager, cx), None);
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn saving_the_account_form_clears_an_earlier_save_error(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_manager("notice-form-save", None, cx);
    let blocked = block_replacement(dir.join("accounts.json"));
    manager.update(cx, |manager, cx| {
        manager.duplicate_setup(id_of("Daily", cx), cx)
    });
    cx.run_until_parked();
    assert!(notice(&manager, cx).is_some());
    drop(blocked);
    manager.update(cx, |manager, cx| {
        let alt8 = accounts(cx, &["alt8"]).remove(0);
        manager.edit(Some(&alt8), cx);
        manager.save(cx);
    });
    cx.run_until_parked();
    assert_eq!(notice(&manager, cx), None);
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn a_failed_account_rename_keeps_the_draft_and_settings_for_retry(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_manager("retry-rename", None, cx);
    let root = dir.join("characters");
    std::fs::create_dir_all(root.join("alt8")).unwrap();
    let blocked = block_replacement(dir.join("accounts.json"));
    manager.update(cx, |manager, cx| {
        manager.marked.ids.insert(id("alt8"));
        manager.edit(Some(&accounts(cx, &["alt8"])[0]), cx);
        set_text(&manager.form.as_ref().unwrap().username, "renamed", cx);
        manager.save(cx);
    });
    cx.run_until_parked();
    drop(blocked);
    manager.update(cx, |manager, cx| {
        let form = manager.form.as_ref().unwrap();
        assert!(form.open && form.error.is_some());
        assert_eq!(form.draft(cx).username, "renamed");
        assert!(manager.marked.ids.contains(&id("alt8")));
        assert!(root.join("alt8").exists());
        assert!(AccountsStore::read(cx).account(&id("renamed")).is_none());
        manager.save(cx);
    });
    cx.run_until_parked();
    assert!(root.join("renamed").exists());
    assert!(
        Accounts::open(dir.join("accounts.json"))
            .unwrap()
            .get(&id("renamed"))
            .is_some()
    );
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
async fn a_closing_player_finishes_saving_before_its_account_can_move_or_be_removed(
    cx: &mut gpui::TestAppContext,
) {
    use crate::{ruffle::shared_objects, worker::Worker};
    use std::{fs, sync::mpsc};

    cx.executor().allow_parking();
    let (manager, cx, dir) = open_manager("closing-player", None, cx);
    let root = dir.join("characters");
    let storage = shared_objects::seed(&root.join("alt8"));
    let (finish, pending) = mpsc::channel();
    let (released, joined) = tokio::sync::oneshot::channel::<()>();
    cx.update(|_, cx| {
        account_settings::init(root.clone(), cx);
        let folder = storage.clone();
        TabRegistry::track(
            Worker::spawn("player", move || {
                pending.recv_timeout(Duration::from_secs(5)).unwrap();
                fs::create_dir_all(&folder).unwrap();
                fs::write(folder.join("options.sol"), "saved").unwrap();
            })
            .unwrap(),
            released,
            Some((storage, tokio::sync::watch::channel(()).1)),
            cx,
        );
    });
    manager.update(cx, |manager, cx| {
        let account = accounts(cx, &["alt8"]).remove(0);
        manager.remove(&account.id(), cx);
        assert_eq!(accounts(cx, &["alt8"]), std::slice::from_ref(&account));
        manager.edit(Some(&account), cx);
        set_text(&manager.form.as_ref().unwrap().username, "renamed", cx);
        manager.save(cx);
        assert_eq!(accounts(cx, &["alt8"]), [account]);
    });
    finish.send(()).unwrap();
    let _ = joined.await;
    manager.update(cx, |manager, cx| manager.save(cx));
    cx.run_until_parked();
    let saved = shared_objects::seed(&root.join("renamed")).join("options.sol");
    assert_eq!(fs::read_to_string(saved).unwrap(), "saved");
    assert!(!root.join("alt8").exists());
    manager.update(cx, |manager, cx| manager.remove(&id("renamed"), cx));
    cx.run_until_parked();
    assert!(!root.join("renamed").exists());
    fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn the_run_dialog_runs_only_once_every_required_input_is_valid(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_manager("run-inputs", None, cx);
    let needs = dir.join("needs.ts");
    std::fs::write(&needs, NEEDS_KILLS).unwrap();
    cx.update(|_, cx| ScriptCatalog::supply(Vec::new(), Vec::new(), cx));
    manager.update(cx, |manager, cx| {
        manager.open_run(vec![id("main")], cx);
        manager.pick_run_script(needs.clone(), false, cx);
    });
    cx.run_until_parked();
    let field = manager.read_with(cx, |manager, cx| {
        let Some(Inputs::Ready {
            form: Some(form), ..
        }) = manager.run.as_ref().map(|run| &run.inputs)
        else {
            panic!("the dialog should show the script's inputs");
        };
        form.read(cx).text(0).unwrap()
    });
    let blocked = |cx: &mut gpui::VisualTestContext| bounds("run-blocked".into(), cx).is_some();
    let submit = |cx: &mut gpui::VisualTestContext| {
        manager.update(cx, |manager, cx| manager.submit_run(Submit::Run, cx));
        cx.run_until_parked();
        manager.read_with(cx, |manager, _| {
            manager.run.as_ref().is_none_or(|run| !run.open)
        })
    };
    assert!(blocked(cx));
    assert!(!submit(cx));
    cx.update(|_, cx| set_text(&field, "lots", cx));
    cx.run_until_parked();
    assert!(blocked(cx));
    assert!(!submit(cx));
    assert!(manager.read_with(cx, |manager, _| manager.confirm.is_none()));
    cx.update(|_, cx| set_text(&field, "5", cx));
    cx.run_until_parked();
    assert!(!blocked(cx));
    assert!(submit(cx));
    manager.read_with(cx, |manager, _| {
        let Ask::Run {
            targets,
            script,
            values,
            ..
        } = &manager.confirm.as_ref().unwrap().ask
        else {
            panic!("replacing main's script should ask first");
        };
        assert_eq!(targets, &[id("main")]);
        assert_eq!(script, &needs);
        assert_eq!(**values, kills(5));
    });
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn run_values_are_checked_against_the_script_as_it_is_on_disk(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_manager("run-inputs-on-disk", None, cx);
    let needs = dir.join("needs.ts");
    std::fs::write(&needs, NEEDS_KILLS).unwrap();
    cx.update(|_, cx| ScriptCatalog::supply(Vec::new(), Vec::new(), cx));
    manager.update(cx, |manager, cx| {
        manager.open_run(vec![id("main")], cx);
        manager.pick_run_script(needs.clone(), false, cx);
    });
    cx.run_until_parked();
    let field = manager.read_with(cx, |manager, cx| {
        let Some(Inputs::Ready {
            form: Some(form), ..
        }) = manager.run.as_ref().map(|run| &run.inputs)
        else {
            panic!("the dialog should show the script's inputs");
        };
        form.read(cx).text(0).unwrap()
    });
    cx.update(|_, cx| set_text(&field, "5", cx));
    cx.run_until_parked();
    std::fs::write(
        &needs,
        r#"export const inputs = { rounds: { type: "number", label: "Rounds" } };
export default function* () {}"#,
    )
    .unwrap();
    manager.update(cx, |manager, cx| manager.submit_run(Submit::Run, cx));
    cx.run_until_parked();
    assert!(manager.read_with(cx, |manager, _| manager.confirm.is_none()));
    assert_eq!(
        notice(&manager, cx).as_deref(),
        Some(super::super::refusal(
            &crate::fleet::commands::TabRefusal::Inputs
        ))
    );
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn an_account_outside_the_shown_setup_runs_and_opens_against_every_account(
    cx: &mut gpui::TestAppContext,
) {
    let (manager, cx, dir) = open_manager("outside-setup", Some("Warlord farm"), cx);
    cx.update(|_, cx| ScriptCatalog::supply(Vec::new(), Vec::new(), cx));
    manager.update(cx, |manager, cx| {
        manager.open_run(vec![id("alt8"), id("main")], cx);
        manager.pick_run_script(dir.join("hunt.ts"), false, cx);
    });
    cx.run_until_parked();
    manager.update(cx, |manager, cx| manager.submit_run(Submit::Run, cx));
    cx.run_until_parked();
    manager.update(cx, |manager, cx| {
        let Ask::Run { targets, .. } = &manager.confirm.as_ref().unwrap().ask else {
            panic!("replacing main's script should ask first");
        };
        assert_eq!(targets, &[id("alt8"), id("main")]);
        manager.open_page(id("alt8"), cx);
        assert_eq!(
            manager.page,
            Page::Account {
                id: id("alt8"),
                back: Scope::All
            }
        );
    });
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn a_confirmed_stop_or_close_leaves_a_tab_that_started_another_job(cx: &mut gpui::TestAppContext) {
    use crate::tabs::access::TabCommand;
    const LEFT: &str = "Left alt2 alone because its tab or script changed after you asked. Check \
                        it, then try again.";
    let (manager, cx, dir) = open_manager("same-script-again", None, cx);
    cx.update(|_, cx| fake_tab("alt2", 7, cx));
    let closed = |cx: &mut gpui::VisualTestContext| {
        cx.read(|cx| {
            cx.global::<FakeTab>()
                .commands
                .iter()
                .filter(|command| matches!(command, TabCommand::Close))
                .count()
        })
    };
    let ask = |close: bool, cx: &mut gpui::VisualTestContext| {
        manager.update(cx, |manager, cx| {
            manager.settle(Topic::Actions);
            let targets = accounts(cx, &["alt2"]);
            if close {
                manager.close(targets, cx);
            } else {
                manager.stop(targets, cx);
            }
            assert!(manager.confirm.as_ref().is_some_and(|confirm| confirm.open));
        });
    };
    let confirm_after = |change: fn(&mut FakeTab), cx: &mut gpui::VisualTestContext| {
        cx.update(|_, cx| change(cx.global_mut::<FakeTab>()));
        manager.update(cx, |manager, cx| manager.confirm(true, cx));
        cx.run_until_parked();
        notice(&manager, cx)
    };
    let restart = |tab: &mut FakeTab| tab.job = Some(QueuedJobId::next());
    let report_loading = |tab: &mut FakeTab| tab.revision += 1;

    ask(false, cx);
    assert_eq!(confirm_after(restart, cx).as_deref(), Some(LEFT));
    ask(false, cx);
    assert_eq!(confirm_after(report_loading, cx), None);

    ask(true, cx);
    assert_eq!(confirm_after(restart, cx).as_deref(), Some(LEFT));
    assert_eq!(closed(cx), 0);
    ask(true, cx);
    assert_eq!(confirm_after(report_loading, cx), None);
    assert_eq!(closed(cx), 1);
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn clearing_a_queue_sends_one_edit_and_refuses_once_the_tab_changed(cx: &mut gpui::TestAppContext) {
    use crate::tabs::access::TabCommand;
    let (manager, cx, dir) = open_manager("clear-queue", None, cx);
    cx.update(|_, cx| fake_tab("alt2", 7, cx));
    let clear = |cx: &mut gpui::VisualTestContext| {
        manager.update(cx, |manager, cx| {
            let ask = Ask::Clear {
                name: "alt2".into(),
                tab: 7,
                revision: 0,
                waiting: 2,
            };
            manager.ask(ask, cx);
            manager.confirm(true, cx);
        });
        cx.run_until_parked();
    };
    let sent = |cx: &mut gpui::VisualTestContext| {
        cx.read(|cx| {
            cx.global::<FakeTab>()
                .commands
                .iter()
                .map(|command| matches!(command, TabCommand::ClearWaiting))
                .collect::<Vec<_>>()
        })
    };

    clear(cx);
    assert_eq!(sent(cx), [true]);
    assert_eq!(notice(&manager, cx), None);

    cx.update(|_, cx| cx.global_mut::<FakeTab>().revision += 1);
    clear(cx);
    assert_eq!(sent(cx), [true]);
    assert_eq!(
        notice(&manager, cx).as_deref(),
        Some(super::super::refusal(
            &crate::fleet::commands::TabRefusal::Stale
        ))
    );
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn enter_answers_a_prompt_that_replaced_one_answered_with_enter(cx: &mut gpui::TestAppContext) {
    use gpui::Focusable as _;

    use crate::{
        scripting::{DialogId, DialogRequest},
        tabs::{access::TabCommand, dialogs::ActiveDialog},
    };
    let (manager, cx, dir) = open_manager("prompt-after-prompt", None, cx);
    let tab = cx.update(|_, cx| {
        let presence = TabRegistry::presences([id("alt1")], cx)
            .remove(&id("alt1"))
            .unwrap();
        let tab = super::snapshots::tab_for("alt1", &presence);
        fake_tab("alt1", tab.id.number(), cx);
        tab
    });
    let ask = |reply: u64, cx: &mut gpui::VisualTestContext| {
        let mut tab = tab.clone();
        tab.active_dialog = Some(std::sync::Arc::new(ActiveDialog {
            reply_id: DialogId(reply),
            script: script("daily.ts"),
            request: DialogRequest::Prompt {
                message: format!("Question {reply}"),
                title: None,
                default: None,
                placeholder: None,
            },
        }));
        cx.update(|_, cx| TabRegistry::supply_tabs(vec![tab], cx));
        cx.run_until_parked();
    };
    let focus_answer = |cx: &mut gpui::VisualTestContext| {
        cx.update(|window, cx| {
            let answer = manager.read(cx).answer.as_ref().unwrap();
            let input = answer.text.clone().unwrap();
            window.focus(&input.focus_handle(cx), cx);
        });
        cx.run_until_parked();
    };
    let replied = |cx: &mut gpui::VisualTestContext| {
        cx.read(|cx| {
            cx.global::<FakeTab>()
                .commands
                .iter()
                .filter_map(|command| match command {
                    TabCommand::ReplyDialog { reply_id, .. } => Some(reply_id.0),
                    _ => None,
                })
                .collect::<Vec<_>>()
        })
    };
    manager.update(cx, |manager, cx| manager.open_page(id("alt1"), cx));
    ask(1, cx);
    focus_answer(cx);
    cx.simulate_keystrokes("enter");
    assert_eq!(replied(cx), [1]);

    ask(2, cx);
    cx.simulate_event(gpui::KeyUpEvent {
        keystroke: gpui::Keystroke::parse("enter").unwrap(),
    });
    focus_answer(cx);
    cx.simulate_keystrokes("enter");
    assert_eq!(replied(cx), [1, 2]);
    std::fs::remove_dir_all(dir).unwrap();
}

fn open_run_picker(manager: &gpui::Entity<Manager>, cx: &mut gpui::VisualTestContext) {
    use gpui::Focusable as _;
    manager.update(cx, |manager, cx| manager.open_run(vec![id("main")], cx));
    cx.run_until_parked();
    cx.update(|window, cx| {
        let query = manager.read(cx).run.as_ref().unwrap().picker.query.clone();
        window.focus(&query.focus_handle(cx), cx);
    });
    cx.run_until_parked();
}

#[gpui::test]
fn down_walks_past_a_recent_script_that_is_also_in_the_library(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_manager("picker-duplicates", None, cx);
    let selected = |cx: &mut gpui::VisualTestContext| {
        manager.read_with(cx, |manager, _| {
            let picker = &manager.run.as_ref().unwrap().picker;
            picker.selected.clone().unwrap()
        })
    };
    for source in [None, Some("recent")] {
        cx.update(|_, cx| supply_library(&dir, source, cx));
        open_run_picker(&manager, cx);
        let recent = manager.read_with(cx, |manager, cx| manager.recent_scripts(cx));
        assert!(recent.contains(&dir.join("daily.ts")));
        let rows: Vec<PathBuf> = recent
            .iter()
            .cloned()
            .chain(["daily.ts", "hunt.ts", "warlord.ts"].map(|file| dir.join(file)))
            .collect();
        assert_eq!(selected(cx), rows[0]);
        let mut walked = vec![selected(cx)];
        for _ in 0..rows.len() {
            cx.simulate_keystrokes("down");
            walked.push(selected(cx));
        }
        assert_eq!(walked[..rows.len()], rows[..], "source {source:?}");
        assert_eq!(walked.last(), rows.last());
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn enter_runs_only_a_script_the_search_still_shows(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_manager("picker-hidden-enter", None, cx);
    cx.update(|_, cx| supply_library(&dir, None, cx));
    open_run_picker(&manager, cx);
    let state = |cx: &mut gpui::VisualTestContext| {
        manager.read_with(cx, |manager, _| {
            let run = manager.run.as_ref().unwrap();
            (
                run.open,
                run.script.clone(),
                run.picker.selected.clone(),
                manager.confirm.is_some(),
            )
        })
    };
    let daily = Some(dir.join("daily.ts"));
    assert_eq!(state(cx), (true, daily.clone(), daily.clone(), false));
    let search = |text: &str, cx: &mut gpui::VisualTestContext| {
        let query = manager.read_with(cx, |manager, _| {
            manager.run.as_ref().unwrap().picker.query.clone()
        });
        cx.update(|_, cx| set_text(&query, text, cx));
        cx.run_until_parked();
        cx.simulate_keystrokes("enter");
    };

    search("zzz", cx);
    assert_eq!(state(cx), (true, daily.clone(), daily, false));

    search("hun", cx);
    let hunt = Some(dir.join("hunt.ts"));
    assert_eq!(state(cx), (true, hunt.clone(), hunt, false));
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn a_cancelled_form_saves_nothing_and_lets_go_of_the_password_once_it_fades(
    cx: &mut gpui::TestAppContext,
) {
    let (manager, cx, dir) = open_manager("form-release", None, cx);
    cx.update(|_, cx| ScriptCatalog::supply(Vec::new(), Vec::new(), cx));
    manager.update(cx, |manager, cx| {
        manager.edit(None, cx);
        let form = manager.form.as_ref().unwrap();
        let (username, password) = (form.username.clone(), form.password.clone());
        set_text(&username, "fresh", cx);
        set_text(&password, "secret", cx);
        manager.close_form(cx);
        manager.save(cx);
        manager.open_run(vec![id("main")], cx);
        manager.pick_run_script(dir.join("hunt.ts"), false, cx);
    });
    cx.run_until_parked();
    manager.update(cx, |manager, cx| {
        manager.close_run(cx);
        manager.submit_run(Submit::Run, cx);
    });
    cx.run_until_parked();
    manager.read_with(cx, |manager, cx| {
        assert!(AccountsStore::read(cx).account(&id("fresh")).is_none());
        assert!(manager.confirm.is_none());
        assert!(manager.form.is_some() && manager.run.is_some());
    });
    cx.executor()
        .advance_clock(mira_ui::motion::LEAVE + super::super::RELEASE_AFTER);
    cx.run_until_parked();
    manager.read_with(cx, |manager, _| {
        assert!(manager.form.is_none() && manager.run.is_none());
    });
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn a_reopened_form_keeps_its_edits_when_a_slow_save_fails(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_manager("form-slow-save", None, cx);
    let closes = mira_ui::motion::LEAVE + super::super::RELEASE_AFTER;
    let blocked = block_replacement(dir.join("accounts.json"));
    manager.update(cx, |manager, cx| {
        manager.edit(None, cx);
        manager.close_form(cx);
        manager.edit(None, cx);
        let form = manager.form.as_ref().unwrap();
        let (username, password) = (form.username.clone(), form.password.clone());
        set_text(&username, "fresh", cx);
        set_text(&password, "secret", cx);
        AccountsStore::delay_next_write(closes * 2, cx);
        manager.save(cx);
        assert!(!manager.form.as_ref().unwrap().open);
    });
    cx.executor().advance_clock(closes);
    cx.run_until_parked();
    assert_eq!(cx.read(|cx| AccountsStore::read(cx).save_error()), None);
    cx.executor().advance_clock(closes);
    cx.run_until_parked();
    manager.read_with(cx, |manager, cx| {
        let form = manager.form.as_ref().expect("the failed form comes back");
        assert!(form.open);
        assert!(matches!(form.error, Some(super::super::Problem::Other(_))));
        assert_eq!(form.username.read(cx).text(), "fresh");
        assert_eq!(form.password.read(cx).text(), "secret");
    });
    drop(blocked);
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn removing_an_account_asks_only_from_an_open_form(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_manager("remove-closed-form", None, cx);
    manager.update(cx, |manager, cx| {
        let main = accounts(cx, &["main"]).remove(0);
        manager.edit(Some(&main), cx);
        manager.close_form(cx);
        manager.ask_remove_editing(main.clone(), cx);
        assert!(manager.confirm.is_none());

        manager.edit(Some(&main), cx);
        manager.ask_remove_editing(main, cx);
        assert!(!manager.form.as_ref().unwrap().open);
        assert!(matches!(
            manager.confirm.as_ref().map(|confirm| &confirm.ask),
            Some(Ask::Remove { .. })
        ));
    });
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn answered_inputs_are_sent_once_and_can_be_sent_again_after_a_refusal(
    cx: &mut gpui::TestAppContext,
) {
    use crate::tabs::access::TabCommand;
    let (manager, cx, dir) = open_manager("fix-sent-once", None, cx);
    let daily = dir.join("daily.ts");
    std::fs::write(&daily, NEEDS_KILLS).unwrap();
    cx.update(|_, cx| {
        crate::script_inputs::save(&daily, kills(5), cx);
        let asking = ScriptState::test(daily.to_str().unwrap(), ScriptPhase::Asking, None);
        let presence = online("alt1", "battleon", "Enter", Some(asking));
        let tab = super::snapshots::tab_for("alt1", &presence);
        set_presence(id("alt1"), presence, cx);
        fake_tab("alt1", tab.id.number(), cx);
        TabRegistry::supply_tabs(vec![tab], cx);
        manager.update(cx, |manager, cx| manager.open_page(id("alt1"), cx));
    });
    cx.run_until_parked();
    let run = |cx: &mut gpui::VisualTestContext| {
        manager.update(cx, |manager, cx| manager.submit_fix(cx));
        cx.run_until_parked();
        cx.read(|cx| {
            cx.global::<FakeTab>()
                .commands
                .iter()
                .filter(|command| matches!(command, TabCommand::Answer(_)))
                .count()
        })
    };
    cx.update(|_, cx| cx.global_mut::<FakeTab>().revision += 1);
    assert_eq!(run(cx), 0);
    assert!(notice(&manager, cx).is_some());
    assert_eq!(run(cx), 1);
    assert_eq!(run(cx), 1);
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn run_and_queue_use_the_displayed_inputs_when_saved_values_change(cx: &mut gpui::TestAppContext) {
    use crate::tabs::access::TabCommand;
    let (manager, cx, dir) = open_manager("displayed-inputs", None, cx);
    let script = dir.join("needs.ts");
    std::fs::write(&script, NEEDS_KILLS).unwrap();
    cx.update(|_, cx| {
        ScriptCatalog::supply(Vec::new(), Vec::new(), cx);
        crate::script_inputs::save(&script, kills(5), cx);
        fake_tab("main", 1, cx);
    });
    manager.update(cx, |manager, cx| {
        manager.open_run(vec![id("main")], cx);
        manager.pick_run_script(script.clone(), false, cx);
    });
    cx.run_until_parked();
    cx.update(|_, cx| crate::script_inputs::save(&script, kills(99), cx));

    manager.update(cx, |manager, cx| manager.submit_run(Submit::Run, cx));
    cx.run_until_parked();
    manager.update(cx, |manager, _| {
        let Ask::Run { values, .. } = &manager.confirm.as_ref().unwrap().ask else {
            panic!("replacing main's script should ask first");
        };
        assert_eq!(values.as_ref(), &kills(5));
        manager.confirm = None;
    });

    cx.update(|_, cx| crate::script_inputs::save(&script, kills(5), cx));
    manager.update(cx, |manager, cx| {
        manager.open_run(vec![id("main")], cx);
        manager.pick_run_script(script.clone(), false, cx);
    });
    cx.run_until_parked();
    cx.update(|_, cx| crate::script_inputs::save(&script, kills(99), cx));

    manager.update(cx, |manager, cx| manager.submit_run(Submit::Queue, cx));
    cx.run_until_parked();
    cx.read(|cx| {
        let enqueued = cx
            .global::<FakeTab>()
            .commands
            .iter()
            .find_map(|command| match command {
                TabCommand::Enqueue(_, values) => Some(values),
                _ => None,
            });
        assert_eq!(enqueued, Some(&kills(5)));
    });
    std::fs::remove_dir_all(dir).unwrap();
}
