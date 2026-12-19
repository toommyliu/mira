use super::*;
use crate::tabs::setup::setup_activity;

#[gpui::test]
fn setup_rows_switch_on_click_and_script_lines_preview_their_paths(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_manager("setup-row-hover", None, cx);
    cx.simulate_resize(size(px(720.0), px(420.0)));
    cx.update(|_, cx| cx.set_reduce_motion(true));
    cx.run_until_parked();
    let mods = gpui::Modifiers::none();
    let account_script = gpui::point(px(262.0), px(122.0));
    cx.simulate_mouse_move(account_script, None, mods);
    cx.run_until_parked();
    assert!(cx.debug_bounds("card-line-main-card").is_none());
    cx.executor().advance_clock(Duration::from_secs(1));
    cx.run_until_parked();
    assert!(cx.debug_bounds("card-line-main-card").is_some());
    cx.simulate_mouse_move(gpui::point(px(8.0), px(300.0)), None, mods);
    cx.executor().advance_clock(Duration::from_secs(1));
    cx.run_until_parked();

    let daily_path = gpui::point(px(100.0), px(136.0));
    cx.simulate_mouse_move(daily_path, None, mods);
    cx.simulate_click(daily_path, mods);
    cx.run_until_parked();
    assert!(manager.read_with(cx, |m, _| m.view == View::Setup(m.id_of("Daily"))));

    let warlord_padding = gpui::point(px(175.0), px(180.0));
    cx.simulate_mouse_move(warlord_padding, None, mods);
    cx.simulate_click(warlord_padding, mods);
    cx.run_until_parked();
    assert!(manager.read_with(cx, |m, _| m.view == View::Setup(m.id_of("Warlord farm"))));

    let daily_actions = gpui::point(px(184.0), px(115.0));
    cx.simulate_mouse_move(daily_actions, None, mods);
    cx.simulate_click(daily_actions, mods);
    cx.run_until_parked();
    let edit = gpui::point(px(225.0), px(148.0));
    cx.simulate_mouse_move(edit, None, mods);
    cx.simulate_click(edit, mods);
    cx.run_until_parked();
    assert!(manager.read_with(cx, |m, _| {
        m.editing
            .as_ref()
            .is_some_and(|editing| editing.setup == m.id_of("Daily"))
    }));
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn start_with_remembers_the_script_only_once_the_start_goes_ahead(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_manager("start-with", None, cx);
    let remembered = |cx: &mut gpui::VisualTestContext| {
        manager.read_with(cx, |manager, _| {
            manager
                .setup_by(manager.id_of("Daily"))
                .and_then(|setup| setup.script.clone())
        })
    };
    let start_with_hunt = |cx: &mut gpui::VisualTestContext| {
        manager.update(cx, |manager, cx| {
            manager.start_with(manager.id_of("Daily"), dir.join("hunt.ts"), cx);
        });
        cx.run_until_parked();
    };
    let path = dir.join("accounts.json");
    let mut saved = Accounts::open(path.clone()).unwrap();
    let farm = saved.setup_named("Warlord farm").unwrap().id();
    saved
        .edit_setup(farm, |setup| setup.launch.grid = false)
        .unwrap();
    let before = crate::accounts::READS.get();
    start_with_hunt(cx);
    manager.update(cx, |manager, cx| manager.dismiss(cx));
    assert_eq!(remembered(cx), Some(dir.join("daily.ts")));
    start_with_hunt(cx);
    cx.update(|window, cx| manager.update(cx, |manager, cx| manager.confirm(false, window, cx)));
    cx.run_until_parked();
    assert_eq!(remembered(cx), Some(dir.join("hunt.ts")));
    assert_eq!(crate::accounts::READS.get() - before, 1);
    let reopened = Accounts::open(path).unwrap();
    assert!(!reopened.setup(farm).unwrap().launch.grid);
    assert_eq!(
        reopened.setup_named("Daily").unwrap().script,
        Some(dir.join("hunt.ts"))
    );
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn arrow_keys_in_a_setup_being_edited_scroll_the_cursor_into_view(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_manager("edit-keys", Some("Daily"), cx);
    cx.simulate_resize(size(px(720.0), px(420.0)));
    cx.update(|window, cx| {
        manager.update(cx, |manager, cx| {
            manager.edit_setup(manager.id_of("Daily"), window, cx);
            window.focus(&manager.focus, cx);
        })
    });
    cx.run_until_parked();
    cx.simulate_keystrokes("down down down down");
    cx.run_until_parked();
    let cursor_in_view = |cx: &mut gpui::VisualTestContext| {
        manager.read_with(cx, |manager, _| {
            let setup = manager.setup_by(manager.id_of("Daily")).unwrap();
            let index = manager
                .members(setup)
                .iter()
                .position(|account| manager.cursor.as_ref() == Some(&account.id()))
                .unwrap();
            let scroll = &manager.grid_scroll;
            let (view, shift) = (scroll.bounds(), scroll.offset().y);
            scroll.bounds_for_item(index).is_some_and(|card| {
                card.top() + shift >= view.top() && card.bottom() + shift <= view.bottom()
            })
        })
    };
    let scrolled = manager.read_with(cx, |manager, _| manager.grid_scroll.offset().y);
    assert!(scrolled < px(0.0));
    assert!(cursor_in_view(cx));
    manager.update(cx, |manager, _| manager.cursor = None);
    cx.simulate_keystrokes("down");
    cx.run_until_parked();
    assert!(cursor_in_view(cx));
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn a_finished_setup_with_a_long_script_name_still_says_again(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_manager("start-again", Some("Daily"), cx);
    manager.update(cx, |manager, cx| {
        let (mut fake, started) = fake(Scene::Done, Instant::now(), &dir);
        let long = script("daily-quests-weekly-bosses-and-the-seasonal-event-farm.ts");
        let with_long = |((account, _), at)| ((account, long.clone()), at);
        fake.finished = fake.finished.into_iter().map(with_long).collect();
        cx.set_global(fake);
        manager.set_setup_script(manager.id_of("Daily"), Some(long), cx);
        start_run(manager, "Daily", started.unwrap(), cx);
        cx.notify();
    });
    cx.simulate_resize(size(px(720.0), px(420.0)));
    cx.run_until_parked();
    let end = cx.debug_bounds("toolbar-end").unwrap();
    let again = cx.debug_bounds("start-again").unwrap();
    assert!(
        again.size.width > px(0.0) && again.right() < end.right(),
        "the truncated label keeps again inside the button: {again:?} in {end:?}"
    );
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn changing_the_script_preserves_stop_but_requires_new_completions(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_manager("script-changed-mid-run", Some("Daily"), cx);
    let began = Instant::now() - Duration::from_secs(32 * 60);
    let read = |cx: &mut gpui::VisualTestContext| {
        manager.read_with(cx, |manager, cx| {
            let setup = manager.setup().unwrap();
            let work = super::prepare_saved_setup(
                setup,
                manager.accounts.as_ref().ok().unwrap(),
                StartMode::Continue,
                Conflicts::Leave,
                cx,
            );
            let starts = work.ok().unwrap().runs;
            let starts_alt4 = starts.iter().any(|run| run.account.id() == id("alt4"));
            let at_work = setup_activity(&manager.setups(), cx)
                .map(|(_, running, waiting)| (running, waiting))
                .collect::<Vec<_>>();
            (at_work, setup_done(setup, cx), starts_alt4)
        })
    };
    manager.update(cx, |manager, cx| start_run(manager, "Daily", began, cx));
    let (at_work, done, starts_alt4) = read(cx);
    assert_eq!(at_work, [(3, 1), (0, 0)]);
    assert_eq!(done, std::collections::HashSet::from([id("alt4")]));
    assert!(!starts_alt4);

    manager.update(cx, |manager, cx| {
        manager.set_setup_script(manager.id_of("Daily"), Some(dir.join("hunt.ts")), cx);
    });

    assert_eq!(read(cx), (at_work, Default::default(), true));
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn a_chosen_script_that_cannot_be_saved_starts_nothing_and_the_manager_says_why(
    cx: &mut gpui::TestAppContext,
) {
    let (manager, cx, dir) = open_manager("unkept", None, cx);
    init_client(&dir, cx);
    cx.update(|_, cx| unfake(cx));
    let farm = manager.read_with(cx, |manager, _| manager.id_of("Warlord farm"));
    let chosen = dir.join("chosen.ts");
    std::fs::write(&chosen, "export default function* () {}").unwrap();
    let blocked = block_replacement(dir.join("accounts.json"));

    manager.update(cx, |manager, cx| manager.start_with(farm, chosen, cx));
    cx.run_until_parked();
    let said = notice(&manager, cx).unwrap();
    assert!(said.starts_with("couldn't save the setups"), "{said}");
    assert_eq!(cx.update(|_, cx| setup_started(farm, cx)), None);
    assert_eq!(cx.update(|_, cx| Client::clients(cx).len()), 0);
    drop(blocked);
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn a_failed_save_stays_through_actions_until_a_later_save_succeeds(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_manager("notice-save", None, cx);
    let blocked = block_replacement(dir.join("accounts.json"));
    manager.update(cx, |manager, cx| {
        manager.move_member(manager.id_of("Daily"), 0, 1, cx)
    });
    let failed = notice(&manager, cx).expect("the locked accounts file cannot be replaced");
    assert!(failed.starts_with("couldn't save the setups"), "{failed}");
    manager.update(cx, |manager, cx| {
        manager.launch(Vec::new(), cx);
        manager.stop_now(super::Stop::Accounts(Vec::new()), cx);
    });
    cx.run_until_parked();
    assert_eq!(notice(&manager, cx), Some(failed));
    drop(blocked);
    manager.update(cx, |manager, cx| {
        manager.move_member(manager.id_of("Daily"), 0, 1, cx)
    });
    assert_eq!(notice(&manager, cx), None);
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn per_member_presets_are_validated_together_and_frozen_before_opening_tabs(
    cx: &mut gpui::TestAppContext,
) {
    use crate::script_inputs;
    let (manager, cx, dir) = open_manager("member-presets", Some("Warlord farm"), cx);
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
    let id = manager.read_with(cx, |m, _| m.id_of("Warlord farm"));
    let alt = manager.update(cx, |m, cx| {
        unfake(cx);
        cx.default_global::<TabRegistry>().detached = true;
        account_settings::init(dir.join("characters"), cx);
        for (script, count) in [(&farm, 500), (&hunt, 300)] {
            script_inputs::edit(script, cx, |i| i.create("Daily", kills(count)));
            script_inputs::save(script, kills(750), cx);
        }
        let daily = script_inputs::inputs(&farm, cx).unwrap().selected_preset_id;
        let alt = script_inputs::inputs(&hunt, cx).unwrap().selected_preset_id;
        m.change_setup(id, cx, |s| {
            s.preset = daily;
            s.members[1].assignment = Some(Assignment {
                script: hunt.clone(),
                preset: Some(uuid::Uuid::new_v4()),
            });
        });
        m.start_setup(id, StartMode::Fresh, Conflicts::Ask, None, cx);
        alt
    });
    cx.run_until_parked();
    assert!(cx.update(|_, cx| Client::clients(cx).is_empty()));
    let message = notice(&manager, cx).unwrap();
    assert!(
        message.contains("alt2")
            && message.contains("hunt.ts")
            && message.contains("Choose another preset")
    );
    assert!(
        Accounts::open(dir.join("accounts.before-presets.json"))
            .unwrap()
            .setups()
            .iter()
            .all(|setup| !setup.customized())
    );
    manager.update(cx, |m, cx| {
        m.change_setup(id, cx, |s| {
            s.members[1].assignment.as_mut().unwrap().preset = alt
        });
        m.start_setup(id, StartMode::Fresh, Conflicts::Ask, None, cx);
    });
    while cx.update(|_, cx| setup_started(id, cx).is_none()) {
        assert!(cx.executor().tick());
    }
    cx.update(|_, cx| script_inputs::edit(&farm, cx, |i| i.presets[0].values = kills(900)));
    cx.run_until_parked();
    cx.update(|_, cx| {
        Client::home_window(&farm_home(&dir), cx)
            .unwrap()
            .update(cx, |client, window, cx| client.take_turn(window, cx))
            .unwrap()
    });
    cx.run_until_parked();
    let [client] = cx.update(|_, cx| Client::clients(cx)).try_into().unwrap();
    let jobs = client.read_with(cx, |client, cx| {
        client
            .views()
            .into_iter()
            .flat_map(|view| view.read(cx).script.entries())
            .map(|e| (e.script, e.values.unwrap()))
            .collect::<HashMap<_, _>>()
    });
    assert_eq!(jobs[&farm]["kills"], 500);
    assert_eq!(jobs[&hunt]["kills"], 300);
    assert_eq!(jobs[&hunt]["buy"], false);
    assert_eq!(
        cx.update(|_, cx| script_inputs::values(&farm, cx).unwrap()),
        kills(750)
    );
    std::fs::remove_dir_all(dir).unwrap();
}
