use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};

use crate::settings::{
    Overrides, init, quit_shortcut,
    theme::{Colors, Hex},
};
use mira_ui::theme::parse_hex;

use super::*;
use crate::test_support::{accessibility_tree, press, screen};

struct Warning;

impl Render for Warning {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div().size_full().children(save_warning(cx))
    }
}

#[gpui::test]
fn each_window_shows_only_the_save_problems_it_can_cause_or_fix(cx: &mut gpui::TestAppContext) {
    use crate::{
        accounts::{self, AccountId, combat_profiles},
        data_file::block_replacement,
        domain::profiles::Profile,
        windows::{client::Client, manager, profiles, scripts, shown_tab::ToolTarget},
    };

    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path();
    let (alice, bob) = (AccountId::of("alice"), AccountId::of("bob"));
    accounts::write_accounts(folder, &["bob"]);
    cx.update(|cx| {
        mira_ui::init(cx);
        init(folder.join("settings.json"), cx);
        accounts::install_from(folder, cx);
        account_settings::init(folder.join("characters"), cx);
        combat_profiles::init(folder.join("profiles.json"), cx);
        combat_profiles::save(None, "Boss".into(), Profile::generic(), cx).unwrap();
        for id in [&alice, &bob] {
            account_settings::change(id, cx, |s| {
                s.options.auto_attack_profile = Some("Boss".into())
            });
        }
        settings::set_confirm_close(false, cx);
        packages::init(
            folder.join("packages"),
            folder.join("skua"),
            folder.join("token"),
            cx,
        );
        crate::script_inputs::init(folder.join("inputs"), cx);
        cx.set_global(crate::tabs::script_catalog::ScriptCatalog::default());
        cx.set_global(crate::schedules::ScheduleDriver::new(
            crate::schedules::ScheduleStore::open(folder.join("schedules.json")),
            chrono::Utc::now,
        ));
    });
    cx.run_until_parked();
    let windows = ["Settings", "Combat profiles", "Scripts", "Manager"].map(|name| {
        let before = cx.windows();
        cx.update(|cx| match name {
            "Settings" => open(cx),
            "Combat profiles" => profiles::open(None, cx),
            "Scripts" => scripts::open(
                Client::empty_for_tests(folder, cx),
                folder.join("scripts"),
                folder.join("types"),
                ToolTarget::Selected,
                cx,
            ),
            _ => manager::open(cx).detach(),
        });
        cx.run_until_parked();
        let opened = cx.windows().into_iter().find(|w| !before.contains(w));
        let mut window = gpui::VisualTestContext::from_window(opened.expect(name), cx);
        window.simulate_accessibility_activation();
        (name, window)
    });
    let shown = |title: &str, cx: &mut gpui::TestAppContext| {
        cx.run_until_parked();
        let mut shown: Vec<_> = windows
            .clone()
            .into_iter()
            .filter_map(|(name, mut window)| screen(&mut window).contains(title).then_some(name))
            .collect();
        if cx.read(|cx| save_toast(cx).is_some()) {
            shown.push("game window");
        }
        shown
    };
    assert!(shown("Couldn't save", cx).is_empty());

    let locked = block_replacement(folder.join("settings.json"));
    cx.update(|cx| settings::set_confirm_close(true, cx));
    assert_eq!(
        shown("Couldn't save settings", cx),
        ["Settings", "Scripts", "Manager", "game window"]
    );
    drop(locked);
    cx.update(retry_saves);
    assert!(shown("Couldn't save", cx).is_empty());

    let locked = block_replacement(folder.join("characters/alice/settings.json"));
    cx.update(|cx| combat_profiles::delete("Boss", cx).unwrap());
    assert_eq!(
        shown("Couldn't save account settings", cx),
        ["Scripts", "Manager", "game window"]
    );
    assert_eq!(shown("Couldn't save", cx).len(), 3);

    drop(locked);
    cx.update(|cx| account_settings::rename(&alice, &bob, cx));
    assert_eq!(shown("Couldn't save settings for bob", cx), ["Manager"]);
    assert_eq!(shown("Couldn't save", cx), ["Manager"]);
}

#[gpui::test]
fn try_again_keeps_the_warning_until_both_settings_files_are_saved(cx: &mut gpui::TestAppContext) {
    use crate::{accounts::AccountId, data_file};
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("settings.json");
    let characters = dir.path().join("characters");
    let alice = AccountId::of("alice");
    cx.update(|cx| {
        mira_ui::init(cx);
        init(path.clone(), cx);
        account_settings::init(characters.clone(), cx);
        account_settings::change(&alice, cx, |s| s.options.frame_rate = Some(30));
    });
    let (_, cx) = cx.add_window_view(|_, _| Warning);
    cx.run_until_parked();
    let prefs = data_file::block_replacement(&path);
    let account = data_file::block_replacement(characters.join("alice/settings.json"));
    cx.update(|_, cx| {
        settings::set_sidebar(false, cx);
        account_settings::change(&alice, cx, |s| s.options.frame_rate = Some(60));
    });
    cx.run_until_parked();
    let retry = |cx: &mut gpui::VisualTestContext| {
        let button = cx.debug_bounds("retry-settings").expect("Try again");
        cx.simulate_click(button.center(), gpui::Modifiers::none());
        cx.run_until_parked();
    };
    drop(prefs);
    retry(cx);
    assert!(Settings::load(&path).unwrap().hide_sidebar);
    assert_eq!(
        cx.update(|_, cx| account_settings::get(&alice, cx))
            .options
            .frame_rate,
        Some(30)
    );
    drop(account);
    retry(cx);
    assert!(cx.debug_bounds("retry-settings").is_none());
    assert_eq!(
        cx.update(|_, cx| account_settings::get(&alice, cx))
            .options
            .frame_rate,
        Some(60)
    );
}

#[test]
fn snapshot_settings_save_failure() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("settings.json");
    fs::write(&path, "{}").unwrap();
    let _lock = crate::data_file::block_replacement(&path);
    mira_ui::snapshot(
        "settings-unsaved",
        size(px(SETTINGS_MIN_WIDTH), px(SETTINGS_MIN_HEIGHT)),
        |_, cx| {
            init(path.clone(), cx);
            settings::set_confirm_close(false, cx);
            packages::init(
                dir.path().join("packages"),
                dir.path().join("skua"),
                dir.path().join("token"),
                cx,
            );
            cx.new(SettingsWindow::new)
        },
    );
}

#[gpui::test]
fn settings_picks_up_a_system_appearance_change_while_no_windows_were_open(
    cx: &mut gpui::TestAppContext,
) {
    let dir = crate::test_support::scratch("settings-system");
    cx.update(|cx| {
        mira_ui::init(cx);
        settings::init(dir.join("settings.json"), cx);
        packages::init(
            dir.join("packages"),
            dir.join("skua"),
            dir.join("token"),
            cx,
        );
        cx.set_global(Theme::dark());
        open(cx);
    });
    cx.run_until_parked();
    assert!(!cx.read(|cx| cx.theme().dark_mode));
    fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn settings_reflects_confirmation_changes_from_other_windows(cx: &mut gpui::TestAppContext) {
    let dir = crate::test_support::scratch("settings-confirmation-notifications");
    cx.update(|cx| {
        mira_ui::init(cx);
        settings::load(
            dir.join("settings.json"),
            crate::windows::settings::apply_changes,
            cx,
        );
        packages::init(
            dir.join("packages"),
            dir.join("skua"),
            dir.join("token"),
            cx,
        );
        open(cx);
    });
    cx.run_until_parked();
    let window = cx
        .read(single_window::shown::<SettingsWindow>)
        .expect("settings window open");
    let count = Rc::new(std::cell::Cell::new(0));
    let changes = count.clone();
    let _subscription = cx.update(|cx| {
        let view = window.root(cx).unwrap();
        cx.observe(&view, move |_, _| changes.set(changes.get() + 1))
    });
    cx.update(|cx| settings::set_confirm_close(false, cx));
    cx.run_until_parked();
    assert_eq!(count.get(), 1);
    cx.update(|cx| settings::set_shop_warning(false, cx));
    cx.run_until_parked();
    assert_eq!(count.get(), 2);
    cx.update(|cx| {
        settings::set_color(Variant::Dark, ColorToken::Accent, parse_hex("#123456"), cx)
    });
    cx.run_until_parked();
    assert_eq!(count.get(), 3);
    cx.update(|cx| {
        settings::set_shop_warning(false, cx);
        settings::set_sidebar(false, cx);
    });
    cx.run_until_parked();
    assert_eq!(count.get(), 3);
    cx.update(|cx| settings::set_restart_scripts_at_launch(true, cx));
    cx.run_until_parked();
    assert_eq!(count.get(), 4);
    let saved = fs::read_to_string(dir.join("settings.json")).unwrap();
    assert!(saved.contains("\"restartScriptsAtLaunch\": true"));
    fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn typing_a_size_applies_it_and_resetting_restores_the_default(cx: &mut gpui::TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("settings.json");
    cx.update(|cx| {
        mira_ui::init(cx);
        init(path.clone(), cx);
        packages::init(
            std::env::temp_dir().join("mira-settings-size-packages"),
            std::env::temp_dir().join("mira-settings-size-skua"),
            std::env::temp_dir().join("mira-settings-size-token"),
            cx,
        );
    });
    let (view, cx) = cx.add_window_view(|_, cx| SettingsWindow::new(cx));
    let size = |cx: &mut gpui::VisualTestContext| cx.update(|_, cx| settings::get(cx).text_size);
    let input = cx.update(|_, cx| view.read(cx).text_size.clone());
    cx.update(|_, cx| input.update(cx, |input, cx| input.set_text("15", cx)));
    cx.run_until_parked();
    assert_eq!(size(cx), FontSize(15));
    cx.update(|_, cx| input.update(cx, |input, cx| input.set_text("40", cx)));
    cx.run_until_parked();
    assert_eq!(size(cx), FontSize(15), "an out-of-range size isn't applied");
    cx.update(|window, cx| reset_size(&input, TextSize::default().0)(window, cx));
    cx.run_until_parked();
    assert_eq!(size(cx), TextSize::default());
    assert_eq!(cx.update(|_, cx| input.read(cx).text().to_owned()), "13");
}

#[test]
fn device_usage_counts_local_dates_across_midnight() {
    use chrono::{Local, TimeZone as _};

    let at = |day, hour| Local.with_ymd_and_hms(2026, 1, day, hour, 0, 0).unwrap();
    let today = at(7, 9).date_naive();
    assert_eq!(used(today, at(7, 8).timestamp() as u64), "Used today");
    assert_eq!(used(today, at(6, 22).timestamp() as u64), "Used yesterday");
    assert_eq!(used(today, at(5, 20).timestamp() as u64), "Used 2 days ago");
}

#[gpui::test]
fn a_shortcut_reset_explains_who_uses_the_default_until_it_is_free(cx: &mut gpui::TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    cx.update(|cx| {
        mira_ui::init(cx);
        init(dir.path().join("settings.json"), cx);
        packages::init(
            dir.path().join("packages"),
            dir.path().join("skua"),
            dir.path().join("token"),
            cx,
        );
        set_shortcut(Shortcut::Bank, Keystroke::parse("cmd-j").ok(), cx).unwrap();
        set_shortcut(
            Shortcut::StartStopScript,
            Keystroke::parse("cmd-b").ok(),
            cx,
        )
        .unwrap();
    });
    let (view, cx) = cx.add_window_view(|window, cx| {
        window.activate_window();
        SettingsWindow::new(cx)
    });
    cx.simulate_accessibility_activation();
    view.update(cx, |settings, cx| settings.show(Pane::Shortcuts, cx));
    let reset = |cx: &mut gpui::VisualTestContext| {
        cx.run_until_parked();
        accessibility_tree(cx)["nodes"]
            .as_object()
            .unwrap()
            .values()
            .map(|node| &node["aria"])
            .find(|node| node["label"] == "Reset bank")
            .unwrap()
            .clone()
    };
    let hover_reset = |cx: &mut gpui::VisualTestContext| {
        let at = cx.debug_bounds("Bank-reset").unwrap().center();
        cx.simulate_mouse_move(at, None, gpui::Modifiers::none());
        cx.executor().advance_clock(Duration::from_secs(1));
        cx.run_until_parked();
        cx.debug_bounds("Bank-reset-tooltip").is_some()
    };
    let blocked = reset(cx);
    let expected = "Can't reset while ⌘B is used by Run or stop script.";
    assert_eq!(blocked["description"], expected);
    assert_eq!(blocked["disabled"], true);
    assert!(!hover_reset(cx));
    let search = view.read_with(cx, |settings, _| settings.search.clone());
    search.update(cx, |input, cx| input.set_text("can't reset", cx));
    assert!(screen(cx).contains("Reset bank"));
    search.update(cx, |input, cx| input.set_text("", cx));
    view.update(cx, |_, cx| {
        set_shortcut(Shortcut::StartStopScript, None, cx).unwrap();
        cx.notify();
    });
    let available = reset(cx);
    assert_ne!(available["disabled"], true);
    assert_ne!(available["description"], expected);
    assert!(hover_reset(cx));
}

#[gpui::test]
fn returning_to_a_settings_page_restores_its_scroll_position(cx: &mut gpui::TestAppContext) {
    let dir = crate::test_support::scratch("settings-page-scroll");
    cx.update(|cx| {
        mira_ui::init(cx);
        init(dir.join("settings.json"), cx);
        packages::init(
            dir.join("packages"),
            dir.join("skua"),
            dir.join("github-token"),
            cx,
        );
    });
    let (settings, cx) = cx.add_window_view(|window, cx| {
        window.activate_window();
        SettingsWindow::new(cx)
    });
    settings.update(cx, |settings, cx| {
        settings.show(Pane::Shortcuts, cx);
        settings.page_scrolls[Pane::Shortcuts as usize].set_offset(point(px(0.0), px(-180.0)));
    });
    cx.run_until_parked();
    let offset = |cx: &mut gpui::VisualTestContext| {
        settings.read_with(cx, |settings, _| {
            settings.page_scrolls[settings.pane as usize].offset().y
        })
    };
    let scrolled = offset(cx);
    assert!(scrolled < px(0.0));

    settings.update(cx, |settings, cx| settings.show(Pane::General, cx));
    cx.run_until_parked();
    assert_eq!(offset(cx), px(0.0));
    settings.update(cx, |settings, cx| settings.show(Pane::Shortcuts, cx));
    cx.run_until_parked();
    assert_eq!(offset(cx), scrolled);

    let search = settings.read_with(cx, |settings, _| settings.search.clone());
    for query in ["font", ""] {
        search.update(cx, |input, cx| input.set_text(query, cx));
        cx.run_until_parked();
    }
    assert_eq!(offset(cx), scrolled);
    fs::remove_dir_all(dir).ok();
}

#[gpui::test]
fn resetting_a_page_restores_only_that_pages_settings(cx: &mut gpui::TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("settings.json");
    let chosen = Settings {
        start: Start::Manager,
        appearance: Appearance::Dark,
        pointer_cursors: true,
        font_smoothing: true,
        font: Some("Menlo".into()),
        mono_font: Some("Courier".into()),
        text_size: FontSize(15),
        mono_size: FontSize(12),
        colors: Colors {
            light: BTreeMap::new(),
            dark: BTreeMap::from([(ColorToken::Accent, Hex(parse_hex("#3B82F6").unwrap()))]),
        },
        script_folders: vec![PathBuf::from("/Volumes/USB/bots")],
        shortcuts: Overrides::from([(Shortcut::Bank, Some("cmd-k".into()))]),
        ..Settings::default()
    };
    chosen.save(&path).unwrap();
    cx.update(|cx| {
        mira_ui::init(cx);
        init(path.clone(), cx);
        packages::init(
            std::env::temp_dir().join("mira-settings-reset-packages"),
            std::env::temp_dir().join("mira-settings-reset-skua"),
            std::env::temp_dir().join("mira-settings-reset-token"),
            cx,
        );
    });
    let (view, cx) = cx.add_window_view(|_, cx| SettingsWindow::new(cx));
    let settings = |cx: &mut gpui::VisualTestContext| cx.update(|_, cx| settings::get(cx).clone());
    assert!(Pane::Appearance.changed(&settings(cx)));
    assert!(!Pane::General.changed(&settings(cx)));

    view.update(cx, |this, cx| this.reset(Pane::Appearance, cx));
    cx.run_until_parked();
    let expected = Settings {
        start: Start::Manager,
        script_folders: chosen.script_folders.clone(),
        shortcuts: chosen.shortcuts.clone(),
        ..Settings::default()
    };
    assert_eq!(settings(cx), expected);
    assert_eq!(Settings::load(&path).unwrap(), expected);
    let field = |input: fn(&SettingsWindow) -> &Entity<Input>, cx: &mut gpui::VisualTestContext| {
        cx.update(|_, cx| input(view.read(cx)).read(cx).text().to_owned())
    };
    assert_eq!(field(|this| &this.text_size, cx), "13");
    assert_eq!(field(|this| &this.mono_size, cx), "11");
    assert!(!Pane::Appearance.changed(&settings(cx)));
    assert!(Pane::Shortcuts.changed(&settings(cx)));

    view.update(cx, |this, cx| {
        this.pane = Pane::Shortcuts;
        cx.notify();
    });
    cx.run_until_parked();
    let root = cx.update(|_, cx| view.read(cx).focus.clone());
    cx.update(|window, cx| {
        window.activate_window();
        window.focus(&root, cx);
    });
    cx.simulate_keystrokes("tab tab tab");
    cx.run_until_parked();
    let button = cx.update(|window, cx| window.focused(cx)).unwrap();
    view.update(cx, |this, cx| {
        this.resetting = Some(Pane::Shortcuts);
        cx.notify();
    });
    cx.run_until_parked();
    view.update(cx, |this, cx| this.reset(Pane::Shortcuts, cx));
    cx.run_until_parked();
    cx.simulate_keystrokes("tab");
    cx.run_until_parked();
    assert!(
        cx.update(|window, cx| window.focused(cx).is_some_and(|focus| focus != button)),
        "Tab moves on once the reset button is disabled"
    );
    assert_eq!(
        settings(cx),
        Settings {
            shortcuts: Overrides::new(),
            ..expected
        }
    );
    assert!(!Pane::Shortcuts.changed(&settings(cx)));
}

#[gpui::test]
fn computer_use_cancel_appearance_reset(cx: &mut gpui::TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("settings.json");
    let before = Settings {
        appearance: Appearance::Dark,
        ..Settings::default()
    };
    before.save(&path).unwrap();
    cx.update(|cx| {
        mira_ui::init(cx);
        init(path.clone(), cx);
        packages::init(
            dir.path().join("packages"),
            dir.path().join("skua"),
            dir.path().join("token"),
            cx,
        );
        open(cx);
    });
    cx.run_until_parked();
    let window = cx
        .read(single_window::shown::<SettingsWindow>)
        .expect("settings window open");
    let view = window.root(cx).unwrap();
    let cx = &mut gpui::VisualTestContext::from_window(window.into(), cx);
    view.update(cx, |view, cx| view.show(Pane::Appearance, cx));
    cx.simulate_accessibility_activation();
    let opener = (0..32)
        .find_map(|_| {
            cx.simulate_keystrokes("tab");
            cx.run_until_parked();
            let dump = accessibility_tree(cx);
            let node = &dump["nodes"][dump["gpui_focus"].as_str()?]["aria"];
            if node["label"] == "Reset to defaults…" {
                cx.update(|window, cx| window.focused(cx))
            } else {
                None
            }
        })
        .expect("Reset to defaults must be reachable by keyboard");
    press(cx, "enter");
    assert_eq!(
        view.read_with(cx, |v, _| v.resetting),
        Some(Pane::Appearance)
    );
    let tree = accessibility_tree(cx);
    assert!(tree["nodes"].as_object().unwrap().values().any(|n| {
        let aria = &n["aria"];
        aria["role"] == "AlertDialog"
            && aria["label"] == "Reset appearance?"
            && aria["description"] == Pane::Appearance.reset_description()
    }));
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert_eq!(view.read_with(cx, |v, _| v.resetting), None);
    assert_eq!(cx.update(|window, cx| window.focused(cx)), Some(opener));
    assert_eq!(cx.update(|_, cx| settings::get(cx).clone()), before);
    assert_eq!(Settings::load(&path).unwrap(), before);
}

fn labs_window<'a>(
    path: &Path,
    labs: &'static [settings::Lab],
    cx: &'a mut gpui::TestAppContext,
) -> &'a mut gpui::VisualTestContext {
    let dir = path.parent().unwrap();
    cx.update(|cx| {
        mira_ui::init(cx);
        init(path.to_owned(), cx);
        settings::set_available_labs(labs, cx);
        packages::init(
            dir.join("packages"),
            dir.join("skua"),
            dir.join("token"),
            cx,
        );
    });
    let (_, cx) = cx.add_window_view(|window, cx| {
        let settings = SettingsWindow::new(cx);
        window.activate_window();
        window.focus(&settings.focus, cx);
        settings
    });
    cx.simulate_accessibility_activation();
    cx
}

#[gpui::test]
fn no_labs_hides_the_pane_and_ignores_saved_opt_ins(cx: &mut gpui::TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("settings.json");
    fs::write(&path, r#"{"headlessTabs":true}"#).unwrap();
    let cx = labs_window(&path, &[], cx);
    assert!(!cx.update(|_, cx| settings::lite_tabs(cx)));
    let sidebar = screen(cx);
    assert!(sidebar.contains("Remote access"));
    assert!(!sidebar.contains("Labs"));
    press(cx, "tab tab end");
    assert!(screen(cx).contains("Web dashboard"));
    press(cx, "cmd-f l i t e");
    let results = screen(cx);
    assert!(results.contains("Results"));
    assert!(!results.contains("Lite tabs"));
    assert!(Settings::load(&path).unwrap().lite_tabs);
}

#[gpui::test]
fn lite_tabs_can_be_enabled_in_labs_and_disabled_from_search(cx: &mut gpui::TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("settings.json");
    let cx = labs_window(&path, &[settings::Lab::LiteTabs], cx);
    assert!(!cx.update(|_, cx| settings::lite_tabs(cx)));
    for (keys, enabled) in [("tab tab end", true), ("cmd-f l i t e", false)] {
        press(cx, keys);
        let reached = (0..8).any(|_| {
            press(cx, "tab");
            let tree = accessibility_tree(cx);
            let Some(focus) = tree["gpui_focus"].as_str() else {
                return false;
            };
            tree["nodes"][focus]["aria"]["label"] == "Lite tabs"
        });
        assert!(reached, "{}", screen(cx));
        press(cx, "space");
        cx.run_until_parked();
        assert_eq!(Settings::load(&path).unwrap().lite_tabs, enabled);
    }
}

#[gpui::test]
fn quit_shortcut_select_applies_and_saves_the_chosen_mode(cx: &mut gpui::TestAppContext) {
    let dir = crate::test_support::scratch("quit-shortcut-setting");
    let path = dir.join("settings.json");
    cx.update(|cx| {
        mira_ui::init(cx);
        init(path.clone(), cx);
        packages::init(
            dir.join("packages"),
            dir.join("skua"),
            dir.join("token"),
            cx,
        );
    });
    let (_, cx) = cx.add_window_view(|window, cx| {
        let settings = SettingsWindow::new(cx);
        window.activate_window();
        window.focus(&settings.focus, cx);
        settings
    });
    cx.simulate_keystrokes("tab tab tab tab tab space down escape");
    assert_eq!(cx.update(|_, cx| quit_shortcut(cx)), QuitShortcut::Hold);
    for (choice, expected) in [
        ("space end enter", QuitShortcut::DoublePress),
        ("space home enter", QuitShortcut::Direct),
    ] {
        cx.simulate_keystrokes(choice);
        cx.run_until_parked();
        assert_eq!(cx.update(|_, cx| quit_shortcut(cx)), expected);
        assert_eq!(Settings::load(&path).unwrap().quit_shortcut, expected);
    }
    fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn a_recorded_shortcut_is_saved_and_bound_and_a_taken_one_is_not(cx: &mut gpui::TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("settings.json");
    cx.update(|cx| {
        settings::load(path.clone(), crate::windows::settings::apply_changes, cx);
        bind_actions(cx);
        crate::windows::shortcuts::apply(cx);
        let keys = |keys: &'static str| Some(Keystroke::parse(keys).unwrap());
        set_shortcut(Shortcut::Bank, keys("cmd-j"), cx).unwrap();
        assert_eq!(
            crate::windows::shortcuts::keys_for(&crate::windows::OpenBank, cx).as_deref(),
            Some("⌘J")
        );
        assert!(set_shortcut(Shortcut::StartStopScript, keys("cmd-,"), cx).is_err());
        assert_eq!(
            Shortcut::StartStopScript.keys(settings::shortcuts(cx)),
            Some("cmd-r")
        );
    });
    cx.run_until_parked();
    let saved: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    assert_eq!(saved["shortcuts"]["bank"], "cmd-j");
    assert_eq!(saved["shortcuts"]["startStopScript"], "cmd-r");
}

fn update_states() -> Vec<(&'static str, crate::updates::UpdateState)> {
    use crate::updates::UpdateState;
    use semver::Version;
    let next = Version::new(0, 2, 0);
    let error = || Some("Couldn’t download Mira 0.2.0: GitHub took too long to answer".into());
    vec![
        ("idle", UpdateState::Idle),
        ("checking", UpdateState::Checking),
        ("current", UpdateState::Current(std::time::Instant::now())),
        (
            "available",
            UpdateState::available_preview(next.clone(), None),
        ),
        (
            "download-failed",
            UpdateState::available_preview(next.clone(), error()),
        ),
        (
            "downloading",
            UpdateState::downloading_preview(next.clone(), 0.4),
        ),
        ("ready", UpdateState::ready_preview(next.clone())),
        ("restarting", UpdateState::Restarting(next)),
        (
            "failed",
            UpdateState::Failed(
                "Couldn’t check GitHub for updates: GitHub took too long to answer".into(),
            ),
        ),
        ("unavailable", UpdateState::Unavailable(None)),
        (
            "unavailable-with-reason",
            UpdateState::Unavailable(Some("Move Mira to Applications to get updates.".into())),
        ),
    ]
}

#[gpui::test]
fn the_update_footer_keeps_its_place_in_every_state(cx: &mut gpui::TestAppContext) {
    let dir = crate::test_support::scratch("update-footer-layout");
    cx.update(|cx| {
        mira_ui::init(cx);
        init(dir.join("settings.json"), cx);
        packages::init(
            dir.join("packages"),
            dir.join("skua"),
            dir.join("token"),
            cx,
        );
        cx.set_global(crate::updates::UpdateController::preview(
            crate::updates::UpdateState::Idle,
        ));
    });
    let (_, cx) = cx.add_window_view(|_, cx| SettingsWindow::new(cx));
    cx.run_until_parked();
    let bounds = |cx: &mut gpui::VisualTestContext| {
        let footer = cx.debug_bounds("settings-update-footer").unwrap();
        let version = cx.debug_bounds("settings-update-version").unwrap();
        (footer, version.origin, version.size.height)
    };
    let idle = bounds(cx);
    for (name, state) in update_states() {
        cx.update(|_, cx| cx.set_global(crate::updates::UpdateController::preview(state)));
        cx.run_until_parked();
        assert_eq!(bounds(cx), idle, "{name}");
    }
}

#[test]
fn snapshot_settings_updates() {
    for (state, _) in update_states() {
        let name = format!("settings-update-{state}");
        mira_ui::snapshot(
            &name,
            size(px(SETTINGS_WIDTH), px(SETTINGS_MIN_HEIGHT)),
            move |_, cx| {
                settings::preview(PathBuf::new(), Settings::default(), cx);
                let found = update_states().into_iter().find(|(s, _)| *s == state);
                cx.set_global(crate::updates::UpdateController::preview(found.unwrap().1));
                let dir = crate::test_support::scratch(&format!("settings-update-{state}"));
                packages::init(
                    dir.join("packages"),
                    dir.join("skua"),
                    dir.join("token"),
                    cx,
                );
                cx.new(SettingsWindow::new)
            },
        );
    }
}

#[test]
fn snapshot_settings_remote_access() {
    let tailscale = "https://studio.example.ts.net:8443";
    let connected = || Some(remote::Reach::Connected(tailscale.into()));
    let devices = [
        ("Safari on iPhone", tailscale, 0),
        ("Chrome on Mac", remote::LOOPBACK, 3),
    ];
    let no_https = Some(remote::Reach::Failed(
        "Turn on MagicDNS and HTTPS certificates at login.tailscale.com/admin/dns.".into(),
    ));
    for (name, reach, paired, unsaved, pairing, redact) in [
        (
            "settings-remote-access-off",
            None,
            &[][..],
            Some("Permission denied (os error 13)"),
            false,
            false,
        ),
        (
            "settings-remote-access-local",
            Some(remote::Reach::Off),
            &[][..],
            None,
            false,
            false,
        ),
        (
            "settings-remote-access",
            connected(),
            &devices[..],
            None,
            false,
            false,
        ),
        (
            "settings-remote-access-no-https",
            no_https,
            &[][..],
            None,
            false,
            false,
        ),
        (
            "settings-pair-device",
            connected(),
            &devices[..],
            None,
            true,
            false,
        ),
        (
            "settings-pair-browser-with-tailscale",
            connected(),
            &devices[..],
            None,
            true,
            false,
        ),
        (
            "settings-pair-browser",
            Some(remote::Reach::Off),
            &[][..],
            None,
            true,
            false,
        ),
        (
            "settings-remote-access-redacted",
            connected(),
            &devices[..],
            None,
            false,
            true,
        ),
        (
            "settings-pair-device-redacted",
            connected(),
            &devices[..],
            None,
            true,
            true,
        ),
    ] {
        let dir = crate::test_support::scratch(name);
        mira_ui::snapshot(
            name,
            size(px(SETTINGS_WIDTH), px(SETTINGS_HEIGHT)),
            move |_, cx| {
                settings::preview(
                    PathBuf::new(),
                    Settings {
                        remote_access: reach.is_some(),
                        tailscale: reach
                            .as_ref()
                            .is_some_and(|reach| *reach != remote::Reach::Off),
                        redact,
                        ..Settings::default()
                    },
                    cx,
                );
                packages::init(
                    dir.join("packages"),
                    dir.join("skua"),
                    dir.join("token"),
                    cx,
                );
                remote::fake(&dir, paired, reach.clone(), unsaved, cx);
                let window = cx.new(SettingsWindow::new);
                window.update(cx, |window, cx| {
                    window.show(Pane::Remote, cx);
                    if pairing {
                        let invite = if name.starts_with("settings-pair-device") {
                            remote::invite_over_tailscale(cx)
                        } else {
                            remote::invite(cx)
                        };
                        window.pair(invite, cx);
                    }
                });
                window
            },
        );
    }
}

const TAILSCALE: &str = "https://studio.example.ts.net:8443";

fn pairing_window<'a>(
    name: &str,
    redact: bool,
    cx: &'a mut gpui::TestAppContext,
) -> &'a mut gpui::VisualTestContext {
    let dir = crate::test_support::scratch(name);
    cx.update(|cx| {
        mira_ui::init(cx);
        settings::preview(
            PathBuf::new(),
            Settings {
                remote_access: true,
                tailscale: true,
                redact,
                ..Settings::default()
            },
            cx,
        );
        packages::init(
            dir.join("packages"),
            dir.join("skua"),
            dir.join("token"),
            cx,
        );
        remote::fake(
            &dir,
            &[],
            Some(remote::Reach::Connected(TAILSCALE.into())),
            None,
            cx,
        );
    });
    let (view, cx) = cx.add_window_view(|window, cx| {
        let settings = SettingsWindow::new(cx);
        window.activate_window();
        window.focus(&settings.focus, cx);
        settings
    });
    cx.simulate_accessibility_activation();
    view.update(cx, |this, cx| this.show(Pane::Remote, cx));
    cx.run_until_parked();
    cx
}

fn clipboard(cx: &mut gpui::VisualTestContext) -> String {
    cx.read_from_clipboard()
        .and_then(|item| item.text())
        .unwrap()
}

fn pick_from_pair_menu(place: usize, cx: &mut gpui::VisualTestContext) {
    let pair = cx.debug_bounds("settings-pair").unwrap().center();
    cx.simulate_click(pair, gpui::Modifiers::none());
    cx.run_until_parked();
    for _ in 0..=place {
        press(cx, "down");
    }
    press(cx, "enter");
    cx.run_until_parked();
}

#[gpui::test]
fn pairing_on_this_mac_opens_the_local_link_while_tailscale_is_connected(
    cx: &mut gpui::TestAppContext,
) {
    let cx = pairing_window("settings-pair-here", false, cx);

    pick_from_pair_menu(0, cx);
    press(cx, "enter");

    let opened = cx.opened_url().unwrap();
    assert!(
        opened.starts_with(&format!("{}/pair#", remote::LOOPBACK)),
        "{opened}"
    );
    assert!(cx.update(|_, cx| remote::redeem(&opened, cx)));
}

#[gpui::test]
fn pairing_on_another_device_copies_the_tailscale_link(cx: &mut gpui::TestAppContext) {
    let cx = pairing_window("settings-pair-elsewhere", false, cx);

    pick_from_pair_menu(1, cx);
    assert!(screen(cx).contains(SCAN_OR_OPEN));
    press(cx, "enter");

    let copied = clipboard(cx);
    assert!(
        copied.starts_with(&format!("{TAILSCALE}/pair#")),
        "{copied}"
    );
    assert!(cx.update(|_, cx| remote::redeem(&copied, cx)));
}

#[gpui::test]
fn copying_a_hidden_pairing_link_copies_all_of_it_and_says_so_for_a_moment(
    cx: &mut gpui::TestAppContext,
) {
    let cx = pairing_window("settings-copy-pairing-link", true, cx);
    pick_from_pair_menu(0, cx);
    assert!(screen(cx).contains("Copy link"));

    press(cx, "shift-tab");
    press(cx, "enter");
    assert!(screen(cx).contains("Copied"));
    let copied = clipboard(cx);
    assert!(cx.update(|_, cx| remote::redeem(&copied, cx)));

    cx.executor().advance_clock(COPIED_FOR);
    assert!(!screen(cx).contains("Copied"));
}

#[gpui::test]
fn turning_tailscale_off_ends_its_pairing_link_and_leaves_the_dashboard_and_its_links(
    cx: &mut gpui::TestAppContext,
) {
    let dir = crate::test_support::scratch("settings-tailscale-switch");
    let tailscale = "https://studio.example.ts.net:8443";
    cx.update(|cx| {
        mira_ui::init(cx);
        settings::preview(
            dir.join("settings.json"),
            Settings {
                remote_access: true,
                tailscale: true,
                ..Settings::default()
            },
            cx,
        );
        remote::fake(
            &dir,
            &[],
            Some(remote::Reach::Connected(tailscale.into())),
            None,
            cx,
        );
    });
    let link = cx.update(|cx| remote::invite_over_tailscale(cx).unwrap());

    cx.update(|cx| set_tailscale(false, cx));
    assert_eq!(cx.update(|cx| remote::reach(cx)), Some(remote::Reach::Off));
    assert_eq!(cx.update(|cx| remote::status(cx)), remote::Status::On);
    assert!(!cx.update(|cx| remote::redeem(&link.link, cx)));
    assert!(cx.update(|cx| remote::invite_over_tailscale(cx).is_none()));
    let local = cx.update(|cx| remote::invite(cx).unwrap());

    cx.update(|cx| set_tailscale(true, cx));
    assert_eq!(
        cx.update(|cx| remote::reach(cx)),
        Some(remote::Reach::Checking)
    );
    cx.update(|cx| set_tailscale(false, cx));
    assert!(cx.update(|cx| remote::redeem(&local.link, cx)));
}

fn launch_with_the_dashboard_on(dir: &Path, cx: &mut gpui::TestAppContext) {
    cx.executor().allow_parking();
    cx.update(|cx| {
        mira_ui::init(cx);
        settings::preview(
            dir.join("settings.json"),
            Settings {
                remote_access: true,
                ..Settings::default()
            },
            cx,
        );
        crate::accounts::install_from(dir, cx);
        remote::RemoteService::new(dir.to_owned(), Default::default()).start(cx);
    });
}

#[track_caller]
fn until(cx: &mut gpui::TestAppContext, done: impl Fn(&App) -> bool) {
    crate::test_support::until(cx, |cx| cx.update(|cx| done(cx)));
}

fn pair(cx: &mut gpui::TestAppContext) {
    let link = cx.update(|cx| remote::invite(cx).unwrap());
    assert!(cx.update(|cx| remote::redeem(&link.link, cx)));
}

#[gpui::test]
fn a_copy_of_mira_waiting_for_the_dashboard_takes_it_over_when_the_other_turns_it_off(
    first: &mut gpui::TestAppContext,
    second: &mut gpui::TestAppContext,
) {
    let dir = crate::test_support::scratch("settings-remote-handoff");
    let on = |cx: &App| remote::status(cx) == remote::Status::On;
    let refused = |cx: &App| matches!(remote::status(cx), remote::Status::Failed(_));

    launch_with_the_dashboard_on(&dir, first);
    until(first, on);
    pair(first);
    launch_with_the_dashboard_on(&dir, second);
    until(second, refused);
    assert!(second.update(|cx| remote::paired(cx).is_empty()));

    first.update(|cx| set_remote_access(false, cx));
    until(second, on);
    assert_eq!(second.update(|cx| remote::paired(cx)).len(), 1);
    assert_eq!(first.update(|cx| remote::status(cx)), remote::Status::Off);

    pair(second);
    first.update(|cx| set_remote_access(true, cx));
    until(first, refused);
    second.update(|cx| set_remote_access(false, cx));
    until(first, on);
    assert_eq!(first.update(|cx| remote::paired(cx)).len(), 2);
}

#[gpui::test]
fn a_copy_of_mira_waiting_for_the_dashboard_takes_it_over_when_the_other_quits(
    first: &mut gpui::TestAppContext,
    second: &mut gpui::TestAppContext,
) {
    let dir = crate::test_support::scratch("settings-remote-quit");
    launch_with_the_dashboard_on(&dir, first);
    until(first, |cx| remote::status(cx) == remote::Status::On);
    launch_with_the_dashboard_on(&dir, second);
    until(second, |cx| {
        matches!(remote::status(cx), remote::Status::Failed(_))
    });

    first.update(|cx| cx.remove_global::<remote::RemoteService>());
    until(second, |cx| remote::status(cx) == remote::Status::On);
}

#[gpui::test]
fn a_copy_of_mira_that_stopped_waiting_for_the_dashboard_leaves_it_for_the_next_one(
    first: &mut gpui::TestAppContext,
    second: &mut gpui::TestAppContext,
) {
    let dir = crate::test_support::scratch("settings-remote-stopped-waiting");
    let on = |cx: &App| remote::status(cx) == remote::Status::On;
    launch_with_the_dashboard_on(&dir, first);
    until(first, on);
    launch_with_the_dashboard_on(&dir, second);
    until(second, |cx| {
        matches!(remote::status(cx), remote::Status::Failed(_))
    });

    second.update(|cx| set_remote_access(false, cx));
    first.update(|cx| set_remote_access(false, cx));
    until(first, |cx| {
        remote::paired(cx).is_empty() && remote::unsaved(cx).is_none()
    });
    first.update(|cx| set_remote_access(true, cx));
    until(first, on);
    assert_eq!(second.update(|cx| remote::status(cx)), remote::Status::Off);
}

#[gpui::test]
fn the_dashboard_keeps_its_devices_when_it_is_turned_off_and_on(cx: &mut gpui::TestAppContext) {
    let dir = crate::test_support::scratch("settings-remote-off-and-on");
    launch_with_the_dashboard_on(&dir, cx);
    until(cx, |cx| remote::status(cx) == remote::Status::On);
    pair(cx);

    cx.update(|cx| set_remote_access(false, cx));
    until(cx, |cx| remote::paired(cx).is_empty());
    cx.update(|cx| set_remote_access(true, cx));
    until(cx, |cx| remote::status(cx) == remote::Status::On);
    assert_eq!(cx.update(|cx| remote::paired(cx)).len(), 1);
}

#[test]
fn snapshot_settings_sidebar_hover() {
    let dir = crate::test_support::scratch("settings-sidebar-hover");
    mira_ui::snapshot_with(
        "settings-sidebar-hover",
        size(px(SETTINGS_WIDTH), px(SETTINGS_HEIGHT)),
        |_, cx| {
            init(dir.join("settings.json"), cx);
            packages::init(
                dir.join("packages"),
                dir.join("skua"),
                dir.join("token"),
                cx,
            );
            cx.new(SettingsWindow::new)
        },
        |cx, owner| mira_ui::hover(cx, owner, 90.0, 140.0),
    );
}

#[test]
fn find_focuses_the_search_and_typing_replaces_the_query() {
    use gpui::Focusable as _;

    let dir = crate::test_support::scratch("settings-find");
    mira_ui::snapshot_with(
        "settings-find",
        size(px(SETTINGS_WIDTH), px(SETTINGS_HEIGHT)),
        |window, cx| {
            init(dir.join("settings.json"), cx);
            packages::init(
                dir.join("packages"),
                dir.join("skua"),
                dir.join("token"),
                cx,
            );
            let settings = cx.new(SettingsWindow::new);
            let focus = settings.read(cx).focus.clone();
            window.focus(&focus, cx);
            settings
        },
        |cx, owner| {
            let assert_query = |cx: &mut gpui::HeadlessAppContext, query| {
                cx.update_window(owner, |root, window, cx| {
                    let settings = root.downcast::<SettingsWindow>().unwrap();
                    let search = settings.read(cx).search.read(cx);
                    assert!(search.focus_handle(cx).is_focused(window));
                    assert_eq!(search.text(), query);
                })
                .unwrap();
            };
            mira_ui::press_keys(cx, owner, &["cmd-f", "c", "o", "l", "d", "end"]);
            mira_ui::press_keys(cx, owner, &["cmd-f", "f", "o", "n", "t"]);
            assert_query(cx, "font");

            cx.update(|cx| cx.dispatch_action(&Find));
            cx.run_until_parked();
            mira_ui::press_keys(cx, owner, &["c", "o", "l", "o", "r"]);
            assert_query(cx, "color");
        },
    );
}

#[test]
fn snapshot_settings_window() {
    let edited = Settings {
        appearance: Appearance::System,
        colors: Colors {
            light: BTreeMap::from([(ColorToken::Accent, Hex(parse_hex("#2563EB").unwrap()))]),
            dark: BTreeMap::from([
                (ColorToken::Accent, Hex(parse_hex("#3B82F6").unwrap())),
                (ColorToken::Background, Hex(parse_hex("#101830").unwrap())),
            ]),
        },
        shortcuts: Overrides::from([
            (Shortcut::StartStopScript, Some("cmd-b".into())),
            (Shortcut::Bank, Some("cmd-j".into())),
            (Shortcut::Packets, None),
        ]),
        ..Settings::default()
    };
    for (name, height, pane, settings, query) in [
        (
            "settings",
            SETTINGS_HEIGHT,
            Pane::General,
            Settings::default(),
            "",
        ),
        (
            "settings-labs",
            SETTINGS_HEIGHT,
            Pane::Labs,
            Settings::default(),
            "",
        ),
        (
            "settings-confirmations",
            SETTINGS_MIN_HEIGHT,
            Pane::General,
            Settings::default(),
            "",
        ),
        (
            "settings-appearance",
            980.0,
            Pane::Appearance,
            edited.clone(),
            "",
        ),
        (
            "settings-appearance-light",
            SETTINGS_HEIGHT,
            Pane::Appearance,
            Settings {
                appearance: Appearance::Light,
                ..Settings::default()
            },
            "",
        ),
        (
            "settings-shortcuts",
            1300.0,
            Pane::Shortcuts,
            edited.clone(),
            "",
        ),
        (
            "settings-shortcuts-scrolled",
            SETTINGS_HEIGHT,
            Pane::Shortcuts,
            Settings::default(),
            "",
        ),
        (
            "settings-window-shortcuts",
            440.0,
            Pane::Shortcuts,
            edited.clone(),
            "Windows",
        ),
        (
            "settings-reset",
            SETTINGS_HEIGHT,
            Pane::Appearance,
            edited.clone(),
            "",
        ),
        (
            "settings-min",
            SETTINGS_MIN_HEIGHT,
            Pane::Appearance,
            Settings::default(),
            "",
        ),
        (
            "settings-nightly",
            SETTINGS_HEIGHT,
            Pane::General,
            Settings {
                update_channel: Some(Channel::Nightly),
                ..Settings::default()
            },
            "channel",
        ),
        (
            "settings-search",
            SETTINGS_HEIGHT,
            Pane::General,
            edited,
            "color",
        ),
    ] {
        let keys: &[&str] = if name == "settings-confirmations" {
            &["tab", "tab", "tab", "tab", "space"]
        } else {
            &[]
        };
        mira_ui::snapshot_after(
            name,
            size(
                px(
                    if matches!(name, "settings-min" | "settings-confirmations") {
                        SETTINGS_MIN_WIDTH
                    } else {
                        SETTINGS_WIDTH
                    },
                ),
                px(height),
            ),
            keys,
            move |window, cx| {
                settings::preview(PathBuf::new(), settings.clone(), cx);
                if pane == Pane::Labs {
                    settings::set_available_labs(&[settings::Lab::LiteTabs], cx);
                }
                packages::init(
                    std::env::temp_dir().join("mira-settings-snapshot-packages"),
                    std::env::temp_dir().join("mira-settings-snapshot-skua"),
                    std::env::temp_dir().join("mira-settings-snapshot-token"),
                    cx,
                );
                cx.new(|cx| {
                    let mut settings = SettingsWindow::new(cx);
                    settings.pane = pane;
                    settings.advanced =
                        pane == Pane::Appearance && name != "settings-appearance-light";
                    settings.resetting = (name == "settings-reset").then_some(pane);
                    if name == "settings-shortcuts-scrolled" {
                        settings.page_scrolls[pane as usize].set_offset(point(px(0.0), px(-40.0)));
                    }
                    if !query.is_empty() {
                        settings
                            .search
                            .update(cx, |search, cx| search.set_text(query, cx));
                    }
                    window.focus(&settings.focus, cx);
                    settings
                })
            },
        );
    }
}

#[test]
fn snapshot_quit_overlay() {
    let dir = crate::test_support::scratch("quit-overlay-snapshots");
    for (name, mode) in [
        ("quit-hold", QuitShortcut::Hold),
        ("quit-double-press", QuitShortcut::DoublePress),
    ] {
        mira_ui::snapshot_with(
            name,
            size(px(SETTINGS_WIDTH), px(SETTINGS_MIN_HEIGHT)),
            |window, cx| {
                settings::preview(
                    dir.join("settings.json"),
                    Settings {
                        quit_shortcut: mode,
                        ..Settings::default()
                    },
                    cx,
                );
                packages::init(
                    dir.join("packages"),
                    dir.join("skua"),
                    dir.join("token"),
                    cx,
                );
                cx.new(|cx| {
                    let settings = SettingsWindow::new(cx);
                    window.focus(&settings.focus, cx);
                    settings
                })
            },
            |cx, _| cx.update(crate::windows::quit::tests::press_quit_shortcut),
        );
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn snapshot_settings_with_large_text_in_another_font() {
    let settings = Settings {
        font: Some("Georgia".into()),
        text_size: FontSize(16),
        mono_size: FontSize(13),
        ..Settings::default()
    };
    let themed = settings.clone();
    mira_ui::snapshot_with(
        "settings-text",
        size(px(SETTINGS_WIDTH), px(900.0)),
        move |window, cx| {
            settings::preview(PathBuf::new(), settings.clone(), cx);
            packages::init(
                std::env::temp_dir().join("mira-settings-snapshot-packages"),
                std::env::temp_dir().join("mira-settings-snapshot-skua"),
                std::env::temp_dir().join("mira-settings-snapshot-token"),
                cx,
            );
            cx.new(|cx| {
                let mut settings = SettingsWindow::new(cx);
                settings.pane = Pane::Appearance;
                settings.advanced = true;
                window.focus(&settings.focus, cx);
                settings
            })
        },
        move |cx, _| {
            cx.update(|cx| {
                let dark = cx.theme().dark_mode;
                let variant = if dark { Variant::Dark } else { Variant::Light };
                cx.set_global(themed.theme(variant));
            });
        },
    );
}

#[gpui::test]
fn computer_use_redact_hides_the_pairing_link(cx: &mut gpui::TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    cx.update(|cx| {
        mira_ui::init(cx);
        settings::preview(
            dir.path().join("settings.json"),
            Settings {
                remote_access: true,
                tailscale: true,
                ..Default::default()
            },
            cx,
        );
        packages::init(
            dir.path().join("packages"),
            dir.path().join("skua"),
            dir.path().join("token"),
            cx,
        );
        remote::fake(
            dir.path(),
            &[],
            Some(remote::Reach::Connected(
                "https://fixture.example.ts.net:8443".into(),
            )),
            None,
            cx,
        );
    });
    let (view, cx) = cx.add_window_view(|window, cx| {
        window.activate_window();
        SettingsWindow::new(cx)
    });
    cx.simulate_accessibility_activation();
    cx.run_until_parked();
    let tree = accessibility_tree(cx);
    let redact = tree["nodes"]
        .as_object()
        .unwrap()
        .values()
        .find(|node| node["aria"]["label"] == "Redact")
        .unwrap();
    cx.update(|window, cx| {
        window.simulate_a11y_action(
            gpui::accesskit::ActionRequest {
                action: gpui::AccessibleAction::Click,
                target_tree: gpui::accesskit::TreeId::ROOT,
                target_node: gpui::accesskit::NodeId(
                    redact["accesskit_id"].as_str().unwrap().parse().unwrap(),
                ),
                data: None,
            },
            cx,
        )
    });
    cx.run_until_parked();
    let link = view.update(cx, |this, cx| {
        assert!(settings::redact(cx));
        this.show(Pane::Remote, cx);
        this.pair(remote::invite_over_tailscale(cx), cx);
        this.pairing.as_ref().unwrap().invite.link.to_string()
    });
    let output = screen(cx);
    assert!(output.contains(PAIR_ANOTHER_DEVICE));
    assert!(!output.contains(&link));
    assert!(!output.contains("fixture.example.ts.net"));
}
