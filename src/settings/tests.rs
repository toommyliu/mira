use super::theme::{Colors, FontSize, Hex, TextSize, Variant};
use super::*;
use gpui::px;
use mira_ui::{
    ColorToken, Theme,
    theme::{parse_hex, to_hex},
};
use std::{collections::BTreeMap, fs};

#[gpui::test]
fn locating_a_script_folder_keeps_its_place_without_duplicates(cx: &mut gpui::TestAppContext) {
    let dir = crate::test_support::scratch("locate-script-folder");
    let path = dir.join("settings.json");
    let usb = Path::new("/Volumes/USB/bots");
    let moved = Path::new("/Volumes/Backup/bots");
    let other = Path::new("/Users/me/scripts");
    cx.update(|cx| {
        init(path.clone(), cx);
        add_script_folder(usb.into(), cx);
        add_script_folder(other.into(), cx);
    });
    cx.run_until_parked();
    fs::remove_file(&path).unwrap();
    cx.update(|cx| {
        replace_script_folder(usb, usb.into(), cx);
        assert_eq!(script_folders(cx), [usb, other]);
    });
    cx.run_until_parked();
    assert!(!path.exists());
    cx.update(|cx| {
        replace_script_folder(usb, moved.into(), cx);
        assert_eq!(script_folders(cx), [moved, other]);

        replace_script_folder(moved, other.into(), cx);
        assert_eq!(script_folders(cx), [other]);
    });
    cx.run_until_parked();
    assert_eq!(Settings::load(&path).unwrap().script_folders, [other]);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn settings_default_to_the_system_appearance_and_arrow_cursors_and_survive_restarts() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("settings.json");
    assert_eq!(Settings::load(&path).unwrap(), Settings::default());
    assert_eq!(Settings::default().appearance, Appearance::System);
    assert!(!Settings::default().pointer_cursors);
    assert!(!Settings::default().font_smoothing);
    assert_eq!(Settings::default().start, Start::Client);
    assert!(!Settings::default().restart_scripts_at_launch);
    assert_eq!(Settings::default().quit_shortcut, QuitShortcut::Hold);
    assert!(!Settings::default().skip_close_confirmation);
    assert!(!Settings::default().hide_sidebar);
    assert!(!Settings::default().hide_manager_sidebar);
    assert!(!Settings::default().skip_update_checks);
    assert!(!Settings::default().separate_aqw_settings);
    assert!(!Settings::default().remote_access);
    assert!(!Settings::default().tailscale);
    assert!(!Settings::default().redact);
    let chosen = Settings {
        start: Start::Manager,
        restart_scripts_at_launch: true,
        quit_shortcut: QuitShortcut::DoublePress,
        skip_close_confirmation: true,
        hide_sidebar: true,
        sidebar_width: SidebarWidth::new(px(264.0)),
        hide_manager_sidebar: true,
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
        skip_shop_warning: true,
        skip_update_checks: true,
        update_channel: Some(Channel::Nightly),
        separate_aqw_settings: true,
        lite_tabs: true,
        start_replacements: true,
        collapsed_sources: CollapsedSources {
            folders: true,
            packages: false,
        },
        player: Player {
            smooth_motion: true,
            performance_stats: false,
        },
        remote_access: true,
        tailscale: true,
        extras: Extras {
            chat_recall: true,
            ..Extras::default()
        },
        redact: true,
        shortcuts: Overrides::from([(Shortcut::Bank, None)]),
    };
    chosen.save(&path).unwrap();
    assert_eq!(Settings::load(&path).unwrap(), chosen);
    let saved: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    assert_eq!(saved["quitShortcut"], "doublePress");
    assert_eq!(saved["colors"]["dark"]["accent"], "#3B82F6");
    assert_eq!(saved["textSize"], 15);
    assert_eq!(saved["separateAqwSettings"], true);
    assert_eq!(saved["headlessTabs"], true);
    assert_eq!(saved["collapsedSources"]["folders"], true);
    assert_eq!(saved["player"]["smoothMotion"], true);
    assert_eq!(saved["remoteAccess"], true);
    assert_eq!(saved["tailscale"], true);
    assert_eq!(saved["redact"], true);
    assert_eq!(saved["extras"]["chatRecall"], true);
    assert_eq!(saved["extras"]["copyMenus"], false);
    assert_eq!(saved["updateChannel"], "nightly");
    for (saved, expected) in [("40", 16), ("300", 16), ("-1", 11), ("13.5", 14)] {
        let settings: Settings =
            serde_json::from_str(&format!(r#"{{"appearance":"dark","textSize":{saved}}}"#))
                .unwrap();
        assert_eq!(settings.text_size, FontSize(expected));
        assert_eq!(settings.appearance, Appearance::Dark);
    }
    for (saved, width) in [("90", 176.0), ("9000", 400.0)] {
        assert_eq!(
            serde_json::from_str::<Settings>(&format!(r#"{{"sidebarWidth":{saved}}}"#))
                .unwrap()
                .sidebar_width
                .pixels(),
            px(width),
            "a sidebar width outside the range is clamped instead of discarding the file"
        );
    }
    let theme = chosen.theme(Variant::Dark);
    assert_eq!(theme.font_family.as_ref(), "Menlo");
    assert_eq!(theme.mono_family.as_ref(), "Courier");
    assert_eq!(theme.typography.mono, px(12.0));
    assert_eq!(TextSize::parse("16"), Some(FontSize(16)));
    assert_eq!(TextSize::parse("17"), None);
    assert_eq!(TextSize::parse(""), None);
    assert_eq!(theme.typography.body, px(15.0));
}

#[test]
fn a_custom_color_paints_only_its_variant_and_picking_the_default_clears_it() {
    let blue = parse_hex("#1D4ED8").unwrap();
    let mut settings = Settings::default();
    settings.set_color(Variant::Dark, ColorToken::Accent, blue);
    assert_eq!(to_hex(settings.theme(Variant::Dark).primary), "#1D4ED8");
    assert_eq!(
        to_hex(settings.theme(Variant::Dark).primary_foreground),
        "#FAFAFA"
    );
    assert_eq!(
        to_hex(settings.theme(Variant::Light).primary),
        to_hex(Theme::light().primary)
    );
    settings.set_color(Variant::Dark, ColorToken::Accent, Theme::dark().primary);
    assert_eq!(settings.colors, Colors::default());
    let navy = parse_hex("#101830").unwrap();
    settings.set_color(Variant::Dark, ColorToken::Background, navy);
    let card = settings.theme(Variant::Dark).card;
    settings.set_color(Variant::Dark, ColorToken::Card, card);
    assert_eq!(
        settings.colors.dark.keys().collect::<Vec<_>>(),
        [&ColorToken::Background],
        "a card that matches what the background derives isn't an override"
    );
    assert!(serde_json::from_str::<Settings>(r#"{"colors":{"dark":{"primary":"blue"}}}"#).is_err());
    let saved: Settings =
        serde_json::from_str(r##"{"colors":{"dark":{"sidebar":"#101010"}}}"##).unwrap();
    assert_eq!(
        saved.colors.dark.keys().collect::<Vec<_>>(),
        [&ColorToken::Frame]
    );
}

#[gpui::test]
fn opening_writes_the_full_settings_and_moves_an_unreadable_file_aside(
    cx: &mut gpui::TestAppContext,
) {
    let folder = crate::test_support::scratch("settings-open");
    let path = folder.join("settings.json");
    let open = |cx: &mut gpui::TestAppContext| {
        cx.update(|cx| init(path.clone(), cx));
        cx.run_until_parked();
    };
    open(cx);
    cx.read(|cx| assert_eq!(get(cx), &Settings::default()));
    let written: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    assert_eq!(
        written["shortcuts"].as_object().unwrap().len(),
        Shortcut::ALL.len()
    );
    assert_eq!(written["shortcuts"]["loadScript"], "cmd-o");

    fs::write(&path, r#"{"appearance":"dark"}"#).unwrap();
    open(cx);
    let written: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    assert_eq!(written["appearance"], "dark");
    assert_eq!(written["shortcuts"]["bank"], "cmd-b");

    fs::write(&path, "{ not json").unwrap();
    open(cx);
    cx.read(|cx| assert_eq!(get(cx), &Settings::default()));
    assert!(data_file::backed_up(&folder, "{ not json"));
    assert_eq!(Settings::load(&path).unwrap(), Settings::default());
    fs::remove_dir_all(folder).unwrap();
}

#[gpui::test]
fn a_no_op_after_startup_preserves_settings_that_could_not_be_read_or_backed_up(
    cx: &mut gpui::TestAppContext,
) {
    use std::os::unix::fs::PermissionsExt as _;

    let folder = crate::test_support::scratch("settings-unreadable");
    let path = folder.join("settings.json");
    let original = r#"{"appearance":"dark"}"#;
    fs::write(&path, original).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o000)).unwrap();
    fs::set_permissions(&folder, fs::Permissions::from_mode(0o555)).unwrap();
    cx.update(|cx| {
        init(path.clone(), cx);
        fs::set_permissions(&folder, fs::Permissions::from_mode(0o755)).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        set_sidebar(true, cx);
    });
    cx.run_until_parked();
    assert_eq!(fs::read_to_string(&path).unwrap(), original);
    cx.update(|cx| set_sidebar(false, cx));
    cx.run_until_parked();
    assert!(Settings::load(&path).unwrap().hide_sidebar);
    assert!(data_file::backed_up(&folder, original));
    fs::remove_dir_all(folder).unwrap();
}

#[gpui::test]
fn a_failed_startup_write_retries_the_loaded_settings(cx: &mut gpui::TestAppContext) {
    use std::os::unix::fs::PermissionsExt as _;

    struct Restore(PathBuf);
    impl Drop for Restore {
        fn drop(&mut self) {
            let _ = fs::set_permissions(&self.0, fs::Permissions::from_mode(0o755));
        }
    }

    let folder = crate::test_support::scratch("settings-rewrite");
    let path = folder.join("settings.json");
    let original = r#"{"appearance":"dark"}"#;
    fs::write(&path, original).unwrap();
    let _restore = Restore(folder.clone());
    fs::set_permissions(&folder, fs::Permissions::from_mode(0o555)).unwrap();
    cx.update(|cx| init(path.clone(), cx));
    cx.run_until_parked();
    assert!(matches!(cx.read(save_state), SaveState::Failed(_)));
    assert_eq!(fs::read_to_string(&path).unwrap(), original);
    fs::set_permissions(&folder, fs::Permissions::from_mode(0o755)).unwrap();
    cx.update(|cx| set_sidebar(true, cx));
    cx.run_until_parked();
    assert_eq!(cx.read(save_state), SaveState::Saved);
    let saved: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    assert_eq!(saved["appearance"], "dark");
    assert_eq!(saved["shortcuts"]["bank"], "cmd-b");
    fs::remove_dir_all(folder).unwrap();
}

#[gpui::test]
fn retrying_unsaved_settings_does_not_reapply_them(cx: &mut gpui::TestAppContext) {
    struct Changes(usize);
    impl Global for Changes {}

    let folder = crate::test_support::scratch("settings-retry");
    let path = folder.join("settings.json");
    cx.update(|cx| {
        cx.set_global(Changes(0));
        load(path.clone(), |_, cx| cx.global_mut::<Changes>().0 += 1, cx);
    });
    cx.run_until_parked();
    let lock = data_file::block_replacement(&path);
    cx.update(|cx| {
        set_appearance(Appearance::Dark, cx);
        set_appearance(Appearance::Light, cx);
        assert_eq!(save_state(cx), SaveState::Pending);
        assert_eq!(get(cx).appearance, Appearance::Light);
        assert_eq!(cx.global::<Changes>().0, 2);
    });
    cx.run_until_parked();
    assert!(matches!(cx.read(save_state), SaveState::Failed(_)));
    assert_eq!(
        Settings::load(&path).unwrap().appearance,
        Appearance::System
    );
    drop(lock);
    cx.update(|cx| retry(cx));
    cx.run_until_parked();
    assert_eq!(cx.read(save_state), SaveState::Saved);
    assert_eq!(Settings::load(&path).unwrap().appearance, Appearance::Light);
    fs::remove_file(&path).unwrap();
    cx.update(|cx| set_appearance(Appearance::Light, cx));
    cx.run_until_parked();
    assert!(!path.exists());
    assert_eq!(cx.read(|cx| cx.global::<Changes>().0), 2);
    fs::remove_dir_all(folder).unwrap();
}

#[gpui::test]
fn a_late_retry_result_cannot_clear_a_newer_failure(cx: &mut gpui::TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("settings.json");
    cx.update(|cx| init(path.clone(), cx));
    cx.run_until_parked();
    let lock = data_file::block_replacement(&path);
    cx.update(|cx| set_sidebar(false, cx));
    cx.run_until_parked();
    drop(lock);

    // Finish the retry on disk but leave its acknowledgement waiting on the UI thread.
    cx.read(retry);
    while cx.dispatcher.tick(true) {}
    assert!(Settings::load(&path).unwrap().hide_sidebar);
    let lock = data_file::block_replacement(&path);
    cx.update(|cx| set_appearance(Appearance::Dark, cx));
    cx.run_until_parked();
    assert!(matches!(cx.read(save_state), SaveState::Failed(_)));
    drop(lock);

    cx.update(|cx| {
        retry(cx);
        set_sidebar(true, cx);
        retry(cx);
    });
    cx.run_until_parked();
    assert_eq!(cx.read(save_state), SaveState::Saved);
    let saved = Settings::load(&path).unwrap();
    assert_eq!(saved.appearance, Appearance::Dark);
    assert!(!saved.hide_sidebar);
}

#[gpui::test]
fn quit_saves_the_last_edit_even_before_the_first_write_finishes(cx: &mut gpui::TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("settings.json");
    cx.update(|cx| {
        init(path.clone(), cx);
        set_sidebar(false, cx);
        set_appearance(Appearance::Dark, cx);
        set_sidebar(true, cx);
    });
    cx.quit();
    let saved = Settings::load(&path).unwrap();
    assert!(!saved.hide_sidebar);
    assert_eq!(saved.appearance, Appearance::Dark);
}

#[derive(Default)]
struct Effects {
    changes: Vec<ChangeImpact>,
    themes: usize,
}

impl Global for Effects {}

struct OtherWindow(std::rc::Rc<std::cell::Cell<usize>>);

impl gpui::Render for OtherWindow {
    fn render(&mut self, _: &mut Window, _: &mut gpui::Context<Self>) -> impl gpui::IntoElement {
        self.0.set(self.0.get() + 1);
        gpui::div()
    }
}

#[gpui::test]
fn edits_only_refresh_their_consumers(cx: &mut gpui::TestAppContext) {
    let dir = crate::test_support::scratch("preference-effects");
    let path = dir.join("settings.json");
    cx.update(|cx| {
        load(
            path.clone(),
            |impact, cx| cx.global_mut::<Effects>().changes.push(impact),
            cx,
        );
        cx.set_global(Effects::default());
        cx.observe_global::<Theme>(|cx| cx.global_mut::<Effects>().themes += 1)
            .detach();
    });
    let renders = std::rc::Rc::new(std::cell::Cell::new(0));
    cx.add_window(|_, _| OtherWindow(renders.clone()));
    cx.run_until_parked();
    let initial = renders.get();
    let local_edits = |cx: &mut App| {
        set_confirm_close(false, cx);
        set_sidebar(false, cx);
        add_script_folder("/scripts".into(), cx);
        set_start_replacements(true, cx);
        change_player(cx, |p| p.smooth_motion = true);
        set_extras(
            Extras {
                chat_recall: true,
                ..Extras::default()
            },
            cx,
        );
    };
    cx.update(local_edits);
    cx.run_until_parked();
    let saved = Settings::load(&path).unwrap();
    assert!(saved.skip_close_confirmation && saved.hide_sidebar && saved.start_replacements);
    assert!(saved.player.smooth_motion && saved.extras.chat_recall);
    assert_eq!(saved.script_folders, [Path::new("/scripts")]);
    assert_eq!(renders.get(), initial);
    cx.update(|cx| {
        let effects = std::mem::take(cx.global_mut::<Effects>());
        assert_eq!(effects.changes, [ChangeImpact::SETTINGS_WINDOW]);
        assert_eq!(effects.themes, 0);
    });
    fs::remove_file(&path).unwrap();
    cx.update(|cx| {
        local_edits(cx);
        set_appearance(Appearance::System, cx);
        set_shortcuts(Overrides::new(), cx);
        reset_appearance(cx);
    });
    cx.run_until_parked();
    assert!(!path.exists());
    assert_eq!(renders.get(), initial);
    cx.update(|cx| {
        let effects = std::mem::take(cx.global_mut::<Effects>());
        assert!(effects.changes.is_empty());
        assert_eq!(effects.themes, 0);
    });

    let check = |edit: fn(&mut App), expected: ChangeImpact, redraws: bool| {
        let before = renders.get();
        cx.update(edit);
        cx.run_until_parked();
        let effects = cx.update(|cx| std::mem::take(cx.global_mut::<Effects>()));
        assert_eq!(effects.changes, [expected]);
        assert_eq!(effects.themes, usize::from(expected.theme));
        if redraws {
            assert!(renders.get() > before, "{expected:?}");
        } else {
            assert_eq!(renders.get(), before, "{expected:?}");
        }
    };
    let theme = ChangeImpact::THEME;
    let mode = ChangeImpact::APPEARANCE;
    let smoothing = ChangeImpact::SMOOTHING;
    let shortcuts = ChangeImpact::SHORTCUTS;
    let settings_only = ChangeImpact::SETTINGS_WINDOW;

    check(
        |cx| set_color(Variant::Dark, ColorToken::Accent, parse_hex("#123456"), cx),
        settings_only,
        false,
    );
    check(reset_appearance, settings_only, false);
    check(
        |cx| set_color(Variant::Light, ColorToken::Accent, parse_hex("#123456"), cx),
        theme,
        true,
    );
    check(reset_appearance, theme, true);
    check(|cx| set_appearance(Appearance::Dark, cx), mode, true);
    check(|cx| set_pointer_cursors(true, cx), theme, true);
    check(|cx| set_font(Some("Georgia".into()), cx), theme, true);
    check(|cx| set_mono_font(Some("Menlo".into()), cx), theme, true);
    check(|cx| set_text_size(FontSize(15), cx), theme, true);
    check(|cx| set_mono_size(FontSize(13), cx), theme, true);
    check(
        |cx| set_color(Variant::Dark, ColorToken::Accent, parse_hex("#123456"), cx),
        theme,
        true,
    );
    check(
        |cx| set_color(Variant::Light, ColorToken::Accent, parse_hex("#654321"), cx),
        settings_only,
        false,
    );
    check(|cx| set_font_smoothing(true, cx), smoothing, true);
    check(
        reset_appearance,
        ChangeImpact {
            font_smoothing: true,
            ..mode
        },
        true,
    );
    check(|cx| set_font_smoothing(true, cx), smoothing, true);
    check(reset_appearance, smoothing, true);
    check(
        |cx| set_shortcuts(Overrides::from([(Shortcut::Bank, None)]), cx),
        shortcuts,
        true,
    );
    check(
        |cx| {
            assert!(set_redact(true, cx));
            assert!(!set_redact(true, cx));
        },
        ChangeImpact::REDACT,
        true,
    );
    assert!(Settings::load(&path).unwrap().redact);
    fs::remove_dir_all(dir).unwrap();
}
