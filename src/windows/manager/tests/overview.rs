use super::*;

#[gpui::test]
fn a_failed_save_stays_through_actions_until_a_later_save_succeeds(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_manager("notice-save", None, cx);
    let blocked = block_replacement(dir.join("accounts.json"));
    let add = |cx: &mut gpui::VisualTestContext| {
        manager.update(cx, |manager, cx| {
            let alt8 = accounts(cx, &["alt8"]);
            manager.add_to_setup(id_of("Daily", cx), alt8, cx)
        });
        cx.run_until_parked();
    };
    add(cx);
    let failed = notice(&manager, cx).expect("the locked file cannot be replaced");
    assert!(
        failed.starts_with("Mira couldn't save the accounts and setups"),
        "{failed}"
    );
    manager.update(cx, |manager, cx| {
        manager.launch(Vec::new(), cx);
        manager.stop_now(&[], cx);
    });
    cx.run_until_parked();
    assert_eq!(notice(&manager, cx), Some(failed));
    drop(blocked);
    add(cx);
    assert_eq!(notice(&manager, cx), None);
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn every_step_is_checked_before_a_tab_opens_and_keeps_the_values_it_started_with(
    cx: &mut gpui::TestAppContext,
) {
    use crate::script_inputs;
    let (manager, cx, dir) = open_manager("step-presets", Some("Warlord farm"), cx);
    init_client(&dir, cx);
    let farm = dir.join("warlord.ts");
    let hunt = dir.join("hunt.ts");
    for path in [&farm, &hunt] {
        std::fs::write(
            path,
            r#"export const inputs = {
                kills: {type: "number", label: "Kills", min: 1},
                buy: {type: "boolean", label: "Buy", default: false}
            };"#,
        )
        .unwrap();
    }
    let setup = cx.read(|cx| id_of("Warlord farm", cx));
    let hunt_daily = manager.update(cx, |manager, cx| {
        cx.default_global::<TabRegistry>().detached = true;
        account_settings::init(dir.join("characters"), cx);
        for (script, count) in [(&farm, 500), (&hunt, 300)] {
            script_inputs::edit(script, cx, |inputs| inputs.create("Daily", kills(count)));
            script_inputs::save(script, kills(750), cx);
        }
        let preset = |script, cx: &gpui::App| {
            script_inputs::inputs(script, cx)
                .unwrap()
                .selected_preset_id
        };
        let farm_daily = preset(&farm, cx);
        change_setup(setup, cx, |setup| {
            setup.members.truncate(1);
            setup.queue[0].preset = farm_daily;
            setup.queue.push(Step {
                script: hunt.clone(),
                preset: Some(uuid::Uuid::new_v4()),
            });
            setup.queue.push(Step::of(&farm));
        });
        manager.start_setup(setup, Conflicts::Ask, cx);
        preset(&hunt, cx)
    });
    cx.run_until_parked();
    assert!(cx.read(|cx| Client::clients(cx).is_empty()));
    assert_eq!(
        notice(&manager, cx).as_deref(),
        Some("Step 2 · hunt.ts: Missing preset. Choose another.")
    );

    manager.update(cx, |manager, cx| {
        change_setup(setup, cx, |setup| setup.queue[1].preset = hunt_daily);
        manager.start_setup(setup, Conflicts::Ask, cx);
    });
    while !cx.read(|cx| dispatched("main", cx)) {
        assert!(cx.executor().tick());
    }
    cx.update(|_, cx| {
        script_inputs::edit(&farm, cx, |inputs| inputs.presets[0].values = kills(900));
    });
    cx.run_until_parked();
    let [client] = cx.update(|_, cx| Client::clients(cx)).try_into().unwrap();
    let steps: Vec<_> = listed_in(&client, cx)
        .into_iter()
        .map(|(script, values)| {
            let values = values.unwrap();
            assert_eq!(values["buy"], false);
            (script, values["kills"].as_u64().unwrap())
        })
        .collect();
    assert_eq!(steps, [(farm.clone(), 500), (hunt, 300), (farm, 750)]);
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn leaving_a_setup_deleted_outside_mira_drops_what_was_picked_in_it(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_manager("deleted-view", Some("Daily"), cx);
    manager.update(cx, |manager, cx| {
        manager.set_filter(Some(Standing::Running), cx);
        manager.checked.insert(id("main"));
        manager.cursor = Some(id("main"));
    });
    crate::accounts::write_setups(&dir, Vec::new());
    cx.update(|_, cx| crate::accounts::AccountsStore::reload(cx));
    cx.run_until_parked();
    manager.read_with(cx, |manager, _| {
        assert!(manager.page == Page::Overview(Scope::All));
        assert!(manager.filter.is_none() && manager.cursor.is_none());
        assert!(manager.checked.is_empty());
    });
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn accounts_that_cannot_be_read_leave_no_way_to_make_a_setup(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_manager("unreadable-accounts", None, cx);
    cx.update(|_, cx| {
        supply_catalog(cx);
        crate::windows::manager::bind_keys(cx);
    });
    cx.simulate_resize(size(px(1000.0), px(600.0)));
    cx.simulate_accessibility_activation();
    let path = dir.join("accounts.json");
    let saved = std::fs::read(&path).unwrap();
    let reload = |cx: &mut gpui::VisualTestContext| {
        cx.update(|window, cx| {
            AccountsStore::reload(cx);
            manager.update(cx, |manager, cx| {
                window.focus(&manager.focus, cx);
                manager.checked.insert(id("main"));
                cx.notify();
            });
        });
        cx.run_until_parked();
    };
    let shows = |label: &str, cx: &mut gpui::VisualTestContext| {
        let tree = accessibility_tree(cx);
        let mut nodes = tree["nodes"].as_object().unwrap().values();
        nodes.any(|node| node["aria"]["label"] == label)
    };

    std::fs::write(&path, "{").unwrap();
    reload(cx);
    assert!(shows("Try again", cx) && shows("Show in Finder", cx));
    assert!(!shows("New setup", cx) && !shows("Add to setup", cx));
    cx.simulate_keystrokes("cmd-n");
    assert_eq!(notice(&manager, cx), None);
    assert!(manager.read_with(cx, |manager, _| manager.setup_form.is_none()));
    assert_eq!(std::fs::read(&path).unwrap(), b"{");

    std::fs::write(&path, saved).unwrap();
    reload(cx);
    assert!(shows("New setup", cx) && shows("Add to setup", cx));
    cx.simulate_keystrokes("cmd-n");
    assert!(manager.read_with(cx, |manager, _| manager.setup_form.as_ref().unwrap().open));
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn choosing_a_page_in_the_sidebar_shows_all_of_it_and_going_back_keeps_the_filter(
    cx: &mut gpui::TestAppContext,
) {
    let (manager, cx, dir) = open_manager("sidebar-filter", None, cx);
    cx.simulate_resize(size(px(1000.0), px(600.0)));
    let filter = |cx: &mut gpui::VisualTestContext| manager.read_with(cx, |it, _| it.filter);
    let overview = gpui::point(px(60.0), px(56.0));
    manager.update(cx, |manager, cx| {
        manager.set_filter(Some(Standing::Running), cx);
        manager.open_page(id("main"), cx);
        manager.back(cx);
    });
    cx.run_until_parked();
    assert!(filter(cx) == Some(Standing::Running));

    cx.simulate_click(overview, Default::default());
    assert!(filter(cx).is_none());

    manager.update(cx, |manager, cx| {
        manager.set_filter(Some(Standing::Running), cx);
        manager.open_page(id("main"), cx);
    });
    cx.run_until_parked();
    cx.simulate_click(overview, Default::default());
    assert!(filter(cx).is_none());
    manager.read_with(cx, |manager, _| {
        assert!(manager.page == Page::Overview(Scope::All))
    });
    std::fs::remove_dir_all(dir).unwrap();
}

fn open_list<'a>(
    name: &str,
    cx: &'a mut gpui::TestAppContext,
) -> (
    gpui::Entity<Manager>,
    &'a mut gpui::VisualTestContext,
    PathBuf,
) {
    let (manager, cx, dir) = open_manager(name, None, cx);
    cx.update(|_, cx| crate::windows::manager::bind_keys(cx));
    cx.simulate_resize(size(px(720.0), px(900.0)));
    cx.simulate_accessibility_activation();
    cx.run_until_parked();
    (manager, cx, dir)
}

fn rows_down_the_page(
    cx: &mut gpui::VisualTestContext,
) -> Vec<(AccountId, gpui::Bounds<gpui::Pixels>)> {
    let mut rows: Vec<_> = ROSTER
        .iter()
        .map(|(name, ..)| {
            let username = name.replace(' ', "");
            let selector: &'static str = format!("account-{username}").leak();
            (id(&username), cx.debug_bounds(selector).unwrap())
        })
        .collect();
    rows.sort_by_key(|(_, bounds)| bounds.top().as_f32().round() as i32);
    rows
}

fn checked(
    manager: &gpui::Entity<Manager>,
    cx: &mut gpui::VisualTestContext,
) -> std::collections::HashSet<AccountId> {
    manager.read_with(cx, |manager, _| manager.checked.clone())
}

fn drag(
    from: gpui::Point<gpui::Pixels>,
    to: gpui::Point<gpui::Pixels>,
    modifiers: gpui::Modifiers,
    cx: &mut gpui::VisualTestContext,
) {
    let left = gpui::MouseButton::Left;
    cx.simulate_mouse_move(from, None, modifiers);
    cx.simulate_mouse_down(from, left, modifiers);
    cx.simulate_mouse_move(to, left, modifiers);
    cx.run_until_parked();
}

fn release(at: gpui::Point<gpui::Pixels>, cx: &mut gpui::VisualTestContext) {
    cx.simulate_mouse_up(at, gpui::MouseButton::Left, gpui::Modifiers::none());
    cx.run_until_parked();
}

#[gpui::test]
fn dragging_a_box_selects_the_accounts_it_touches(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_list("box", cx);
    let rows = rows_down_the_page(cx);
    let at = |row: usize| rows[row].1.center();
    let ids = |rows_wanted: &[usize]| rows_wanted.iter().map(|row| rows[*row].0.clone()).collect();
    let none = gpui::Modifiers::none();
    let on_overview = |cx: &mut gpui::VisualTestContext| {
        manager.read_with(cx, |manager, _| manager.page.account().is_none())
    };

    drag(at(0), at(2), none, cx);
    assert_eq!(checked(&manager, cx), ids(&[0, 1, 2]));
    cx.simulate_mouse_move(at(1), gpui::MouseButton::Left, none);
    assert_eq!(checked(&manager, cx), ids(&[0, 1]));
    release(at(1), cx);
    assert_eq!(checked(&manager, cx), ids(&[0, 1]));
    assert!(on_overview(cx), "letting go of a drag opened an account");

    drag(at(4), at(5), gpui::Modifiers::command(), cx);
    release(at(5), cx);
    assert_eq!(checked(&manager, cx), ids(&[0, 1, 4, 5]));

    drag(at(8), at(7), none, cx);
    assert_eq!(checked(&manager, cx), ids(&[7, 8]));
    cx.simulate_keystrokes("escape");
    assert_eq!(checked(&manager, cx), ids(&[0, 1, 4, 5]));
    cx.simulate_mouse_move(at(2), gpui::MouseButton::Left, none);
    release(at(8), cx);
    assert_eq!(checked(&manager, cx), ids(&[0, 1, 4, 5]));
    assert!(on_overview(cx));

    let last = rows[9].1;
    let blank = gpui::point(last.center().x, last.bottom() + px(12.0));
    drag(blank, blank, none, cx);
    release(blank, cx);
    assert!(checked(&manager, cx).is_empty());

    drag(at(3), at(3) + gpui::point(px(1.0), px(1.0)), none, cx);
    release(at(3), cx);
    assert!(!on_overview(cx), "a click no longer opens an account");
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn pressing_the_selection_bar_keeps_the_selection(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_list("bar", cx);
    manager.update(cx, |manager, cx| manager.toggle(id("alt8"), cx));
    cx.run_until_parked();
    let bar = cx.debug_bounds("selection-bar").unwrap();
    let count = gpui::point(bar.left() + px(20.0), bar.center().y);
    cx.simulate_click(count, gpui::Modifiers::none());
    assert_eq!(checked(&manager, cx), [id("alt8")].into());
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn closing_the_selection_leaves_out_accounts_that_are_closed_or_filtered_out(
    cx: &mut gpui::TestAppContext,
) {
    let (manager, cx, dir) = open_list("close-selected", cx);
    manager.update(cx, |manager, cx| {
        manager.checked = [id("main"), id("alt4")].into();
        cx.notify();
    });
    cx.run_until_parked();
    press("Close tab", cx);
    let closing = manager.read_with(cx, |manager, _| {
        match &manager.confirm.as_ref().unwrap().ask {
            Ask::Close { targets, .. } => targets.iter().map(Account::id).collect::<Vec<_>>(),
            _ => panic!("the wrong question"),
        }
    });
    assert_eq!(closing, [id("main")]);

    manager.update(cx, |manager, cx| {
        manager.dismiss(cx);
        manager.set_filter(Some(Standing::Running), cx);
        manager.checked = [id("main"), id("alt2")].into();
    });
    cx.update(|_, cx| set_presence(id("main"), online("main", "battleon", "Enter", None), cx));
    cx.run_until_parked();
    assert_eq!(checked(&manager, cx), [id("alt2")].into());
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn an_account_taken_out_of_the_open_setup_is_no_longer_selected(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_list("taken-out", cx);
    manager.update(cx, |manager, cx| {
        manager.page = page_of(Some("Daily"), cx);
        manager.checked = [id("main"), id("alt2")].into();
    });
    cx.update(|_, cx| {
        let daily = id_of("Daily", cx);
        let drop = |setup: &mut Setup| setup.members.retain(|member| *member != id("main"));
        AccountsStore::save_setup(Some(daily), "Daily", drop, cx).unwrap();
    });
    cx.run_until_parked();
    assert_eq!(checked(&manager, cx), [id("alt2")].into());
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn shift_click_reaches_from_the_last_account_still_listed(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_list("shift-hidden", cx);
    manager.update(cx, |manager, cx| {
        manager.cursor = Some(id("alt8"));
        manager.set_filter(Some(Standing::NeedsYou), cx);
    });
    cx.run_until_parked();
    let blocked: Vec<AccountId> = manager.read_with(cx, |manager, cx| {
        manager.shown(cx).iter().map(Account::id).collect()
    });
    let [first, _, .., last] = blocked.as_slice() else {
        panic!("too few accounts need you");
    };
    manager.update(cx, |manager, cx| {
        manager.select_through(first.clone(), cx);
        manager.select_through(last.clone(), cx);
    });
    assert_eq!(checked(&manager, cx), blocked.into_iter().collect());
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn the_fleet_buttons_show_only_when_they_would_do_something(cx: &mut gpui::TestAppContext) {
    let (_, cx, dir) = open_list("fleet-buttons", cx);
    let shown = |cx: &mut gpui::VisualTestContext| {
        cx.run_until_parked();
        let tree = accessibility_tree(cx).to_string();
        ["Launch all", "Stop all"].map(|label| tree.contains(&format!("\"{label}\"")))
    };
    assert_eq!(shown(cx), [true, true]);
    cx.update(|_, cx| supply(HashMap::new(), cx));
    assert_eq!(shown(cx), [true, false]);
    cx.update(|_, cx| {
        let idle = ROSTER.map(|(name, ..)| {
            let username = name.replace(' ', "");
            let presence = online(&username, "battleon", "Enter", None);
            (id(&username), presence)
        });
        supply(HashMap::from(idle), cx);
    });
    assert_eq!(shown(cx), [false, false]);
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn the_sidebar_adds_an_account_from_any_page(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_list("sidebar-add", cx);
    cx.simulate_resize(size(px(1000.0), px(600.0)));
    manager.update(cx, |manager, cx| manager.open_page(id("alt4"), cx));
    cx.run_until_parked();
    press("Add account", cx);
    assert!(manager.read_with(cx, |manager, _| {
        manager.form.as_ref().is_some_and(|form| form.open)
    }));
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn escape_walks_back_from_a_setup_to_the_overview(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_list("escape-back", cx);
    cx.update(|window, cx| {
        let focus = manager.read(cx).focus.clone();
        window.focus(&focus, cx);
        manager.update(cx, |manager, cx| {
            manager.page = page_of(Some("Daily"), cx);
            manager.set_filter(Some(Standing::Running), cx);
            manager.checked.insert(id("main"));
        });
    });
    cx.run_until_parked();
    let state = |cx: &mut gpui::VisualTestContext| {
        cx.simulate_keystrokes("escape");
        manager.read_with(cx, |manager, _| {
            (
                manager.checked.is_empty(),
                manager.filter.is_none(),
                manager.page.scope() == Scope::All,
            )
        })
    };
    assert_eq!(state(cx), (true, false, false));
    assert_eq!(state(cx), (true, true, false));
    assert_eq!(state(cx), (true, true, true));
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn the_status_line_counts_accounts_starting_apart_from_those_running(
    cx: &mut gpui::TestAppContext,
) {
    let (manager, cx, dir) = open_list("status-counts", cx);
    let supply_with = |phase: ScriptPhase, cx: &mut gpui::VisualTestContext| {
        let running = ScriptState::test("hunt.ts", ScriptPhase::Running, Some(Instant::now()));
        let other = ScriptState::test("hunt.ts", phase, None);
        cx.update(|_, cx| {
            supply(
                HashMap::from([
                    (
                        id("main"),
                        online("main", "battleon", "Enter", Some(running)),
                    ),
                    (id("alt1"), online("alt1", "battleon", "Enter", Some(other))),
                    (id("alt2"), online("alt2", "battleon", "Enter", None)),
                ]),
                cx,
            )
        });
        cx.run_until_parked();
    };
    let counts = |cx: &mut gpui::VisualTestContext| {
        let tree = accessibility_tree(cx).to_string();
        let mut found: Vec<_> = ["need you", "starting", "running", "idle", "done", "offline"]
            .into_iter()
            .flat_map(|status| (1..=10).map(move |count| format!("{count} {status}")))
            .filter_map(|text| Some((tree.find(&format!("\"{text}\""))?, text)))
            .collect();
        found.sort();
        found.into_iter().map(|(_, text)| text).collect::<Vec<_>>()
    };
    supply_with(ScriptPhase::Queued, cx);
    assert_eq!(
        counts(cx),
        ["1 starting", "1 running", "1 idle", "7 offline"]
    );

    press("1 starting", cx);
    let shown = |cx: &mut gpui::VisualTestContext| {
        manager.read_with(cx, |manager, cx| {
            manager
                .shown(cx)
                .iter()
                .map(Account::id)
                .collect::<Vec<_>>()
        })
    };
    assert_eq!(shown(cx), [id("alt1")]);

    supply_with(ScriptPhase::Running, cx);
    assert_eq!(counts(cx), ["2 running", "1 idle", "7 offline"]);
    assert_eq!(shown(cx).len(), ROSTER.len());
    std::fs::remove_dir_all(dir).unwrap();
}
