use gpui::{Size, point};

use super::{
    snapshots::{click_at, hover_at, opening, shoot, shoot_with},
    *,
};
use crate::{
    fleet::commands, schedules::ScheduleTrigger, scripting::catalog::CatalogEntry,
    tabs::script_catalog::ScriptCatalog, windows::manager::setup_form::SetupForm,
};

fn supply_library(dir: &std::path::Path, cx: &mut gpui::App) {
    cx.set_global(ScriptCatalog::default());
    let entry = |file: &str, name: &str, folder: &str| CatalogEntry {
        path: dir.join(file),
        name: name.into(),
        description: None,
        tags: Vec::new(),
        folder: Some(folder.into()),
        source: None,
    };
    let entries = vec![
        entry("daily.ts", "Daily quests", "dailies"),
        entry("warlord.ts", "Warlord farm", "farming"),
        entry("hunt.ts", "Hunt", "farming"),
    ];
    ScriptCatalog::supply(Vec::new(), entries, cx);
}

fn open_editor<'a>(
    name: &str,
    setup: Option<&str>,
    arrange: impl FnOnce(&std::path::Path, &mut gpui::App),
    cx: &'a mut gpui::TestAppContext,
) -> (
    gpui::Entity<Manager>,
    &'a mut gpui::VisualTestContext,
    PathBuf,
) {
    let (manager, cx, dir) = open_manager(name, setup, cx);
    cx.simulate_accessibility_activation();
    cx.update(|window, cx| {
        crate::windows::manager::bind_keys(cx);
        window.activate_window();
        supply_library(&dir, cx);
        arrange(&dir, cx);
        manager.update(cx, |manager, cx| match setup {
            Some(setup) => manager.edit_setup(id_of(setup, cx), window, cx),
            None => manager.new_setup(Vec::new(), Vec::new(), window, cx),
        });
    });
    cx.run_until_parked();
    (manager, cx, dir)
}

fn form<R>(
    manager: &gpui::Entity<Manager>,
    cx: &mut gpui::VisualTestContext,
    read: impl FnOnce(&SetupForm, &gpui::App) -> R,
) -> R {
    manager.read_with(cx, |manager, cx| {
        read(manager.setup_form.as_ref().unwrap(), cx)
    })
}

fn picked(manager: &gpui::Entity<Manager>, cx: &mut gpui::VisualTestContext) -> Vec<Step> {
    form(manager, cx, |form, _| {
        form.steps.iter().map(|step| step.pick.clone()).collect()
    })
}

fn file_names(manager: &gpui::Entity<Manager>, cx: &mut gpui::VisualTestContext) -> Vec<String> {
    let name = |step: &Step| step.script.file_stem().unwrap().display().to_string();
    picked(manager, cx).iter().map(name).collect()
}

fn type_name(name: &str, cx: &mut gpui::VisualTestContext) {
    tab_to("Setup name", cx);
    cx.simulate_input(name);
    cx.run_until_parked();
}

fn pick_script(from: &str, search: &str, cx: &mut gpui::VisualTestContext) {
    press(from, cx);
    assert_eq!(focused(cx), "Search scripts");
    cx.simulate_input(search);
    cx.run_until_parked();
    keystroke("enter", cx);
}

fn hold(key: &'static str, cx: &mut gpui::VisualTestContext) {
    let keystroke = gpui::Keystroke::parse(key).unwrap().with_simulated_ime();
    for is_held in [false, true, true, true] {
        let event = gpui::KeyDownEvent {
            keystroke: keystroke.clone(),
            is_held,
            prefer_character_input: false,
        };
        let unhandled = cx.update(|window, cx| {
            let event = gpui::PlatformInput::KeyDown(event);
            window.dispatch_event(event, cx).propagate
        });
        if let Some(text) = keystroke.key_char.as_ref().filter(|_| is_held && unhandled) {
            cx.simulate_input(text);
        }
        cx.run_until_parked();
    }
}

fn says(text: &str, cx: &mut gpui::VisualTestContext) -> bool {
    accessibility_tree(cx).to_string().contains(text)
}

fn three_scripts(dir: &std::path::Path, cx: &mut gpui::App) {
    let files = ["daily.ts", "warlord.ts", "hunt.ts"];
    change_setup(id_of("Daily", cx), cx, |setup| {
        setup.queue = files.map(|file| Step::of(dir.join(file))).into();
    });
}

fn save(manager: &gpui::Entity<Manager>, cx: &mut gpui::VisualTestContext) {
    manager.update(cx, |manager, cx| manager.save_setup_form(cx));
    cx.run_until_parked();
}

fn saved(dir: &std::path::Path) -> Vec<Setup> {
    let saved = Accounts::open(dir.join("accounts.json")).unwrap();
    saved.setups().list().to_vec()
}

fn presets(script: &std::path::Path, names: &[&str], cx: &mut gpui::App) -> Vec<uuid::Uuid> {
    crate::script_inputs::edit(script, cx, |inputs| {
        for name in names {
            inputs.create(name, kills(500));
        }
    });
    let inputs = crate::script_inputs::inputs(script, cx).unwrap();
    inputs.presets.iter().map(|preset| preset.id).collect()
}

#[gpui::test]
fn creating_a_setup_saves_what_the_form_shows_and_opens_its_page(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_editor("setup-create", None, |_, _| {}, cx);
    assert_eq!(focused(cx), "Setup name");
    cx.simulate_input("  Boss runs ");
    for search in ["hunt", "daily"] {
        pick_script("Add script", search, cx);
        assert_eq!(focused(cx), "Add script");
    }
    tab_to("Show in grid view", cx);
    keystroke("space", cx);
    tab_to("Accounts", cx);
    for key in ["down", "space", "up", "space"] {
        keystroke(key, cx);
    }
    press("Create setup", cx);

    let setups = saved(&dir);
    assert_eq!(setups.len(), 3);
    let made = &setups[2];
    assert_eq!(made.name, "Boss runs");
    let scripts = ["hunt.ts", "daily.ts"].map(|file| Step::of(dir.join(file)));
    assert_eq!(made.queue, scripts);
    assert_eq!(made.members, ["main", "alt1"].map(id));
    let grid = Launch {
        new_window: false,
        grid: true,
    };
    assert_eq!(made.launch, grid);
    manager.read_with(cx, |manager, _| {
        assert_eq!(manager.page, Page::Overview(Scope::Setup(made.id())));
        assert!(!manager.dialog_open());
    });
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn editing_a_setup_saves_each_change_and_leaves_the_rest_alone(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_editor("setup-edit", Some("Warlord farm"), |_, _| {}, cx);
    let before = saved(&dir);
    assert_eq!(focused(cx), "Edit setup");
    type_name("Warlord farm 2", cx);
    pick_script("Add script", "daily", cx);
    tab_to("Open in a new window", cx);
    keystroke("space", cx);
    for account in ["target-alt2", "target-alt5"] {
        click(account, cx);
    }
    press("Save", cx);

    let after = saved(&dir);
    assert_eq!(after[0], before[0]);
    let farm = &after[1];
    assert_eq!(farm.id(), before[1].id());
    assert_eq!(farm.name, "Warlord farm 2");
    assert_eq!(farm.members, ["main", "alt5"].map(id));
    let scripts = ["warlord.ts", "daily.ts"].map(|file| Step::of(dir.join(file)));
    assert_eq!(farm.queue, scripts);
    let grid = Launch {
        new_window: false,
        grid: true,
    };
    assert_eq!(farm.launch, grid);
    assert!(manager.read_with(cx, |manager, _| !manager.dialog_open()));
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn saving_after_the_setups_changed_elsewhere_keeps_the_form_open_with_the_error(
    cx: &mut gpui::TestAppContext,
) {
    let (manager, cx, dir) = open_editor("setup-stale", Some("Daily"), |_, _| {}, cx);
    type_name("Daily bosses", cx);
    cx.update(|_, cx| rename(id_of("Warlord farm", cx), "Gold farm", cx));
    cx.run_until_parked();
    let before = saved(&dir);
    save(&manager, cx);
    form(&manager, cx, |form, cx| {
        assert!(form.open);
        assert_eq!(form.name.read(cx).text(), "Daily bosses");
        assert_eq!(
            form.error.as_deref(),
            Some("Accounts or setups changed. Close this and open it again.")
        );
    });
    assert_eq!(saved(&dir), before);
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn a_save_after_the_file_changed_outside_mira_says_so(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_editor("setup-outside", Some("Daily"), |_, _| {}, cx);
    type_name("Daily bosses", cx);
    let path = dir.join("accounts.json");
    let outside = std::fs::read_to_string(&path).unwrap() + "\n";
    std::fs::write(&path, &outside).unwrap();
    save(&manager, cx);
    let error = form(&manager, cx, |form, _| form.error.clone());
    assert_eq!(
        error.as_deref(),
        Some("accounts.json changed outside Mira, so this change wasn't saved. Try again.")
    );
    assert_eq!(std::fs::read_to_string(&path).unwrap(), outside);
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn a_save_that_could_not_be_written_works_once_the_file_can_be(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_editor("setup-unwritten", Some("Daily"), |_, _| {}, cx);
    type_name("Daily bosses", cx);
    let locked = crate::data_file::block_replacement(dir.join("accounts.json"));
    save(&manager, cx);
    form(&manager, cx, |form, _| {
        assert!(form.open && form.error.is_some())
    });
    drop(locked);
    cx.update(|_, cx| {
        cx.spawn(async |cx| AccountsStore::sync(cx).await.unwrap())
            .detach()
    });
    cx.run_until_parked();
    save(&manager, cx);
    assert!(manager.read_with(cx, |manager, _| !manager.dialog_open()));
    assert!(saved(&dir).iter().any(|setup| setup.name == "Daily bosses"));
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn a_setup_lists_its_accounts_in_account_order_however_they_were_picked(
    cx: &mut gpui::TestAppContext,
) {
    let (manager, cx, dir) = open_editor("setup-order", Some("Daily"), |_, _| {}, cx);
    let listed = |cx: &mut gpui::VisualTestContext| {
        manager.read_with(cx, |manager, cx| {
            let accounts = manager.scope_accounts(cx);
            accounts.iter().map(Account::id).collect::<Vec<_>>()
        })
    };
    let before = listed(cx);
    tab_to("Accounts", cx);
    keystroke("space", cx);
    keystroke("space", cx);
    save(&manager, cx);
    assert_eq!(listed(cx), before);
    let daily = cx.read(|cx| id_of("Daily", cx));
    cx.update(|_, cx| change_setup(daily, cx, |setup| setup.members.reverse()));
    assert_eq!(listed(cx), before);
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn a_name_another_setup_has_is_refused_until_it_changes(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_editor("setup-taken-name", None, |_, _| {}, cx);
    cx.simulate_input("Daily");
    keystroke("enter", cx);
    let error = form(&manager, cx, |form, _| form.error.clone());
    assert_eq!(
        error.as_deref(),
        Some("Another setup has this name. Choose a different name.")
    );
    cx.simulate_input(" 2");
    cx.run_until_parked();
    assert_eq!(form(&manager, cx, |form, _| form.error.clone()), None);
    keystroke("enter", cx);
    assert_eq!(saved(&dir)[2].name, "Daily 2");
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn repeated_steps_keep_their_own_presets_when_moved_and_removed(cx: &mut gpui::TestAppContext) {
    let mut made = Vec::new();
    let arrange = |dir: &std::path::Path, cx: &mut gpui::App| {
        let hunt = dir.join("hunt.ts");
        made = presets(&hunt, &["One", "Two", "Three"], cx);
        change_setup(id_of("Daily", cx), cx, |setup| {
            setup.queue = made
                .iter()
                .map(|preset| Step {
                    script: hunt.clone(),
                    preset: Some(*preset),
                })
                .collect();
        });
    };
    let (manager, cx, dir) = open_editor("setup-moves", Some("Daily"), arrange, cx);
    let order = |cx: &mut gpui::VisualTestContext| {
        let index = |step: Step| {
            let place = made.iter().position(|preset| step.preset == Some(*preset));
            place.unwrap() + 1
        };
        picked(&manager, cx)
            .into_iter()
            .map(index)
            .collect::<Vec<_>>()
    };
    assert_eq!(order(cx), [1, 2, 3]);

    tab_to("Step 1 presets: One", cx);
    for (key, moved, on) in [
        ("alt-down", [2, 1, 3], "Step 2 presets: One"),
        ("alt-down", [2, 3, 1], "Step 3 presets: One"),
        ("alt-down", [2, 3, 1], "Step 3 presets: One"),
        ("alt-up", [2, 1, 3], "Step 2 presets: One"),
    ] {
        keystroke(key, cx);
        assert_eq!(
            (order(cx).as_slice(), focused(cx).as_str()),
            (&moved[..], on)
        );
    }

    for list in ["Step 2 presets: One", "Step 2 script"] {
        press(list, cx);
        keystroke("alt-down", cx);
        assert_eq!(
            order(cx),
            [2, 1, 3],
            "{list} keeps the arrow keys while open"
        );
        keystroke("escape", cx);
        assert_eq!(focused(cx), list);
    }

    for (left, on) in [(&[2, 3][..], "Remove step 2"), (&[2][..], "Remove step 1")] {
        press("Remove step 2", cx);
        assert_eq!((order(cx).as_slice(), focused(cx).as_str()), (left, on));
    }
    save(&manager, cx);
    assert_eq!(
        saved(&dir)[0].queue,
        [Step {
            script: dir.join("hunt.ts"),
            preset: Some(made[1]),
        }]
    );
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn a_step_picked_up_by_its_grip_moves_with_the_arrows_until_it_is_put_down(
    cx: &mut gpui::TestAppContext,
) {
    let (manager, cx, dir) = open_editor("setup-grip", Some("Daily"), three_scripts, cx);
    let order = |cx: &mut gpui::VisualTestContext| file_names(&manager, cx).join(" ");
    tab_to("Reorder step 1", cx);
    keystroke("down", cx);
    assert_eq!(order(cx), "daily warlord hunt", "it isn't picked up yet");
    keystroke("space", cx);
    keystroke("down", cx);
    assert_eq!(order(cx), "warlord daily hunt");
    assert_eq!(focused(cx), "Reorder step 2");
    keystroke("space", cx);
    keystroke("down", cx);
    assert_eq!(order(cx), "warlord daily hunt", "it was put down");

    keystroke("enter", cx);
    keystroke("down", cx);
    assert_eq!(order(cx), "warlord hunt daily");
    keystroke("escape", cx);
    assert_eq!(order(cx), "warlord daily hunt", "escape puts it back");
    assert_eq!(focused(cx), "Reorder step 2");

    keystroke("space", cx);
    keystroke("up", cx);
    keystroke("tab", cx);
    assert_eq!(order(cx), "daily warlord hunt", "leaving keeps the order");
    tab_to("Reorder step 1", cx);
    keystroke("down", cx);
    assert_eq!(order(cx), "daily warlord hunt", "leaving put it down");
    keystroke("escape", cx);
    assert!(manager.read_with(cx, |manager, _| !manager.dialog_open()));
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn only_the_grip_drags_a_step(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_editor("setup-drag", Some("Daily"), three_scripts, cx);
    let order = |cx: &mut gpui::VisualTestContext| file_names(&manager, cx).join(" ");
    let row = |step: &'static str, cx: &mut gpui::VisualTestContext| cx.debug_bounds(step).unwrap();
    let drag = |across: f32, cx: &mut gpui::VisualTestContext| {
        let from = row("setup-step-1", cx).origin + point(px(across), px(15.0));
        let to = row("setup-step-3", cx).origin + point(px(across), px(20.0));
        let (left, none) = (gpui::MouseButton::Left, gpui::Modifiers::none());
        cx.simulate_mouse_move(from, None, none);
        cx.simulate_mouse_down(from, left, none);
        for at in [from + point(px(0.0), px(10.0)), to, to] {
            cx.simulate_mouse_move(at, left, none);
            cx.run_until_parked();
        }
        cx.simulate_mouse_up(to, left, none);
        cx.run_until_parked();
    };
    drag(60.0, cx);
    assert_eq!(order(cx), "daily warlord hunt");
    drag(16.0, cx);
    assert_eq!(order(cx), "warlord hunt daily");
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn a_single_step_cannot_be_moved(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_editor("setup-one-step", Some("Daily"), |_, _| {}, cx);
    assert!(!says("Reorder step", cx));
    tab_to("Step 1 script", cx);
    keystroke("alt-down", cx);
    assert_eq!(file_names(&manager, cx), ["daily"]);
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn removing_the_only_step_moves_focus_to_add_script(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_editor("setup-last-step", Some("Daily"), |_, _| {}, cx);
    press("Remove step 1", cx);
    assert_eq!(focused(cx), "Add script");
    save(&manager, cx);
    assert_eq!(saved(&dir)[0].queue, []);
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn choosing_another_script_clears_the_preset_and_the_same_script_keeps_it(
    cx: &mut gpui::TestAppContext,
) {
    let mut preset = None;
    let arrange = |dir: &std::path::Path, cx: &mut gpui::App| {
        let hunt = dir.join("hunt.ts");
        preset = presets(&hunt, &["Ultra"], cx).pop();
        change_setup(id_of("Daily", cx), cx, |setup| {
            setup.queue = vec![Step {
                script: hunt,
                preset,
            }];
        });
    };
    let (manager, cx, dir) = open_editor("setup-repick", Some("Daily"), arrange, cx);
    let hunt = [Step {
        script: dir.join("hunt.ts"),
        preset,
    }];
    press("Step 1 script", cx);
    keystroke("enter", cx);
    assert_eq!(picked(&manager, cx), hunt);
    press("Step 1 script", cx);
    keystroke("up", cx);
    keystroke("escape", cx);
    assert_eq!(picked(&manager, cx), hunt);
    pick_script("Step 1 script", "warlord", cx);
    assert_eq!(focused(cx), "Step 1 script");
    let warlord = Step::of(dir.join("warlord.ts"));
    assert_eq!(picked(&manager, cx), [warlord]);
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn the_script_list_searches_folders_and_says_when_nothing_matches(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_editor("setup-search", Some("Daily"), |_, _| {}, cx);
    press("Add script", cx);
    cx.simulate_input("zzz");
    cx.run_until_parked();
    assert!(says("No scripts match.", cx));
    keystroke("enter", cx);
    assert_eq!(file_names(&manager, cx), ["daily"]);
    keystroke("escape", cx);
    cx.simulate_input("farming");
    cx.run_until_parked();
    keystroke("down", cx);
    keystroke("enter", cx);
    assert_eq!(file_names(&manager, cx), ["daily", "hunt"]);
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn holding_enter_opens_the_script_list_without_picking_from_it(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_editor("setup-held-enter", Some("Daily"), |_, _| {}, cx);
    tab_to("Add script", cx);
    hold("enter", cx);
    assert_eq!(focused(cx), "Search scripts");
    assert_eq!(file_names(&manager, cx), ["daily"]);
    hold("enter", cx);
    assert_eq!(focused(cx), "Add script");
    assert_eq!(file_names(&manager, cx).len(), 2);
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn holding_space_opens_the_script_list_on_the_script_already_chosen(cx: &mut gpui::TestAppContext) {
    let farm = Some("Warlord farm");
    let (manager, cx, dir) = open_editor("setup-held-space", farm, |_, _| {}, cx);
    let before = file_names(&manager, cx);
    tab_to("Step 1 script", cx);
    hold("space", cx);
    assert_eq!(focused(cx), "Search scripts");
    keystroke("enter", cx);
    assert_eq!(file_names(&manager, cx), before);
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn escape_closes_the_script_list_before_the_editor(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_editor("setup-list-escape", Some("Daily"), |_, _| {}, cx);
    let open = |cx: &mut gpui::VisualTestContext| {
        manager.read_with(cx, |manager, _| manager.dialog_open())
    };
    press("Add script", cx);
    keystroke("escape", cx);
    assert!(open(cx));
    assert_eq!(focused(cx), "Add script");
    keystroke("escape", cx);
    assert!(!open(cx));
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn save_waits_for_a_name(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_editor("setup-reasons", None, |_, _| {}, cx);
    let reason = |cx: &mut gpui::VisualTestContext| form(&manager, cx, SetupForm::reason);
    assert_eq!(reason(cx), Some("Name the setup"));
    keystroke("enter", cx);
    assert_eq!(saved(&dir).len(), 2);
    cx.simulate_input("Bosses");
    cx.run_until_parked();
    assert_eq!(reason(cx), None);
    keystroke("enter", cx);
    assert_eq!(saved(&dir).len(), 3);
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn a_missing_script_blocks_save_until_another_replaces_it(cx: &mut gpui::TestAppContext) {
    let arrange = |dir: &std::path::Path, cx: &mut gpui::App| {
        set_script(id_of("Daily", cx), Some(dir.join("deleted.ts")), cx);
    };
    let (manager, cx, dir) = open_editor("setup-missing-script", Some("Daily"), arrange, cx);
    let before = saved(&dir);
    let reason = |cx: &mut gpui::VisualTestContext| form(&manager, cx, SetupForm::reason);
    assert!(says("deleted.ts, missing", cx));
    assert_eq!(reason(cx), Some("Replace missing scripts before saving"));
    save(&manager, cx);
    assert_eq!(saved(&dir), before);

    pick_script("Step 1 script", "daily", cx);
    assert_eq!(reason(cx), None);
    save(&manager, cx);
    assert_eq!(saved(&dir)[0].queue, [Step::of(dir.join("daily.ts"))]);
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn a_missing_script_put_back_on_disk_can_be_saved_again(cx: &mut gpui::TestAppContext) {
    let arrange = |dir: &std::path::Path, cx: &mut gpui::App| {
        set_script(id_of("Daily", cx), Some(dir.join("deleted.ts")), cx);
    };
    let (manager, cx, dir) = open_editor("setup-script-back", Some("Daily"), arrange, cx);
    let reason = |cx: &mut gpui::VisualTestContext| form(&manager, cx, SetupForm::reason);
    assert_eq!(reason(cx), Some("Replace missing scripts before saving"));
    std::fs::write(dir.join("deleted.ts"), "export default function* () {}").unwrap();
    manager.update(cx, |manager, cx| manager.refresh_setup_scripts(cx));
    cx.run_until_parked();
    assert_eq!(reason(cx), None);
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn a_script_deleted_while_the_form_is_open_is_caught_on_save(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_editor("setup-script-deleted", Some("Daily"), |_, _| {}, cx);
    let before = saved(&dir);
    std::fs::remove_file(dir.join("daily.ts")).unwrap();
    save(&manager, cx);
    form(&manager, cx, |form, cx| {
        assert!(form.open);
        assert_eq!(
            form.reason(cx),
            Some("Replace missing scripts before saving")
        );
    });
    assert_eq!(saved(&dir), before);
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn a_script_outside_the_library_and_a_deleted_preset_show_and_survive_a_save(
    cx: &mut gpui::TestAppContext,
) {
    let deleted = uuid::Uuid::new_v4();
    let mut queue = Vec::new();
    let arrange = |dir: &std::path::Path, cx: &mut gpui::App| {
        let own = dir.join("own.ts");
        std::fs::write(&own, "export default function* () {}").unwrap();
        queue.push(Step {
            script: own,
            preset: Some(deleted),
        });
        change_setup(id_of("Daily", cx), cx, |setup| setup.queue = queue.clone());
    };
    let (manager, cx, dir) = open_editor("setup-unlisted", Some("Daily"), arrange, cx);
    assert!(says("Step 1 presets: Missing preset", cx));
    assert!(!says("own.ts, missing", cx));
    save(&manager, cx);
    assert_eq!(saved(&dir)[0].queue, queue);
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn a_step_offers_presets_only_when_its_script_has_some(cx: &mut gpui::TestAppContext) {
    let arrange = |dir: &std::path::Path, cx: &mut gpui::App| {
        let hunt = dir.join("hunt.ts");
        presets(&hunt, &["Ultra"], cx);
        let deleted = Step {
            script: dir.join("daily.ts"),
            preset: Some(uuid::Uuid::from_u128(1)),
        };
        let gone = Step {
            script: dir.join("deleted.ts"),
            ..deleted.clone()
        };
        let queue = vec![
            Step::of(hunt),
            Step::of(dir.join("daily.ts")),
            deleted,
            gone,
        ];
        change_setup(id_of("Daily", cx), cx, |setup| setup.queue = queue);
    };
    let (_, cx, dir) = open_editor("setup-presets", Some("Daily"), arrange, cx);
    let offering = |cx: &mut gpui::VisualTestContext| {
        let shown = accessibility_tree(cx).to_string();
        (1..=4)
            .filter(|step| shown.contains(&format!("Step {step} presets")))
            .collect::<Vec<_>>()
    };
    assert_eq!(offering(cx), [1, 3]);

    press("Step 3 presets: Missing preset", cx);
    for key in ["home", "enter"] {
        keystroke(key, cx);
    }
    assert_eq!(offering(cx), [1]);
    assert_eq!(focused(cx), "Step 3 script");
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn saving_twice_creates_one_setup(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_editor("setup-double-save", None, |_, _| {}, cx);
    cx.simulate_input("Bosses");
    cx.run_until_parked();
    let before = cx.read(|cx| AccountsStore::read(cx).generation());
    manager.update(cx, |manager, cx| {
        manager.save_setup_form(cx);
        manager.save_setup_form(cx);
    });
    cx.run_until_parked();
    save(&manager, cx);
    assert_eq!(saved(&dir).len(), 3);
    let after = cx.read(|cx| AccountsStore::read(cx).generation());
    assert_eq!(after, before + 1);
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn what_changes_during_a_save_stays_in_the_editor(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_editor("setup-mid-save", None, |_, _| {}, cx);
    cx.simulate_input("Bosses");
    cx.run_until_parked();
    let bosses = |dir: &std::path::Path| {
        let mut saved = saved(dir);
        saved.retain(|setup| setup.name == "Bosses");
        <[Setup; 1]>::try_from(saved).unwrap()
    };
    manager.update(cx, |manager, cx| {
        manager.save_setup_form(cx);
        manager.pick_targets([id("main")].into(), cx);
    });
    cx.run_until_parked();
    assert!(manager.read_with(cx, |manager, _| manager.dialog_open()));
    assert_eq!(bosses(&dir)[0].members, []);
    save(&manager, cx);
    assert!(manager.read_with(cx, |manager, _| !manager.dialog_open()));
    assert_eq!(bosses(&dir)[0].members, [id("main")]);
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn closing_the_editor_drops_the_draft_and_a_save_that_has_not_started_writing(
    cx: &mut gpui::TestAppContext,
) {
    let (manager, cx, dir) = open_editor("setup-cancel", Some("Daily"), |_, _| {}, cx);
    let before = saved(&dir);
    type_name("Daily 2", cx);
    manager.update(cx, |manager, cx| manager.save_setup_form(cx));
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert_eq!(saved(&dir), before);
    assert!(manager.read_with(cx, |manager, _| !manager.dialog_open()));
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn a_closed_editor_fades_out_whole_however_late_it_is_drawn(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_editor("setup-late-close", Some("Daily"), |_, _| {}, cx);
    let late = std::time::Duration::from_millis(500);
    let clock = cx.executor();
    cx.update(|_, cx| {
        let saved = Ok(id_of("Daily", cx));
        manager.update(cx, |manager, cx| manager.finish_setup_form(saved, cx));
        clock.advance_clock(late);
    });
    assert!(says("Step 1 script", cx));
    clock.advance_clock(late);
    cx.update(|window, _| window.refresh());
    assert!(!says("Step 1 script", cx));
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn deleting_a_setup_takes_a_second_press_and_returns_to_the_overview(
    cx: &mut gpui::TestAppContext,
) {
    let (manager, cx, dir) = open_editor("setup-delete", Some("Daily"), |_, _| {}, cx);
    let before = saved(&dir);
    let question = "Delete Daily? Its accounts stay in Mira.";
    for back_out in ["enter", "escape"] {
        press("Delete", cx);
        assert!(says(question, cx));
        assert_eq!(focused(cx), "Keep setup");
        assert!(says(&format!("\"description\":\"{question}\""), cx));
        save(&manager, cx);
        keystroke(back_out, cx);
        assert!(!says(question, cx));
        assert_eq!(focused(cx), "Delete");
        assert_eq!(saved(&dir), before);
    }

    keystroke("enter", cx);
    press("Delete setup", cx);
    assert_eq!(saved(&dir), before[1..]);
    manager.read_with(cx, |manager, _| {
        assert_eq!(manager.page, Page::Overview(Scope::All));
        assert!(!manager.dialog_open());
    });
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn a_refused_delete_keeps_the_editor_and_what_was_changed_in_it(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_editor("setup-delete-refused", Some("Daily"), |_, _| {}, cx);
    type_name("Daily bosses", cx);
    cx.update(|_, cx| rename(id_of("Warlord farm", cx), "Gold farm", cx));
    cx.run_until_parked();
    press("Delete", cx);
    press("Delete setup", cx);
    form(&manager, cx, |form, cx| {
        assert!(form.open);
        assert_eq!(form.name.read(cx).text(), "Daily bosses");
        assert_eq!(
            form.error.as_deref(),
            Some("Accounts or setups changed. Close this and open it again.")
        );
    });
    assert_eq!(focused(cx), "Delete");
    assert_eq!(saved(&dir).len(), 2);
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn a_delete_that_could_not_be_written_brings_the_editor_back(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_editor("setup-delete-unwritten", Some("Daily"), |_, _| {}, cx);
    type_name("Daily bosses", cx);
    let page = manager.read_with(cx, |manager, _| manager.page.clone());
    let locked = crate::data_file::block_replacement(dir.join("accounts.json"));
    press("Delete", cx);
    press("Delete setup", cx);
    form(&manager, cx, |form, cx| {
        assert!(form.open);
        assert_eq!(form.name.read(cx).text(), "Daily bosses");
        assert!(form.error.as_ref().unwrap().contains("couldn't save"));
    });
    assert!(manager.read_with(cx, |manager, _| manager.page == page));
    drop(locked);
    save(&manager, cx);
    assert!(manager.read_with(cx, |manager, _| !manager.dialog_open()));
    assert!(saved(&dir).iter().any(|setup| setup.name == "Daily bosses"));
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn a_setup_deleted_elsewhere_takes_its_delete_question_with_it(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_editor("setup-deleted-elsewhere", Some("Daily"), |_, _| {}, cx);
    press("Delete", cx);
    cx.update(|_, cx| {
        AccountsStore::remove_setup(id_of("Daily", cx), cx).unwrap();
    });
    cx.run_until_parked();
    assert!(!says("Its accounts stay in Mira.", cx));
    assert!(!says("\"Delete\"", cx));
    keystroke("escape", cx);
    assert!(manager.read_with(cx, |manager, _| !manager.dialog_open()));
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn accounts_are_picked_by_dragging_down_the_list_or_all_at_once(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_editor("setup-accounts", None, |_, _| {}, cx);
    let members = |cx: &mut gpui::VisualTestContext| {
        form(&manager, cx, |form, _| form.members.picked().len())
    };
    let at = |row: &'static str, cx: &mut gpui::VisualTestContext| {
        cx.debug_bounds(row).unwrap().center()
    };
    let (from, to) = (at("target-main", cx), at("target-alt2", cx));
    let (left, none) = (gpui::MouseButton::Left, gpui::Modifiers::none());
    cx.simulate_mouse_move(from, None, none);
    cx.simulate_mouse_down(from, left, none);
    cx.simulate_mouse_move(to, left, none);
    cx.simulate_mouse_up(to, left, none);
    cx.run_until_parked();
    assert_eq!(members(cx), 3);
    assert!(says("Accounts · 3 of 10", cx));
    tab_to("Accounts · 3 of 10", cx);
    keystroke("space", cx);
    assert_eq!(members(cx), 10);
    press("Clear", cx);
    assert_eq!(members(cx), 0);
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn the_editor_stays_closed_while_accounts_cannot_be_read(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_manager("setup-unreadable", None, cx);
    let daily = cx.read(|cx| id_of("Daily", cx));
    std::fs::write(dir.join("accounts.json"), "{").unwrap();
    cx.update(|window, cx| {
        supply_library(&dir, cx);
        AccountsStore::reload(cx);
        manager.update(cx, |manager, cx| {
            manager.new_setup(Vec::new(), Vec::new(), window, cx);
            manager.edit_setup(daily, window, cx);
            assert!(!manager.dialog_open());
        });
    });
    std::fs::remove_dir_all(dir).unwrap();
}

fn smallest() -> Size<gpui::Pixels> {
    size(px(720.0), px(420.0))
}

fn several_steps(cx: &mut gpui::App) -> SetupId {
    supply_catalog(cx);
    let daily = id_of("Daily", cx);
    let hunt = script("hunt.ts");
    if crate::script_inputs::inputs(&hunt, cx).is_none_or(|inputs| inputs.presets.is_empty()) {
        presets(&hunt, &["Ultra Engineer"], cx);
    }
    let preset = crate::script_inputs::inputs(&hunt, cx)
        .unwrap()
        .selected_preset_id;
    change_setup(daily, cx, |setup| {
        setup.members.truncate(3);
        setup.launch.grid = true;
        setup.queue = vec![
            Step {
                script: hunt,
                preset,
            },
            Step::of(script("daily.ts")),
            Step::of(script("Legion.cs")),
        ];
    });
    daily
}

fn edit(change: fn(&mut Setup)) -> impl Fn(&mut Manager, &mut Window, &mut Context<Manager>) {
    move |manager, window, cx| {
        let daily = several_steps(cx);
        change_setup(daily, cx, change);
        manager.edit_setup(daily, window, cx);
    }
}

fn repeat_steps<const TIMES: usize>(setup: &mut Setup) {
    setup.queue = vec![setup.queue.clone(); TIMES].concat();
}

fn lift_the_first_step(cx: &mut gpui::HeadlessAppContext, owner: gpui::AnyWindowHandle) {
    let at = |y| point(px(164.0), px(y));
    let moved = |y| {
        gpui::PlatformInput::MouseMove(gpui::MouseMoveEvent {
            position: at(y),
            pressed_button: Some(gpui::MouseButton::Left),
            ..Default::default()
        })
    };
    let down = gpui::PlatformInput::MouseDown(gpui::MouseDownEvent {
        position: at(124.0),
        button: gpui::MouseButton::Left,
        click_count: 1,
        ..Default::default()
    });
    for event in [down, moved(134.0), moved(158.0), moved(160.0)] {
        cx.update_window(owner, |_, window, cx| window.dispatch_event(event, cx))
            .unwrap();
        cx.run_until_parked();
    }
}

fn lose_a_script(setup: &mut Setup) {
    setup.queue[0].preset = Some(uuid::Uuid::from_u128(1));
    setup.queue[2] = Step::of(script("deleted.ts"));
}

#[test]
fn snapshot_the_setup_editor() {
    for (suffix, size) in [("", opening()), ("-min", smallest())] {
        let name = |state: &str| format!("manager-setup-{state}{suffix}");
        shoot(
            &name("new"),
            size,
            Scene::MidRun,
            None,
            |manager, window, cx| {
                supply_catalog(cx);
                manager.new_setup(Vec::new(), Vec::new(), window, cx);
            },
        );
        let daily = Some("Daily");
        shoot(&name("edit"), size, Scene::MidRun, daily, edit(|_| {}));
        shoot(
            &name("missing"),
            size,
            Scene::MidRun,
            daily,
            edit(lose_a_script),
        );
        shoot(
            &name("delete"),
            size,
            Scene::MidRun,
            daily,
            |manager, window, cx| {
                edit(|setup| {
                    setup.name = "Every boss that drops a Scroll of Enrage before reset".into()
                })(manager, window, cx);
                manager.ask_delete_setup(true, window, cx);
            },
        );
    }
}

#[test]
fn snapshot_the_setup_editor_answering() {
    let daily = Some("Daily");
    shoot_with(
        "manager-setup-scripts",
        opening(),
        Scene::MidRun,
        daily,
        click_at(200.0, 184.0),
        edit(|_| {}),
    );
    shoot_with(
        "manager-setup-add",
        opening(),
        Scene::MidRun,
        daily,
        click_at(200.0, 304.0),
        edit(repeat_steps::<2>),
    );
    shoot_with(
        "manager-setup-scripts-min",
        smallest(),
        Scene::MidRun,
        daily,
        click_at(80.0, 120.0),
        edit(|_| {}),
    );
    shoot_with(
        "manager-setup-scripts-late-min",
        smallest(),
        Scene::MidRun,
        daily,
        click_at(80.0, 210.0),
        edit(repeat_steps::<2>),
    );
    shoot_with(
        "manager-setup-presets",
        opening(),
        Scene::MidRun,
        daily,
        click_at(480.0, 124.0),
        edit(|_| {}),
    );
    shoot_with(
        "manager-setup-step-hover",
        opening(),
        Scene::MidRun,
        daily,
        hover_at(300.0, 124.0),
        edit(|setup| setup.name = "Void Aura".into()),
    );
    shoot_with(
        "manager-setup-drag",
        opening(),
        Scene::MidRun,
        daily,
        lift_the_first_step,
        edit(|_| {}),
    );
    shoot_with(
        "manager-setup-many",
        opening(),
        Scene::MidRun,
        daily,
        click_at(300.0, 88.0),
        edit(|setup| {
            setup.name = "Every boss that drops a Scroll of Enrage before the weekly reset, \
                then the rest of the dailies in whatever order they come"
                .into();
            repeat_steps::<6>(setup);
        }),
    );
    shoot(
        "manager-setup-refused",
        opening(),
        Scene::MidRun,
        daily,
        |manager, window, cx| {
            edit(|_| {})(manager, window, cx);
            let stale = commands::SetupUpdateError::Stale;
            manager.finish_setup_form(Err(stale), cx);
        },
    );
}

#[test]
fn snapshot_a_schedule_popover() {
    let daily_at_three = |cx: &mut gpui::App| {
        supply_catalog(cx);
        let trigger = ScheduleTrigger::every_day("03:00:00".parse().unwrap());
        crate::schedules::save(id_of("Daily", cx), trigger, cx).unwrap();
    };
    for (suffix, size) in [("", opening()), ("-min", smallest())] {
        let name = |state: &str| format!("manager-schedule{state}{suffix}");
        let open = |cx: &mut Context<Manager>, manager: &mut Manager| {
            manager.edit_schedule(id_of("Daily", cx), cx)
        };
        shoot(
            &name(""),
            size,
            Scene::MidRun,
            Some("Daily"),
            move |manager, _, cx| {
                daily_at_three(cx);
                open(cx, manager);
            },
        );
        shoot(
            &name("-new"),
            size,
            Scene::MidRun,
            Some("Daily"),
            move |manager, _, cx| {
                supply_catalog(cx);
                open(cx, manager);
            },
        );
        shoot(
            &name("-remove"),
            size,
            Scene::MidRun,
            Some("Daily"),
            move |manager, _, cx| {
                daily_at_three(cx);
                open(cx, manager);
                manager.set_schedule_days(chrono::WeekdaySet::EMPTY, cx);
            },
        );
    }
}

#[test]
fn snapshot_a_schedule_whose_last_run_did_not_start() {
    for (suffix, size) in [("", opening()), ("-min", smallest())] {
        let dir = tempfile::tempdir().unwrap();
        shoot(
            &format!("manager-schedule-failed{suffix}"),
            size,
            Scene::MidRun,
            Some("Daily"),
            move |manager, _, cx| {
                let daily = id_of("Daily", cx);
                let ran = "2026-12-10T10:16:00Z";
                let saved = serde_json::json!({ "setups": { (schedule_key(daily)): {
                    "trigger": ScheduleTrigger::every_day("02:16:00".parse().unwrap()),
                    "through": ran,
                    "last": { "at": ran, "result": "noMembers" },
                } } });
                std::fs::write(dir.path().join("schedules.json"), saved.to_string()).unwrap();
                init_schedules(dir.path(), fixed_now, cx);
                supply_catalog(cx);
                manager.edit_schedule(daily, cx);
                manager.refuse_schedule(
                    schedule::Part::Time,
                    schedule::Refusal::Says(
                        "main is also in Warlord farm, which is scheduled to start at the same time."
                            .into(),
                    ),
                    cx,
                );
            },
        );
    }
}
