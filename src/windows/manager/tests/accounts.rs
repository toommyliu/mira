use mira_ui::primitives::text_field::Find;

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
            Ask::Stop { prompt, .. } => prompt.text(cx).0,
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
fn the_edit_menu_select_all_checks_every_shown_account(cx: &mut gpui::TestAppContext) {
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
        assert!(!manager.checked.is_empty());
        assert_eq!(manager.checked.len(), manager.shown(cx).len());
    });
    cx.simulate_click(gpui::point(px(250.0), px(62.0)), gpui::Modifiers::none());
    cx.run_until_parked();
    manager.read_with(cx, |manager, _| {
        assert!(
            !manager.checked.is_empty(),
            "picking the filter that's already showing keeps the selection"
        );
    });
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn the_toolbar_keeps_its_filters_and_commands_inside_the_pane_at_every_width(
    cx: &mut gpui::TestAppContext,
) {
    for (name, view) in [("toolbar-all", None), ("toolbar-setup", Some("Daily"))] {
        let (_manager, cx, dir) = open_manager(name, view, cx);
        for width in 720..=1100 {
            cx.simulate_resize(size(px(width as f32), px(600.0)));
            cx.run_until_parked();
            let filters = cx.debug_bounds("toolbar-filters").unwrap();
            let end = cx.debug_bounds("toolbar-end").unwrap();
            assert!(
                filters.right() + px(8.0) <= end.left(),
                "{name} at {width}: the filters end at {:?} and the commands start at {:?}",
                filters.right(),
                end.left()
            );
            assert!(
                end.right() <= px(width as f32 - 12.0),
                "{name} at {width}: the commands end at {:?}",
                end.right()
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
    std::fs::write(&path, r#"{ "accounts": [], }"#).unwrap();
    cx.update(|cx| {
        mira_ui::init(cx);
        crate::settings::init(dir.join("settings.json"), cx);
        crate::accounts::install_from(&dir, cx);
        init_schedules(&dir, fixed_now, cx);
    });
    let (manager, cx) = cx.add_window_view(|window, cx| {
        let manager = Manager::new(cx);
        window.focus(&manager.focus, cx);
        manager
    });
    cx.update(|_, cx| crate::accounts::AccountsStore::reload(cx));
    assert!(cx.read(|cx| AccountsStore::read(cx).open_error().is_some()));
    cx.run_until_parked();
    assert!(!cx.update(|window, cx| window.is_action_available(&Find, cx)));

    write_accounts(&dir, &dir);
    cx.update(|_, cx| crate::accounts::AccountsStore::reload(cx));
    assert_eq!(
        cx.read(|cx| AccountsStore::read(cx).accounts().len()),
        ROSTER.len()
    );
    cx.run_until_parked();
    cx.simulate_keystrokes("cmd-f");
    cx.simulate_input("main");
    assert_eq!(
        manager.read_with(cx, |manager, cx| manager.search.read(cx).text().to_owned()),
        "main"
    );
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn player_failure_disables_run_unless_a_healthy_account_is_selected(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_manager("failed-selection", None, cx);
    cx.simulate_resize(size(px(1100.0), px(600.0)));
    cx.simulate_accessibility_activation();
    manager.update(cx, |manager, cx| {
        let mut presences = scene_presences(Scene::MidRun, Instant::now(), &dir);
        presences.insert(
            id("main"),
            signing_in(Login::Broken("Player stopped".into())),
        );
        supply(presences, cx);
        manager.checked.insert(id("main"));
        cx.notify();
    });
    let run_focusable = |cx: &mut gpui::VisualTestContext| {
        cx.run_until_parked();
        let tree = accessibility_tree(cx);
        let button = tree["nodes"]
            .as_object()
            .unwrap()
            .values()
            .find(|node| node["aria"]["label"] == "Run script")
            .unwrap();
        button["aria"]["on_action"]
            .as_array()
            .is_some_and(|actions| actions.iter().any(|action| action == "Focus"))
    };
    assert!(!run_focusable(cx));
    manager.update(cx, |manager, cx| {
        manager.checked.insert(id("alt2"));
        cx.notify();
    });
    assert!(run_focusable(cx));
    manager.update(cx, |manager, cx| {
        manager.run(manager.checked_accounts(cx), dir.join("hunt.ts"), cx);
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
fn computer_use_opens_account_and_setup_menus_without_hover(cx: &mut gpui::TestAppContext) {
    use gpui::accesskit::{Action, ActionRequest, NodeId, TreeId};

    let (manager, cx, dir) = open_manager("menu-actions", None, cx);
    cx.simulate_resize(size(px(720.0), px(420.0)));
    cx.update(|window, _| window.activate_window());
    cx.simulate_accessibility_activation();
    for (button, item) in [
        ("Account actions for main", "Edit account…"),
        ("Daily actions", "Duplicate"),
    ] {
        cx.run_until_parked();
        let tree = accessibility_tree(cx);
        let trigger = tree["nodes"]
            .as_object()
            .unwrap()
            .values()
            .find(|node| node["aria"]["label"] == button && node["aria"]["role"] == "Button")
            .unwrap();
        let request = ActionRequest {
            action: Action::Click,
            target_tree: TreeId::ROOT,
            target_node: NodeId(trigger["accesskit_id"].as_str().unwrap().parse().unwrap()),
            data: None,
        };
        cx.update(|window, cx| window.simulate_a11y_action(request, cx));
        cx.run_until_parked();
        assert!(
            accessibility_tree(cx)["nodes"]
                .as_object()
                .unwrap()
                .values()
                .any(|node| node["aria"]["role"] == "MenuItem" && node["aria"]["label"] == item),
            "{button} did not open"
        );
        cx.simulate_keystrokes("escape");
    }
    assert!(manager.read_with(cx, |manager, _| manager.checked.is_empty()));
    std::fs::remove_dir_all(dir).unwrap();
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

    let daily = gpui::point(px(100.0), px(136.0));
    cx.simulate_mouse_move(daily, None, gpui::Modifiers::none());
    cx.simulate_click(daily, gpui::Modifiers::none());
    cx.run_until_parked();
    assert!(manager.read_with(cx, |m, cx| m.view == View::Setup(id_of("Daily", cx))));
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
fn the_login_server_can_be_changed_while_redact_is_on(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_manager("redacted-server", None, cx);
    cx.simulate_resize(size(px(1100.0), px(600.0)));
    cx.simulate_accessibility_activation();
    cx.update(|_, cx| {
        crate::settings::set_redact(true, cx);
        cx.set_global(crate::fleet::servers::ServerDirectory::sample(vec![
            crate::ruffle::net::Server::sample("Safiria", 42, 100, 20),
        ]));
    });
    manager.update(cx, |manager, cx| {
        manager.set_servers([id("alt8")].into(), None, cx);
        manager.checked.insert(id("alt8"));
    });
    cx.run_until_parked();
    let press = |key: &'static str, cx: &mut gpui::VisualTestContext| {
        cx.simulate_keystrokes(key);
        cx.simulate_event(gpui::KeyUpEvent {
            keystroke: gpui::Keystroke::parse(key).unwrap(),
        });
        cx.run_until_parked();
    };
    let focused = |cx: &mut gpui::VisualTestContext| {
        let tree = accessibility_tree(cx);
        let node = tree["gpui_focus"].as_str().unwrap_or_default();
        tree["nodes"][node]["aria"]["label"] == "Login server"
    };
    let reached = (0..40).any(|_| {
        cx.update(|window, cx| window.focus_next(cx));
        cx.run_until_parked();
        focused(cx)
    });
    assert!(reached, "{}", accessibility_tree(cx));
    press("enter", cx);
    press("down", cx);
    press("enter", cx);
    let server = cx.update(|_, cx| accounts(cx, &["alt8"]).remove(0).server);
    assert_eq!(server.as_deref(), Some("Safiria"));
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn saving_the_account_form_clears_an_earlier_save_error(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_manager("notice-form-save", None, cx);
    let blocked = block_replacement(dir.join("accounts.json"));
    manager.update(cx, |manager, cx| {
        manager.set_servers([id("alt8")].into(), Some("Artix".into()), cx)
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
        manager.checked.insert(id("alt8"));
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
        assert!(manager.checked.contains(&id("alt8")));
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
fn a_launch_waits_for_the_character_folder_and_retry_moves_it_before_saving_edits(
    cx: &mut gpui::TestAppContext,
) {
    use crate::settings::save::SaveState;

    let (manager, cx, dir) = open_manager("retry-character-move", None, cx);
    init_client(&dir, cx);
    let root = dir.join("characters");
    let (old, new) = (id("alt8"), id("renamed"));
    cx.update(|_, cx| {
        cx.default_global::<TabRegistry>().detached = true;
        crate::settings::set_separate_aqw_settings(true, cx);
        account_settings::change(&old, cx, |s| s.options.frame_rate = Some(24));
    });
    cx.run_until_parked();
    let lock = block_replacement(root.join("alt8"));
    manager.update(cx, |manager, cx| {
        let mut draft = crate::accounts::Draft::of(&accounts(cx, &["alt8"])[0]);
        draft.username = "renamed".into();
        AccountsStore::save_account(Some(&old), draft, cx).unwrap();
        manager.launch(accounts(cx, &["renamed"]), cx);
    });
    cx.run_until_parked();
    cx.update(|_, cx| {
        assert!(
            TabRegistry::unopened(&new, cx)
                .unwrap()
                .contains("Retry saving account settings")
        );
        assert!(matches!(
            account_settings::save_state(cx),
            SaveState::Failed(_)
        ));
        account_settings::change(&new, cx, |s| s.scripts.safe_start_stop = false);
    });
    cx.run_until_parked();
    assert!(!root.join("renamed").exists());
    drop(lock);
    cx.update(|_, cx| account_settings::retry(cx));
    cx.run_until_parked();
    assert!(!root.join("alt8").exists());
    let saved = crate::data_file::read_json::<account_settings::AccountSettings>(
        &root.join("renamed/settings.json"),
    )
    .unwrap()
    .unwrap();
    assert_eq!(saved.options.frame_rate, Some(24));
    assert!(!saved.scripts.safe_start_stop);
    assert_eq!(
        cx.update(|_, cx| account_settings::save_state(cx)),
        SaveState::Saved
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
