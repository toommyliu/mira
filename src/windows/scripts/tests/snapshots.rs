use super::*;
use crate::tabs::{jobs::RunEvent, script_log::ScriptLog};

struct SkuaInputs(Entity<ScriptsWindow>, PathBuf);

impl Render for SkuaInputs {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let script = &self.1;
        let key = FormKey::Script(script.clone());
        let inputs = self.0.update(cx, |scripts, cx| {
            scripts.inputs(&theme, &key, script, window, cx)
        });
        div()
            .size_full()
            .window_surface(&theme)
            .p(theme.space(4.0))
            .child(
                v_flex()
                    .w(theme.layout.inspector)
                    .gap(theme.space(2.0))
                    .children(inputs),
            )
    }
}

#[test]
fn snapshot_skua_inputs() {
    let mut random = [0; 8];
    getrandom::getrandom(&mut random).unwrap();
    let temp =
        std::env::temp_dir().join(format!("mira-skua-inputs-{:x}", u64::from_ne_bytes(random)));
    let field =
        |key: &str, group: Option<&str>, label: &str, kind: InputKind| script_inputs::InputField {
            key: key.into(),
            group: group.map(Into::into),
            label: label.into(),
            description: None,
            kind,
        };
    let definition = Definition::new(vec![
        field(
            "BoostReward",
            None,
            "Choose Your Daily Boost Reward",
            InputKind::Select {
                options: vec!["LowestQuantOwned".into(), "EXP".into(), "Gold".into()],
                default: Some("LowestQuantOwned".into()),
            },
        ),
        field(
            "Generic:mode",
            Some("Generic"),
            "Mode",
            InputKind::Select {
                options: vec!["Farm".into(), "Buy".into()],
                default: Some("Farm".into()),
            },
        ),
        field(
            "Select:Sword",
            Some("Select"),
            "Abyssal Sword",
            InputKind::Boolean { default: true },
        ),
        field(
            "Select:Helm",
            Some("Select"),
            "Abyssal Helm",
            InputKind::Boolean { default: false },
        ),
    ]);
    let size = gpui::size(px(372.0), px(360.0));
    let unread = "Object reference not set to an instance of an object. (at CoreBots.CheckInventory(String item, Int32 quant, Boolean toInv) in CoreBots.cs:line 938)";
    let scenes = [
        (
            "scripts-skua-inputs",
            Ok(scripting::SkuaDescribed::Inputs(Some(definition))),
        ),
        (
            "scripts-skua-unread",
            Ok(scripting::SkuaDescribed::Unread(unread.to_string())),
        ),
        (
            "scripts-skua-error",
            Err("The Skua runner is missing.".into()),
        ),
    ];
    for (name, described) in scenes {
        let temp = temp.clone();
        for written in mira_ui::snapshot(name, size, move |window, cx| {
            let temp = temp.clone();
            crate::settings::init(temp.join("settings.json"), cx);
            crate::script_inputs::init(temp.join("script-inputs.json"), cx);
            crate::packages::init(
                temp.join("packages"),
                temp.join("skua"),
                temp.join("github-token"),
                crate::script_inputs::PACKAGE_HOOKS,
                cx,
            );
            let script = temp.join("skua/Scripts/Dailies/FreeDailyBoost.cs");
            let scripts = cx.new(|cx| {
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
            let shown = FormKey::Script(script.clone());
            let (read, unread) = inspector::skua_read(described.clone());
            scripts.update(cx, |scripts, cx| {
                scripts.loaded(
                    shown,
                    FormSource::Failed(scripts.generation),
                    read,
                    unread,
                    None,
                    cx,
                )
            });
            cx.new(|_| SkuaInputs(scripts, script))
        }) {
            assert!(written.exists(), "{} was not written", written.display());
        }
    }
}

struct OptionsPanels {
    scripts: Entity<ScriptsWindow>,
    rooms: [Entity<Input>; 5],
    minutes: [[Entity<Input>; 2]; 5],
    options: [(Option<ScriptOptions>, bool); 5],
}

fn watching() -> ScriptOptions {
    ScriptOptions {
        rooms: Rooms::Private {
            room: PrivateRoom::parse("4242"),
        },
        stalled: Rule {
            action: Some(WatchdogAction::Relogin),
            minutes: 20,
        },
        every: Rule {
            action: Some(WatchdogAction::Restart),
            minutes: 1440,
        },
        ..ScriptOptions::default()
    }
}

impl Render for OptionsPanels {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let layout = cx.theme().layout;
        let this = self.scripts.downgrade();
        let panels = (0..self.options.len()).map(|at| {
            let (options, skua) = self.options[at];
            div()
                .w(px(376.0))
                .p(layout.space(3.0))
                .rounded(px(8.0))
                .border_1()
                .border_color(cx.theme().border)
                .bg(cx.theme().popover)
                .child(options_panel(
                    this.clone(),
                    options,
                    self.rooms[at].clone(),
                    self.minutes[at].clone(),
                    skua,
                    cx,
                ))
        });
        h_flex()
            .size_full()
            .items_start()
            .gap(layout.space(4.0))
            .p(layout.space(4.0))
            .window_surface(cx.theme())
            .children(panels)
    }
}

#[test]
fn snapshot_options() {
    let mut random = [0; 8];
    getrandom::getrandom(&mut random).unwrap();
    let temp = std::env::temp_dir().join(format!("mira-options-{:x}", u64::from_ne_bytes(random)));
    let size = gpui::size(px(2008.0), px(540.0));
    for written in mira_ui::snapshot("scripts-options", size, move |window, cx| {
        let temp = temp.clone();
        crate::settings::init(temp.join("settings.json"), cx);
        crate::packages::init(
            temp.join("packages"),
            temp.join("skua"),
            temp.join("github-token"),
            crate::script_inputs::PACKAGE_HOOKS,
            cx,
        );
        let scripts = cx.new(|cx| {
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
        let pinned = ScriptOptions {
            rooms: Rooms::Private {
                room: PrivateRoom::parse("4242"),
            },
            ..ScriptOptions::default()
        };
        let public = ScriptOptions {
            rooms: Rooms::Public,
            ..ScriptOptions::default()
        };
        let options = [
            (Some(pinned), false),
            (Some(public), false),
            (None, false),
            (Some(pinned), true),
            (Some(watching()), false),
        ];
        let rooms = [
            ("4242", false),
            ("", true),
            ("", true),
            ("4242", true),
            ("4242", false),
        ]
        .map(|(text, disabled)| {
            cx.new(|cx| {
                let mut room = Input::new("Room", cx).placeholder("Random");
                room.set_text(text, cx);
                room.set_disabled(disabled, cx);
                room
            })
        });
        let minutes = options.map(|(options, _)| {
            WatchdogRule::ALL.map(|rule| {
                let saved = rule.saved(options.unwrap_or_default());
                cx.new(|cx| {
                    let mut input = rule.minutes_input(cx);
                    input.set_text(saved.minutes.to_string(), cx);
                    input.set_disabled(options.is_none() || saved.action.is_none(), cx);
                    input
                })
            })
        });
        cx.new(|_| OptionsPanels {
            scripts,
            rooms,
            minutes,
            options,
        })
    }) {
        assert!(written.exists(), "{} was not written", written.display());
    }
}

fn snapshot_window(
    name: &str,
    size: (f32, f32),
    tab: &'static str,
    files: &[(&str, &str)],
    setup: fn(&mut ScriptsWindow),
) {
    snapshot_window_with(name, size, tab, files, setup, |_, _| {});
}

const STRESS: &[(&str, &str)] = &[
    (
        "scripts/legion/daily-quests-and-weekly-bosses/ultra-bosses-with-a-very-long-folder-name/legion-revenant-fealty-and-exalted-crown-farm-with-fallbacks.ts",
        r#"export const meta = { name: "Legion Revenant fealty and Exalted Crown farm with every fallback room", description: "Farms all three Legion Fealty quests in order, banks the rewards between runs, swaps to the fallback room when the first one is full, and stops when the Exalted Crown drops or the bank has no free slot left. Needs Legion Revenant unlocked and at least 50 free inventory slots before it starts." };
export const inputs = {
  target: { type: "string", label: "The monster or the comma separated list of monsters this script should hunt first", description: "Use the exact in-game names, separated by commas, in the order the script should try them. Names with apostrophes are fine.", required: true },
  kills: { type: "number", label: "How many kills before banking the drops", description: "A whole number from 1 to 100000.", integer: true, min: 1, max: 100000, default: 100000 },
  loot: { type: "boolean", label: "Pick up every drop including the ones nobody wants", description: "Turn this off if the inventory fills up before the run ends, which it will." },
  mode: { type: "select", label: "Mode", options: ["Farm the quest items only and skip everything else", "Quest", "Merge"], default: "Farm the quest items only and skip everything else" },
  buy: { type: "select", label: "Buy", options: ["Exalted Crown of the Undead Legion Champion", "Helm of the Eternal Void Highlord", "Cape", "Sword", "Shield", "Pet"], multiple: true, default: ["Exalted Crown of the Undead Legion Champion", "Helm of the Eternal Void Highlord", "Cape"] },
} as const;
export default function* () {}"#,
    ),
    (
        "scripts/Wwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwww.ts",
        "",
    ),
    ("scripts/a.ts", ""),
    (
        "packages/long/package.json",
        r#"{"name":"The Complete Legion Revenant And Void Highlord Farming Collection","version":"12.345.6789-beta.12","description":"Every farm the community has written for Legion Revenant, Void Highlord, Archmage and the seasonal events, kept up to date weekly by volunteers.","mira":{}}"#,
    ),
    ("packages/long/scripts/daily.ts", ""),
];

#[test]
fn snapshot_stress() {
    let select: fn(&mut ScriptsWindow) = |_| {};
    for (name, size) in [
        ("stress-scripts", (WIDTH, HEIGHT)),
        ("stress-scripts-min", (MIN_WIDTH, MIN_HEIGHT)),
    ] {
        snapshot_window(
            name,
            size,
            "Sepulchure farm alt with a long name",
            STRESS,
            select,
        );
    }
    for (name, size) in [
        ("stress-scripts-long", (WIDTH, 900.0)),
        ("stress-scripts-long-min", (MIN_WIDTH, MIN_HEIGHT)),
    ] {
        snapshot_window(name, size, "Alt 1", STRESS, |scripts| {
            scripts.pick(scripts.folder.join(
                "legion/daily-quests-and-weekly-bosses/ultra-bosses-with-a-very-long-folder-name/legion-revenant-fealty-and-exalted-crown-farm-with-fallbacks.ts",
            ));
        });
    }
    snapshot_window_with(
        "stress-scripts-package-min",
        (MIN_WIDTH, MIN_HEIGHT),
        "Alt 1",
        STRESS,
        |_| {},
        |cx, window| {
            update_scripts(cx, window, |scripts, cx| {
                let root = scripts.library.as_ref().and_then(|library| {
                    library
                        .sources
                        .iter()
                        .find(|source| source.root.ends_with("long"))
                        .map(|source| source.root.clone())
                });
                if let Some(root) = root {
                    scripts.set_page(Page::Library(Some(root)), cx);
                }
            });
        },
    );
}

const NESTED: &[(&str, &str)] = &[
    ("scripts/hunt.ts", ""),
    ("scripts/bosses/dage.ts", ""),
    ("scripts/legion/daily-quests/ultras/temple.ts", ""),
    (
        "scripts/legion/daily-quests/ultras/void-highlord-farm.ts",
        r#"export const meta = { name: "Void Highlord farm" };"#,
    ),
    (
        "packages/community/package.json",
        r#"{"name":"Community","version":"1.4.0","mira":{}}"#,
    ),
    ("packages/community/scripts/daily.ts", ""),
    ("packages/community/scripts/bosses/nulgath.ts", ""),
];

#[test]
fn snapshot_library() {
    for (name, size, tab) in [
        ("scripts-nested", (WIDTH, HEIGHT), "Alt 1"),
        ("scripts-nested-min", (MIN_WIDTH, MIN_HEIGHT), "Alt 1"),
        (
            "scripts-long-tab-min",
            (MIN_WIDTH, MIN_HEIGHT),
            "Sepulchure farm alt with a long name",
        ),
    ] {
        snapshot_window(name, size, tab, NESTED, |_| {});
    }
    snapshot_window_with(
        "scripts-search-min",
        (MIN_WIDTH, MIN_HEIGHT),
        "Alt 1",
        NESTED,
        |scripts| scripts.page = Page::Queue,
        |cx, window| {
            update_scripts(cx, window, |scripts, cx| {
                scripts
                    .search
                    .update(cx, |search, cx| search.set_text("daily", cx))
            })
        },
    );
    snapshot_window(
        "scripts-filtered-min",
        (MIN_WIDTH, MIN_HEIGHT),
        "Alt 1",
        NESTED,
        |scripts| {
            scripts.page = Page::Library(Some(
                scripts.folder.with_file_name("packages").join("community"),
            ))
        },
    );
}

#[test]
fn snapshot_toasts_in_the_pane() {
    use mira_ui::primitives::Toast;

    for (name, toast) in [
        (
            "scripts-toast-installing-min",
            Toast::new("Installing package…")
                .loading()
                .action("Cancel", |_, _| {}),
        ),
        (
            "scripts-toast-installed-min",
            Toast::new("Installed Dailies").tone(Tone::Success),
        ),
        (
            "scripts-toast-failed-min",
            Toast::new("Couldn't install package")
                .body("Couldn't find o/missing. If it's private, add a GitHub token in Settings.")
                .tone(Tone::Danger)
                .action("Retry", |_, _| {}),
        ),
    ] {
        snapshot_window_with(
            name,
            (MIN_WIDTH, MIN_HEIGHT),
            "Alt 1",
            NESTED,
            |_| {},
            move |cx, window| {
                update_scripts(cx, window, |scripts, cx| {
                    Toaster::push(&scripts.toasts, toast.clone(), cx);
                })
            },
        );
    }
}

#[test]
fn snapshot_preset_menu() {
    snapshot_window_with(
        "scripts-save-preset",
        (MIN_WIDTH, MIN_HEIGHT),
        "Alt 1",
        &[(
            "scripts/hunt.ts",
            include_str!("../../../../examples/hunt.ts"),
        )],
        |_| {},
        |cx, window| {
            pointer(
                gpui::point(px(703.0), px(62.0)),
                Some(gpui::MouseButton::Left),
            )(cx, window);
            cx.update_window(window, |_, window, cx| {
                cx.write_to_clipboard(gpui::ClipboardItem::new_string("W".repeat(40)));
                window.dispatch_keystroke(gpui::Keystroke::parse("cmd-v").unwrap(), cx);
            })
            .unwrap();
        },
    );
    for (name, long, label) in [
        ("scripts-presets", false, "Daily restock"),
        (
            "scripts-presets-long",
            true,
            "Weekly restock for daily quests",
        ),
        ("scripts-presets-wide", true, &"M".repeat(32)),
    ] {
        let mut source = include_str!("../../../../examples/farm.ts").to_owned();
        if long {
            source = source.replace(
                "name: \"Farm\"",
                "name: \"Farm every reagent for the ArchMage quest and replenish all daily crafting materials\"",
            );
        }
        snapshot_window_with(
            name,
            (MIN_WIDTH, MIN_HEIGHT),
            "Alt 1",
            &[("scripts/farm.ts", &source)],
            |_| {},
            move |cx, window| {
                update_scripts(cx, window, |scripts, cx| {
                    let path = scripts.folder.join("farm.ts");
                    crate::script_inputs::edit(&path, cx, |i| {
                        if !i.presets.is_empty() {
                            return;
                        }
                        let values = |quantity: u32| {
                            serde_json::json!({
                                "monster": "Skeleton Warrior",
                                "item": "Bone Dust",
                                "quantity": quantity
                            })
                            .as_object()
                            .unwrap()
                            .clone()
                        };
                        i.create(&"W".repeat(32), values(1000));
                        i.create(label, values(500));
                        i.current = values(750);
                    });
                    cx.notify();
                });
                if !long {
                    pointer(
                        gpui::point(px(663.0), px(62.0)),
                        Some(gpui::MouseButton::Left),
                    )(cx, window);
                    pointer(gpui::point(px(644.0), px(99.0)), None)(cx, window);
                }
            },
        );
    }
}

#[test]
fn snapshot_inputs_in_the_inspector() {
    for (name, size) in [
        ("scripts-inputs", (WIDTH, 760.0)),
        ("scripts-inputs-min", (MIN_WIDTH, MIN_HEIGHT)),
    ] {
        snapshot_window(name, size, "Alt 1", INPUTS, |_| {});
    }
    snapshot_window(
        "scripts-inputs-ready-min",
        (MIN_WIDTH, MIN_HEIGHT),
        "Alt 1",
        &[(
            "scripts/hunt.ts",
            include_str!("../../../../examples/hunt.ts"),
        )],
        |_| {},
    );
    snapshot_window(
        "scripts-no-inputs-min",
        (MIN_WIDTH, MIN_HEIGHT),
        "Alt 1",
        &[(
            "scripts/daily.ts",
            r#"export const meta = { name: "Daily", description: "Run daily" };"#,
        )],
        |_| {},
    );
}

const SKUA: &[(&str, &str)] = &[
    ("skua/Scripts/.mira-install.json", RECEIPT),
    (
        "skua/Scripts/scripts.json",
        r#"[{"name":"Free Daily Boost","description":"Claims the daily boost reward you pick.","tags":["daily"],"path":"Dailies/FreeDailyBoost.cs"}]"#,
    ),
    ("skua/Scripts/CoreBots.cs", ""),
    ("skua/Scripts/Dailies/FreeDailyBoost.cs", ""),
];

#[test]
fn snapshot_skua_preset_and_unfinished_inputs() {
    for name in ["scripts-skua-preset", "scripts-skua-unfinished"] {
        snapshot_window_with(
            name,
            (MIN_WIDTH, MIN_HEIGHT),
            "Alt 1",
            SKUA,
            |scripts| {
                scripts.page = Page::Library(Some(scripts.skua.clone()));
                let path = scripts.skua.join("Dailies/FreeDailyBoost.cs");
                scripts
                    .skua_options
                    .insert(path.clone(), count_options(&path));
            },
            move |cx, window| {
                update_scripts(cx, window, |scripts, cx| {
                    let path = scripts.skua.join("Dailies/FreeDailyBoost.cs");
                    script_inputs::edit(&path, cx, |inputs| {
                        if inputs.presets.is_empty() {
                            inputs.create(
                                "Daily restock",
                                [("Count".into(), 7.into())].into_iter().collect(),
                            );
                        }
                    });
                });
                if name == "scripts-skua-unfinished" {
                    update_scripts(cx, window, |scripts, cx| {
                        let path = scripts.skua.join("Dailies/FreeDailyBoost.cs");
                        scripts
                            .inputs_form(&FormKey::Script(path.clone()))
                            .unwrap()
                            .update(cx, |form, cx| form.set_draft(0, Draft::Text("".into()), cx));
                        fs::write(path, "// changed").unwrap();
                        scripts.rescan(cx);
                    });
                }
            },
        );
    }
}

#[test]
fn snapshot_empty_library_input_recovery() {
    snapshot_window(
        "scripts-empty-damaged-inputs",
        (MIN_WIDTH, MIN_HEIGHT),
        "Alt 1",
        &[("inputs.json", "{")],
        |_| {},
    );
}

#[test]
fn snapshot_skua_input_recovery() {
    snapshot_window(
        "scripts-skua-retry",
        (MIN_WIDTH, MIN_HEIGHT),
        "Alt 1",
        SKUA,
        |scripts| {
            scripts.page = Page::Library(Some(scripts.skua.clone()));
            let path = scripts.skua.join("Dailies/FreeDailyBoost.cs");
            scripts
                .skua_options
                .insert(path.clone(), unread_options(&path));
        },
    );
    let mut files = SKUA.to_vec();
    files.push(("inputs.json", "{"));
    for (name, size) in [
        ("scripts-skua-store", (MIN_WIDTH, MIN_HEIGHT)),
        ("scripts-skua-store-full", (WIDTH, HEIGHT)),
    ] {
        snapshot_window(name, size, "Alt 1", &files, |scripts| {
            scripts.page = Page::Library(Some(scripts.skua.clone()))
        });
    }
    for (name, unread) in [
        ("scripts-skua-queue-recovery", false),
        ("scripts-skua-queue-unread", true),
    ] {
        snapshot_window_with(
            name,
            (MIN_WIDTH, MIN_HEIGHT),
            "Alt 1",
            SKUA,
            |_| {},
            move |cx, window| {
                cx.update_window(window, |root, window, cx| {
                    let scripts = root.downcast::<ScriptsWindow>().unwrap();
                    let client = scripts.read(cx).client.clone();
                    let tab = cx.new(|cx| PlayerView::detached(window, cx));
                    client.update(cx, |client, cx| client.hold(tab, window, cx));
                    scripts.update(cx, |scripts, cx| {
                        scripts.show(cx);
                        let path = scripts.skua.join("Dailies/FreeDailyBoost.cs");
                        scripts.skua_options.insert(
                            path.clone(),
                            if unread {
                                unread_options(&path)
                            } else {
                                count_options(&path)
                            },
                        );
                        scripts.edit_queue(cx, |queue| {
                            let id = queue.add(path, Values::new());
                            queue.set_values(id, None);
                        });
                        scripts.set_page(Page::Queue, cx);
                    });
                })
                .unwrap();
                cx.run_until_parked();
            },
        );
    }
}

#[test]
fn snapshot_skua_library() {
    let mut installed = SKUA.to_vec();
    installed[0].1 = SKUA_RECEIPT;
    snapshot_window(
        "scripts-skua-loading",
        (MIN_WIDTH, MIN_HEIGHT),
        "Alt 1",
        &installed,
        |scripts| scripts.page = Page::Library(Some(scripts.skua.clone())),
    );
    snapshot_window(
        "scripts-skua-library",
        (MIN_WIDTH, MIN_HEIGHT),
        "Alt 1",
        SKUA,
        |scripts| {
            scripts.page = Page::Library(Some(scripts.skua.clone()));
            let path = scripts.skua.join("Dailies/FreeDailyBoost.cs");
            scripts
                .skua_options
                .insert(path.clone(), count_options(&path));
        },
    );
}

#[test]
fn snapshot_core_bots() {
    use crate::accounts::core_bots::Gear;
    use crate::windows::core_bots::Wardrobe;
    for (name, size) in [
        ("scripts-core-bots", (WIDTH, HEIGHT)),
        ("scripts-core-bots-min", (MIN_WIDTH, MIN_HEIGHT)),
        ("scripts-core-bots-tall", (WIDTH, 2400.0)),
    ] {
        snapshot_window_with(
            name,
            size,
            "Alt 1",
            SKUA,
            |scripts| scripts.page = Page::CoreBots,
            |cx, window| {
                cx.update_window(window, |root, _, cx| {
                    let scripts = root.downcast::<ScriptsWindow>().unwrap();
                    let page = scripts.update(cx, |scripts, _| {
                        scripts.shown = Some(ShownTab::fake("Alt 1", Default::default()));
                        scripts.core_bots.clone()
                    });
                    page.update(cx, |page, cx| {
                        page.fake(
                            "hero",
                            "PrivateRooms: True\nPrivateRoomNr: 4242\nSoloClassSelect: Legion Revenant\nSoloModeSelect: Solo\nFarmClassSelect: Lich\nFarmEquipCheck: False\nHelm1Select: Hollowborn Reaper's Hood\nWeapon1Select: Necrotic Sword of Doom\nAntiLag: False\n",
                            Some(Wardrobe::fake(
                                &["ArchPaladin", "Legion Revenant", "Lich"],
                                &[
                                    (Gear::Helm, &["Hollowborn Reaper's Hood"]),
                                    (Gear::Weapon, &["Necrotic Sword of Doom"]),
                                ],
                            )),
                            [
                                ("Legion Revenant".to_owned(), vec!["Base", "Solo", "Farm"]),
                                ("Lich".to_owned(), vec!["Base"]),
                            ]
                            .into_iter()
                            .collect(),
                            cx,
                        )
                    });
                })
                .unwrap();
                cx.run_until_parked();
            },
        );
    }
}

#[test]
fn snapshot_inputs_scrolled_to_the_end() {
    snapshot_window_with(
        "scripts-inputs-end-min",
        (MIN_WIDTH, MIN_HEIGHT),
        "Alt 1",
        INPUTS,
        |_| {},
        |cx, window| {
            update_scripts(cx, window, |scripts, cx| {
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
        },
    );
}

#[test]
fn snapshot_options_open_from_the_sidebar() {
    let pages: [(&str, fn(&mut ScriptsWindow)); 3] = [
        ("scripts-options-open-min", |_| {}),
        ("scripts-options-open-queue-min", |scripts| {
            scripts.page = Page::Queue
        }),
        ("scripts-options-open-log-min", |scripts| {
            scripts.page = Page::Log
        }),
    ];
    for (name, setup) in pages {
        snapshot_window_with(
            name,
            (MIN_WIDTH, MIN_HEIGHT),
            "Alt 1",
            NESTED,
            setup,
            open_options,
        );
    }
}

fn open_options(cx: &mut gpui::HeadlessAppContext, window: gpui::AnyWindowHandle) {
    let position = gpui::point(px(100.0), px(MIN_HEIGHT - 50.0));
    for event in [
        gpui::PlatformInput::MouseDown(gpui::MouseDownEvent {
            position,
            button: gpui::MouseButton::Left,
            click_count: 1,
            first_mouse: false,
            modifiers: Default::default(),
        }),
        gpui::PlatformInput::MouseUp(gpui::MouseUpEvent {
            position,
            button: gpui::MouseButton::Left,
            click_count: 1,
            modifiers: Default::default(),
        }),
    ] {
        cx.update_window(window, |_, window, cx| {
            window.dispatch_event(event, cx);
        })
        .expect("click Options");
        cx.run_until_parked();
    }
}

fn fill_log(log: &mut ScriptLog, cx: &mut Context<ScriptLog>) {
    use crate::scripting::{Level, Limit};
    let sink = log.sink();
    fn ended(outcome: Outcome) -> RunEvent {
        RunEvent::Ended {
            outcome,
            took: Duration::from_secs(192),
        }
    }
    log.run(
        "Hunt".into(),
        RunEvent::Started {
            place: Some((1, 2)),
        },
        cx,
    );
    sink.push(Level::Info, "hunting Frogzard (#3) in Enter");
    sink.push(Level::Info, "killed 1/5");
    for _ in 0..14 {
        sink.push(
            Level::Info,
            "no live Frogzard in the map, waiting for a respawn",
        );
    }
    sink.push(Level::Info, "hunting Frogzard (#2) in Enter");
    sink.push(
        Level::Debug,
        r#"target {"monMapId":2,"name":"Frogzard","cell":"Enter","hp":1250,"maxHp":1250,"state":"alive"}"#,
    );
    sink.push(Level::Info, "killed 2/5");
    sink.push(
        Level::Warn,
        "A subscription fell behind and dropped what it was holding.",
    );
    for kill in 3..=5 {
        sink.push(Level::Info, &format!("killed {kill}/5"));
    }
    log.run("Hunt".into(), ended(Outcome::Completed), cx);
    log.run(
        "Daily quests".into(),
        RunEvent::Started {
            place: Some((2, 2)),
        },
        cx,
    );
    sink.push(Level::Info, "accepting Bounty Hunter's Drone Parts");
    log.run("Daily quests".into(), RunEvent::Interrupted, cx);
    log.run(
        "Daily quests".into(),
        RunEvent::Started {
            place: Some((2, 2)),
        },
        cx,
    );
    sink.push(Level::Info, "accepting Bounty Hunter's Drone Parts");
    log.run(
        "Daily quests".into(),
        ended(Outcome::Failed {
            message:
                "Couldn't find Ultra Avatar Tyndarius in r4 of ultratyndarius after 30 seconds."
                    .into(),
            stack: Some("    at hunt (daily.ts:42:11)\n    at default (daily.ts:88:5)".into()),
        }),
        cx,
    );
    log.run("Farm".into(), RunEvent::Started { place: None }, cx);
    sink.push(
        Level::Error,
        "Error: no quest 9999\n    at accept (farm.ts:12:3)",
    );
    log.run("Farm".into(), ended(Outcome::Killed(Limit::Turn)), cx);
}

fn show_log(
    fill: fn(&mut ScriptLog, &mut Context<ScriptLog>),
) -> impl Fn(&mut gpui::HeadlessAppContext, gpui::AnyWindowHandle) {
    move |cx, window| {
        cx.update_window(window, |root, _, cx| {
            let scripts = root.downcast::<ScriptsWindow>().unwrap();
            let log = cx.new(|cx| {
                let mut log = ScriptLog::new(cx);
                fill(&mut log, cx);
                log
            });
            scripts.update(cx, |scripts, cx| {
                scripts.page = Page::Log;
                scripts.log.update(cx, |page, cx| page.show(Some(log), cx));
            });
        })
        .unwrap();
        cx.run_until_parked();
    }
}

fn pointer_at(
    cx: &mut gpui::HeadlessAppContext,
    window: gpui::AnyWindowHandle,
    events: Vec<gpui::PlatformInput>,
) {
    for event in events {
        cx.update_window(window, |_, window, cx| {
            window.dispatch_event(event, cx);
        })
        .unwrap();
        cx.run_until_parked();
    }
}

fn click(x: f32, y: f32, shift: bool) -> Vec<gpui::PlatformInput> {
    let position = gpui::point(px(x), px(y));
    let modifiers = gpui::Modifiers {
        shift,
        ..Default::default()
    };
    vec![
        gpui::PlatformInput::MouseDown(gpui::MouseDownEvent {
            position,
            button: gpui::MouseButton::Left,
            click_count: 1,
            first_mouse: false,
            modifiers,
        }),
        gpui::PlatformInput::MouseUp(gpui::MouseUpEvent {
            position,
            button: gpui::MouseButton::Left,
            click_count: 1,
            modifiers,
        }),
    ]
}

#[test]
fn snapshot_log_scrolled_back() {
    let show = show_log(fill_log);
    snapshot_window_with(
        "scripts-log-scrolled-back",
        (WIDTH, HEIGHT),
        "Alt 1",
        NESTED,
        |_| {},
        move |cx, window| {
            show(cx, window);
            let scroll = gpui::PlatformInput::Scroll(gpui::ScrollEvent {
                position: gpui::point(px(500.0), px(300.0)),
                delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.0), px(118.0))),
                ..Default::default()
            });
            pointer_at(cx, window, vec![scroll]);
            pointer_at(cx, window, click(500.0, 150.0, false));
            pointer_at(cx, window, click(500.0, 190.0, true));
        },
    );
}

fn fill_midnight(log: &mut ScriptLog, after: u32, cx: &mut Context<ScriptLog>) {
    use crate::scripting::Level;
    use chrono::TimeZone as _;
    let at = |day, hour, minute, second| {
        chrono::Local
            .with_ymd_and_hms(2026, 11, day, hour, minute, second)
            .unwrap()
    };
    for (second, kill) in [(31, 37), (38, 38), (44, 39), (52, 40), (58, 41)] {
        log.record(
            at(23, 23, 59, second),
            Level::Info,
            &format!("killed {kill}/50"),
            cx,
        );
    }
    log.record(
        at(24, 0, 0, 1),
        Level::Warn,
        "low on potions after 41 kills",
        cx,
    );
    for step in 0..after {
        let seconds = 4 + step * 7;
        log.record(
            at(24, 0, seconds / 60, seconds % 60),
            Level::Info,
            &format!("hunting Frogzard (#{}) in Enter", step % 4 + 1),
            cx,
        );
    }
}

#[test]
fn snapshot_log_across_midnight() {
    let few: fn(&mut ScriptLog, &mut Context<ScriptLog>) = |log, cx| fill_midnight(log, 4, cx);
    let many: fn(&mut ScriptLog, &mut Context<ScriptLog>) = |log, cx| fill_midnight(log, 40, cx);
    for (name, fill) in [
        ("scripts-log-midnight", few),
        ("scripts-log-midnight-pinned", many),
    ] {
        snapshot_window_with(
            name,
            (MIN_WIDTH, MIN_HEIGHT),
            "Alt 1",
            NESTED,
            |_| {},
            show_log(fill),
        );
    }
}

#[test]
fn snapshot_log() {
    for (name, size) in [
        ("scripts-log", (WIDTH, HEIGHT)),
        ("scripts-log-min", (MIN_WIDTH, MIN_HEIGHT)),
    ] {
        snapshot_window_with(name, size, "Alt 1", NESTED, |_| {}, show_log(fill_log));
    }
}

#[test]
fn snapshot_empty_pages() {
    let pages: [(&str, &[(&str, &str)], fn(&mut ScriptsWindow)); 3] = [
        ("scripts-empty-min", &[], |_| {}),
        ("scripts-queue-min", NESTED, |scripts| {
            scripts.page = Page::Queue
        }),
        ("scripts-log-no-tab-min", NESTED, |scripts| {
            scripts.page = Page::Log
        }),
    ];
    for (name, files, setup) in pages {
        snapshot_window(name, (MIN_WIDTH, MIN_HEIGHT), "Alt 1", files, setup);
    }
}

const LONG_ERROR: &str = "Couldn't find Ultra Avatar Tyndarius in r4 of ultratyndarius after 30 seconds. Check that the cell matches the map and that the monster spawns while you're in the room.
Cells visited: Enter, r1, r2, r3, r4.";

struct Headers {
    client: Followed,
    shown: Option<ShownTab>,
    statuses: Vec<(String, Activity, bool)>,
}

impl Render for Headers {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        v_flex()
            .size_full()
            .window_surface(&theme)
            .children(self.statuses.iter().map(|(text, activity, stoppable)| {
                let failure = text.strip_prefix("hunt failed: ").map(|message| Failure {
                    title: "hunt failed".into(),
                    script: "~/Mira/scripts/hunt.ts".into(),
                    message: message.to_owned().into(),
                });
                shown_tab::header(
                    "Scripts",
                    TabBinding {
                        client: &mut self.client,
                        target: &mut ToolTarget::Selected,
                        shown: &mut self.shown,
                    },
                    |_, _, _| {},
                    window,
                    cx,
                )
                .child(run_status(
                    RunStatus {
                        text: text.clone().into(),
                        activity: *activity,
                        message: matches!(activity, Activity::Running)
                            .then(|| "18/50 Bone Dust".into()),
                        stop: stoppable.then_some("hunt".into()),
                        failure,
                    },
                    |_, _, _| {},
                    |_, _| {},
                    &theme,
                ))
            }))
    }
}

fn snapshot_headers(
    name: &str,
    height: f32,
    statuses: Vec<(String, Activity, bool)>,
    interact: impl Fn(&mut gpui::HeadlessAppContext, gpui::AnyWindowHandle),
) {
    let mut random = [0; 8];
    getrandom::getrandom(&mut random).unwrap();
    let temp = std::env::temp_dir().join(format!("mira-headers-{:x}", u64::from_ne_bytes(random)));
    let size = gpui::size(px(MIN_WIDTH), px(height));
    let build = |_: &mut Window, cx: &mut App| {
        crate::settings::init(temp.join("settings.json"), cx);
        cx.new(|cx| Headers {
            client: Followed::fake(scripts_client(&temp, cx)),
            shown: Some(ShownTab::fake("Alt 1", Default::default())),
            statuses: statuses.clone(),
        })
    };
    for written in mira_ui::snapshot_with(name, size, build, interact) {
        assert!(written.exists(), "{} was not written", written.display());
    }
}

#[test]
fn snapshot_run_status_in_the_header() {
    let statuses = [
        ("Running hunt".to_owned(), Activity::Running, true),
        (
            "hunt is waiting for you".to_owned(),
            Activity::NeedsYou,
            true,
        ),
        ("Stopping hunt".to_owned(), Activity::Waiting, false),
        ("hunt stopped".to_owned(), Activity::Stopped, false),
        (
            "hunt failed: Bank is full".to_owned(),
            Activity::Failed,
            false,
        ),
        (
            format!("hunt failed: {LONG_ERROR}"),
            Activity::Failed,
            false,
        ),
        (
            "Running void-highlord-farm-with-a-very-long-script-name".to_owned(),
            Activity::Running,
            true,
        ),
    ];
    snapshot_headers(
        "scripts-run-status",
        statuses.len() as f32 * 38.0,
        statuses.into(),
        |_, _| {},
    );
    snapshot_headers(
        "scripts-run-status-failure",
        320.0,
        vec![(
            format!("hunt failed: {LONG_ERROR}"),
            Activity::Failed,
            false,
        )],
        pointer(gpui::point(px(MIN_WIDTH - 200.0), px(19.0)), None),
    );
}

#[test]
fn snapshot_queue() {
    let mut random = [0; 8];
    getrandom::getrandom(&mut random).unwrap();
    let temp = std::env::temp_dir().join(format!("mira-queue-{:x}", u64::from_ne_bytes(random)));
    let scripts = [
        (
            "scripts/hunt.ts",
            include_str!("../../../../examples/hunt.ts"),
        ),
        ("scripts/legion/daily-quests/ultras/temple.ts", ""),
        ("packages/community/scripts/daily.ts", ""),
        (
            "scripts/hunt-copy/hunt.ts",
            include_str!("../../../../examples/hunt.ts"),
        ),
    ];
    let states = [
        QueueState::Ended {
            outcome: Outcome::Completed,
            took: Duration::from_secs(150),
        },
        QueueState::Underway(ScriptPhase::Running),
        QueueState::Waiting,
        QueueState::Waiting,
    ];
    let mut entries = Vec::new();
    for ((file, contents), state) in scripts.into_iter().zip(states) {
        let path = temp.join(file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, contents).unwrap();
        entries.push(QueuedJob {
            id: QueuedJobId::next(),
            script: path,
            values: Some(Values::new()),
            state,
        });
    }
    for (name, width, height, held) in [
        ("scripts-queue", WIDTH - 208.0, HEIGHT - 78.0, false),
        (
            "scripts-queue-no-inputs",
            MIN_WIDTH - 208.0,
            MIN_HEIGHT - 78.0,
            false,
        ),
        (
            "scripts-queue-skua-waiting-defaults",
            MIN_WIDTH - 208.0,
            MIN_HEIGHT - 78.0,
            false,
        ),
        (
            "scripts-queue-narrow",
            MIN_WIDTH - 208.0,
            MIN_HEIGHT - 78.0,
            false,
        ),
        ("scripts-queue-held", WIDTH - 208.0, HEIGHT - 78.0, true),
        (
            "scripts-queue-skua",
            MIN_WIDTH - 208.0,
            MIN_HEIGHT - 78.0,
            false,
        ),
        (
            "scripts-queue-skua-running",
            MIN_WIDTH - 208.0,
            MIN_HEIGHT - 78.0,
            false,
        ),
        (
            "scripts-queue-skua-finished",
            MIN_WIDTH - 208.0,
            MIN_HEIGHT - 78.0,
            false,
        ),
        (
            "scripts-queue-skua-defaults",
            MIN_WIDTH - 208.0,
            MIN_HEIGHT - 78.0,
            false,
        ),
    ] {
        let mut entries = entries.clone();
        let skua = name.starts_with("scripts-queue-skua");
        let selected = match name {
            "scripts-queue-skua-running" | "scripts-queue-no-inputs" => 1,
            "scripts-queue-skua-finished" | "scripts-queue-skua-defaults" => 0,
            _ => 2,
        };
        if skua {
            entries[selected].script = temp.join("skua/Scripts/Dailies/FreeDailyBoost.cs");
            entries[selected].values = Some(
                serde_json::from_value(serde_json::json!({
                    "Count": 7, "BoostReward": "Gold", "Collect": true
                }))
                .unwrap(),
            );
        }
        if held {
            entries[1].state = QueueState::Underway(ScriptPhase::Held);
        }
        if name.ends_with("-defaults") {
            entries[selected].values = Some(Values::new());
        }
        let size = gpui::size(px(width), px(height));
        for written in mira_ui::snapshot(name, size, |window, cx| {
            crate::settings::init(temp.join("settings.json"), cx);
            crate::packages::init(
                temp.join("packages"),
                temp.join("skua"),
                temp.join("github-token"),
                crate::script_inputs::PACKAGE_HOOKS,
                cx,
            );
            crate::script_inputs::init(temp.join("inputs.json"), cx);
            let scripts = cx.new(|cx| {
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
            if skua {
                scripts.update(cx, |scripts, _| {
                    scripts.shown = Some(ShownTab::fake("Alt 1", Default::default()));
                    if !entries[selected].waiting() {
                        let script = &entries[selected].script;
                        scripts.skua_options.insert(
                            script.clone(),
                            skua_field(script, "Items", InputKind::Boolean { default: true }),
                        );
                    }
                });
            }
            let entries = entries.clone();
            let mut navigation = QueueNavigation::default();
            navigation.pick(Some(selected), &entries);
            cx.new(|_| QueuePage {
                scripts,
                entries,
                navigation,
            })
        }) {
            assert!(written.exists(), "{} was not written", written.display());
        }
    }
}
