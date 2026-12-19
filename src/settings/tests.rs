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
        fs::remove_file(&path).unwrap();

        replace_script_folder(usb, usb.into(), cx);
        assert_eq!(script_folders(cx), [usb, other]);
        assert!(!path.exists());

        replace_script_folder(usb, moved.into(), cx);
        assert_eq!(script_folders(cx), [moved, other]);

        replace_script_folder(moved, other.into(), cx);
        assert_eq!(script_folders(cx), [other]);
        assert_eq!(Settings::load(&path).unwrap().script_folders, [other]);
    });
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn settings_default_to_the_system_appearance_and_arrow_cursors_and_survive_restarts() {
    let mut random = [0; 8];
    getrandom::getrandom(&mut random).unwrap();
    let path = std::env::temp_dir().join(format!(
        "mira-settings-{:x}.json",
        u64::from_ne_bytes(random)
    ));
    assert_eq!(Settings::load(&path).unwrap(), Settings::default());
    assert_eq!(Settings::default().appearance, Appearance::System);
    assert!(!Settings::default().pointer_cursors);
    assert!(!Settings::default().font_smoothing);
    assert_eq!(Settings::default().start, Start::Client);
    assert_eq!(Settings::default().quit_shortcut, QuitShortcut::Hold);
    assert!(!Settings::default().skip_close_confirmation);
    assert!(!Settings::default().hide_sidebar);
    assert!(!Settings::default().skip_update_checks);
    assert!(!Settings::default().separate_aqw_settings);
    assert!(!Settings::default().remote_access);
    assert!(!Settings::default().tailscale);
    let chosen = Settings {
        start: Start::Manager,
        quit_shortcut: QuitShortcut::DoublePress,
        skip_close_confirmation: true,
        hide_sidebar: true,
        tab_rows: TabRows::default()
            .moved(TabFact::Time, TabLine::Name, 0)
            .moved(TabFact::Server, TabLine::Third, 0),
        tab_height: TabHeight::Same,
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
        hidden_recent_scripts: vec![PathBuf::from("/Volumes/USB/bots/old.ts")],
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
        shortcuts: Overrides::from([(Shortcut::Bank, None)]),
    };
    chosen.save(&path).unwrap();
    assert_eq!(Settings::load(&path).unwrap(), chosen);
    let saved: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    assert_eq!(saved["quitShortcut"], "doublePress");
    assert_eq!(saved["colors"]["dark"]["accent"], "#3B82F6");
    assert_eq!(saved["textSize"], 15);
    assert_eq!(saved["separateAqwSettings"], true);
    assert_eq!(saved["collapsedSources"]["folders"], true);
    assert_eq!(saved["player"]["smoothMotion"], true);
    assert_eq!(saved["remoteAccess"], true);
    assert_eq!(saved["tailscale"], true);
    assert_eq!(saved["extras"]["chatRecall"], true);
    assert_eq!(saved["extras"]["copyMenus"], false);
    assert_eq!(saved["updateChannel"], "nightly");
    Settings {
        start: Start::Manager,
        ..Settings::default()
    }
    .save(&path)
    .unwrap();
    assert_eq!(
        Settings::load(&path).unwrap().update_channel,
        None,
        "saving another setting leaves the channel following the running build"
    );
    assert_eq!(
        serde_json::from_str::<Settings>(r#"{"textSize":40}"#)
            .unwrap()
            .text_size,
        FontSize(16),
        "a size outside the offered range is clamped instead of discarding the file"
    );
    let theme = chosen.theme(Variant::Dark);
    assert_eq!(theme.font_family.as_ref(), "Menlo");
    assert_eq!(theme.mono_family.as_ref(), "Courier");
    assert_eq!(theme.typography.mono, px(12.0));
    assert_eq!(TextSize::parse("16"), Some(FontSize(16)));
    assert_eq!(TextSize::parse("17"), None);
    assert_eq!(TextSize::parse(""), None);
    assert_eq!(theme.typography.body, px(15.0));
    fs::write(&path, r#"{"appearance":"light"}"#).unwrap();
    assert_eq!(
        Settings::load(&path).unwrap(),
        Settings {
            appearance: Appearance::Light,
            ..Settings::default()
        }
    );
    fs::remove_file(path).unwrap();
}

#[test]
fn a_tab_layout_keeps_every_fact_once_in_the_order_it_was_dropped() {
    use TabFact::{Activity, Queue, Script, Server, Status, Time};
    use TabLine::{Hidden, Name, Second, Third};
    let on = |rows: TabRows, line| rows.on(line).collect::<Vec<_>>();
    let rows = TabRows::default();
    assert_eq!(on(rows, Name), [Status]);
    assert_eq!(on(rows, Second), [Script, Time]);
    assert_eq!(on(rows, Hidden), [Server, Queue]);
    assert_eq!(on(rows, Third), [Activity]);
    assert_eq!(rows.below_name().collect::<Vec<_>>(), [Second, Third]);

    let moved = rows.moved(Server, Second, 1).moved(Status, Third, 0);
    assert_eq!(on(moved, Name), []);
    assert_eq!(on(moved, Second), [Script, Server, Time]);
    assert_eq!(on(moved, Third), [Status, Activity]);
    assert_eq!(moved.below_name().collect::<Vec<_>>(), [Second, Third]);
    assert_eq!(
        on(moved.moved(Time, Second, 0), Second),
        [Time, Script, Server]
    );
    assert_eq!(
        moved.moved(Script, Name, 0),
        moved,
        "the name line has no room"
    );
    assert_eq!(
        rows.moved(Status, Third, 0).moved(Status, Name, 0),
        rows,
        "a fact put back leaves the layout it started from"
    );

    let saved = serde_json::to_string(&moved).unwrap();
    assert_eq!(serde_json::from_str::<TabRows>(&saved).unwrap(), moved);
    let partial: TabRows =
        serde_json::from_str(r#"[["time","name"],["script","name"],["time","third"]]"#).unwrap();
    assert_eq!(on(partial, Name), [Time, Status]);
    assert_eq!(on(partial, Second), [Script]);
    assert_eq!(on(partial, Hidden), [Activity, Server, Queue]);
    assert_eq!(on(partial, Third), []);
    assert_eq!(
        rows.without_activity().below_name().collect::<Vec<_>>(),
        [Second]
    );
    assert_eq!(
        moved.without_activity().below_name().collect::<Vec<_>>(),
        [Second, Third]
    );
}

#[test]
fn older_tab_layouts_load_without_writing_new_facts_to_the_old_key() {
    use TabFact::{Queue, Script, Server, Status, Time};
    use TabLine::{Hidden, Name, Second};
    let previous = vec![
        (Status, Name),
        (Script, Second),
        (Time, Second),
        (Server, Hidden),
        (Queue, Hidden),
    ];
    let saved = serde_json::json!({"tabRows": previous, "hideSidebar": true});
    let settings: Settings = serde_json::from_value(saved).unwrap();
    assert_eq!(settings.tab_rows, TabRows::default());
    let saved = serde_json::to_value(settings).unwrap();
    assert!(
        saved.get("tabRows").is_none(),
        "older clients reject the new fact"
    );
    assert_eq!(saved["hideSidebar"], true);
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

#[test]
fn opening_writes_the_full_settings_and_moves_an_unreadable_file_aside() {
    let folder = crate::test_support::scratch("settings-open");
    let path = folder.join("settings.json");
    assert_eq!(
        PreferencesStore::open(path.clone(), |_, _| {}).settings,
        Settings::default()
    );
    let written: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    assert_eq!(
        written["shortcuts"].as_object().unwrap().len(),
        Shortcut::ALL.len()
    );
    assert_eq!(written["shortcuts"]["loadScript"], "cmd-o");

    fs::write(&path, r#"{"appearance":"dark"}"#).unwrap();
    PreferencesStore::open(path.clone(), |_, _| {});
    let written: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    assert_eq!(written["appearance"], "dark");
    assert_eq!(written["shortcuts"]["bank"], "cmd-b");

    fs::write(&path, "{ not json").unwrap();
    assert_eq!(
        PreferencesStore::open(path.clone(), |_, _| {}).settings,
        Settings::default()
    );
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
        assert_eq!(fs::read_to_string(&path).unwrap(), original);

        set_sidebar(false, cx);
        assert!(Settings::load(&path).unwrap().hide_sidebar);
        assert!(data_file::backed_up(&folder, original));
    });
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
    cx.update(|cx| {
        init(path.clone(), cx);
        assert_eq!(fs::read_to_string(&path).unwrap(), original);
        fs::set_permissions(&folder, fs::Permissions::from_mode(0o755)).unwrap();
        set_sidebar(true, cx);
    });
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
        fs::remove_file(&path).unwrap();
        fs::create_dir(&path).unwrap();
        set_appearance(Appearance::Dark, cx);
        set_appearance(Appearance::Light, cx);

        assert_eq!(get(cx).appearance, Appearance::Light);
        assert_eq!(cx.global::<Changes>().0, 2);
        assert!(path.is_dir());

        fs::remove_dir(&path).unwrap();
        set_appearance(Appearance::Light, cx);
        let saved = Settings::load(&path).unwrap();

        assert_eq!(saved.appearance, Appearance::Light);
        assert_eq!(cx.global::<Changes>().0, 2);

        fs::remove_file(&path).unwrap();
        set_appearance(Appearance::Light, cx);
        assert!(!path.exists());
        assert_eq!(cx.global::<Changes>().0, 2);
    });
    fs::remove_dir_all(folder).unwrap();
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
        set_tab_rows(TabRows::default(), cx);
        reset_tab_layout(cx);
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
    let clients = ChangeImpact::CLIENTS;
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
        |cx| set_tab_rows(TabRows::default().without_activity(), cx),
        clients,
        false,
    );
    check(|cx| set_tab_height(TabHeight::Same, cx), clients, false);
    check(reset_tab_layout, clients, false);
    fs::remove_dir_all(dir).unwrap();
}
