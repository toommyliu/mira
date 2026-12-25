use super::*;

#[test]
fn inputs_scroll_under_a_pinned_heading() {
    let mut files = INPUTS.to_vec();
    files.extend([
        ("packages/alt/package.json", r#"{"name":"Alt","mira":{}}"#),
        ("packages/alt/scripts/other.ts", ""),
    ]);
    snapshot_window_with(
        "scripts-inputs-scrolled-min",
        (MIN_WIDTH, MIN_HEIGHT),
        "Alt 1",
        &files,
        |_| {},
        |cx, window| {
            update_scripts(cx, window, |scripts, cx| {
                scripts
                    .library_navigation(cx)
                    .unwrap()
                    .detail
                    .set_offset(gpui::point(px(0.0), px(-120.0)));
                cx.notify();
            });
            update_scripts(cx, window, |scripts, cx| {
                scripts.set_page(
                    Page::Library(Some(scripts.folder.with_file_name("packages").join("alt"))),
                    cx,
                );
            });
            update_scripts(cx, window, |scripts, cx| {
                assert_eq!(
                    scripts.library_navigation(cx).unwrap().detail.offset().y,
                    px(0.0)
                );
                scripts.set_page(Page::Library(None), cx);
            });
            update_scripts(cx, window, |scripts, cx| {
                assert_eq!(
                    scripts.library_navigation(cx).unwrap().detail.offset().y,
                    px(-120.0)
                );
            });
        },
    );
}

fn damage_inputs(temp: &Path, script: &Path) -> PathBuf {
    let legacy = temp.join("inputs.json");
    fs::write(
        &legacy,
        serde_json::json!({(script.to_str().unwrap()): {"Count": 42}}).to_string(),
    )
    .unwrap();
    let folder = temp.join("inputs.d");
    drop(script_inputs::ScriptInputStore::open(
        legacy,
        folder.clone(),
    ));
    let file = fs::read_dir(folder)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    fs::write(&file, "{").unwrap();
    file
}

#[gpui::test]
fn skua_rescan_refreshes_damaged_aliases_even_when_selected_later(cx: &mut gpui::TestAppContext) {
    let (temp, alias, a, b) = skua_alias();
    let other = temp.join("scripts/other.cs");
    std::os::unix::fs::symlink(&a, &other).unwrap();
    let file = damage_inputs(&temp, &a);
    let (scripts, cx) = open_skua(&temp, &alias, cx);
    let select = |path: &Path, cx: &mut gpui::VisualTestContext| {
        scripts.update(cx, |scripts, cx| {
            scripts.pick(path.to_owned());
            cx.notify();
        });
        cx.run_until_parked();
    };
    for path in [&other, &alias] {
        select(path, cx);
        assert!(tree(cx).to_string().contains("Start fresh"));
        assert!(!enabled("Run", cx));
    }
    cx.deactivate_window();
    for path in [&alias, &other] {
        retarget(path, &b);
    }
    cx.update(|window, _| window.activate_window());
    cx.run_until_parked();
    for path in [&alias, &other] {
        select(path, cx);
        assert!(!tree(cx).to_string().contains("Start fresh"));
        assert!(enabled("Run", cx));
        scripts.read_with(cx, |scripts, cx| {
            assert_eq!(scripts.launch(cx), Some((path.clone(), Values::new())))
        });
    }
    assert_eq!(fs::read_to_string(file).unwrap(), "{");
    fs::remove_dir_all(temp).unwrap();
}

#[gpui::test]
fn skua_start_fresh_rechecks_the_alias_before_moving_inputs(cx: &mut gpui::TestAppContext) {
    let (temp, alias, a, b) = skua_alias();
    let file = damage_inputs(&temp, &a);
    let (scripts, cx) = open_skua(&temp, &alias, cx);
    tab_to(&scripts, "Start fresh", cx);
    retarget(&alias, &b);
    press_enter(cx);
    assert_eq!(fs::read_to_string(file).unwrap(), "{");
    assert!(!tree(cx).to_string().contains("Start fresh"));
    fs::remove_dir_all(temp).unwrap();
}

#[gpui::test]
fn skua_reactivation_cannot_launch_queue_or_save_a_retargeted_form(cx: &mut gpui::TestAppContext) {
    let (temp, alias, a, b) = skua_alias();
    cx.update(bind_keys);
    let (scripts, cx) = open_skua(&temp, &alias, cx);
    scripts.update(cx, |scripts, cx| {
        scripts
            .skua_options
            .insert(alias.clone(), count_options(&alias));
        cx.notify();
    });
    cx.run_until_parked();
    let count = form_of(&scripts, &alias, cx).read_with(cx, |form, _| form.text(0).unwrap());
    cx.update(|window, cx| window.focus(&count.focus_handle(cx), cx));
    count.update(cx, |input, cx| input.set_text("17", cx));
    cx.run_until_parked();
    scripts.read_with(cx, |scripts, cx| {
        assert_eq!(scripts.launch(cx).unwrap().1["Count"], 17)
    });
    cx.deactivate_window();
    retarget(&alias, &b);
    count.update(cx, |input, cx| input.set_text("23", cx));
    cx.run_until_parked();
    cx.update(|window, _| window.activate_window());
    while !scripts.read_with(cx, |scripts, _| scripts.scanning.is_some()) {
        assert!(cx.executor().tick());
    }
    assert_eq!(focused_label(cx).as_deref(), Some("Count"));
    let launch = scripts.read_with(cx, |scripts, cx| scripts.launch(cx));
    cx.simulate_keystrokes("cmd-enter");
    cx.run_until_parked();
    scripts.read_with(cx, |scripts, cx| {
        let queue = scripts.queue(cx);
        assert!(queue.is_empty(), "queued {:?}", queue[0].values);
        assert!(launch.is_none());
        assert_eq!(scripts.launch(cx), Some((alias.clone(), Values::new())));
        assert_eq!(script_inputs::values(&a, cx).unwrap()["Count"], 17);
        assert!(script_inputs::values(&b, cx).unwrap().is_empty());
    });
    fs::remove_dir_all(temp).unwrap();
}

#[gpui::test]
fn preset_names_stop_at_32_characters(cx: &mut gpui::TestAppContext) {
    let (temp, path, scripts, cx) = skua_fixture(cx, "{}");
    scripts.update(cx, |scripts, cx| {
        scripts
            .skua_options
            .insert(path.clone(), count_options(&path));
        cx.notify();
    });
    cx.run_until_parked();
    tab_to(&scripts, "Save as preset", cx);
    press_enter(cx);
    cx.simulate_input(&"雪".repeat(40));
    cx.simulate_keystrokes("backspace");
    cx.simulate_input("!");
    press_enter(cx);
    let name = format!("{}!", "雪".repeat(31));
    tab_to(&scripts, &name, cx);
    press_enter(cx);
    cx.simulate_keystrokes("r");
    press_enter(cx);
    cx.simulate_input(&"é".repeat(40));
    press_enter(cx);
    cx.update(|_, cx| {
        let inputs = script_inputs::inputs(&path, cx).unwrap();
        assert_eq!(inputs.presets.len(), 1);
        assert_eq!(inputs.selected().unwrap().name, "é".repeat(32));
    });
    fs::remove_dir_all(temp).unwrap();
}

#[gpui::test]
fn skua_retargeting_while_naming_a_preset_does_not_save_it(cx: &mut gpui::TestAppContext) {
    let (temp, alias, a, b) = skua_alias();
    let (scripts, cx) = open_skua(&temp, &alias, cx);
    scripts.update(cx, |scripts, cx| {
        scripts
            .skua_options
            .insert(alias.clone(), count_options(&alias));
        cx.notify();
    });
    cx.run_until_parked();
    tab_to(&scripts, "Save as preset", cx);
    press_enter(cx);
    cx.simulate_input("Daily");
    cx.run_until_parked();
    assert!(enabled("Save", cx));
    retarget(&alias, &b);
    press_enter(cx);
    cx.update(|_, cx| {
        for path in [&a, &b] {
            assert!(script_inputs::inputs(path, cx).unwrap().presets.is_empty());
        }
    });
    fs::remove_dir_all(temp).unwrap();
}

#[gpui::test]
fn unreadable_skua_inputs_can_be_recovered_before_loading_options(cx: &mut gpui::TestAppContext) {
    let (temp, path, scripts, cx) = skua_fixture(cx, "{");
    assert!(
        tree(cx)
            .to_string()
            .contains("Mira can't open your saved script inputs")
    );
    scripts.read_with(cx, |scripts, cx| assert!(scripts.launch(cx).is_none()));
    tab_to(&scripts, "Start fresh", cx);
    press_enter(cx);
    assert!(!tree(cx).to_string().contains("Start fresh"));
    scripts.read_with(cx, |scripts, cx| {
        assert_eq!(scripts.launch(cx), Some((path, Values::new())));
        assert!(scripts.skua_options.is_empty());
    });
    fs::remove_dir_all(temp).unwrap();
}

#[gpui::test]
fn skua_drafts_survive_store_recovery_unless_newer_values_are_saved(cx: &mut gpui::TestAppContext) {
    let Some(temp) = fake_skua_runner() else {
        return;
    };
    for (draft, repaired, newer, expected) in [
        ("12", false, None, Some(12)),
        ("-", false, None, None),
        ("12", false, Some(7), Some(7)),
        ("12", true, None, Some(1)),
    ] {
        let dir = temp.join(uuid::Uuid::new_v4().to_string());
        let path = dir.join("scripts/daily.cs");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, "// ScriptMain(").unwrap();
        fs::write(dir.join("inputs.json"), "{").unwrap();
        let (scripts, cx) = open_skua(&dir, &path, cx);
        settle_options(cx);
        let field = form_of(&scripts, &path, cx).read_with(cx, |form, _| form.text(0).unwrap());
        field.update(cx, |input, cx| input.set_text(draft, cx));
        cx.run_until_parked();
        assert!(scripts.read_with(cx, |scripts, cx| scripts.launch(cx).is_none()));
        cx.deactivate_window();
        fs::write(&path, "// ScriptMain( edited").unwrap();
        cx.update(|window, _| window.activate_window());
        cx.run_until_parked();
        if repaired {
            // Another copy repaired the file while the options were detached.
            fs::write(dir.join("inputs.json"), "{}").unwrap();
        }
        tab_to(&scripts, "Start fresh", cx);
        press_enter(cx);
        if let Some(value) = newer {
            cx.update(|_, cx| {
                script_inputs::save(
                    &path,
                    [("Count".into(), value.into())].into_iter().collect(),
                    cx,
                )
            });
        }
        settle_options(cx);
        scripts.read_with(cx, |scripts, cx| {
            let launched = scripts
                .launch(cx)
                .map(|(_, values)| values["Count"].clone());
            assert_eq!(launched, expected.map(Into::into));
            let saved = script_inputs::values(&path, cx).unwrap();
            if repaired {
                assert!(saved.is_empty());
            } else {
                assert_eq!(saved.get("Count").cloned(), launched);
            }
        });
        let field = form_of(&scripts, &path, cx).read_with(cx, |form, _| form.text(0).unwrap());
        assert_eq!(
            field.read_with(cx, |input, _| input.text().to_owned()),
            expected.map_or_else(|| draft.to_owned(), |value| value.to_string())
        );
        cx.update(|window, _| window.remove_window());
    }
}

#[gpui::test]
fn skua_drafts_survive_matching_options_but_follow_changed_includes(cx: &mut gpui::TestAppContext) {
    let (temp, path, scripts, cx) = skua_fixture(cx, "{}");
    let include = temp.join("scripts/common.cs");
    fs::write(&include, "").unwrap();
    let load = |mut options: Arc<SkuaOptions>, cx: &mut gpui::VisualTestContext| {
        let loaded = Arc::get_mut(&mut options).unwrap();
        loaded.entry = path.clone();
        loaded.sources.selected = fs::canonicalize(&path).unwrap();
        scripts.update(cx, |scripts, cx| {
            scripts.skua_options.insert(path.clone(), options);
            cx.notify();
        });
        cx.run_until_parked();
    };
    load(count_options(&include), cx);
    let count = form_of(&scripts, &path, cx).read_with(cx, |form, _| form.text(0).unwrap());
    count.update(cx, |input, cx| input.set_text("", cx));
    cx.run_until_parked();
    scripts.update(cx, |scripts, cx| {
        scripts.edit_queue(cx, |queue| {
            queue.add(path.clone(), Values::new());
        });
    });
    for changed in [false, true] {
        fs::write(&include, if changed { "new fields" } else { "same fields" }).unwrap();
        cx.deactivate_window();
        cx.update(|window, _| window.activate_window());
        cx.run_until_parked();
        assert!(tree(cx).to_string().contains("Loading inputs"));
        assert!(!tree(cx).to_string().contains("\"Count\""));
        count.update(cx, |input, cx| input.set_text("9", cx));
        cx.run_until_parked();
        scripts.read_with(cx, |scripts, cx| {
            assert!(scripts.launch(cx).is_none());
            assert!(script_inputs::values(&path, cx).unwrap().is_empty());
        });
        scripts.update(cx, |scripts, cx| scripts.set_page(Page::Queue, cx));
        cx.run_until_parked();
        assert!(tree(cx).to_string().contains("Loading inputs"));
        let options = if changed {
            skua_field(&include, "Items", InputKind::Boolean { default: true })
        } else {
            count_options(&include)
        };
        load(options, cx);
        scripts.update(cx, |scripts, cx| scripts.set_page(Page::Library(None), cx));
        cx.run_until_parked();
        if !changed {
            let form = form_of(&scripts, &path, cx);
            form.read_with(cx, |form, cx| {
                assert_eq!(form.text(0).unwrap().read(cx).text(), "");
                assert!(form.ready_values(cx).is_none());
            });
        }
    }
    scripts.read_with(cx, |scripts, cx| {
        assert_eq!(scripts.launch(cx).unwrap().1["Items"], true);
        assert_eq!(scripts.queue(cx)[0].values, Some(Values::new()));
    });
    fs::remove_dir_all(temp).unwrap();
}

#[gpui::test]
fn unreadable_skua_options_run_with_saved_values_until_a_retry_restores_the_draft(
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
    let recovered = temp.join("recovered");
    fs::write(&recovered, "").unwrap();
    let (scripts, cx) = open_skua(&temp, &script, cx);
    settle_options(cx);
    let count = form_of(&scripts, &script, cx).read_with(cx, |form, _| form.text(0).unwrap());
    for text in ["7", ""] {
        count.update(cx, |input, cx| input.set_text(text, cx));
        cx.run_until_parked();
    }
    cx.deactivate_window();
    fs::remove_file(&recovered).unwrap();
    fs::write(&script, "// ScriptMain( edited").unwrap();
    cx.update(|window, _| window.activate_window());
    cx.run_until_parked();
    assert!(!enabled("Run", cx));
    settle_options(cx);
    tab_to(&scripts, "Try again", cx);
    for _ in 0..2 {
        press_enter(cx);
        assert!(tree(cx).to_string().contains("Inventory unavailable"));
        assert!(enabled("Run", cx));
        scripts.read_with(cx, |scripts, cx| {
            assert_eq!(scripts.launch(cx).unwrap().1["Count"], 7)
        });
    }
    fs::write(recovered, "").unwrap();
    press_enter(cx);
    assert_eq!(focused_label(cx).as_deref(), Some("Count"));
    assert!(!enabled("Run", cx));
    form_of(&scripts, &script, cx).read_with(cx, |form, cx| {
        assert_eq!(form.text(0).unwrap().read(cx).text(), "");
    });
}

#[gpui::test]
fn skua_rejects_an_entry_or_helper_retargeted_during_discovery(cx: &mut gpui::TestAppContext) {
    use std::os::unix::fs::symlink;

    let Some(temp) = fake_skua_runner() else {
        return;
    };
    let folder = temp.join("scripts");
    fs::create_dir_all(&folder).unwrap();
    fs::write(folder.join("CoreBots.cs"), "").unwrap();
    let entry = folder.join("quest.cs");
    let local = folder.join("local.cs");
    fs::write(&local, "// ScriptMain(").unwrap();
    for (link, first, second) in [
        (&entry, "// ScriptMain(", "// ScriptMain( changed"),
        (&folder.join("Settings.cs"), "1\n", "9\n"),
    ] {
        let old = temp.join(link.file_name().unwrap());
        let new = old.with_extension("new");
        fs::write(&old, first).unwrap();
        fs::write(&new, second).unwrap();
        symlink(old, link).unwrap();
        symlink(&new, folder.join("replacement")).unwrap();
        let script = if link == &entry { &entry } else { &local };
        let (scripts, cx) = open_skua(&temp, script, cx);
        settle_options(cx);
        tab_to(&scripts, "Try again", cx);
        assert!(tree(cx).to_string().contains("The script changed"));
        scripts.read_with(cx, |scripts, cx| {
            assert!(scripts.launch(cx).is_none());
            assert!(script_inputs::values(&new, cx).unwrap().is_empty());
        });
        press_enter(cx);
        assert_eq!(focused_label(cx).as_deref(), Some("Count"));
        if script == &local {
            scripts.read_with(cx, |scripts, cx| {
                assert_eq!(scripts.launch(cx).unwrap().1["Count"], 9)
            });
        }
    }
}

#[gpui::test]
async fn game_menu_reports_each_skua_discovery_once(cx: &mut gpui::TestAppContext) {
    let Some(temp) = fake_skua_runner() else {
        return;
    };
    let skua = temp.join("skua/Scripts");
    fs::create_dir_all(&skua).unwrap();
    cx.executor().allow_parking();
    cx.update(|cx| {
        mira_ui::init(cx);
        crate::settings::init(temp.join("settings.json"), cx);
        crate::packages::init(
            temp.join("packages"),
            temp.join("skua"),
            temp.join("github-token"),
            crate::script_inputs::PACKAGE_HOOKS,
            cx,
        );
        script_inputs::init(temp.join("inputs.json"), cx);
    });
    let app = cx.clone();
    let window = cx.update(|cx| {
        let client = scripts_client(&temp, cx);
        cx.open_window(Default::default(), |window, cx| {
            let tab = cx.new(|cx| PlayerView::detached(window, cx));
            client.update(cx, |client, cx| client.hold(tab, window, cx));
            client
        })
    });
    let window = window.await.unwrap();
    let client = window.root(cx).unwrap();
    let tab = client.read_with(cx, |client, _| client.views().remove(0));
    let cx = &mut gpui::VisualTestContext::from_window(window.into(), cx);
    cx.simulate_accessibility_activation();
    let slow = skua.join("slow.cs");
    fs::write(&slow, "").unwrap();
    tab.update(cx, |tab, cx| {
        tab.load_script(slow, false, cx);
    });
    let started = Instant::now();
    while !temp.join("calls").exists() {
        assert!(started.elapsed() < Duration::from_secs(5));
        std::thread::sleep(Duration::from_millis(5));
    }
    for (file, message) in [
        ("empty.cs", None),
        ("unreadable.cs", Some("Inventory unavailable")),
        ("daily.cs", Some("Count")),
    ] {
        let path = skua.join(file);
        fs::write(&path, "").unwrap();
        tab.update(cx, |tab, cx| {
            tab.load_script(path, false, cx);
            assert!(tab.script.loading_options.is_some());
        });
        while tab.read_with(cx, |tab, _| tab.script.loading_options.is_some()) {
            tab.next_notification(Duration::ZERO, &app).await;
        }
        cx.run_until_parked();
        assert_eq!(
            tab.read_with(cx, |tab, _| tab.script.has_inputs()),
            message.is_some()
        );
        let Some(message) = message else { continue };
        tab.update(cx, |tab, cx| {
            tab.edit_inputs(cx);
            assert!(tab.script.loading_options.is_some());
            tab.edit_inputs(cx);
        });
        while tab.read_with(cx, |tab, _| tab.script.loading_options.is_some()) {
            tab.next_notification(Duration::ZERO, &app).await;
        }
        cx.run_until_parked();
        let result = tree(cx).to_string();
        assert_eq!(result.matches(message).count(), 1);
        let dialog = tab.read_with(cx, |tab, _| tab.script_ui.inputs().unwrap());
        dialog.update(cx, |dialog, cx| dialog.close(cx));
        cx.run_until_parked();
    }
    let calls = fs::read_to_string(temp.join("calls")).unwrap();
    assert_eq!(calls.lines().count(), 6);
    assert!(started.elapsed() < Duration::from_secs(10));
}

#[gpui::test]
fn the_window_and_saved_inputs_stay_in_step(cx: &mut gpui::TestAppContext) {
    let mut random = [0; 8];
    getrandom::getrandom(&mut random).unwrap();
    let temp = std::env::temp_dir().join(format!("mira-edits-{:x}", u64::from_ne_bytes(random)));
    let script = temp.join("scripts/wheel.ts");
    fs::create_dir_all(script.parent().unwrap()).unwrap();
    fs::write(
        &script,
        r#"export const inputs = {
                bankRewards: { type: "boolean", label: "Bank rewards", default: true },
                spins: { type: "number", label: "Spins", integer: true, min: 1, default: 1 },
            };"#,
    )
    .unwrap();
    fs::write(
        temp.join("inputs.json"),
        serde_json::to_vec(&serde_json::json!({
            fs::canonicalize(&script).unwrap().to_str().unwrap(): { "bankRewards": true, "spins": 1 }
        }))
        .unwrap(),
    )
    .unwrap();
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
    let form = form_of(&scripts, &script, cx);
    let spins = form.read_with(cx, |form, _| form.text(1).expect("a text field"));
    let run_values = |cx: &mut gpui::VisualTestContext| {
        cx.update(|_, cx| script_inputs::values(&script, cx).unwrap())
    };
    let expected = |banks: bool, spins: u64| {
        serde_json::json!({ "bankRewards": banks, "spins": spins })
            .as_object()
            .unwrap()
            .clone()
    };

    assert_eq!(run_values(cx), expected(true, 1));

    form.update(cx, |form, cx| form.set_draft(0, Draft::Toggle(false), cx));
    cx.run_until_parked();
    assert_eq!(run_values(cx), expected(false, 1));

    spins.update(cx, |input, cx| input.set_text("", cx));
    cx.run_until_parked();
    assert_eq!(
        run_values(cx),
        expected(false, 1),
        "an input shown as invalid is never handed to a run"
    );

    spins.update(cx, |input, cx| input.set_text("3", cx));
    cx.run_until_parked();
    assert_eq!(run_values(cx), expected(false, 3));

    cx.update(|_, cx| script_inputs::save(&script, expected(true, 7), cx));
    cx.run_until_parked();
    let shown = |cx: &mut gpui::VisualTestContext| {
        let spins = spins.read_with(cx, |input, _| input.text().to_owned());
        let banks = form.read_with(cx, |form, _| match &form.state {
            FormState::Fields { drafts, .. } => drafts[0].draft.clone(),
            _ => panic!("the inputs are loaded"),
        });
        (banks, spins)
    };
    assert_eq!(
        shown(cx),
        (Draft::Toggle(true), "7".to_owned()),
        "inputs saved from elsewhere show in the window"
    );
    assert_eq!(run_values(cx), expected(true, 7));

    spins.update(cx, |input, cx| input.set_text("", cx));
    cx.run_until_parked();
    cx.update(|_, cx| script_inputs::save(&temp.join("scripts/other.ts"), expected(false, 1), cx));
    cx.run_until_parked();
    assert_eq!(
        shown(cx),
        (Draft::Toggle(true), String::new()),
        "saving another script leaves a half-typed value alone"
    );
    fs::remove_dir_all(temp).unwrap();
}

fn open_damaged_library<'a>(
    temp: &Path,
    cx: &'a mut gpui::TestAppContext,
) -> (Entity<ScriptsWindow>, &'a mut gpui::VisualTestContext) {
    fs::write(temp.join("inputs.json"), "{").unwrap();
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
        let client = scripts_client(temp, cx);
        window.activate_window();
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
    cx.simulate_accessibility_activation();
    cx.run_until_parked();
    (scripts, cx)
}

#[test]
fn saved_inputs_can_be_recovered_without_a_working_input_form() {
    for source in [
        None,
        Some("export default function* () {}"),
        Some("export const inputs = {"),
    ] {
        let mut app = gpui::TestAppContext::single();
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("scripts/hunt.ts");
        if let Some(source) = source {
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, source).unwrap();
        }
        let (scripts, cx) = open_damaged_library(temp.path(), &mut app);
        assert!(cx.read(|cx| script_inputs::unreadable(&path, cx)));
        tab_to(&scripts, "Start fresh", cx);
        press_enter(cx);
        assert!(!tree(cx).to_string().contains("Start fresh"));
        assert!(cx.read(|cx| script_inputs::values(&path, cx).unwrap().is_empty()));
    }
}

#[gpui::test]
fn starting_fresh_saves_inputs_edited_while_they_were_unreadable(cx: &mut gpui::TestAppContext) {
    let mut random = [0; 8];
    getrandom::getrandom(&mut random).unwrap();
    let temp = std::env::temp_dir().join(format!("mira-fresh-{:x}", u64::from_ne_bytes(random)));
    let wheel = temp.join("scripts/wheel.ts");
    fs::create_dir_all(wheel.parent().unwrap()).unwrap();
    fs::write(
        &wheel,
        r#"export const inputs = {
                bankRewards: { type: "boolean", label: "Bank rewards", default: true },
            };"#,
    )
    .unwrap();
    let hunt = temp.join("scripts/hunt.ts");
    fs::write(
        &hunt,
        r#"export const inputs = { kills: { type: "number", label: "Kills", default: 5 } };"#,
    )
    .unwrap();
    let (scripts, cx) = open_damaged_library(&temp, cx);
    let select = |script: &Path, cx: &mut gpui::VisualTestContext| {
        scripts.update(cx, |scripts, cx| {
            scripts.pick(script.to_owned());
            cx.notify();
        });
        cx.run_until_parked();
    };
    select(&wheel, cx);
    form_of(&scripts, &wheel, cx)
        .update(cx, |form, cx| form.set_draft(0, Draft::Toggle(false), cx));
    select(&hunt, cx);

    assert_eq!(
        tree(cx)["nodes"]
            .as_object()
            .unwrap()
            .values()
            .filter(|node| node["aria"]["label"] == "Start fresh")
            .count(),
        1
    );
    tab_to(&scripts, "Start fresh", cx);
    press_enter(cx);
    let saved = |script: &Path, cx: &mut gpui::VisualTestContext| {
        cx.update(|_, cx| script_inputs::values(script, cx).unwrap())
    };
    assert_eq!(
        saved(&wheel, cx),
        serde_json::json!({ "bankRewards": false })
            .as_object()
            .unwrap()
            .clone()
    );
    assert_eq!(
        saved(&hunt, cx),
        serde_json::json!({ "kills": 5 })
            .as_object()
            .unwrap()
            .clone()
    );
    fs::remove_dir_all(temp).unwrap();
}

#[gpui::test]
fn the_inputs_bar_counts_inputs_to_fix_and_steps_through_them(cx: &mut gpui::TestAppContext) {
    let mut random = [0; 8];
    getrandom::getrandom(&mut random).unwrap();
    let temp = std::env::temp_dir().join(format!("mira-fix-{:x}", u64::from_ne_bytes(random)));
    let script = temp.join("scripts/inputs.ts");
    fs::create_dir_all(script.parent().unwrap()).unwrap();
    fs::write(
        &script,
        format!(
            "{}\nexport const meta = {{ description: \"Every kind of input.\" }};\n",
            include_str!("../../../../examples/inputs.ts")
        ),
    )
    .unwrap();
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
    cx.simulate_resize(gpui::size(px(MIN_WIDTH), px(MIN_HEIGHT)));
    cx.run_until_parked();
    let errors = |cx: &mut gpui::VisualTestContext| {
        scripts.read_with(cx, |scripts, cx| scripts.input_errors(&script, cx))
    };
    assert_eq!(errors(cx), 2);

    let text = |field: usize, cx: &mut gpui::VisualTestContext| {
        form_of(&scripts, &script, cx)
            .read_with(cx, |form, _| form.text(field).expect("a text field"))
    };
    let offset = text(4, cx);
    let focused = |input: &Entity<Input>, cx: &mut gpui::VisualTestContext| {
        cx.update(|window, cx| input.focus_handle(cx).is_focused(window))
    };
    let jump = |by: isize, cx: &mut gpui::VisualTestContext| {
        cx.update(|window, cx| {
            scripts.update(cx, |scripts, cx| scripts.jump_to_error(by, window, cx))
        });
        cx.run_until_parked();
    };
    jump(1, cx);
    assert!(focused(&offset, cx), "the first input to fix is Offset");
    jump(1, cx);
    let (viewport, room, scrolled, clearance) = scripts.read_with(cx, |scripts, cx| {
        let scroll = &scripts.library_navigation(cx).unwrap().detail;
        (
            scroll.bounds(),
            scroll.bounds_for_item(8).unwrap(),
            scroll.offset().y,
            error_bar_clearance(cx.theme()),
        )
    });
    assert!(
        room.top() + scrolled >= viewport.top()
            && room.bottom() + scrolled <= viewport.bottom() - clearance,
        "stepping to Room scrolls it into view: {room:?} in {viewport:?} at {scrolled:?}"
    );
    let room = form_of(&scripts, &script, cx)
        .read_with(cx, |form, cx| form.focus_handle(8, cx))
        .unwrap();
    assert!(cx.update(|window, _| room.is_focused(window)));
    jump(1, cx);
    assert!(
        focused(&offset, cx),
        "stepping past the last input wraps to the first"
    );

    offset.update(cx, |input, cx| input.set_text("3", cx));
    cx.run_until_parked();
    assert_eq!(errors(cx), 1);

    scripts.update(cx, |scripts, cx| {
        let end = scripts
            .library_navigation(cx)
            .unwrap()
            .detail
            .max_offset()
            .y;
        scripts
            .library_navigation(cx)
            .unwrap()
            .detail
            .set_offset(gpui::point(px(0.0), -end));
        cx.notify();
    });
    cx.run_until_parked();
    let (viewport, buy, scrolled, clearance) = scripts.read_with(cx, |scripts, cx| {
        let scroll = &scripts.library_navigation(cx).unwrap().detail;
        (
            scroll.bounds(),
            scroll.bounds_for_item(9).unwrap(),
            scroll.offset().y,
            error_bar_clearance(cx.theme()),
        )
    });
    assert!(
        buy.bottom() + scrolled <= viewport.bottom() - clearance,
        "scrolled to the end, Buy clears the bar and its fade: {buy:?} in {viewport:?} at {scrolled:?}"
    );
    fs::remove_dir_all(temp).unwrap();
}

#[gpui::test]
fn tabbing_through_inputs_keeps_the_focused_field_in_view(cx: &mut gpui::TestAppContext) {
    let mut random = [0; 8];
    getrandom::getrandom(&mut random).unwrap();
    let temp = std::env::temp_dir().join(format!("mira-tab-{:x}", u64::from_ne_bytes(random)));
    let script = temp.join("scripts/inputs.ts");
    fs::create_dir_all(script.parent().unwrap()).unwrap();
    fs::write(&script, include_str!("../../../../examples/inputs.ts")).unwrap();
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
    let input = |field: usize, cx: &mut gpui::VisualTestContext| {
        form_of(&scripts, &script, cx)
            .read_with(cx, |form, _| form.text(field).expect("a text field"))
    };
    let (name, offset) = (input(0, cx), input(4, cx));
    cx.update(|window, cx| window.focus(&name.focus_handle(cx), cx));
    cx.run_until_parked();
    for _ in 0..4 {
        cx.simulate_keystrokes("tab");
        cx.run_until_parked();
    }
    assert!(cx.update(|window, cx| offset.focus_handle(cx).is_focused(window)));
    let at_offset = scripts.read_with(cx, |scripts, cx| {
        scripts.library_navigation(cx).unwrap().detail.offset().y
    });
    assert!(
        at_offset < px(0.0),
        "Offset is below the fold, so tabbing to it scrolls"
    );
    for _ in 0..3 {
        cx.simulate_keystrokes("tab");
        cx.run_until_parked();
    }
    let at_mode = scripts.read_with(cx, |scripts, cx| {
        scripts.library_navigation(cx).unwrap().detail.offset().y
    });
    assert!(
        at_mode < at_offset,
        "tabbing on to Mode scrolls further, even with Offset still marked invalid"
    );
    fs::remove_dir_all(temp).unwrap();
}
