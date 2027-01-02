use super::*;
use crate::{tabs::script_catalog::ScriptCatalog, test_support::screen};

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
        manager.stop(targets, HashSet::new(), cx);
        match manager.confirm.active().unwrap() {
            Ask::Stop { prompt, .. } => prompt.title(cx),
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
            manager.dismiss(cx);
            let targets = accounts(cx, &["alt2"]);
            manager.close(targets, HashSet::new(), cx);
            matches!(manager.confirm.active(), Some(Ask::Close { .. }))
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
    std::fs::remove_dir_all(dir).unwrap();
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
    assert!(
        !cx.update(
            |window, cx| window.is_action_available(&crate::windows::manager::OpenSearch, cx)
        )
    );

    write_accounts(&dir, &dir);
    cx.update(|_, cx| crate::accounts::AccountsStore::reload(cx));
    assert_eq!(
        cx.read(|cx| AccountsStore::read(cx).accounts().len()),
        ROSTER.len()
    );
    cx.run_until_parked();
    cx.dispatch_action(crate::windows::manager::OpenSearch);
    assert!(manager.read_with(cx, |manager, _| manager.search.active().is_some()));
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
        let focusable = |node: &&serde_json::Value| {
            node["aria"]["label"] == "Run…"
                && node["aria"]["on_action"]
                    .as_array()
                    .is_some_and(|actions| actions.iter().any(|action| action == "Focus"))
        };
        let nodes = tree["nodes"].as_object().unwrap().values();
        nodes.filter(focusable).count() == 1
    };
    assert!(!run_focusable(cx));
    manager.update(cx, |manager, cx| {
        manager.checked.insert(id("alt2"));
        cx.notify();
    });
    assert!(run_focusable(cx));
    manager.update(cx, |manager, cx| {
        let picked = AccountsStore::read(cx).named(&manager.picked(cx));
        manager.run(picked, dir.join("hunt.ts"), cx);
    });
    cx.run_until_parked();
    manager.update(cx, |manager, cx| {
        let pending = manager.answer(cx).unwrap();
        let Ask::Run {
            targets, values, ..
        } = &pending
        else {
            panic!("replacing the healthy account's script should ask first");
        };
        assert_eq!(targets, &[id("alt2")]);
        assert!(manager.answer(cx).is_none());
        let inputs = Arc::downgrade(values);
        assert_eq!(inputs.strong_count(), 1);

        manager.ask(pending, cx);
        manager.dismiss(cx);
        assert!(inputs.upgrade().is_none());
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
fn computer_use_reaches_setup_and_account_actions_without_hover(cx: &mut gpui::TestAppContext) {
    use gpui::accesskit::{Action, ActionRequest, NodeId, TreeId};

    let (manager, cx, dir) = open_manager("menu-actions", None, cx);
    cx.simulate_resize(size(px(720.0), px(420.0)));
    cx.update(|window, _| window.activate_window());
    cx.simulate_accessibility_activation();
    let activate = |button: &str, cx: &mut gpui::VisualTestContext| {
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
    };
    activate("Daily actions", cx);
    assert!(
        accessibility_tree(cx)["nodes"]
            .as_object()
            .unwrap()
            .values()
            .any(|node| node["aria"]["role"] == "MenuItem" && node["aria"]["label"] == "Duplicate")
    );
    keystroke("escape", cx);
    manager.update(cx, |manager, cx| manager.open_page(id("main"), cx));
    activate("Edit login", cx);
    manager.read_with(cx, |manager, _| {
        let form = manager.form.as_ref().filter(|form| form.open).unwrap();
        assert_eq!(form.editing, Some(id("main")));
        assert!(manager.checked.is_empty());
    });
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

    let daily = gpui::point(px(100.0), px(182.0));
    cx.simulate_mouse_move(daily, None, gpui::Modifiers::none());
    cx.simulate_click(daily, gpui::Modifiers::none());
    cx.run_until_parked();
    assert!(manager.read_with(cx, |m, cx| m.page == page_of(Some("Daily"), cx)));
    assert_eq!(announced(cx).as_deref(), Some("Daily"));
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn an_action_that_finishes_fine_keeps_an_error_shown_while_it_ran(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_manager("notice-while-acting", None, cx);
    std::fs::write(dir.join("blocked-inputs"), "blocked").unwrap();
    cx.update(|_, cx| crate::script_inputs::init(dir.join("blocked-inputs"), cx));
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
            crate::net::Server::sample("Safiria", 42, 100, 20),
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
        tree["nodes"][node]["aria"]["label"] == "More"
    };
    let reached = (0..40).any(|_| {
        cx.update(|window, cx| window.focus_next(cx));
        cx.run_until_parked();
        focused(cx)
    });
    assert!(reached, "{}", accessibility_tree(cx));
    press("enter", cx);
    press("right", cx);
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
fn a_taken_username_is_fixed_from_the_account_that_has_it(cx: &mut gpui::TestAppContext) {
    use crate::settings::save::SaveState;

    let (manager, cx, dir) = open_manager("taken-username", None, cx);
    cx.simulate_resize(size(px(1100.0), px(600.0)));
    let root = dir.join("characters");
    let (old, taken) = (id("alt8"), id("renamed"));
    cx.update(|_, cx| {
        for id in [&old, &taken] {
            account_settings::change(id, cx, |s| s.options.frame_rate = Some(24));
        }
    });
    cx.run_until_parked();
    let locked = block_replacement(root.join("alt8/settings.json"));
    cx.update(|_, cx| account_settings::change(&old, cx, |s| s.options.frame_rate = Some(48)));
    cx.run_until_parked();
    drop(locked);
    cx.update(|_, cx| {
        let mut draft = crate::accounts::Draft::of(&accounts(cx, &["alt8"])[0]);
        draft.username = "Renamed".into();
        AccountsStore::save_account(Some(&old), draft, cx).unwrap();
    });
    cx.simulate_accessibility_activation();
    let shown = screen(cx);
    assert!(shown.contains("Couldn't save settings for Renamed"));
    assert!(!shown.contains("Try again"));
    cx.update(|_, cx| crate::settings::set_redact(true, cx));
    manager.update(cx, |_, cx| cx.notify());
    let shown = screen(cx);
    assert!(shown.contains("Couldn't save settings for Account 10"));
    assert!(!shown.contains("Couldn't save settings for Renamed"));

    let button = cx.debug_bounds("edit-taken-username").expect("Edit login");
    cx.simulate_click(button.center(), gpui::Modifiers::none());
    cx.run_until_parked();
    manager.update(cx, |manager, cx| {
        let form = manager.form.as_ref().filter(|form| form.open).unwrap();
        assert_eq!(form.editing, Some(taken.clone()));
        let username = form.username.clone();
        username.update(cx, |input, cx| input.set_text("free", cx));
        manager.save(cx);
    });
    assert!(!screen(cx).contains("Couldn't save"));
    cx.update(|_, cx| {
        assert_eq!(account_settings::save_state(cx), SaveState::Saved);
    });
    let rates = ["renamed", "free"].map(|name| {
        let file = root.join(name).join("settings.json");
        let saved = crate::data_file::read_json::<account_settings::AccountSettings>(&file);
        saved.unwrap().unwrap().options.frame_rate
    });
    assert_eq!(rates, [Some(24), Some(48)]);
    assert!(!root.join("alt8").exists());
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
        drop(TabRegistry::track(
            Worker::spawn("player", move || {
                pending.recv_timeout(Duration::from_secs(5)).unwrap();
                fs::create_dir_all(&folder).unwrap();
                fs::write(folder.join("options.sol"), "saved").unwrap();
            })
            .unwrap(),
            released,
            Some((storage, tokio::sync::watch::channel(()).1)),
            cx,
        ));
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
fn the_server_picker_checks_old_counts_on_open_and_fresh_ones_only_on_request(
    cx: &mut gpui::TestAppContext,
) {
    use crate::{fleet::servers::ServerDirectory, moment::Moment, test_support::screen};

    let (manager, cx, dir) = open_manager("server-picker-refresh", None, cx);
    cx.simulate_resize(snapshots::opening());
    cx.simulate_accessibility_activation();
    manager.update(cx, |manager, cx| {
        cx.set_reduce_motion(true);
        manager.edit(None, cx);
    });
    let checked = |seconds| {
        ServerDirectory::sample_at(
            vec![crate::net::Server::sample("Safiria", 42, 100, 20)],
            Moment::ago(Duration::from_secs(seconds)),
        )
    };
    cx.update(|_, cx| cx.set_global(checked(10)));
    cx.run_until_parked();
    press("Server", cx);
    assert!(screen(cx).contains("Safiria"));
    let panel = cx.debug_bounds("menu-panel").unwrap();
    let refresh = cx.debug_bounds("menu-item-2").unwrap().center();
    cx.simulate_click(
        gpui::point(panel.left() + px(40.0), refresh.y),
        gpui::Modifiers::none(),
    );
    assert!(screen(cx).contains("Safiria"));
    cx.simulate_click(refresh, gpui::Modifiers::none());
    assert!(screen(cx).contains("No servers found"));
    keystroke("escape", cx);

    cx.update(|_, cx| cx.set_global(checked(61)));
    cx.run_until_parked();
    press("Server", cx);
    assert!(screen(cx).contains("No servers found"));
    keystroke("tab", cx);
    assert!(cx.debug_bounds("menu-panel").is_none());
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn a_failed_server_check_can_be_retried_without_leaving_the_picker(cx: &mut gpui::TestAppContext) {
    use crate::fleet::servers::{ServerCheckStatus, ServerDirectory};

    let (manager, cx, dir) = open_manager("retry-server-picker", None, cx);
    cx.simulate_resize(snapshots::opening());
    cx.simulate_accessibility_activation();
    manager.update(cx, |manager, cx| {
        cx.set_reduce_motion(true);
        manager.edit(Some(&accounts(cx, &["alt7"])[0]), cx);
        cx.set_global(ServerDirectory::sample_after_failure(vec![
            crate::net::Server::sample("Safiria", 42, 100, 20),
            crate::net::Server::sample("Twig", 51, 100, 30),
            crate::net::Server::sample("Artix", 78, 100, 40),
        ]));
    });
    cx.run_until_parked();
    press("Server", cx);
    let failed = crate::test_support::screen(cx);
    assert!(failed.contains("Couldn't check servers"));
    assert!(!failed.contains("No servers found"));
    keystroke("space", cx);
    cx.update(|_, cx| {
        assert!(matches!(
            ServerDirectory::status(cx),
            ServerCheckStatus::Running
        ))
    });
    cx.executor().advance_clock(Duration::from_secs(1));
    cx.run_until_parked();
    keystroke("enter", cx);
    assert!(cx.debug_bounds("menu-panel").is_some());
    keystroke("down", cx);
    keystroke("enter", cx);
    press("Save", cx);
    let saved = Accounts::open(dir.join("accounts.json")).unwrap();
    assert_eq!(
        saved.get(&id("alt7")).unwrap().server.as_deref(),
        Some("Safiria")
    );
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn a_failed_server_check_says_how_old_the_listed_counts_are(cx: &mut gpui::TestAppContext) {
    use crate::{
        fleet::servers::ServerDirectory, moment::Moment, net::Server, test_support::screen,
    };

    let (manager, cx, dir) = open_manager("failed-server-check", None, cx);
    cx.simulate_resize(snapshots::opening());
    cx.simulate_accessibility_activation();
    cx.update(|_, cx| cx.set_reduce_motion(true));
    let after_failing = |checked: u64, cx: &mut gpui::VisualTestContext| {
        cx.update(|_, cx| {
            cx.set_global(ServerDirectory::sample_at(
                vec![Server::sample("Safiria", 42, 100, 20)],
                Moment::ago(Duration::from_secs(checked)),
            ));
            ServerDirectory::fail(cx);
        });
        screen(cx)
    };
    let says_the_age = |cx: &mut gpui::VisualTestContext| {
        let just_now = after_failing(20, cx);
        assert!(just_now.contains("Couldn't check servers"));
        assert!(!just_now.contains("Last checked"));
        after_failing(12 * 60, cx).contains("Couldn't check servers. Last checked 12m ago.")
    };
    let says_only_that_it_failed = |cx: &mut gpui::VisualTestContext| {
        cx.update(|_, cx| cx.set_global(ServerDirectory::sample_after_failure(Vec::new())));
        let shown = screen(cx);
        shown.contains("Couldn't check servers") && !shown.contains("Last checked")
    };

    manager.update(cx, |manager, cx| manager.edit(None, cx));
    cx.run_until_parked();
    press("Server", cx);
    assert!(says_the_age(cx));
    assert!(says_only_that_it_failed(cx));
    keystroke("escape", cx);

    manager.update(cx, |manager, cx| {
        manager.close_form(cx);
        manager.move_servers(vec![id("main")], HashSet::new(), cx);
    });
    cx.executor().advance_clock(Duration::from_secs(1));
    cx.run_until_parked();
    assert!(says_the_age(cx));
    assert!(says_only_that_it_failed(cx));
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn clearing_a_display_name_restores_the_username(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_manager("account-display-name", None, cx);
    cx.simulate_resize(snapshots::opening());
    cx.simulate_accessibility_activation();
    cx.update(|_, cx| cx.set_reduce_motion(true));
    let saved_name = || {
        let saved = Accounts::open(dir.join("accounts.json")).unwrap();
        saved.get(&id("player")).unwrap().display_name().to_owned()
    };

    manager.update(cx, |manager, cx| manager.edit(None, cx));
    assert_eq!(focused(cx), "Username");
    cx.simulate_input("Player");
    tab_to("Password", cx);
    cx.simulate_input("secret");
    assert!(!crate::test_support::screen(cx).contains("Display name"));
    keystroke("enter", cx);
    assert_eq!(saved_name(), "Player");

    manager.update(cx, |manager, cx| manager.open_page(id("player"), cx));
    cx.run_until_parked();
    press("Change display name", cx);
    assert_eq!(focused(cx), "Display name");
    cx.simulate_input("Daily quests");
    keystroke("enter", cx);
    assert_eq!(saved_name(), "Daily quests");
    assert_eq!(focused(cx), "Change display name");

    press("Edit login", cx);
    assert!(!crate::test_support::screen(cx).contains("Display name"));
    press("Save", cx);
    assert_eq!(saved_name(), "Daily quests");

    press("Change display name", cx);
    keystroke("backspace", cx);
    keystroke("enter", cx);
    assert_eq!(saved_name(), "Player");
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn editing_the_title_saves_on_leaving_the_field_but_not_the_window(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_manager("title-focus", None, cx);
    cx.simulate_resize(snapshots::opening());
    cx.simulate_accessibility_activation();
    manager.update(cx, |manager, cx| manager.open_page(id("alt8"), cx));
    cx.run_until_parked();
    let saved_name = || {
        let saved = Accounts::open(dir.join("accounts.json")).unwrap();
        saved.get(&id("alt8")).unwrap().display_name().to_owned()
    };

    click("account-name", cx);
    assert_eq!(focused(cx), "Display name");
    cx.simulate_input("Unfinished");
    cx.deactivate_window();
    cx.run_until_parked();
    cx.update(|window, _| window.activate_window());
    cx.run_until_parked();
    assert_eq!(focused(cx), "Display name");
    assert_eq!(saved_name(), "alt8");
    keystroke("escape", cx);
    assert_eq!(focused(cx), "Change display name");
    assert_eq!(saved_name(), "alt8");

    click("account-name", cx);
    cx.simulate_input("Daily quests");
    keystroke("tab", cx);
    assert_eq!(saved_name(), "Daily quests");
    click("account-name", cx);
    cx.simulate_input("Weekend");
    click("back-link", cx);
    assert_eq!(saved_name(), "Weekend");
    assert!(manager.read_with(cx, |manager, _| manager.page.account().is_none()));
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn a_failed_display_name_save_keeps_the_latest_name_for_retry(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_manager("retry-display-name", None, cx);
    cx.simulate_resize(snapshots::opening());
    cx.simulate_accessibility_activation();
    cx.update(|_, cx| cx.set_reduce_motion(true));
    let blocked = block_replacement(dir.join("accounts.json"));
    cx.run_until_parked();
    manager.update(cx, |manager, cx| manager.open_page(id("alt8"), cx));
    cx.run_until_parked();
    press("Change display name", cx);
    cx.simulate_input("Daily quests");
    // Submit and reopen the editor without letting the first write finish.
    cx.update(|window, cx| {
        window.dispatch_keystroke(gpui::Keystroke::parse("enter").unwrap(), cx);
    });
    cx.update(|window, cx| window.draw(cx).clear(cx));
    cx.update(|window, cx| manager.update(cx, |manager, cx| manager.rename_account(window, cx)));
    cx.update(|window, cx| window.draw(cx).clear(cx));
    cx.simulate_keystrokes("w e e k e n d enter");
    assert!(notice(&manager, cx).is_some());
    assert!(crate::test_support::screen(cx).contains("weekend"));
    cx.update(|_, cx| assert_eq!(accounts(cx, &["alt8"])[0].display_name(), "alt8"));
    drop(blocked);
    cx.simulate_click(gpui::point(px(430.0), px(200.0)), gpui::Modifiers::none());
    cx.run_until_parked();
    assert!(cx.debug_bounds("account-name-editor").is_some());
    tab_to("Display name", cx);
    keystroke("enter", cx);
    let saved = Accounts::open(dir.join("accounts.json")).unwrap();
    assert_eq!(saved.get(&id("alt8")).unwrap().display_name(), "weekend");
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn the_account_form_saves_its_mode_with_a_new_username(cx: &mut gpui::TestAppContext) {
    use account_settings::ClientMode;

    let (manager, cx, dir) = open_manager("rename-with-mode", None, cx);
    cx.simulate_resize(snapshots::opening());
    cx.update(|_, cx| {
        cx.set_reduce_motion(true);
        account_settings::change(&id("alt8"), cx, |settings| {
            settings.options.game.anti_afk = true
        });
    });
    cx.run_until_parked();
    manager.update(cx, |manager, cx| {
        manager.edit(Some(&accounts(cx, &["alt8"])[0]), cx);
        set_text(&manager.form.as_ref().unwrap().username, "renamed", cx);
    });
    cx.run_until_parked();
    cx.simulate_accessibility_activation();
    assert!(!crate::test_support::screen(cx).contains("Tab mode"));
    cx.update(|_, cx| crate::settings::enable_lite_tabs(cx));
    cx.run_until_parked();
    tab_to("Tab mode", cx);
    keystroke("right", cx);
    manager.update(cx, |manager, cx| manager.save(cx));
    cx.run_until_parked();
    manager.update(cx, |manager, cx| {
        let saved = account_settings::get(&id("renamed"), cx);
        assert_eq!(saved.client_mode, ClientMode::Lite);
        assert!(saved.options.game.anti_afk);
        let renamed = &accounts(cx, &["renamed"])[0];
        assert_eq!(renamed.display_name(), "renamed");
        manager.edit(Some(renamed), cx);
        assert_eq!(
            manager.form.as_ref().unwrap().client_mode(),
            ClientMode::Lite
        );
    });
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn opening_an_account_from_the_menu_preserves_the_selection(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_manager("selection-account", None, cx);
    cx.simulate_resize(snapshots::opening());
    cx.simulate_accessibility_activation();
    cx.update(|_, cx| cx.set_reduce_motion(true));
    let picked = ["main", "alt2"].map(id);
    manager.update(cx, |manager, cx| {
        manager.set_filter(Some(Standing::Running), cx);
        manager.pick(id("main"), false, cx);
        manager.pick(id("alt2"), false, cx);
    });
    cx.run_until_parked();
    let at = cx.debug_bounds("account-alt2").unwrap().center();
    cx.simulate_mouse_down(at, gpui::MouseButton::Right, gpui::Modifiers::none());
    cx.simulate_mouse_up(at, gpui::MouseButton::Right, gpui::Modifiers::none());
    cx.run_until_parked();
    assert!(crate::test_support::screen(cx).contains("View account"));
    cx.simulate_keystrokes("v i e w enter");
    cx.run_until_parked();
    manager.read_with(cx, |m, _| assert_eq!(m.page.account(), Some(&id("alt2"))));
    keystroke("escape", cx);
    manager.read_with(cx, |m, _| {
        assert!(m.page.account().is_none());
        assert_eq!(m.checked, HashSet::from(picked));
        assert_eq!(m.filter, Some(Standing::Running));
    });
    std::fs::remove_dir_all(dir).unwrap();
}
