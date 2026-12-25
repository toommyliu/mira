use super::*;
use crate::{packages, scripting::catalog::CatalogEntry};

#[test]
fn search_and_the_chosen_source_narrow_the_list() {
    let entry = |name: &str, folder: Option<&str>, source: Option<usize>| CatalogEntry {
        source,
        path: PathBuf::from(name),
        name: name.to_owned(),
        folder: folder.map(str::to_owned),
        description: None,
        tags: vec![],
    };
    let source = |name: &str| ScriptSource {
        root: PathBuf::from(name),
        name: name.to_owned().into(),
        kind: SourceKind::Folder,
        problem: None,
    };
    let entries = [
        entry("daily.ts", None, None),
        CatalogEntry {
            name: "Frogzard hunt".into(),
            ..entry("hunt.ts", None, None)
        },
        entry("daily.ts", Some("weekly"), Some(0)),
        CatalogEntry {
            description: Some("Fights Dage the Evil.".into()),
            tags: vec!["Legion".into(), "boss".into()],
            ..entry("dage.ts", None, Some(0))
        },
        entry("spin.ts", None, Some(1)),
    ]
    .map(LibraryEntry::from);
    let sources = [source("community"), source("dailies"), source("unplugged")];
    let names_in = |query: &str, scope: Scope| -> Vec<String> {
        library_rows(&entries, &sources, query, scope)
            .iter()
            .map(|row| match row {
                Row::Source(index) => format!("[{}]", sources[*index].name),
                Row::Script(entry) => entry.name.to_string(),
            })
            .collect()
    };
    let names = |query: &str| names_in(query, Scope::All);
    assert_eq!(
        names(""),
        [
            "daily.ts",
            "Frogzard hunt",
            "[community]",
            "daily.ts",
            "dage.ts",
            "[dailies]",
            "spin.ts"
        ]
    );
    assert_eq!(names("daily"), ["daily.ts", "[community]", "daily.ts"]);
    assert_eq!(names("dailies"), ["[dailies]", "spin.ts"]);
    assert_eq!(names("weekly"), ["[community]", "daily.ts"]);
    assert_eq!(names("frogzard"), ["Frogzard hunt"]);
    assert_eq!(names("hunt.ts"), ["Frogzard hunt"]);
    assert_eq!(names("the evil"), ["[community]", "dage.ts"]);
    assert_eq!(names("legion"), ["[community]", "dage.ts"]);
    assert!(names("zzz").is_empty());
    assert_eq!(names_in("", Scope::BuiltIn), ["daily.ts", "Frogzard hunt"]);
    assert_eq!(names_in("", Scope::Source(0)), ["daily.ts", "dage.ts"]);
    assert_eq!(names_in("", Scope::Source(1)), ["spin.ts"]);
}

type Interaction = Box<dyn Fn(&mut gpui::HeadlessAppContext, gpui::AnyWindowHandle)>;

fn sources_fixture() -> PathBuf {
    let mut random = [0; 8];
    getrandom::getrandom(&mut random).unwrap();
    let temp = std::env::temp_dir().join(format!("mira-sources-{:x}", u64::from_ne_bytes(random)));
    let commit = "4e1c2f0".to_owned() + &"0".repeat(33);
    let receipt = format!(
        r#"{{"repository":1,"owner":"toommyliu","repo":"mira","path":"script-packages/dailies","branch":"main","commit":"{commit}","tree":"{commit}","files":{{}}}}"#
    );
    let farming = receipt.replace("script-packages/dailies", "script-packages/farming");
    let skua_receipt = format!(
        r#"{{"repository":2,"owner":"auqw","repo":"Scripts","path":"","branch":"Skua","commit":"{commit}","tree":"{commit}","files":{{}}}}"#
    );
    let ultras_receipt = format!(
        r#"{{"repository":3,"owner":"l0newolf12","repo":"UltrasLW","path":"","branch":"main","commit":"{commit}","tree":"{commit}","files":{{}}}}"#
    );
    for (file, contents) in [
        ("scripts/hunt.ts", ""),
        ("scripts/bosses/dage.ts", ""),
        ("community/daily.ts", ""),
        ("backup/scripts/old-hunt.ts", ""),
        (
            "packages/toommyliu-mira-dailies/package.json",
            r#"{"name":"Daily quests","mira":{}}"#,
        ),
        ("packages/toommyliu-mira-dailies/scripts/spin.ts", ""),
        (
            "packages/toommyliu-mira-dailies/.mira-install.json",
            receipt.as_str(),
        ),
        (
            "packages/farming/package.json",
            r#"{"name":"Farming","version":"1.2.0","description":"Gold, XP and class point farms.","mira":{}}"#,
        ),
        ("packages/farming/.mira-install.json", farming.as_str()),
        ("packages/farming/scripts/hunt.ts", ""),
        ("packages/farming/scripts/merge/yulgar.ts", ""),
        (
            "packages/future/package.json",
            r#"{"name":"Future","mira":{"requires":"9.0.0"}}"#,
        ),
        ("skua/Scripts/.mira-install.json", skua_receipt.as_str()),
        (
            "skua/Scripts/scripts.json",
            r#"[{"name":"Free Daily Boost","description":"Claims the daily boost reward you pick.","tags":["daily","boost","free"],"path":"Dailies/FreeDailyBoost.cs"}]"#,
        ),
        ("skua/Scripts/Dailies/FreeDailyBoost.cs", ""),
        ("skua/UltrasLW/.mira-install.json", ultras_receipt.as_str()),
        (
            "skua/UltrasLW/UltraDage_LW.cs",
            "/*\nname: Ultra Dage LW\ndescription: Four-player army script for Ultra Dage.\ntags: ultra, dage, army\n*/\nclass Dage { void ScriptMain(IScriptInterface bot) {} }",
        ),
    ] {
        let path = temp.join(file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, contents).unwrap();
    }
    temp
}

fn sources_window(temp: &Path) -> impl Fn(&mut Window, &mut App) -> Entity<ScriptsWindow> + Copy {
    move |window, cx| {
        crate::settings::init(temp.join("settings.json"), cx);
        crate::settings::collapse_sources(cx, |sources| *sources = Default::default());
        crate::settings::add_script_folder(temp.join("community"), cx);
        crate::settings::add_script_folder(temp.join("unplugged"), cx);
        crate::settings::add_script_folder(temp.join("backup/scripts"), cx);
        crate::packages::init(
            temp.join("packages"),
            temp.join("skua"),
            temp.join("github-token"),
            crate::script_inputs::PACKAGE_HOOKS,
            cx,
        );
        crate::packages::packages(cx).update(cx, |packages, _| {
            packages.mark(
                temp.join("packages/toommyliu-mira-dailies"),
                PackageStatus::Available(
                    crate::packages::Sha::parse(&("9a8b7c6".to_owned() + &"0".repeat(33))).unwrap(),
                ),
            );
            packages.mark(temp.join("packages/farming"), PackageStatus::Current);
        });
        crate::script_inputs::init(temp.join("inputs.json"), cx);
        crate::windows::shortcuts::apply(cx);
        cx.new(|cx| {
            let client = scripts_client(temp, cx);
            let mut scripts = ScriptsWindow::new(
                client,
                temp.join("scripts"),
                temp.join("types"),
                ToolTarget::Selected,
                window,
                cx,
            );
            scripts.shown = Some(ShownTab::fake(
                "Alt 1",
                crate::automation::settings::Automation::default(),
            ));
            scripts
        })
    }
}

#[test]
fn a_collapsed_source_header_keeps_its_whole_focus_ring() {
    let temp = sources_fixture();
    let middle = 218;
    let collapse = pointer(
        gpui::point(px(40.0), px(middle as f32)),
        Some(gpui::MouseButton::Left),
    );
    mira_ui::snapshot_with(
        "scripts-sources-packages-focused",
        gpui::size(px(WIDTH), px(HEIGHT)),
        sources_window(&temp),
        move |cx, window| {
            cx.update(|cx| crate::settings::collapse_sources(cx, |sources| sources.folders = true));
            update_scripts(cx, window, |_, cx| cx.notify());
            collapse(cx, window);
            assert!(
                cx.update(|cx| crate::settings::collapsed_sources(cx).packages),
                "the click collapses Packages"
            );
            for key in ["shift-tab", "tab"] {
                cx.update_window(window, |_, window, cx| {
                    window.dispatch_keystroke(gpui::Keystroke::parse(key).unwrap(), cx);
                })
                .unwrap();
                cx.run_until_parked();
            }
            let image = cx.capture_screenshot(window).unwrap();
            let scale = image.width() / WIDTH as u32;
            let middle = middle * scale;
            let row: Vec<_> = (0..image.width())
                .map(|x| *image.get_pixel(x, middle))
                .collect();
            let background = row[0];
            let edge = row
                .iter()
                .position(|pixel| *pixel != background)
                .expect("the focus ring around Packages");
            let ring = row[edge + scale as usize];
            let inside = edge
                + row[edge..]
                    .iter()
                    .position(|pixel| *pixel == background)
                    .unwrap();
            let gap = row[inside..]
                .iter()
                .position(|pixel| *pixel != background)
                .unwrap();
            assert!(
                gap >= 3 * scale as usize,
                "the focus ring touches the Packages label"
            );
            let column = edge as u32 + 30 * scale;
            let stroke = |rows: std::ops::Range<u32>| {
                rows.filter(|&y| *image.get_pixel(column, y) == ring)
                    .count()
            };
            let above = stroke(middle - 16 * scale..middle);
            let below = stroke(middle..middle + 16 * scale);
            assert!(above > 0, "the focus ring has no top edge");
            assert_eq!(above, below, "the sidebar clips the focus ring");
        },
    );
    fs::remove_dir_all(temp).unwrap();
}

#[test]
fn snapshot_script_sources() {
    let temp = sources_fixture();
    let size = gpui::size(px(WIDTH), px(HEIGHT));
    let build = sources_window(&temp);
    let select = |root: PathBuf| -> Interaction {
        Box::new(move |cx, window| {
            let page = Page::Library(Some(root.clone()));
            update_scripts(cx, window, move |scripts, cx| {
                scripts.set_page(page.clone(), cx)
            });
        })
    };
    let all_current = || -> Interaction {
        let pick = select(temp.join("packages/farming"));
        let dailies = temp.join("packages/toommyliu-mira-dailies");
        Box::new(move |cx, window| {
            cx.update(|cx| {
                crate::packages::packages(cx).update(cx, |packages, _| {
                    packages.mark(dailies.clone(), PackageStatus::Current)
                })
            });
            pick(cx, window);
        })
    };
    let shots: [(&str, Interaction); 12] = [
        (
            "scripts-sources-collapsed",
            Box::new(|cx, window| {
                cx.update(|cx| {
                    crate::settings::collapse_sources(cx, |sources| sources.folders = true)
                });
                update_scripts(cx, window, |_, cx| cx.notify())
            }),
        ),
        ("scripts-sources", Box::new(|_, _| {})),
        (
            "scripts-source-actions",
            Box::new({
                let pick = select(temp.join("packages/toommyliu-mira-dailies"));
                let open = pointer(
                    gpui::point(px(WIDTH - 24.0), px(62.0)),
                    Some(gpui::MouseButton::Left),
                );
                move |cx, window| {
                    pick(cx, window);
                    open(cx, window);
                }
            }),
        ),
        (
            "scripts-source-problem",
            select(temp.join("packages/future")),
        ),
        ("scripts-source-package", all_current()),
        (
            "scripts-source-update",
            select(temp.join("packages/toommyliu-mira-dailies")),
        ),
        ("scripts-source-folder", select(temp.join("community"))),
        ("scripts-source-default", select(temp.join("scripts"))),
        ("scripts-source-skua", select(temp.join("skua/Scripts"))),
        ("scripts-source-ultras", select(temp.join("skua/UltrasLW"))),
        (
            "scripts-source-default-actions",
            Box::new({
                let pick = select(temp.join("scripts"));
                let open = pointer(
                    gpui::point(px(WIDTH - 24.0), px(62.0)),
                    Some(gpui::MouseButton::Left),
                );
                move |cx, window| {
                    pick(cx, window);
                    open(cx, window);
                }
            }),
        ),
        (
            "scripts-updates-card",
            Box::new(pointer(gpui::point(px(159.0), px(341.0)), None)),
        ),
    ];
    for (name, interact) in shots {
        for written in mira_ui::snapshot_with(name, size, build, interact) {
            assert!(written.exists(), "{} was not written", written.display());
        }
    }
    let smallest = gpui::size(px(MIN_WIDTH), px(MIN_HEIGHT));
    let shots: [(&str, Interaction); 4] = [
        (
            "scripts-skua-update-min",
            Box::new({
                let skua = temp.join("skua/Scripts");
                let pick = select(skua.clone());
                move |cx, window| {
                    cx.update(|cx| {
                        let commit = packages::Sha::parse(&"c".repeat(40)).unwrap();
                        packages::packages(cx).update(cx, |p, _| {
                            p.mark(skua.clone(), PackageStatus::Available(commit));
                        });
                    });
                    pick(cx, window);
                }
            }),
        ),
        ("scripts-sources-min", Box::new(|_, _| {})),
        ("scripts-source-package-min", all_current()),
        (
            "scripts-source-update-min",
            select(temp.join("packages/toommyliu-mira-dailies")),
        ),
    ];
    for (name, interact) in shots {
        for written in mira_ui::snapshot_with(name, smallest, build, interact) {
            assert!(written.exists(), "{} was not written", written.display());
        }
    }
    fs::remove_dir_all(temp).unwrap();
}

#[gpui::test]
fn returning_to_the_window_picks_up_script_changes(cx: &mut gpui::TestAppContext) {
    use std::os::unix::fs::symlink;

    let mut random = [0; 8];
    getrandom::getrandom(&mut random).unwrap();
    let temp = std::env::temp_dir().join(format!("mira-refocus-{:x}", u64::from_ne_bytes(random)));
    let write = |file: &str, contents: &str| {
        let path = temp.join(file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, contents).unwrap();
    };
    let hunt = temp.join("scripts/hunt.ts");
    let source = include_str!("../../../../examples/hunt.ts");
    write("first.ts", source);
    write(
        "second.ts",
        &source.replace("name: \"Hunt\"", "name: \"Hunt Ultra\""),
    );
    fs::create_dir(temp.join("scripts")).unwrap();
    symlink(temp.join("first.ts"), &hunt).unwrap();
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
        crate::script_inputs::save(
            &hunt,
            [("kills".into(), 10.into())].into_iter().collect(),
            cx,
        );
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
    cx.run_until_parked();
    let names = |cx: &mut gpui::VisualTestContext| {
        scripts.read_with(cx, |scripts, cx| {
            scripts
                .rows(cx)
                .iter()
                .filter_map(|row| match row {
                    Row::Script(entry) => Some(entry.name.to_string()),
                    Row::Source(_) => None,
                })
                .collect::<Vec<_>>()
        })
    };
    assert_eq!(names(cx), ["Hunt"]);
    let kills = |cx: &mut gpui::VisualTestContext| {
        scripts.read_with(cx, |scripts, cx| {
            scripts.launch(cx).unwrap().1["kills"].clone()
        })
    };
    assert_eq!(kills(cx), 10);

    cx.deactivate_window();
    fs::remove_file(&hunt).unwrap();
    symlink(temp.join("second.ts"), &hunt).unwrap();
    cx.update(|window, _| window.activate_window());
    cx.run_until_parked();
    assert_eq!(kills(cx), 5);
    cx.deactivate_window();
    write("scripts/daily.ts", "");
    cx.update(|window, _| window.activate_window());
    cx.run_until_parked();
    assert_eq!(names(cx), ["daily.ts", "Hunt Ultra"]);

    scripts.update(cx, |scripts, cx| {
        scripts.pick(hunt.clone());
        cx.notify();
    });
    cx.run_until_parked();
    assert_eq!(kills(cx), 5);
    write("second.ts", &source.replace("default: 5", "default: 12"));
    write("scripts/daily.ts", "export const meta = { name: 'Daily' };");
    cx.update(|_, cx| drop(ScriptCatalog::refresh(cx)));
    cx.run_until_parked();
    assert_eq!(names(cx), ["Daily", "Hunt"]);
    assert_eq!(kills(cx), 12);
    fs::remove_dir_all(temp).unwrap();
}

#[gpui::test]
fn the_library_loads_the_scripts_in_view_and_lets_go_of_far_ones(cx: &mut gpui::TestAppContext) {
    let mut random = [0; 8];
    getrandom::getrandom(&mut random).unwrap();
    let temp = std::env::temp_dir().join(format!("mira-preload-{:x}", u64::from_ne_bytes(random)));
    let folder = temp.join("scripts");
    fs::create_dir_all(&folder).unwrap();
    for index in 0..150 {
        fs::write(
            folder.join(format!("s{index:03}.ts")),
            "export const inputs = { kills: { type: \"number\", label: \"Kills\" } };\nexport default function* () {}",
        )
        .unwrap();
    }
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
            folder.clone(),
            temp.join("types"),
            ToolTarget::Selected,
            window,
            cx,
        )
    });
    cx.simulate_resize(gpui::size(px(MIN_WIDTH), px(MIN_HEIGHT)));
    let settle = |cx: &mut gpui::VisualTestContext| {
        for _ in 0..3 {
            cx.run_until_parked();
            cx.update(|window, cx| window.simulate_next_frame(cx));
        }
        cx.run_until_parked();
    };
    settle(cx);
    let loaded = |name: &str, cx: &mut gpui::VisualTestContext| {
        let key = FormKey::Script(folder.join(name));
        scripts.read_with(cx, |scripts, _| scripts.forms.contains_key(&key))
    };
    assert!(
        loaded("s005.ts", cx),
        "a row in view loads before it's chosen"
    );
    assert!(!loaded("s100.ts", cx), "a row far out of view waits");

    for (name, text) in [("s003.ts", "many"), ("s004.ts", "7")] {
        let form = form_of(&scripts, &folder.join(name), cx);
        form.update(cx, |form, cx| {
            form.set_draft(0, Draft::Text(text.into()), cx)
        });
    }
    scripts.update(cx, |scripts, cx| {
        scripts.pick(folder.join("s120.ts"));
        cx.notify();
    });
    settle(cx);
    assert!(loaded("s118.ts", cx), "rows around the new position load");
    assert!(!loaded("s000.ts", cx), "rows left far behind let go");
    assert!(
        loaded("s003.ts", cx),
        "a form with edits that can't be saved stays"
    );
    assert!(
        !loaded("s004.ts", cx),
        "a form whose edits were saved lets go"
    );
    fs::remove_dir_all(temp).unwrap();
}

#[gpui::test]
fn search_covers_every_source_until_a_source_is_chosen(cx: &mut gpui::TestAppContext) {
    let mut random = [0; 8];
    getrandom::getrandom(&mut random).unwrap();
    let temp = std::env::temp_dir().join(format!("mira-search-{:x}", u64::from_ne_bytes(random)));
    let write = |file: &str, contents: &str| {
        let path = temp.join(file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, contents).unwrap();
    };
    write("scripts/hunt.ts", "");
    write(
        "packages/dailies/package.json",
        r#"{"name":"Dailies","mira":{}}"#,
    );
    write("packages/dailies/scripts/spin.ts", "");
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
        let scripts = ScriptsWindow::new(
            client,
            temp.join("scripts"),
            temp.join("types"),
            ToolTarget::Selected,
            window,
            cx,
        );
        window.focus(&scripts.focus, cx);
        scripts
    });
    cx.run_until_parked();
    let selected = |cx: &mut gpui::VisualTestContext| {
        scripts.read_with(cx, |scripts, cx| scripts.target(cx).map(|entry| entry.path))
    };
    let dailies = temp.join("packages/dailies");
    let choose_dailies = |cx: &mut gpui::VisualTestContext| {
        scripts.update(cx, |scripts, cx| {
            scripts.set_page(Page::Library(Some(dailies.clone())), cx)
        });
        cx.run_until_parked();
    };
    choose_dailies(cx);
    assert_eq!(selected(cx), Some(dailies.join("scripts/spin.ts")));

    let search = scripts.read_with(cx, |scripts, _| scripts.search.clone());
    cx.simulate_keystrokes("cmd-f");
    cx.simulate_input("hunt");
    cx.run_until_parked();
    assert_eq!(selected(cx), Some(temp.join("scripts/hunt.ts")));

    choose_dailies(cx);
    assert_eq!(
        search.read_with(cx, |search, _| search.text().to_owned()),
        ""
    );
    assert_eq!(selected(cx), Some(dailies.join("scripts/spin.ts")));

    fs::remove_dir_all(&dailies).unwrap();
    let dialogs = scripts.read_with(cx, |scripts, _| scripts.package_dialogs.clone());
    dialogs.update(cx, |_, cx| cx.emit(PackageEvent::Changed));
    cx.run_until_parked();
    assert_eq!(
        scripts.read_with(cx, |scripts, _| scripts.page.clone()),
        Page::Library(None)
    );
    assert_eq!(selected(cx), Some(temp.join("scripts/hunt.ts")));

    let output = scripts.update(cx, |scripts, cx| {
        scripts.set_page(Page::Log, cx);
        scripts.log.read(cx).search().clone()
    });
    cx.run_until_parked();
    cx.simulate_keystrokes("cmd-f");
    cx.simulate_input("error");
    assert_eq!(
        output.read_with(cx, |input, _| input.text().to_owned()),
        "error"
    );
    assert!(search.read_with(cx, |input, _| input.text().is_empty()));
    fs::remove_dir_all(temp).unwrap();
}

#[gpui::test]
fn a_long_source_name_leaves_room_for_its_problem_mark(cx: &mut gpui::TestAppContext) {
    let mut random = [0; 8];
    getrandom::getrandom(&mut random).unwrap();
    let temp =
        std::env::temp_dir().join(format!("mira-long-source-{:x}", u64::from_ne_bytes(random)));
    fs::create_dir_all(temp.join("scripts")).unwrap();
    let missing = temp.join("a folder whose name is far wider than the sidebar row");
    cx.update(mira_ui::init);
    let (scripts, cx) = cx.add_window_view(|window, cx| {
        crate::settings::init(temp.join("settings.json"), cx);
        crate::settings::add_script_folder(missing.clone(), cx);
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
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    let list = scripts.read_with(cx, |scripts, _| scripts.folder_scroll.bounds());
    let mark = cx.debug_bounds("source-mark").unwrap();
    assert!(
        mark.right() <= list.right() - px(8.0),
        "the problem mark stays inside the sources list: {mark:?} in {list:?}"
    );
    fs::remove_dir_all(temp).unwrap();
}

#[test]
fn sources_with_the_same_name_show_the_nearest_folder_that_tells_them_apart() {
    let rows = |rows: &[(&str, &[&str])]| -> Vec<(SharedString, Vec<String>)> {
        rows.iter()
            .map(|(name, segments)| {
                (
                    SharedString::from(*name),
                    segments.iter().map(|segment| segment.to_string()).collect(),
                )
            })
            .collect()
    };
    assert_eq!(
        qualifiers(&rows(&[
            ("scripts", &["Mira", "Documents", "~"]),
            ("scripts", &["aqw", "~"]),
            ("community", &["aqw", "~"]),
        ])),
        [Some("Mira".into()), Some("aqw".into()), None]
    );
    assert_eq!(
        qualifiers(&rows(&[
            ("scripts", &["Mira", "a", "~"]),
            ("scripts", &["Mira", "b", "~"]),
        ])),
        [Some("a/Mira".into()), Some("b/Mira".into())]
    );
}

#[test]
fn long_paths_drop_whole_folders_from_the_middle() {
    let fits = |limit: usize| move |text: &str| text.chars().count() <= limit;
    let path = "~/Documents/Mira/packages/story-scripts/scripts/merge/yulgar-merge.ts";
    assert_eq!(fit_path(path, fits(100)), path);
    assert_eq!(
        fit_path(path, fits(50)),
        "~/Documents/…/scripts/merge/yulgar-merge.ts"
    );
    assert_eq!(fit_path(path, fits(30)), "~/Documents/…/yulgar-merge.ts");
    assert_eq!(fit_path(path, fits(20)), "…/yulgar-merge.ts");
    assert_eq!(
        fit_path("/Volumes/aqw/community/bosses/dage.ts", fits(30)),
        "/Volumes/…/bosses/dage.ts"
    );
    assert_eq!(
        fit_path("~/Documents/dage.ts", fits(5)),
        "~/Documents/dage.ts"
    );
}
