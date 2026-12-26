use super::*;
use crate::packages;

#[test]
fn the_script_selection_survives_a_visit_to_the_log() {
    snapshot_window_with(
        "scripts-selection-after-log",
        (WIDTH, HEIGHT),
        "Alt 1",
        &[
            ("scripts/dailies.ts", ""),
            (
                "scripts/farm/hunt.ts",
                r#"export const meta = { name: "Frogzard hunt" };"#,
            ),
            ("scripts/wheel.ts", ""),
        ],
        |_| {},
        |cx, window| {
            pointer(
                gpui::point(px(320.0), px(118.0)),
                Some(gpui::MouseButton::Left),
            )(cx, window);
            update_scripts(cx, window, |scripts, cx| {
                assert_eq!(
                    scripts.target(cx).map(|entry| entry.path),
                    Some(scripts.folder.join("farm/hunt.ts"))
                );
            });
            pointer(
                gpui::point(px(60.0), px(158.0)),
                Some(gpui::MouseButton::Left),
            )(cx, window);
            update_scripts(cx, window, |scripts, cx| {
                assert_eq!(scripts.shown_page(cx), Page::Log);
            });
            pointer(
                gpui::point(px(60.0), px(100.0)),
                Some(gpui::MouseButton::Left),
            )(cx, window);
            update_scripts(cx, window, |scripts, cx| {
                assert_eq!(scripts.shown_page(cx), Page::Library(None));
                assert_eq!(
                    scripts.target(cx).map(|entry| entry.path),
                    Some(scripts.folder.join("farm/hunt.ts"))
                );
            });
        },
    );
}

#[gpui::test]
fn local_skua_options_load_on_selection_in_library_and_queue(cx: &mut gpui::TestAppContext) {
    let Some(temp) = fake_skua_runner() else {
        return;
    };
    let path = temp.join("scripts/daily.cs");
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, "// ScriptMain(").unwrap();
    let (scripts, cx) = open_skua(&temp, &path, cx);
    settle_options(cx);
    tab_to(&scripts, "Count", cx);
    scripts.update(cx, |scripts, cx| {
        scripts.add_to_queue(cx);
        scripts.set_page(Page::Queue, cx);
    });
    cx.run_until_parked();
    tab_to(&scripts, "Count", cx);
    fs::write(&path, "// ScriptMain( edited").unwrap();
    scripts.update(cx, |scripts, cx| scripts.rescan(cx));
    settle_options(cx);
    tab_to(&scripts, "Count", cx);
    let calls = fs::read_to_string(temp.join("calls")).unwrap();
    assert_eq!(calls.lines().count(), 2);
}

#[gpui::test]
fn skua_options_do_not_take_focus_from_another_control_or_selection(cx: &mut gpui::TestAppContext) {
    let (temp, path, scripts, cx) = skua_fixture(cx, "{}");
    assert!(tree(cx).to_string().contains("Loading options"));
    let search = scripts.read_with(cx, |scripts, cx| scripts.search.focus_handle(cx));
    cx.update(|window, cx| window.focus(&search, cx));
    scripts.update(cx, |scripts, cx| {
        scripts
            .skua_options
            .insert(path.clone(), count_options(&path));
        cx.notify();
    });
    cx.run_until_parked();
    assert!(cx.update(|window, _| search.is_focused(window)));
    scripts.update(cx, |scripts, cx| {
        scripts.add_to_queue(cx);
        scripts.skua_options.clear();
        scripts.set_page(Page::Queue, cx);
    });
    cx.run_until_parked();
    assert!(tree(cx).to_string().contains("Loading options"));
    scripts.update(cx, |scripts, cx| {
        scripts
            .skua_options
            .insert(path.clone(), count_options(&path));
        scripts.set_page(Page::Library(None), cx);
    });
    cx.run_until_parked();
    assert_ne!(focused_label(cx).as_deref(), Some("Count"));
    fs::remove_dir_all(temp).unwrap();
}

#[gpui::test]
fn unreadable_skua_options_keep_keyboard_focus_for_an_explicit_retry(
    cx: &mut gpui::TestAppContext,
) {
    let Some(temp) = fake_skua_runner() else {
        return;
    };
    let folder = temp.join("scripts");
    let script = folder.join("unreadable.cs");
    fs::create_dir_all(&folder).unwrap();
    fs::write(folder.join("CoreBots.cs"), "").unwrap();
    fs::write(&script, "// ScriptMain(").unwrap();
    let (scripts, cx) = open_skua(&temp, &script, cx);
    settle_options(cx);
    assert!(tree(cx).to_string().contains("Inventory unavailable"));
    tab_to(&scripts, "Try again", cx);
    cx.simulate_keystrokes("tab");
    cx.run_until_parked();
    assert_eq!(focused_label(cx).as_deref(), Some("Add to queue"));
    cx.simulate_keystrokes("shift-tab");
    cx.run_until_parked();
    assert_eq!(focused_label(cx).as_deref(), Some("Try again"));
    fs::write(temp.join("recovered"), "").unwrap();
    cx.deactivate_window();
    cx.update(|window, _| window.activate_window());
    cx.run_until_parked();
    let calls = || {
        fs::read_to_string(temp.join("calls"))
            .unwrap()
            .lines()
            .count()
    };
    assert_eq!(calls(), 1);
    press_enter(cx);
    assert_eq!(calls(), 2);
    assert_eq!(focused_label(cx).as_deref(), Some("Count"));
}

#[gpui::test]
fn skua_empty_options_leave_focus_on_the_scripts_list(cx: &mut gpui::TestAppContext) {
    let Some(temp) = fake_skua_runner() else {
        return;
    };
    let folder = temp.join("scripts");
    let script = folder.join("empty.cs");
    fs::create_dir_all(&folder).unwrap();
    fs::write(folder.join("CoreBots.cs"), "").unwrap();
    fs::write(&script, "// ScriptMain(").unwrap();
    let (scripts, cx) = open_skua(&temp, &script, cx);
    tab_to(&scripts, "Scripts", cx);
    settle_options(cx);
    assert!(tree(cx).to_string().contains("No inputs"));
    assert_eq!(focused_label(cx).as_deref(), Some("Scripts"));
    cx.simulate_keystrokes("tab");
    cx.run_until_parked();
    assert_eq!(focused_label(cx).as_deref(), Some("Add to queue"));
}

#[gpui::test]
fn only_selected_skua_scripts_load_automatically(cx: &mut gpui::TestAppContext) {
    let Some(temp) = fake_skua_runner() else {
        return;
    };
    let calls = temp.join("calls");
    let skua = temp.join("skua/Scripts");
    let listed: Vec<String> = (0..40)
        .map(|index| format!(r#"{{"name":"Script {index:02}","path":"s{index:02}.cs"}}"#))
        .collect();
    fs::create_dir_all(&skua).unwrap();
    fs::write(skua.join(".mira-install.json"), RECEIPT).unwrap();
    fs::write(skua.join("scripts.json"), format!("[{}]", listed.join(","))).unwrap();
    for index in 0..40 {
        fs::write(skua.join(format!("s{index:02}.cs")), "").unwrap();
    }
    let (scripts, cx) = open_skua(&temp, &skua.join("s00.cs"), cx);
    let dialogs = scripts.read_with(cx, |scripts, _| scripts.package_dialogs.clone());
    assert!(tree(cx).to_string().contains("Loading options"));
    fs::write(skua.join(packages::RECEIPT), SKUA_RECEIPT).unwrap();
    fs::write(skua.join("CoreBots.cs"), "").unwrap();
    dialogs.update(cx, |_, cx| cx.emit(PackageEvent::Installed(skua.clone())));
    cx.run_until_parked();
    assert!(!calls.exists());

    scripts.update(cx, |scripts, cx| {
        scripts.pick(skua.join("s38.cs"));
        cx.notify();
    });
    cx.run_until_parked();
    assert!(tree(cx).to_string().contains("Loading options"));
    cx.executor().advance_clock(Duration::from_millis(250));
    cx.run_until_parked();
    let script = skua.join("s39.cs");
    let values = |count| {
        serde_json::json!({"Count":count})
            .as_object()
            .unwrap()
            .clone()
    };
    scripts.update(cx, |scripts, cx| {
        script_inputs::save(&script, values(7), cx);
        scripts.pick(script.clone());
        cx.notify();
    });
    cx.run_until_parked();
    scripts.update(cx, |scripts, cx| {
        scripts
            .search
            .update(cx, |input, cx| input.set_text("s39", cx));
    });
    cx.run_until_parked();
    scripts.update(cx, |scripts, cx| {
        scripts.add_to_queue(cx);
        scripts.set_page(Page::Queue, cx);
    });
    cx.run_until_parked();
    assert!(!calls.exists(), "browsing or queuing invoked the runner");
    let entry = scripts.read_with(cx, |scripts, cx| {
        let entries = scripts.queue(cx);
        assert_eq!(entries[0].script, script);
        assert_eq!(entries[0].values, Some(values(7).into()));
        entries[0].id
    });

    let assert_compiles = |expected: &[&str]| {
        let log = fs::read_to_string(&calls).unwrap();
        let entries: Vec<_> = log
            .lines()
            .map(|line| line.split_once(" --entry ").unwrap().1)
            .collect();
        assert_eq!(entries, expected);
        log
    };
    settle_options(cx);
    let inspected = assert_compiles(&["s39.cs"]);
    tab_to(&scripts, "Count", cx);
    cx.deactivate_window();
    cx.update(|window, _| window.activate_window());
    cx.run_until_parked();
    assert_eq!(focused_label(cx).as_deref(), Some("Count"));
    assert_eq!(fs::read_to_string(&calls).unwrap(), inspected);
    let form = scripts.read_with(cx, |scripts, _| {
        scripts
            .inputs_form(&FormKey::Entry(entry))
            .expect("the queue shows the loaded options")
            .clone()
    });
    assert_eq!(
        form.read_with(cx, |form, cx| form.ready_values(cx)),
        Some(values(7))
    );
    form.update(cx, |form, cx| {
        form.set_draft(0, Draft::Text("9".into()), cx)
    });
    cx.run_until_parked();
    scripts.update(cx, |scripts, cx| {
        assert_eq!(scripts.queue(cx)[0].values, Some(values(9).into()));
        scripts.set_page(Page::Library(Some(skua.clone())), cx);
    });
    cx.run_until_parked();
    let form = form_of(&scripts, &script, cx);
    assert_eq!(
        form.read_with(cx, |form, cx| form.ready_values(cx)),
        Some(values(7))
    );
    scripts.update(cx, |scripts, cx| scripts.step(-1, cx));
    cx.run_until_parked();
    assert_eq!(fs::read_to_string(&calls).unwrap(), inspected);
    settle_options(cx);
    tab_to(&scripts, "Count", cx);
    assert!(enabled("Run", cx));
    let inspected = assert_compiles(&["s39.cs", "s38.cs"]);
    scripts.update(cx, |scripts, cx| {
        scripts.rescan(cx);
        scripts.set_page(Page::Queue, cx);
    });
    cx.run_until_parked();
    assert_eq!(fs::read_to_string(&calls).unwrap(), inspected);
    scripts.read_with(cx, |scripts, cx| {
        assert_eq!(scripts.queue(cx)[0].values, Some(values(9).into()));
    });
    scripts.update(cx, |scripts, cx| {
        scripts.set_page(Page::Library(Some(skua.clone())), cx);
        scripts.pick(skua.join("s37.cs"));
        cx.notify();
    });
    cx.run_until_parked();
    dialogs.update(cx, |_, cx| cx.emit(PackageEvent::Changed));
    settle_options(cx);
    let other = skua.join("s37.cs");
    form_of(&scripts, &other, cx);
    let inspected = assert_compiles(&["s39.cs", "s38.cs", "s37.cs"]);
    fs::write(&other, "// changed").unwrap();
    cx.deactivate_window();
    cx.update(|window, _| window.activate_window());
    cx.run_until_parked();
    scripts.read_with(cx, |scripts, _| {
        assert!(scripts.inputs_form(&FormKey::Script(other)).is_none());
        assert!(scripts.skua_options.contains_key(&script));
    });
    let package = temp.join("packages/typescript");
    fs::create_dir_all(&package).unwrap();
    fs::write(package.join("package.json"), r#"{"name":"TS","mira":{}}"#).unwrap();
    dialogs.update(cx, |_, cx| cx.emit(PackageEvent::Changed));
    cx.run_until_parked();
    scripts.read_with(cx, |scripts, cx| {
        assert!(scripts.skua_options.contains_key(&script));
        assert_eq!(scripts.queue(cx)[0].values, Some(values(9).into()));
    });
    assert_eq!(fs::read_to_string(&calls).unwrap(), inspected);

    fs::write(&script, "// edited").unwrap();
    scripts.update(cx, |scripts, cx| {
        scripts.rescan(cx);
        scripts.set_page(Page::Queue, cx);
    });
    settle_options(cx);
    assert_compiles(&["s39.cs", "s38.cs", "s37.cs", "s39.cs"]);
    tab_to(&scripts, "Count", cx);
    assert!(enabled("Start queue", cx));
    tab_to(&scripts, "Start queue", cx);
    press_enter(cx);
    assert!(tree(cx).to_string().contains("Stop queue"));
}

#[gpui::test]
fn arrowing_through_sources_keeps_the_selected_one_in_view(cx: &mut gpui::TestAppContext) {
    let mut random = [0; 8];
    getrandom::getrandom(&mut random).unwrap();
    let temp = std::env::temp_dir().join(format!("mira-arrow-{:x}", u64::from_ne_bytes(random)));
    let folders: Vec<PathBuf> = (0..8)
        .map(|index| temp.join(format!("folder-{index}")))
        .collect();
    for folder in folders.iter().chain([&temp.join("scripts")]) {
        fs::create_dir_all(folder).unwrap();
        fs::write(folder.join("hunt.ts"), "").unwrap();
    }
    cx.update(mira_ui::init);
    let (scripts, cx) = cx.add_window_view(|window, cx| {
        crate::settings::init(temp.join("settings.json"), cx);
        for folder in &folders {
            crate::settings::add_script_folder(folder.clone(), cx);
        }
        crate::packages::init(
            temp.join("packages"),
            temp.join("skua"),
            temp.join("github-token"),
            crate::script_inputs::PACKAGE_HOOKS,
            cx,
        );
        crate::script_inputs::init(temp.join("inputs.json"), cx);
        window.activate_window();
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
    cx.simulate_resize(gpui::size(px(MIN_WIDTH), px(MIN_HEIGHT)));
    cx.run_until_parked();
    cx.simulate_click(gpui::point(px(100.0), px(222.0)), gpui::Modifiers::none());
    cx.run_until_parked();
    for _ in 0..4 {
        cx.simulate_keystrokes("down");
        cx.run_until_parked();
    }
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    let shown = scripts.read_with(cx, |scripts, _| scripts.page.clone());
    assert_eq!(shown, Page::Library(Some(folders[3].clone())));
    let (viewport, row) = scripts.read_with(cx, |scripts, _| {
        let scroll = &scripts.folder_scroll;
        let laid_out = scroll.bounds_for_item(4).unwrap();
        (
            scroll.bounds(),
            laid_out.top() + scroll.offset().y..laid_out.bottom() + scroll.offset().y,
        )
    });
    let fade = cx.update(|_, cx| cx.theme().typography.body_line);
    assert!(
        row.start >= viewport.top() && row.end <= viewport.bottom() - fade,
        "the selected folder sits fully in view above the fade: {row:?} in {viewport:?}"
    );
    fs::remove_dir_all(temp).unwrap();
}

#[gpui::test]
fn computer_use_run_targets_the_original_tab_and_script(cx: &mut gpui::TestAppContext) {
    use gpui::accesskit::{Action, ActionRequest, NodeId, TreeId};

    let temp = tempfile::tempdir().unwrap();
    let script = |folder: &str| temp.path().join("scripts").join(folder).join("Daily.ts");
    let farming = script("Farming");
    let testing = script("Testing");
    for file in [&farming, &testing] {
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(
            file,
            "export const meta = { name: 'Daily' }; export default function* () {}",
        )
        .unwrap();
    }
    let (scripts, cx) = open_skua(temp.path(), &testing, cx);
    let (client, search) = scripts.update(cx, |scripts, cx| {
        scripts.launches = Some(vec![]);
        ((*scripts.client).clone(), scripts.search.focus_handle(cx))
    });
    let first = client.read_with(cx, |client, _| client.views()[0].entity_id());
    let second = cx.update(|window, cx| {
        let tab = cx.new(|cx| PlayerView::detached(window, cx));
        client.update(cx, |client, cx| client.hold(tab.clone(), window, cx));
        window.focus(&search, cx);
        tab
    });
    scripts.update(cx, |scripts, cx| {
        scripts.retarget(ToolTarget::Pinned(second.entity_id()), cx)
    });
    cx.simulate_input("Daily");
    cx.run_until_parked();
    let node_id = |cx: &mut gpui::VisualTestContext, label: &str| {
        let dump = tree(cx);
        let mut matches = dump["nodes"]
            .as_object()
            .unwrap()
            .values()
            .filter(|node| node["aria"]["label"] == label);
        let node = matches.next().unwrap_or_else(|| panic!("missing {label}"));
        assert!(matches.next().is_none());
        NodeId(node["accesskit_id"].as_str().unwrap().parse().unwrap())
    };
    let action = |cx: &mut gpui::VisualTestContext, label: &str| {
        assert!(enabled(label, cx), "{label} disabled");
        ActionRequest {
            action: Action::Click,
            target_tree: TreeId::ROOT,
            target_node: node_id(cx, label),
            data: None,
        }
    };
    let press = |cx: &mut gpui::VisualTestContext, request| {
        cx.update(|window, cx| window.simulate_a11y_action(request, cx));
    };
    let old_script = action(cx, "Run");
    cx.simulate_keystrokes("enter");
    cx.simulate_event(gpui::KeyDownEvent {
        keystroke: gpui::Keystroke::parse("enter").unwrap(),
        is_held: true,
        prefer_character_input: false,
    });
    cx.run_until_parked();
    scripts.read_with(cx, |scripts, cx| {
        assert_eq!(scripts.target(cx).unwrap().path, testing);
        assert!(scripts.launches.as_ref().unwrap().is_empty());
        assert!(scripts.queue(cx).is_empty());
    });
    let row = action(cx, "Daily, Farming");
    press(cx, row);
    press(cx, old_script);
    cx.run_until_parked();
    scripts.read_with(cx, |scripts, cx| {
        assert_eq!(scripts.target(cx).unwrap().path, farming);
        assert!(scripts.launches.as_ref().unwrap().is_empty());
        assert!(scripts.queue(cx).is_empty());
    });
    let queued = |entry: &Path, cx: &mut gpui::VisualTestContext| {
        for tab in client.read_with(cx, |client, _| client.views()) {
            tab.update(cx, |tab, cx| {
                tab.script
                    .jobs
                    .publish_as(crate::tabs::jobs::ScriptStatus::showing(
                        entry,
                        ScriptPhase::Queued,
                        None,
                    ));
                cx.notify();
            });
        }
        scripts.update(cx, |_, cx| cx.notify());
    };
    queued(&farming, cx);
    cx.run_until_parked();
    let search_node = node_id(cx, "Search scripts");
    let old_stop = action(cx, "Stop Daily");
    let old_tab = action(cx, "Run");
    let old_queue = action(cx, "Add to queue");
    second.update(cx, |_, cx| cx.emit(crate::tabs::script::TabRequest::Close));
    press(cx, old_tab);
    press(cx, old_queue);
    press(cx, old_stop.clone());
    cx.run_until_parked();
    scripts.read_with(cx, |scripts, cx| {
        assert_eq!(scripts.view().unwrap().entity_id(), first);
        assert!(scripts.launches.as_ref().unwrap().is_empty());
        assert!(scripts.queue(cx).is_empty());
    });
    assert_eq!(node_id(cx, "Search scripts"), search_node);
    let stop_farming = action(cx, "Stop Daily");
    assert_ne!(stop_farming.target_node, old_stop.target_node);
    queued(&testing, cx);
    press(cx, stop_farming.clone());
    cx.run_until_parked();
    assert_ne!(
        action(cx, "Stop Daily").target_node,
        stop_farming.target_node
    );
    let run = action(cx, "Run");
    press(cx, run);
    scripts.read_with(cx, |scripts, _| {
        assert_eq!(scripts.launches.as_ref().unwrap(), &[(first, farming)]);
    });
}

#[gpui::test]
fn computer_use_open_file_survives_return_with_overlapping_sources(cx: &mut gpui::TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("scripts/Farming");
    let daily = folder.join("Daily.ts");
    let opened = dir.path().join("other.ts");
    fs::create_dir_all(&folder).unwrap();
    for file in [&daily, &opened] {
        fs::write(file, "export default function* () {}").unwrap();
    }
    let (scripts, cx) = open_skua(dir.path(), &daily, cx);
    let search = scripts.update(cx, |scripts, cx| {
        crate::settings::add_script_folder(folder, cx);
        scripts.rescan(cx);
        scripts.search.focus_handle(cx)
    });
    cx.run_until_parked();
    assert_eq!(
        tree(cx)["nodes"]
            .as_object()
            .unwrap()
            .values()
            .filter(|node| node["aria"]["role"] == "ListBoxOption"
                && node["aria"]["label"]
                    .as_str()
                    .is_some_and(|name| name.contains("Daily")))
            .count(),
        2
    );
    scripts.update(cx, |s, cx| {
        s.chosen = Some((None, opened.clone()));
        s.launches = Some(vec![]);
        cx.notify();
    });
    cx.update(|window, cx| window.focus(&search, cx));
    cx.simulate_keystrokes("enter enter");
    scripts.read_with(cx, |scripts, cx| {
        assert_eq!(scripts.target(cx).unwrap().path, opened);
        assert!(scripts.launches.as_ref().unwrap().is_empty());
    });
}
