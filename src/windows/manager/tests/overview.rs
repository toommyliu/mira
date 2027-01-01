use super::*;
use crate::{fleet::servers::ServerDirectory, net::Server, tabs::access::AccountCommand};

#[gpui::test]
fn add_to_setup_refuses_the_whole_selection_if_an_account_would_start_twice(
    cx: &mut gpui::TestAppContext,
) {
    let (manager, cx, dir) = open_manager("add-overlap", None, cx);
    let farm = cx.update(|_, cx| {
        let farm = id_of("Warlord farm", cx);
        change_setup(farm, cx, |setup| setup.members = vec![id("alt7")]);
        let midnight = crate::schedules::ScheduleTrigger::every_day(chrono::NaiveTime::MIN);
        for setup in [farm, id_of("Daily", cx)] {
            crate::schedules::save(setup, midnight, cx).unwrap();
        }
        farm
    });
    cx.run_until_parked();
    let before = std::fs::read(dir.join("accounts.json")).unwrap();
    manager.update(cx, |manager, cx| {
        manager.add_to_setup(farm, accounts(cx, &["alt8", "main"]), cx)
    });
    cx.run_until_parked();
    assert_eq!(std::fs::read(dir.join("accounts.json")).unwrap(), before);
    assert!(
        notice(&manager, cx)
            .unwrap()
            .contains("main is also in Daily")
    );
    cx.update(|_, cx| crate::settings::set_redact(true, cx));
    assert!(
        notice(&manager, cx)
            .unwrap()
            .contains("Account 1 is also in Setup 1")
    );
    let mut outside = Accounts::open(dir.join("accounts.json"))
        .unwrap()
        .setups()
        .list()
        .to_vec();
    outside[0].remove(&id("main"));
    crate::accounts::write_setups(&dir, outside);
    manager.update(cx, |manager, cx| {
        manager.add_to_setup(farm, accounts(cx, &["main"]), cx)
    });
    cx.run_until_parked();
    assert_eq!(notice(&manager, cx), None);
    let saved = Accounts::open(dir.join("accounts.json")).unwrap();
    assert!(!saved.setups().list()[0].has(&id("main")));
    assert!(saved.setups().list()[1].has(&id("main")));
    std::fs::write(dir.join("schedules.json"), r#"{"version":99}"#).unwrap();
    manager.update(cx, |manager, cx| {
        manager.add_to_setup(farm, accounts(cx, &["alt1"]), cx)
    });
    cx.run_until_parked();
    assert!(
        notice(&manager, cx)
            .unwrap()
            .contains("can't check for schedule conflicts")
    );
    manager.update(cx, |manager, cx| {
        manager.add_to_setup(farm, accounts(cx, &["alt8"]), cx)
    });
    cx.run_until_parked();
    assert_eq!(notice(&manager, cx), None);
    assert!(cx.read(|cx| {
        AccountsStore::read(cx)
            .setup(farm)
            .unwrap()
            .has(&id("alt8"))
    }));
    std::fs::remove_dir_all(dir).unwrap();
}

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
        manager.stop_now(Vec::new(), HashSet::new(), false, cx);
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
    assert!(!shows("New setup", cx) && !shows("Selected accounts", cx));
    cx.simulate_keystrokes("cmd-n");
    assert_eq!(notice(&manager, cx), None);
    assert!(manager.read_with(cx, |manager, _| manager.setup_form.is_none()));
    assert_eq!(std::fs::read(&path).unwrap(), b"{");

    std::fs::write(&path, saved).unwrap();
    reload(cx);
    assert!(shows("New setup", cx) && shows("Selected accounts", cx));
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

    drag(at(4), at(5), none, cx);
    release(at(5), cx);
    assert_eq!(checked(&manager, cx), ids(&[0, 1, 4, 5]));

    drag(at(5), at(3), none, cx);
    assert_eq!(checked(&manager, cx), ids(&[0, 1]));
    cx.simulate_keystrokes("escape");
    assert_eq!(checked(&manager, cx), ids(&[0, 1, 4, 5]));
    cx.simulate_mouse_move(at(2), gpui::MouseButton::Left, none);
    release(at(8), cx);
    assert_eq!(checked(&manager, cx), ids(&[0, 1, 4, 5]));
    assert!(on_overview(cx));

    let last = rows[9].1;
    let blank = gpui::point(last.center().x, last.bottom() + px(12.0));
    drag(blank, at(8), none, cx);
    release(at(8), cx);
    assert_eq!(checked(&manager, cx), ids(&[0, 1, 4, 5, 8, 9]));

    press("Clear", cx);
    assert!(checked(&manager, cx).is_empty());
    drag(at(3), at(3) + gpui::point(px(1.0), px(1.0)), none, cx);
    release(at(3), cx);
    assert!(!on_overview(cx), "a click no longer opens an account");
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn only_the_row_under_the_pointer_is_lit(cx: &mut gpui::TestAppContext) {
    let (_manager, cx, dir) = open_list("row-hover", cx);
    let rows = rows_down_the_page(cx);
    let lit = |cx: &mut gpui::VisualTestContext| -> Vec<usize> {
        let (scale, quads) = cx.update(|window, _| (window.scale_factor(), window.painted_quads()));
        (0..rows.len())
            .filter(|row| {
                let bounds = rows[*row].1.scale(scale);
                quads.iter().any(|quad| quad.bounds == bounds)
            })
            .collect()
    };
    let mut point_at = |at: gpui::Point<gpui::Pixels>| {
        cx.simulate_mouse_move(at, None, gpui::Modifiers::none());
        cx.run_until_parked();
        lit(cx)
    };

    for row in [1, 2, 5] {
        assert_eq!(point_at(rows[row].1.center()), [row]);
    }
    let last = rows[9].1;
    let blank = gpui::point(last.center().x, last.bottom() + px(12.0));
    assert!(point_at(blank).is_empty());
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn a_row_opens_its_account_until_one_is_ticked(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_list("ticking", cx);
    let rows = rows_down_the_page(cx);
    let ids = |rows_wanted: &[usize]| rows_wanted.iter().map(|row| rows[*row].0.clone()).collect();
    let click = |at: gpui::Point<gpui::Pixels>, keys, cx: &mut gpui::VisualTestContext| {
        cx.simulate_click(at, keys);
        cx.run_until_parked();
        checked(&manager, cx)
    };
    let (none, shift) = (gpui::Modifiers::none(), gpui::Modifiers::shift());
    let row = |at: usize| rows[at].1.center();
    let tick_box = |at: usize| rows[at].1.origin + gpui::point(px(12.0), px(12.0));

    assert_eq!(click(tick_box(1), none, cx), ids(&[1]));
    assert_eq!(click(row(4), shift, cx), ids(&[1, 2, 3, 4]));
    assert_eq!(click(row(3), none, cx), ids(&[1, 2, 4]));
    assert_eq!(click(tick_box(2), shift, cx), ids(&[1, 4]));
    assert_eq!(click(row(1), none, cx), ids(&[4]));
    assert_eq!(click(tick_box(4), none, cx), ids(&[]));
    assert_eq!(click(row(5), gpui::Modifiers::command(), cx), ids(&[5]));

    keystroke("escape", cx);
    click(row(5), none, cx);
    manager.read_with(cx, |manager, _| {
        assert_eq!(manager.page.account(), Some(&rows[5].0));
    });
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn the_header_picks_everything_shown_or_nothing(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_list("pick-tools", cx);
    let offers = |label: &str, cx: &mut gpui::VisualTestContext| {
        let tree = accessibility_tree(cx).to_string();
        tree.contains(&format!("\"{label}\""))
    };
    manager.update(cx, |manager, cx| {
        manager.pick(id("alt8"), false, cx);
        manager.set_filter(Some(Standing::Running), cx);
    });
    cx.run_until_parked();
    assert_eq!(checked(&manager, cx), [id("alt8")].into());
    assert!(cx.debug_bounds("selection-bar").is_none());

    manager.update(cx, |manager, cx| manager.pick(id("main"), false, cx));
    cx.run_until_parked();
    assert!(!offers("Stop all", cx));
    press("Select all", cx);
    let shown = manager.read_with(cx, |manager, cx| manager.shown(cx).len());
    assert_eq!(checked(&manager, cx).len(), shown);
    assert!(!offers("Select all", cx));
    press("Clear", cx);
    assert!(checked(&manager, cx).is_empty() && offers("Stop all", cx));
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn accounts_that_refuse_an_action_stay_ticked(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_list("refused", cx);
    cx.update(|_, cx| {
        let tabs = ["main", "alt1"].map(|username| {
            let failed =
                ScriptState::test("hunt.ts", ScriptPhase::Failed("Bank is full".into()), None);
            let presence = online(username, "battleon", "Enter", Some(failed));
            set_presence(id(username), presence.clone(), cx);
            let mut tab = tab_for(username, &presence);
            let mut script = (*tab.status.script).clone();
            script.can_retry = true;
            tab.status.script = Arc::new(script);
            tab
        });
        fake_tab("main", tabs[0].id.number(), cx);
        TabRegistry::supply_tabs(tabs.into(), cx);
    });
    manager.update(cx, |manager, cx| {
        manager.checked = [id("main"), id("alt1"), id("alt4")].into();
        cx.notify();
    });
    cx.run_until_parked();
    press("Restart", cx);
    assert_eq!(checked(&manager, cx), [id("alt1")].into());
    assert_eq!(
        notice(&manager, cx).as_deref(),
        Some(
            "Couldn't restart the script on alt1. \
             The tab can't do that now. Check the current script and queue."
        )
    );
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn a_question_about_a_run_that_changed_does_nothing(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_list("changed-run", cx);
    let running = |script: &str| {
        let shown = ScriptState::test(script, ScriptPhase::Running, Some(Instant::now()));
        online("main", "battleon", "Enter", Some(shown))
    };
    let waiting = |script: &str| {
        let shown = ScriptState::test(script, ScriptPhase::Queued, None);
        Presence::Waiting(Waits::to_open(shown))
    };
    let answer =
        |question: &str, asked: Presence, answered: Presence, cx: &mut gpui::VisualTestContext| {
            cx.update(|_, cx| {
                set_presence(id("main"), asked, cx);
                manager.update(cx, |manager, cx| {
                    manager.checked = [id("main")].into();
                    cx.notify();
                });
            });
            cx.run_until_parked();
            press(question, cx);
            cx.update(|_, cx| {
                set_presence(id("main"), answered, cx);
                record_sent(cx);
            });
            manager.update(cx, |manager, cx| manager.confirm(cx));
            cx.run_until_parked();
            for _ in 0..2 {
                cx.update(|window, _| window.refresh());
                cx.run_until_parked();
                cx.executor().advance_clock(Duration::from_secs(1));
            }
            let sent = cx.update(|_, cx| std::mem::take(&mut cx.global_mut::<Sent>().0));
            (sent, notice(&manager, cx), checked(&manager, cx).len())
        };
    let changed = "The run changed. Check the latest status and try again.";
    assert_eq!(
        answer("Stop", running("hunt.ts"), running("gold.ts"), cx),
        (
            vec![],
            Some(format!("Couldn't stop the script on main. {changed}")),
            1
        )
    );
    assert_eq!(
        answer("Close", running("hunt.ts"), running("gold.ts"), cx),
        (vec![], Some(format!("Couldn't close main. {changed}")), 1)
    );
    for (asked, answered) in [
        (running("hunt.ts"), running("hunt.ts")),
        (waiting("hunt.ts"), running("hunt.ts")),
    ] {
        assert_eq!(
            answer("Stop", asked, answered, cx),
            (vec![("stop", id("main"))], None, 0)
        );
    }
    for ended in [
        online("main", "battleon", "Enter", None),
        Presence::Waiting(Waits::ToOpen(None)),
    ] {
        assert_eq!(
            answer("Stop", running("hunt.ts"), ended, cx),
            (vec![], None, 0)
        );
    }
    let _coming = cx.update(|_, cx| PendingRuns::edit(cx).track_script(&id("main")));
    assert_eq!(
        answer("Stop", Presence::Closed(None), running("hunt.ts"), cx),
        (vec![("stop", id("main"))], None, 0)
    );
    assert_eq!(
        answer("Close", running("hunt.ts"), running("hunt.ts"), cx),
        (vec![("close", id("main"))], None, 0)
    );
    std::fs::remove_dir_all(dir).unwrap();
}

#[derive(Default)]
struct Sent(Vec<(&'static str, AccountId)>);

impl gpui::Global for Sent {}

fn record_sent(cx: &mut gpui::App) {
    cx.set_global(Sent::default());
    TabRegistry::supply_account_commands(
        |accounts, cx| {
            let stopped = accounts.iter().map(|id| ("stop", id.clone()));
            cx.global_mut::<Sent>().0.extend(stopped);
        },
        |targets, command, _, cx| {
            assert!(matches!(command, AccountCommand::Close));
            let closed = targets.iter().map(|target| ("close", target.account.id()));
            cx.global_mut::<Sent>().0.extend(closed);
            gpui::Task::ready(DispatchOutcome::Reached)
        },
        cx,
    );
}

#[gpui::test]
fn stopping_ticked_accounts_says_who_stays_logged_in_and_who_wont_open(
    cx: &mut gpui::TestAppContext,
) {
    let (manager, cx, dir) = open_list("stop-says", cx);
    let running = |username: &str| {
        let shown = ScriptState::test("hunt.ts", ScriptPhase::Running, Some(Instant::now()));
        (
            id(username),
            online(username, "battleon", "Enter", Some(shown)),
        )
    };
    let waiting = |username: &str| {
        let shown = ScriptState::test("hunt.ts", ScriptPhase::Queued, None);
        (id(username), Presence::Waiting(Waits::to_open(shown)))
    };
    for (presences, says) in [
        (vec![waiting("main")], "1 account won't open."),
        (
            vec![running("main"), running("alt1")],
            "main and alt1 stay logged in.",
        ),
        (
            vec![running("main"), waiting("alt1")],
            "main stays logged in. 1 account won't open.",
        ),
        (
            ["main", "alt1", "alt2", "alt3"]
                .map(running)
                .into_iter()
                .chain(["alt4", "alt5"].map(waiting))
                .collect(),
            "The accounts stay logged in. 2 accounts won't open.",
        ),
    ] {
        cx.update(|_, cx| supply(presences.into_iter().collect(), cx));
        let description = manager.update(cx, |manager, cx| {
            let everyone = AccountsStore::read(cx).accounts().to_vec();
            manager.stop(everyone, HashSet::new(), cx);
            match manager.confirm.active().unwrap() {
                Ask::Stop { prompt, .. } => prompt.description(cx),
                _ => panic!("stopping asks first"),
            }
        });
        assert_eq!(description, says);
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn the_start_shortcut_waits_until_nothing_is_ticked(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_list("start-ticked", cx);
    manager.update(cx, |manager, cx| {
        manager.page = page_of(Some("Daily"), cx);
        manager.checked = [id("main")].into();
        cx.notify();
    });
    cx.run_until_parked();
    let asks = |cx: &mut gpui::VisualTestContext| {
        cx.simulate_keystrokes("cmd-enter");
        cx.run_until_parked();
        manager.read_with(cx, |manager, _| {
            let ask = manager.confirm.active();
            matches!(ask, Some(Ask::Start { .. }))
        })
    };
    assert!(!asks(cx));
    press("Clear", cx);
    assert!(asks(cx));
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn a_server_change_reaches_every_ticked_account(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_list("move-servers", cx);
    cx.update(|_, cx| {
        let servers = ["Artix", "Galanoth", "Yorumi"].map(|name| Server::sample(name, 1, 2000, 40));
        cx.set_global(ServerDirectory::sample(servers.into()));
        let tabs = ["main", "alt1", "alt2"].map(|username| {
            let presence = online(username, "battleon", "Enter", None);
            set_presence(id(username), presence.clone(), cx);
            let mut tab = tab_for(username, &presence);
            let server = if username == "alt2" {
                "Galanoth"
            } else {
                "Artix"
            };
            tab.status.place.as_mut().unwrap().server = Some(server.into());
            tab
        });
        fake_tab("main", tabs[0].id.number(), cx);
        TabRegistry::supply_tabs(tabs.into(), cx);
    });
    manager.update(cx, |manager, cx| {
        manager.checked = [id("main"), id("alt1"), id("alt2")].into();
        cx.notify();
    });
    cx.run_until_parked();
    press("Server…", cx);
    let tree = accessibility_tree(cx).to_string();
    for says in ["Change server on 3 accounts", "2 here", "1 here"] {
        assert!(tree.contains(says), "{says}");
    }
    press("Galanoth", cx);
    let sent = cx.update(|_, cx| std::mem::take(&mut cx.global_mut::<FakeTab>().commands));
    assert!(matches!(&sent[..], [TabCommand::SelectServer(server)] if server == "Galanoth"));
    assert_eq!(checked(&manager, cx), [id("alt1")].into());
    assert_eq!(
        notice(&manager, cx).as_deref(),
        Some("Couldn't change server on alt1. This tab closed. Open the account again.")
    );
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn pressing_the_selection_bar_keeps_the_selection(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_list("bar", cx);
    manager.update(cx, |manager, cx| manager.pick(id("alt8"), false, cx));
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
    press("Close", cx);
    let closing = manager.read_with(cx, |manager, _| match manager.confirm.active().unwrap() {
        Ask::Close { targets, .. } => targets
            .iter()
            .map(|seen| seen.account.id())
            .collect::<Vec<_>>(),
        _ => panic!("the wrong question"),
    });
    assert_eq!(closing, [id("main")]);

    manager.update(cx, |manager, cx| {
        manager.dismiss(cx);
        manager.set_filter(Some(Standing::Running), cx);
        manager.checked = [id("main"), id("alt2")].into();
    });
    cx.update(|_, cx| set_presence(id("main"), online("main", "battleon", "Enter", None), cx));
    cx.run_until_parked();
    let picked = manager.read_with(cx, |manager, cx| manager.picked(cx));
    assert_eq!(picked, [id("alt2")]);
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
    let blocked = manager.read_with(cx, |manager, cx| manager.shown(cx));
    let [first, _, .., last] = blocked.as_slice() else {
        panic!("too few accounts need you");
    };
    manager.update(cx, |manager, cx| {
        manager.pick(first.clone(), true, cx);
        manager.pick(last.clone(), true, cx);
    });
    assert_eq!(checked(&manager, cx), blocked.into_iter().collect());
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn stop_all_shows_only_while_a_script_can_stop(cx: &mut gpui::TestAppContext) {
    let (_, cx, dir) = open_list("fleet-buttons", cx);
    let shown = |cx: &mut gpui::VisualTestContext| {
        cx.run_until_parked();
        let tree = accessibility_tree(cx).to_string();
        tree.contains("\"Stop all\"")
    };
    assert!(shown(cx));
    cx.update(|_, cx| supply(HashMap::new(), cx));
    assert!(!shown(cx));
    cx.update(|_, cx| {
        let idle = ROSTER.map(|(name, ..)| {
            let username = name.replace(' ', "");
            let presence = online(&username, "battleon", "Enter", None);
            (id(&username), presence)
        });
        supply(HashMap::from(idle), cx);
    });
    assert!(!shown(cx));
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
    let shown =
        |cx: &mut gpui::VisualTestContext| manager.read_with(cx, |manager, cx| manager.shown(cx));
    assert_eq!(shown(cx), [id("alt1")]);

    supply_with(ScriptPhase::Running, cx);
    assert_eq!(counts(cx), ["2 running", "1 idle", "7 offline"]);
    assert_eq!(shown(cx).len(), ROSTER.len());
    std::fs::remove_dir_all(dir).unwrap();
}
