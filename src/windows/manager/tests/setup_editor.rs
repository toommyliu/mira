use super::*;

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
    assert!(manager.read_with(cx, |m, cx| m.view == View::Setup(id_of("Daily", cx))));

    let warlord_padding = gpui::point(px(175.0), px(180.0));
    cx.simulate_mouse_move(warlord_padding, None, mods);
    cx.simulate_click(warlord_padding, mods);
    cx.run_until_parked();
    assert!(manager.read_with(cx, |m, cx| m.view == View::Setup(id_of("Warlord farm", cx))));

    let daily_actions = gpui::point(px(184.0), px(115.0));
    cx.simulate_mouse_move(daily_actions, None, mods);
    cx.simulate_click(daily_actions, mods);
    cx.run_until_parked();
    let edit = gpui::point(px(225.0), px(148.0));
    cx.simulate_mouse_move(edit, None, mods);
    cx.simulate_click(edit, mods);
    cx.run_until_parked();
    assert!(manager.read_with(cx, |m, cx| {
        m.editing
            .as_ref()
            .is_some_and(|editing| editing.setup == id_of("Daily", cx))
    }));
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn arrow_keys_in_a_setup_being_edited_scroll_the_cursor_into_view(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_manager("edit-keys", Some("Daily"), cx);
    cx.simulate_resize(size(px(720.0), px(420.0)));
    cx.update(|window, cx| {
        manager.update(cx, |manager, cx| {
            manager.edit_setup(id_of("Daily", cx), window, cx);
            window.focus(&manager.focus, cx);
        })
    });
    cx.run_until_parked();
    cx.simulate_keystrokes("down down down down");
    cx.run_until_parked();
    let cursor_in_view = |cx: &mut gpui::VisualTestContext| {
        manager.read_with(cx, |manager, cx| {
            let index = manager
                .shown(cx)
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
fn a_failed_save_stays_through_actions_until_a_later_save_succeeds(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_manager("notice-save", None, cx);
    let blocked = block_replacement(dir.join("accounts.json"));
    let toggle = |cx: &mut gpui::VisualTestContext| {
        manager.update(cx, |manager, cx| {
            let alt8 = accounts(cx, &["alt8"]).remove(0);
            manager.toggle_member(id_of("Daily", cx), &alt8, cx)
        });
        cx.run_until_parked();
    };
    toggle(cx);
    let failed = notice(&manager, cx).expect("the locked file cannot be replaced");
    assert!(
        failed.starts_with("couldn't save the accounts and setups"),
        "{failed}"
    );
    manager.update(cx, |manager, cx| {
        manager.launch(Vec::new(), cx);
        manager.stop_now(&[], cx);
    });
    cx.run_until_parked();
    assert_eq!(notice(&manager, cx), Some(failed));
    drop(blocked);
    toggle(cx);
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
        manager.change_setup(setup, cx, |setup| {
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
        Some("Step 2 · hunt.ts — Preset missing. Choose another preset.")
    );

    manager.update(cx, |manager, cx| {
        manager.change_setup(setup, cx, |setup| setup.queue[1].preset = hunt_daily);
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
fn steps_are_added_changed_and_removed_one_at_a_time(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_manager("edit-steps", Some("Daily"), cx);
    let [daily, hunt, warlord] = ["daily.ts", "hunt.ts", "warlord.ts"].map(|name| dir.join(name));
    let setup = cx.read(|cx| id_of("Daily", cx));
    let queue = |cx: &mut gpui::VisualTestContext| {
        cx.run_until_parked();
        cx.read(|cx| AccountsStore::read(cx).setup(setup).unwrap().queue.clone())
    };
    let preset = uuid::Uuid::new_v4();
    let with_preset = Step {
        script: hunt.clone(),
        preset: Some(preset),
    };
    manager.update(cx, |manager, cx| {
        manager.add_script(setup, hunt.clone(), cx);
        manager.add_script(setup, daily.clone(), cx);
        manager.change_step(setup, 1, &Step::of(&hunt), with_preset.clone(), cx);
    });
    let edited = [Step::of(&daily), with_preset.clone(), Step::of(&daily)];
    assert_eq!(queue(cx), edited);

    manager.update(cx, |manager, cx| {
        manager.change_script(setup, 1, warlord.clone(), cx);
        assert!(manager.confirm.as_ref().is_some_and(|confirm| confirm.open));
    });
    assert_eq!(queue(cx), edited, "a preset is only dropped once confirmed");
    cx.update(|window, cx| manager.update(cx, |manager, cx| manager.confirm(window, cx)));
    assert_eq!(queue(cx)[1], Step::of(&warlord));

    manager.update(cx, |manager, cx| {
        manager.remove_step(setup, 0, &with_preset, cx);
        manager.remove_step(setup, 0, &Step::of(&daily), cx);
    });
    assert_eq!(queue(cx), [Step::of(&warlord), Step::of(&daily)]);
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn a_name_mira_cannot_use_keeps_the_setup_being_edited_in_view(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_manager("edit-invalid", Some("Daily"), cx);
    cx.update(|window, cx| {
        manager.update(cx, |manager, cx| {
            let daily = id_of("Daily", cx);
            let farm = id_of("Warlord farm", cx);
            manager.rename(daily, "Warlord farm", window, cx);
            let setups = AccountsStore::read(cx).setups().len();
            manager.set_view(View::Setup(farm), window, cx);
            manager.edit_setup(farm, window, cx);
            manager.new_setup(window, cx);
            manager.duplicate_setup(farm, window, cx);
            assert!(manager.view == View::Setup(daily));
            let editing = manager.editing.as_ref().unwrap();
            assert!(editing.setup == daily && editing.error.is_some());
            assert_eq!(AccountsStore::read(cx).setups().len(), setups);

            let name = editing.name.clone();
            set_text(&name, "Dailies", cx);
            manager.set_view(View::Setup(farm), window, cx);
            assert!(manager.view == View::Setup(farm) && manager.editing.is_none());
        })
    });
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn leaving_a_setup_deleted_outside_mira_drops_what_was_picked_in_it(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_manager("deleted-view", Some("Daily"), cx);
    manager.update(cx, |manager, cx| {
        manager.set_filter(Some(super::super::view::Filter::Running), cx);
        manager.checked.insert(id("main"));
        manager.cursor = Some(id("main"));
    });
    crate::accounts::write_setups(&dir, Vec::new());
    cx.update(|_, cx| crate::accounts::AccountsStore::reload(cx));
    cx.run_until_parked();
    manager.read_with(cx, |manager, _| {
        assert!(manager.view == View::All);
        assert!(manager.filter.is_none() && manager.cursor.is_none());
        assert!(manager.checked.is_empty());
    });
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn recent_scripts_stop_at_the_limit_and_leave_out_repeats_and_hidden_ones(
    cx: &mut gpui::TestAppContext,
) {
    let (manager, cx, dir) = open_manager("recent-limit", None, cx);
    let scripts: Vec<_> = (0..12)
        .map(|index| dir.join(format!("step-{index}.ts")))
        .collect();
    manager.update(cx, |manager, cx| {
        manager.recent = scripts[..2].to_vec();
        crate::settings::hide_recent_script(scripts[2].clone(), cx);
        let queue: Vec<_> = scripts.iter().map(Step::of).collect();
        AccountsStore::edit_setup(id_of("Daily", cx), |setup| setup.queue = queue, cx).unwrap();
        let recent = manager.recent_scripts(cx);
        assert_eq!(recent.len(), 8);
        assert_eq!(recent[..2], scripts[..2]);
        assert!(!recent.contains(&scripts[2]));
        let distinct: std::collections::HashSet<_> = recent.iter().collect();
        assert_eq!(distinct.len(), recent.len());
    });
    std::fs::remove_dir_all(dir).unwrap();
}
