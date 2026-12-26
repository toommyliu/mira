use super::*;

#[gpui::test]
fn uninstalling_skua_from_core_bots_returns_to_the_library(cx: &mut gpui::TestAppContext) {
    let temp = tempfile::tempdir().unwrap();
    let skua = temp.path().join("skua/Scripts");
    fs::create_dir_all(&skua).unwrap();
    fs::write(skua.join(crate::packages::RECEIPT), SKUA_RECEIPT).unwrap();
    fs::write(skua.join("scripts.json"), "[]").unwrap();
    let (window, cx) = open_skua(temp.path(), &skua.join("CoreBots.cs"), cx);
    assert!(enabled("Check for updates", cx));
    window.update(cx, |window, cx| window.set_page(Page::CoreBots, cx));
    cx.run_until_parked();
    let dialogs = window.read_with(cx, |window, _| {
        assert_eq!(window.page, Page::CoreBots);
        window.package_dialogs.clone()
    });
    fs::remove_dir_all(skua).unwrap();
    dialogs.update(cx, |_, cx| cx.emit(PackageEvent::Changed));
    cx.run_until_parked();
    assert_eq!(
        window.read_with(cx, |window, _| window.page.clone()),
        Page::Library(None)
    );
    assert!(!tree(cx).to_string().contains("Check for updates"));
}

#[gpui::test]
fn an_empty_package_keeps_the_library_actions_and_its_own_message(cx: &mut gpui::TestAppContext) {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("packages/dailies");
    fs::create_dir_all(&root).unwrap();
    fs::write(root.join("package.json"), r#"{"name":"Dailies","mira":{}}"#).unwrap();
    let (window, cx) = open_skua(temp.path(), &root.join("missing.ts"), cx);
    assert!(tree(cx).to_string().contains("No scripts yet"));
    assert!(enabled("Show in Finder", cx));
    window.update(cx, |window, cx| {
        window.set_page(Page::Library(Some(root)), cx)
    });
    cx.run_until_parked();
    assert!(tree(cx).to_string().contains("No scripts here"));
}

#[gpui::test]
fn a_package_appearing_above_the_selection_keeps_it(cx: &mut gpui::TestAppContext) {
    let mut random = [0; 8];
    getrandom::getrandom(&mut random).unwrap();
    let temp = std::env::temp_dir().join(format!("mira-rescan-{:x}", u64::from_ne_bytes(random)));
    let write = |file: &str, contents: &str| {
        let path = temp.join(file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, contents).unwrap();
    };
    write("scripts/hunt.ts", "");
    write("packages/zeta/package.json", r#"{"name":"Zeta","mira":{}}"#);
    write(
        "packages/zeta/scripts/earlier.ts",
        r#"export const meta = { name: "Rotation earlier" };"#,
    );
    write(
        "packages/zeta/scripts/spin.ts",
        r#"export const meta = { name: "Rotation spin" };"#,
    );
    write(
        "packages/zeta/scripts/weekly.ts",
        r#"export const meta = { name: "Rotation weekly" };"#,
    );
    write(
        "packages/zeta/scripts/zen.ts",
        r#"export const meta = { name: "Rotation zen" };"#,
    );
    cx.update(mira_ui::init);
    let (scripts, cx) = cx.add_window_view(|window, cx| {
        crate::settings::init(temp.join("settings.json"), cx);
        crate::packages::init(
            temp.join("packages"),
            temp.join("skua"),
            temp.join("github-token"),
            crate::script_inputs::PACKAGE_HOOKS,
            cx,
        );
        crate::script_inputs::init(temp.join("inputs.json"), cx);
        let client = scripts_client(&temp, cx);
        ScriptsWindow::new(
            client,
            temp.join("scripts"),
            temp.join("types"),
            ToolTarget::Selected,
            window,
            cx,
        )
    });
    cx.run_until_parked();
    let spin = temp.join("packages/zeta/scripts/spin.ts");
    scripts.update(cx, |scripts, cx| {
        scripts.pick(spin.clone());
        cx.notify();
    });
    scripts.update(cx, |scripts, cx| {
        scripts.set_page(Page::Log, cx);
        scripts.set_page(Page::Library(None), cx);
    });
    scripts.read_with(cx, |scripts, cx| {
        assert_eq!(
            scripts.target(cx).map(|entry| entry.path),
            Some(spin.clone())
        );
    });
    let search = scripts.read_with(cx, |scripts, _| scripts.search.clone());
    search.update(cx, |search, cx| search.set_text("hunt", cx));
    scripts.read_with(cx, |scripts, cx| {
        assert_eq!(
            scripts.target(cx).map(|entry| entry.path),
            Some(temp.join("scripts/hunt.ts"))
        );
    });
    search.update(cx, |search, cx| search.set_text("", cx));
    scripts.read_with(cx, |scripts, cx| {
        assert_eq!(
            scripts.target(cx).map(|entry| entry.path),
            Some(spin.clone())
        );
    });

    write(
        "packages/alpha/package.json",
        r#"{"name":"Alpha","mira":{}}"#,
    );
    write("packages/alpha/scripts/daily.ts", "");
    let dialogs = scripts.read_with(cx, |scripts, _| scripts.package_dialogs.clone());
    dialogs.update(cx, |_, cx| cx.emit(PackageEvent::Changed));
    cx.run_until_parked();
    let daily = temp.join("packages/alpha/scripts/daily.ts");
    scripts.read_with(cx, |scripts, cx| {
        assert!(
            scripts
                .rows(cx)
                .iter()
                .any(|row| matches!(row, Row::Script(entry) if entry.path == daily))
        );
        assert_eq!(
            scripts.target(cx).map(|entry| entry.path),
            Some(spin.clone())
        );
    });
    let zeta = temp.join("packages/zeta");
    for source in [&zeta, &temp.join("scripts")] {
        scripts.update(cx, |scripts, cx| {
            scripts.set_page(Page::Library(Some(source.clone())), cx)
        });
        cx.run_until_parked();
    }
    search.update(cx, |search, cx| search.set_text("rotation", cx));
    cx.run_until_parked();
    fs::remove_file(spin).unwrap();
    write(
        "packages/zeta/scripts/weekly.ts",
        r#"export const meta = { name: "Weekly" };"#,
    );
    dialogs.update(cx, |_, cx| cx.emit(PackageEvent::Changed));
    cx.run_until_parked();
    scripts.read_with(cx, |scripts, cx| {
        assert_eq!(
            scripts.target(cx).map(|entry| entry.path),
            Some(zeta.join("scripts/zen.ts"))
        );
    });
    scripts.update(cx, |scripts, cx| {
        scripts.set_page(Page::Library(Some(zeta.clone())), cx)
    });
    cx.run_until_parked();
    scripts.read_with(cx, |scripts, cx| {
        assert_eq!(
            scripts.target(cx).map(|entry| entry.path),
            Some(zeta.join("scripts/weekly.ts"))
        );
    });
    fs::remove_dir_all(temp).unwrap();
}

#[gpui::test]
fn installing_a_package_selects_its_first_script_in_the_library(cx: &mut gpui::TestAppContext) {
    let mut random = [0; 8];
    getrandom::getrandom(&mut random).unwrap();
    let temp = std::env::temp_dir().join(format!("mira-install-{:x}", u64::from_ne_bytes(random)));
    let write = |file: &str, contents: &str| {
        let path = temp.join(file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, contents).unwrap();
    };
    write("scripts/hunt.ts", "");
    cx.update(mira_ui::init);
    let (scripts, cx) = cx.add_window_view(|window, cx| {
        crate::settings::init(temp.join("settings.json"), cx);
        crate::packages::init(
            temp.join("packages"),
            temp.join("skua"),
            temp.join("github-token"),
            crate::script_inputs::PACKAGE_HOOKS,
            cx,
        );
        crate::script_inputs::init(temp.join("inputs.json"), cx);
        let client = scripts_client(&temp, cx);
        ScriptsWindow::new(
            client,
            temp.join("scripts"),
            temp.join("types"),
            ToolTarget::Selected,
            window,
            cx,
        )
    });
    cx.run_until_parked();
    let selected = |cx: &mut gpui::VisualTestContext| {
        scripts.read_with(cx, |scripts, cx| scripts.target(cx).map(|entry| entry.path))
    };
    assert_eq!(selected(cx), Some(temp.join("scripts/hunt.ts")));

    write(
        "packages/dailies/package.json",
        r#"{"name":"Dailies","mira":{}}"#,
    );
    write("packages/dailies/scripts/spin.ts", "");
    write("packages/dailies/scripts/wheel.ts", "");
    let dialogs = scripts.read_with(cx, |scripts, _| scripts.package_dialogs.clone());
    dialogs.update(cx, |_, cx| {
        cx.emit(PackageEvent::Installed(temp.join("packages/dailies")))
    });
    cx.run_until_parked();
    assert_eq!(
        selected(cx),
        Some(temp.join("packages/dailies/scripts/spin.ts"))
    );

    scripts.update(cx, |scripts, cx| scripts.set_page(Page::Log, cx));
    dialogs.update(cx, |_, cx| {
        cx.emit(PackageEvent::Installed(temp.join("packages/dailies")))
    });
    cx.run_until_parked();
    assert!(scripts.read_with(cx, |scripts, _| scripts.page == Page::Log));
    fs::remove_dir_all(temp).unwrap();
}

#[gpui::test]
fn dotnet_retry_resumes_automatic_skua_options(cx: &mut gpui::TestAppContext) {
    use crate::{packages::dotnet::RuntimeState, windows::dotnet::test_runtime};
    let progress = cx.update(|cx| test_runtime(RuntimeState::Failed("Offline".into()), cx));
    let (temp, _, scripts, cx) = skua_fixture(cx, "{}");
    assert!(enabled("Retry", cx));
    tab_to(&scripts, "Retry", cx);
    press_enter(cx);
    assert!(tree(cx).to_string().contains("Checking .NET"));
    progress.send_replace(RuntimeState::Downloading {
        received: 11_000_000,
        total: 33_000_000,
    });
    cx.run_until_parked();
    assert!(tree(cx).to_string().contains("11.0 of 33.0 MB · 33%"));
    progress.send_replace(RuntimeState::Verifying);
    cx.run_until_parked();
    assert!(tree(cx).to_string().contains("Verifying .NET"));
    progress.send_replace(RuntimeState::Ready);
    cx.run_until_parked();
    let screen = tree(cx).to_string();
    assert!(!screen.contains(".NET"));
    assert!(screen.contains("Loading options"));
    assert!(enabled("Run", cx));
    assert!(!screen.contains("Couldn't load Skua options"));
    fs::remove_dir_all(temp).unwrap();
}

#[gpui::test]
fn skua_reloads_options_when_a_missing_core_helper_appears(cx: &mut gpui::TestAppContext) {
    let Some(temp) = fake_skua_runner() else {
        return;
    };
    let folder = temp.join("scripts");
    fs::create_dir_all(&folder).unwrap();
    fs::write(folder.join("CoreBots.cs"), "").unwrap();
    let script = folder.join("quest.cs");
    fs::write(&script, "// ScriptMain(").unwrap();
    let (scripts, cx) = open_skua(&temp, &script, cx);
    let load = |count, cx: &mut gpui::VisualTestContext| {
        settle_options(cx);
        scripts.read_with(cx, |scripts, cx| {
            assert_eq!(scripts.launch(cx).unwrap().1["Count"], count)
        });
    };
    load(1, cx);
    let calls = temp.join("calls");
    let before = fs::read(&calls).unwrap();
    cx.deactivate_window();
    fs::write(folder.join("CoreFarms.cs"), "").unwrap();
    cx.update(|window, _| window.activate_window());
    cx.run_until_parked();
    assert_eq!(fs::read(&calls).unwrap(), before);
    scripts.read_with(cx, |scripts, cx| {
        assert!(scripts.launch(cx).unwrap().1.is_empty())
    });
    load(9, cx);
}

#[gpui::test]
fn skua_package_replacements_discard_stale_discovery(cx: &mut gpui::TestAppContext) {
    let Some(temp) = fake_skua_runner() else {
        return;
    };
    let package = temp.join("skua/Scripts");
    let staged = temp.join("staged");
    let local = temp.join("scripts");
    for (folder, value) in [(&package, "5\n"), (&staged, "9\n")] {
        fs::create_dir_all(folder).unwrap();
        fs::write(folder.join("Settings.cs"), value).unwrap();
    }
    fs::create_dir_all(&local).unwrap();
    let script = local.join("local.cs");
    fs::write(&script, "// ScriptMain(").unwrap();
    let (scripts, cx) = open_skua(&temp, &script, cx);
    settle_options(cx);
    tab_to(&scripts, "Try again", cx);
    let result = tree(cx).to_string();
    assert!(result.contains("The script changed while Mira was reading its options."));
    press_enter(cx);
    scripts.read_with(cx, |scripts, cx| {
        assert_eq!(scripts.launch(cx).unwrap().1["Count"], 9)
    });
    let calls = temp.join("calls");
    let previous = fs::read(&calls).unwrap();
    fs::rename(&package, temp.join("previous")).unwrap();
    fs::rename(temp.join("old"), &package).unwrap();
    let dialogs = scripts.read_with(cx, |scripts, _| scripts.package_dialogs.clone());
    dialogs.update(cx, |_, cx| cx.emit(PackageEvent::Changed));
    cx.run_until_parked();
    assert_eq!(fs::read(&calls).unwrap(), previous);
    settle_options(cx);
    scripts.read_with(cx, |scripts, cx| {
        assert_eq!(scripts.launch(cx).unwrap().1["Count"], 5)
    });
}

#[gpui::test]
fn skua_options_follow_the_nearest_core_bots_after_reactivation(cx: &mut gpui::TestAppContext) {
    let Some(temp) = fake_skua_runner() else {
        return;
    };
    let package = temp.join("skua/Scripts");
    let local = temp.join("scripts");
    fs::create_dir_all(&package).unwrap();
    fs::create_dir_all(&local).unwrap();
    fs::write(package.join("Settings.cs"), "5\n").unwrap();
    let script = local.join("local.cs");
    fs::write(&script, "// ScriptMain(\n//cs_include Scripts/Settings.cs").unwrap();
    let (scripts, cx) = open_skua(&temp, &script, cx);
    let load = |count, cx: &mut gpui::VisualTestContext| {
        settle_options(cx);
        scripts.read_with(cx, |scripts, cx| {
            assert_eq!(scripts.launch(cx).unwrap().1["Count"], count);
        });
    };
    load(5, cx);
    let calls = temp.join("calls");
    let first = fs::read(&calls).unwrap();
    cx.deactivate_window();
    fs::write(local.join("CoreBots.cs"), "").unwrap();
    fs::write(local.join("Settings.cs"), "9\n").unwrap();
    cx.update(|window, _| window.activate_window());
    cx.run_until_parked();
    assert_eq!(fs::read(&calls).unwrap(), first);
    scripts.read_with(cx, |scripts, cx| {
        assert!(scripts.launch(cx).unwrap().1.is_empty())
    });
    load(9, cx);
    let previous = fs::read(&calls).unwrap();
    cx.deactivate_window();
    fs::remove_file(local.join("Settings.cs")).unwrap();
    std::os::unix::fs::symlink(package.join("Settings.cs"), local.join("Settings.cs")).unwrap();
    cx.update(|window, _| window.activate_window());
    cx.run_until_parked();
    assert_eq!(fs::read(&calls).unwrap(), previous);
    load(5, cx);
}
