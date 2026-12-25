use super::{super::StepFocus, *};

#[gpui::test]
fn setup_rows_switch_on_click_and_script_lines_preview_their_paths(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_manager("setup-row-hover", None, cx);
    cx.simulate_resize(size(px(720.0), px(420.0)));
    cx.update(|_, cx| cx.set_reduce_motion(true));
    cx.run_until_parked();
    let mods = gpui::Modifiers::none();
    let account_script = gpui::point(px(262.0), px(134.0));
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
        manager.change_step(&step_at(setup, 1, cx), with_preset.clone(), cx);
    });
    let edited = [Step::of(&daily), with_preset.clone(), Step::of(&daily)];
    assert_eq!(queue(cx), edited);

    manager.update(cx, |manager, cx| {
        manager.change_script(&step_at(setup, 1, cx), warlord.clone(), cx);
        assert!(manager.confirm.as_ref().is_some_and(|confirm| confirm.open));
    });
    assert_eq!(queue(cx), edited, "a preset is only dropped once confirmed");
    cx.update(|window, cx| manager.update(cx, |manager, cx| manager.confirm(window, cx)));
    assert_eq!(queue(cx)[1], Step::of(&warlord));

    manager.update(cx, |manager, cx| {
        manager.remove_step(&step_at(setup, 0, cx), None, cx);
    });
    assert_eq!(queue(cx), [Step::of(&warlord), Step::of(&daily)]);
    std::fs::remove_dir_all(dir).unwrap();
}

fn edit_queue(
    manager: &gpui::Entity<Manager>,
    setup: SetupId,
    queue: &[Step],
    cx: &mut gpui::VisualTestContext,
) {
    cx.update(|window, cx| {
        manager.update(cx, |manager, cx| {
            manager.change_setup(setup, cx, |setup| setup.queue = queue.to_vec());
            manager.edit_setup(setup, window, cx);
        })
    });
    cx.run_until_parked();
}

fn saved_queue(setup: SetupId, cx: &mut gpui::VisualTestContext) -> Vec<Step> {
    cx.run_until_parked();
    cx.read(|cx| AccountsStore::read(cx).setup(setup).unwrap().queue.clone())
}

fn grip(row: &'static str, cx: &mut gpui::VisualTestContext) -> gpui::Point<gpui::Pixels> {
    let row = cx.debug_bounds(row).unwrap();
    gpui::point(row.left() + px(8.0), row.center().y)
}

fn lift(row: &'static str, cx: &mut gpui::VisualTestContext) -> gpui::Point<gpui::Pixels> {
    let from = grip(row, cx);
    let to = from + gpui::point(px(0.0), px(5.0));
    let mods = gpui::Modifiers::none();
    cx.simulate_mouse_down(from, gpui::MouseButton::Left, mods);
    cx.simulate_mouse_move(to, gpui::MouseButton::Left, mods);
    to
}

fn drop_at(to: gpui::Point<gpui::Pixels>, cx: &mut gpui::VisualTestContext) {
    let mods = gpui::Modifiers::none();
    cx.simulate_mouse_move(to, gpui::MouseButton::Left, mods);
    cx.simulate_mouse_up(to, gpui::MouseButton::Left, mods);
}

fn repeated_steps(dir: &std::path::Path) -> [Step; 4] {
    let preset = |script: &str| Step {
        script: dir.join(script),
        preset: Some(uuid::Uuid::new_v4()),
    };
    [
        preset("hunt.ts"),
        preset("hunt.ts"),
        Step::of(dir.join("hunt.ts")),
        preset("daily.ts"),
    ]
}

#[gpui::test]
fn dragging_a_step_keeps_every_preset_with_its_own_step(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_manager("drag-steps", Some("Daily"), cx);
    cx.simulate_resize(size(px(720.0), px(420.0)));
    let setup = cx.read(|cx| id_of("Daily", cx));
    let [first, second, plain, daily] = repeated_steps(&dir);
    edit_queue(
        &manager,
        setup,
        &[first.clone(), second.clone(), plain.clone(), daily.clone()],
        cx,
    );
    let to = grip("step-2", cx);
    lift("step-0", cx);
    drop_at(to, cx);
    let dragged = [second, plain, first, daily];
    assert_eq!(saved_queue(setup, cx), dragged);

    manager.update(cx, |manager, cx| {
        let step = step_at(setup, 1, cx);
        manager.move_step(&step, 1, cx);
        manager.move_step(&step, 4, cx);
    });
    assert_eq!(saved_queue(setup, cx), dragged);
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn option_arrows_move_the_focused_step_and_keep_focus_on_it(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_manager("key-steps", Some("Daily"), cx);
    let setup = cx.read(|cx| id_of("Daily", cx));
    let [first, second, plain, daily] = repeated_steps(&dir);
    let queue = [first.clone(), second.clone(), plain.clone(), daily.clone()];
    let controls = [
        |focus: &StepFocus| focus.script.clone(),
        |focus: &StepFocus| focus.preset.clone(),
        |focus: &StepFocus| focus.remove.clone(),
    ];
    for control in controls {
        edit_queue(&manager, setup, &queue, cx);
        let control = manager.read_with(cx, |manager, _| {
            control(&manager.editing.as_ref().unwrap().step_focus[0])
        });
        cx.update(|window, cx| window.focus(&control, cx));
        cx.simulate_keystrokes("alt-up");
        assert_eq!(saved_queue(setup, cx), queue);
        cx.simulate_keystrokes("alt-down alt-down");
        let moved = [second.clone(), plain.clone(), first.clone(), daily.clone()];
        assert_eq!(saved_queue(setup, cx), moved);
        cx.simulate_keystrokes("alt-down alt-down alt-up");
        assert_eq!(saved_queue(setup, cx), moved);
        assert!(cx.update(|window, _| control.is_focused(window)));
    }
    cx.simulate_keystrokes("enter");
    cx.simulate_event(gpui::KeyUpEvent {
        keystroke: gpui::Keystroke::parse("enter").unwrap(),
    });
    assert_eq!(saved_queue(setup, cx), [second, plain, daily]);
    std::fs::remove_dir_all(dir).unwrap();
}

#[derive(Clone, Copy, Debug)]
enum Elsewhere {
    Edit,
    Reload,
}

fn drop_first_step(
    how: Elsewhere,
    setup: SetupId,
    dir: &std::path::Path,
    cx: &mut gpui::VisualTestContext,
) {
    cx.run_until_parked();
    cx.update(|_, cx| match how {
        Elsewhere::Edit => AccountsStore::edit_setup(
            setup,
            |setup| {
                setup.queue.remove(0);
            },
            cx,
        )
        .unwrap(),
        Elsewhere::Reload => {
            let mut setups = AccountsStore::read(cx).setups().to_vec();
            let saved = setups.iter_mut().find(|saved| saved.id() == setup).unwrap();
            saved.queue.remove(0);
            crate::accounts::write_setups(dir, setups);
            AccountsStore::reload(cx);
        }
    });
    cx.run_until_parked();
}

fn identical_steps(dir: &std::path::Path, preset: Option<uuid::Uuid>) -> [Step; 3] {
    let farm = Step {
        script: dir.join("hunt.ts"),
        preset,
    };
    [farm.clone(), farm, Step::of(dir.join("daily.ts"))]
}

#[gpui::test]
fn an_action_on_a_step_that_left_spares_the_identical_step_in_its_place(
    cx: &mut gpui::TestAppContext,
) {
    let (manager, cx, dir) = open_manager("stale-step", Some("Daily"), cx);
    let setup = cx.read(|cx| id_of("Daily", cx));
    let warlord = dir.join("warlord.ts");
    type Act = fn(&mut Manager, &StepRef, PathBuf, &mut Context<Manager>);
    let actions: [(&str, Act); 4] = [
        ("choose a file", |manager, step, script, cx| {
            manager.change_script(step, script, cx)
        }),
        ("choose a preset", |manager, step, script, cx| {
            let preset = Some(uuid::Uuid::from_u128(9));
            manager.change_step(step, Step { script, preset }, cx);
        }),
        ("remove", |manager, step, _, cx| {
            manager.remove_step(step, None, cx)
        }),
        ("move", |manager, step, _, cx| {
            manager.move_step(step, 1, cx)
        }),
    ];
    let revision = |cx: &mut gpui::VisualTestContext| {
        cx.run_until_parked();
        cx.read(|cx| AccountsStore::read(cx).generation())
    };
    for how in [Elsewhere::Edit, Elsewhere::Reload] {
        for preset in [None, Some(uuid::Uuid::from_u128(7))] {
            let steps = identical_steps(&dir, preset);
            for (name, act) in actions {
                let case = format!("{name} after {how:?} with {preset:?}");
                edit_queue(&manager, setup, &steps, cx);
                let seen = cx.read(|cx| step_at(setup, 0, cx));
                drop_first_step(how, setup, &dir, cx);
                let before = revision(cx);
                manager.update(cx, |manager, cx| {
                    act(manager, &seen, warlord.clone(), cx);
                    assert!(manager.confirm.is_none(), "{case}");
                });
                assert_eq!(saved_queue(setup, cx), steps[1..], "{case}");
                assert_eq!(revision(cx), before, "{case}");
                assert_eq!(notice(&manager, cx).as_deref(), Some(QUEUE_CHANGED));
            }
        }
    }

    let [farm, _, daily] = identical_steps(&dir, None);
    edit_queue(&manager, setup, &[farm.clone(), farm.clone(), daily], cx);
    manager.update(cx, |manager, cx| {
        manager.change_script(&step_at(setup, 0, cx), warlord.clone(), cx)
    });
    assert_eq!(saved_queue(setup, cx)[..2], [Step::of(&warlord), farm]);
    assert_eq!(notice(&manager, cx), None);
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn confirming_a_script_change_after_the_step_left_spares_the_identical_step(
    cx: &mut gpui::TestAppContext,
) {
    let (manager, cx, dir) = open_manager("stale-confirm", Some("Daily"), cx);
    let setup = cx.read(|cx| id_of("Daily", cx));
    let steps = identical_steps(&dir, Some(uuid::Uuid::from_u128(7)));
    for how in [Elsewhere::Edit, Elsewhere::Reload] {
        edit_queue(&manager, setup, &steps, cx);
        manager.update(cx, |manager, cx| {
            let step = step_at(setup, 0, cx);
            manager.change_script(&step, dir.join("warlord.ts"), cx);
            assert!(manager.confirm.as_ref().is_some_and(|confirm| confirm.open));
        });
        drop_first_step(how, setup, &dir, cx);
        cx.update(|window, cx| manager.update(cx, |manager, cx| manager.confirm(window, cx)));
        assert_eq!(saved_queue(setup, cx), steps[1..], "{how:?}");
        assert_eq!(notice(&manager, cx).as_deref(), Some(QUEUE_CHANGED));
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn a_queue_changed_mid_gesture_never_hands_the_gesture_to_another_step(
    cx: &mut gpui::TestAppContext,
) {
    let (manager, cx, dir) = open_manager("mid-gesture", Some("Daily"), cx);
    cx.simulate_resize(size(px(720.0), px(420.0)));
    let setup = cx.read(|cx| id_of("Daily", cx));
    let steps = identical_steps(&dir, Some(uuid::Uuid::from_u128(7)));
    let steps = steps.map(|step| Step {
        script: dir.join(format!("{}.ts", "long-name-".repeat(8))),
        ..step
    });
    let (left, mods) = (gpui::MouseButton::Left, gpui::Modifiers::none());
    let remove_button = |cx: &mut gpui::VisualTestContext| {
        let row = cx.debug_bounds("step-0").unwrap();
        gpui::point(row.right() - px(16.0), row.center().y)
    };
    for how in [Elsewhere::Edit, Elsewhere::Reload] {
        edit_queue(&manager, setup, &steps, cx);
        lift("step-0", cx);
        assert!(cx.update(|_, cx| cx.has_active_drag()));
        drop_first_step(how, setup, &dir, cx);
        assert!(!cx.update(|_, cx| cx.has_active_drag()), "{how:?}");
        let last = grip("step-1", cx);
        drop_at(last, cx);
        assert_eq!(saved_queue(setup, cx), steps[1..], "dragged, {how:?}");

        edit_queue(&manager, setup, &steps, cx);
        let button = remove_button(cx);
        cx.simulate_mouse_down(button, left, mods);
        drop_first_step(how, setup, &dir, cx);
        cx.simulate_mouse_up(button, left, mods);
        assert_eq!(saved_queue(setup, cx), steps[1..], "clicked, {how:?}");

        edit_queue(&manager, setup, &steps, cx);
        let focus = manager.read_with(cx, |manager, _| {
            manager.editing.as_ref().unwrap().step_focus[0]
                .remove
                .clone()
        });
        cx.update(|window, cx| window.focus(&focus, cx));
        drop_first_step(how, setup, &dir, cx);
        cx.simulate_keystrokes("alt-down enter");
        cx.simulate_event(gpui::KeyUpEvent {
            keystroke: gpui::Keystroke::parse("enter").unwrap(),
        });
        assert_eq!(saved_queue(setup, cx), steps[1..], "typed, {how:?}");
    }

    let button = remove_button(cx);
    cx.simulate_click(button, mods);
    assert_eq!(saved_queue(setup, cx), steps[2..]);
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn removing_a_step_keeps_surviving_row_identities_and_blocks_held_pointer_transfer(
    cx: &mut gpui::TestAppContext,
) {
    let (manager, cx, dir) = open_manager("local-remove-identity", Some("Daily"), cx);
    cx.simulate_resize(size(px(720.0), px(420.0)));
    let setup = cx.read(|cx| id_of("Daily", cx));
    let steps = identical_steps(&dir, Some(uuid::Uuid::from_u128(7))).map(|step| Step {
        script: dir.join(format!("{}.ts", "long-name-".repeat(8))),
        ..step
    });
    let (left, mods) = (gpui::MouseButton::Left, gpui::Modifiers::none());
    let remove_button = |cx: &mut gpui::VisualTestContext| {
        let row = cx.debug_bounds("step-0").unwrap();
        gpui::point(row.right() - px(16.0), row.center().y)
    };

    edit_queue(&manager, setup, &steps, cx);
    let ids_before: Vec<u64> = manager.read_with(cx, |manager, _| {
        manager
            .editing
            .as_ref()
            .unwrap()
            .step_focus
            .iter()
            .map(|focus| focus.id)
            .collect()
    });
    let first_remove = manager.read_with(cx, |manager, _| {
        manager.editing.as_ref().unwrap().step_focus[0]
            .remove
            .clone()
    });
    cx.update(|window, cx| window.focus(&first_remove, cx));
    let button = remove_button(cx);
    cx.simulate_mouse_down(button, left, mods);
    assert!(cx.update(|window, _| first_remove.is_focused(window)));
    cx.simulate_keystrokes("enter");
    cx.simulate_event(gpui::KeyUpEvent {
        keystroke: gpui::Keystroke::parse("enter").unwrap(),
    });
    cx.run_until_parked();
    assert_eq!(saved_queue(setup, cx), steps[1..]);
    let ids_after: Vec<u64> = manager.read_with(cx, |manager, _| {
        manager
            .editing
            .as_ref()
            .unwrap()
            .step_focus
            .iter()
            .map(|focus| focus.id)
            .collect()
    });
    assert_eq!(ids_after, ids_before[1..]);

    let nudged = gpui::point(button.x + px(1.0), button.y);
    cx.simulate_mouse_move(nudged, Some(left), mods);
    cx.simulate_mouse_up(nudged, left, mods);
    cx.run_until_parked();
    assert_eq!(saved_queue(setup, cx), steps[1..]);

    let [first, second, plain, _] = repeated_steps(&dir);
    let distinct = [first.clone(), second.clone(), plain.clone()];
    edit_queue(&manager, setup, &distinct, cx);
    lift("step-0", cx);
    assert!(cx.update(|_, cx| cx.has_active_drag()));
    manager.update(cx, |manager, cx| {
        manager.remove_step(&step_at(setup, 0, cx), None, cx);
    });
    cx.run_until_parked();
    assert_eq!(saved_queue(setup, cx), [second.clone(), plain.clone()]);
    assert!(!cx.update(|_, cx| cx.has_active_drag()));
    let last = grip("step-1", cx);
    drop_at(last, cx);
    assert_eq!(saved_queue(setup, cx), [second.clone(), plain.clone()]);

    edit_queue(&manager, setup, &distinct, cx);
    let first_remove = manager.read_with(cx, |manager, _| {
        manager.editing.as_ref().unwrap().step_focus[0]
            .remove
            .clone()
    });
    lift("step-1", cx);
    assert!(cx.update(|_, cx| cx.has_active_drag()));
    cx.update(|window, cx| window.focus(&first_remove, cx));
    cx.simulate_keystrokes("enter");
    cx.simulate_event(gpui::KeyUpEvent {
        keystroke: gpui::Keystroke::parse("enter").unwrap(),
    });
    cx.run_until_parked();
    assert_eq!(saved_queue(setup, cx), [second.clone(), plain.clone()]);
    assert!(cx.update(|_, cx| cx.has_active_drag()));
    let target = grip("step-1", cx);
    drop_at(target, cx);
    assert_eq!(saved_queue(setup, cx), [plain.clone(), second]);
    cx.background_executor
        .advance_clock(std::time::Duration::from_secs(1));
    cx.run_until_parked();

    let last_remove = manager.read_with(cx, |manager, _| {
        manager.editing.as_ref().unwrap().step_focus[1]
            .remove
            .clone()
    });
    let surviving_remove = manager.read_with(cx, |manager, _| {
        manager.editing.as_ref().unwrap().step_focus[0]
            .remove
            .clone()
    });
    cx.update(|window, cx| window.focus(&last_remove, cx));
    cx.simulate_keystrokes("enter");
    cx.simulate_event(gpui::KeyUpEvent {
        keystroke: gpui::Keystroke::parse("enter").unwrap(),
    });
    assert_eq!(saved_queue(setup, cx), [plain]);
    assert!(cx.update(|window, _| surviving_remove.is_focused(window)));
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn removing_and_restoring_an_identical_step_still_invalidates_pending_actions(
    cx: &mut gpui::TestAppContext,
) {
    let (manager, cx, dir) = open_manager("remove-restore-stale", Some("Daily"), cx);
    let setup = cx.read(|cx| id_of("Daily", cx));
    let steps = identical_steps(&dir, Some(uuid::Uuid::from_u128(7)));
    let warlord = dir.join("warlord.ts");
    let replace_elsewhere = |how: Elsewhere, cx: &mut gpui::VisualTestContext| {
        drop_first_step(how, setup, &dir, cx);
        cx.update(|_, cx| match how {
            Elsewhere::Edit => AccountsStore::edit_setup(
                setup,
                |setup| {
                    setup.queue.insert(1, steps[0].clone());
                },
                cx,
            )
            .unwrap(),
            Elsewhere::Reload => {
                let mut setups = AccountsStore::read(cx).setups().to_vec();
                let saved = setups.iter_mut().find(|saved| saved.id() == setup).unwrap();
                saved.queue.insert(1, steps[0].clone());
                crate::accounts::write_setups(&dir, setups);
                AccountsStore::reload(cx);
            }
        });
        cx.run_until_parked();
    };

    for how in [Elsewhere::Edit, Elsewhere::Reload] {
        edit_queue(&manager, setup, &steps, cx);
        let picked = cx.read(|cx| step_at(setup, 0, cx));
        replace_elsewhere(how, cx);
        assert_eq!(saved_queue(setup, cx), steps);
        manager.update(cx, |manager, cx| {
            manager.change_script(&picked, warlord.clone(), cx);
            assert!(
                !manager.confirm.as_ref().is_some_and(|confirm| confirm.open),
                "{how:?}"
            );
        });
        assert_eq!(saved_queue(setup, cx), steps, "picker {how:?}");
        assert_eq!(notice(&manager, cx).as_deref(), Some(QUEUE_CHANGED));

        edit_queue(&manager, setup, &steps, cx);
        manager.update(cx, |manager, cx| {
            let step = step_at(setup, 0, cx);
            manager.change_script(&step, warlord.clone(), cx);
            assert!(manager.confirm.as_ref().is_some_and(|confirm| confirm.open));
        });
        replace_elsewhere(how, cx);
        assert_eq!(saved_queue(setup, cx), steps);
        cx.update(|window, cx| manager.update(cx, |manager, cx| manager.confirm(window, cx)));
        assert_eq!(saved_queue(setup, cx), steps, "confirm {how:?}");
        assert_eq!(notice(&manager, cx).as_deref(), Some(QUEUE_CHANGED));
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn consecutive_same_frame_option_arrows_advance_without_spurious_stale_warnings(
    cx: &mut gpui::TestAppContext,
) {
    let (manager, cx, dir) = open_manager("rapid-option-arrows", Some("Daily"), cx);
    let setup = cx.read(|cx| id_of("Daily", cx));
    let [first, second, plain, _] = repeated_steps(&dir);
    let distinct = [first.clone(), second.clone(), plain.clone()];
    let identical = identical_steps(&dir, Some(uuid::Uuid::from_u128(7)));
    let down = gpui::KeyDownEvent {
        keystroke: gpui::Keystroke::parse("alt-down").unwrap(),
        is_held: false,
        prefer_character_input: false,
    };

    for (label, queue, expected) in [
        ("distinct", distinct.as_slice(), [second, plain, first]),
        (
            "identical",
            identical.as_slice(),
            [
                identical[1].clone(),
                identical[2].clone(),
                identical[0].clone(),
            ],
        ),
    ] {
        edit_queue(&manager, setup, queue, cx);
        let first_focus = manager.read_with(cx, |manager, _| {
            manager.editing.as_ref().unwrap().step_focus[0].clone()
        });
        cx.update(|window, cx| {
            window.focus(&first_focus.script, cx);
            window.dispatch_event(gpui::PlatformInput::KeyDown(down.clone()), cx);
            window.dispatch_event(gpui::PlatformInput::KeyDown(down.clone()), cx);
        });
        cx.run_until_parked();
        assert_eq!(saved_queue(setup, cx), expected, "{label}");
        assert_eq!(notice(&manager, cx), None, "{label}");
        let moved_id = manager.read_with(cx, |manager, _| {
            manager.editing.as_ref().unwrap().step_focus[2].id
        });
        assert_eq!(moved_id, first_focus.id, "{label}");
        assert!(
            cx.update(|window, _| first_focus.script.is_focused(window)),
            "{label}"
        );
    }

    edit_queue(&manager, setup, &identical, cx);
    let [first_row, second_row, third_row] = manager.read_with(cx, |manager, _| {
        let focus = &manager.editing.as_ref().unwrap().step_focus;
        [focus[0].clone(), focus[1].clone(), focus[2].clone()]
    });
    let stale_first = StepRef {
        row: Some(first_row.id),
        ..cx.read(|cx| step_at(setup, 0, cx))
    };
    let enter_down = gpui::KeyDownEvent {
        keystroke: gpui::Keystroke::parse("enter").unwrap(),
        is_held: false,
        prefer_character_input: false,
    };
    let enter_up = gpui::KeyUpEvent {
        keystroke: gpui::Keystroke::parse("enter").unwrap(),
    };
    cx.update(|window, cx| {
        window.focus(&first_row.remove, cx);
        window.dispatch_event(gpui::PlatformInput::KeyDown(down), cx);
    });
    cx.run_until_parked();
    let swapped: Vec<u64> = manager.read_with(cx, |manager, _| {
        manager
            .editing
            .as_ref()
            .unwrap()
            .step_focus
            .iter()
            .map(|focus| focus.id)
            .collect()
    });
    assert_eq!(swapped, [second_row.id, first_row.id, third_row.id]);
    manager.update(cx, |manager, cx| {
        manager.remove_step(&stale_first, None, cx);
    });
    assert_eq!(notice(&manager, cx).as_deref(), Some(QUEUE_CHANGED));
    manager.update(cx, |manager, cx| {
        manager.change_script(&stale_first, dir.join("warlord.ts"), cx);
        assert!(!manager.confirm.as_ref().is_some_and(|confirm| confirm.open));
    });
    assert_eq!(saved_queue(setup, cx), identical);

    cx.update(|window, cx| {
        window.dispatch_event(gpui::PlatformInput::KeyDown(enter_down), cx);
        window.dispatch_event(gpui::PlatformInput::KeyUp(enter_up), cx);
    });
    cx.run_until_parked();
    let surviving: Vec<u64> = manager.read_with(cx, |manager, _| {
        manager
            .editing
            .as_ref()
            .unwrap()
            .step_focus
            .iter()
            .map(|focus| focus.id)
            .collect()
    });
    assert_eq!(surviving, [second_row.id, third_row.id]);
    assert_eq!(saved_queue(setup, cx), identical[1..]);

    let orphan = dir.join("never-added.ts");
    cx.update(|_, cx| AccountsStore::remove_setup(setup, cx).unwrap());
    manager.update(cx, |manager, cx| {
        manager.add_script(setup, orphan.clone(), cx);
        assert!(!manager.recent.contains(&orphan));
    });
    assert_eq!(
        notice(&manager, cx).as_deref(),
        Some(super::super::SETUP_GONE)
    );
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn only_a_queue_with_another_step_to_pass_lifts_a_dragged_step(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_manager("one-step", Some("Daily"), cx);
    let setup = cx.read(|cx| id_of("Daily", cx));
    let steps = identical_steps(&dir, None);
    for count in [1, 2] {
        edit_queue(&manager, setup, &steps[..count], cx);
        let at = lift("step-0", cx);
        assert_eq!(cx.update(|_, cx| cx.has_active_drag()), count > 1);
        drop_at(at, cx);
        assert_eq!(saved_queue(setup, cx), steps[..count]);
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn a_long_queue_scrolls_above_the_accounts_and_shows_the_script_just_added(
    cx: &mut gpui::TestAppContext,
) {
    let (manager, cx, dir) = open_manager("long-queue", Some("Daily"), cx);
    cx.simulate_resize(size(px(720.0), px(420.0)));
    let setup = cx.read(|cx| id_of("Daily", cx));
    let accounts_area = |cx: &mut gpui::VisualTestContext| {
        cx.run_until_parked();
        manager.read_with(cx, |manager, _| manager.grid_scroll.bounds())
    };
    let step = Step::of(dir.join("daily.ts"));
    edit_queue(&manager, setup, &vec![step.clone(); 7], cx);
    let seven = accounts_area(cx);
    manager.update(cx, |manager, cx| {
        manager.add_script(setup, step.script.clone(), cx)
    });
    let eight = accounts_area(cx);
    assert_eq!(eight, seven);
    assert!(eight.size.height > px(100.0), "{eight:?}");
    manager.read_with(cx, |manager, _| {
        let steps = &manager.editing.as_ref().unwrap().steps_scroll;
        let added = steps.bounds_for_item(7).unwrap().bottom() + steps.offset().y;
        assert!(added <= steps.bounds().bottom(), "{added:?}");
    });
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn accounts_that_cannot_be_read_leave_no_way_to_make_a_setup(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_manager("unreadable-accounts", None, cx);
    cx.update(|_, cx| crate::windows::manager::bind_keys(cx));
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
    let setups = |cx: &mut gpui::VisualTestContext| {
        cx.run_until_parked();
        cx.read(|cx| AccountsStore::read(cx).setups().len())
    };
    let before = setups(cx);

    std::fs::write(&path, "{").unwrap();
    reload(cx);
    assert!(shows("Try again", cx) && shows("Show in Finder", cx));
    assert!(!shows("New setup", cx) && !shows("Add to setup", cx));
    cx.simulate_keystrokes("cmd-n");
    assert_eq!(notice(&manager, cx), None);
    cx.update(|window, cx| {
        manager.update(cx, |manager, cx| {
            manager.new_setup(window, cx);
            manager.new_setup_from(Vec::new(), window, cx);
            assert!(manager.view == View::All && manager.editing.is_none());
        })
    });
    assert_eq!(setups(cx), 0);
    assert_eq!(std::fs::read(&path).unwrap(), b"{");

    std::fs::write(&path, saved).unwrap();
    reload(cx);
    assert!(shows("New setup", cx) && shows("Add to setup", cx));
    cx.simulate_keystrokes("cmd-n");
    assert_eq!(setups(cx), before + 1);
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
fn a_name_mira_cannot_use_is_dropped_while_redact_hides_it(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_manager("edit-invalid-redacted", Some("Daily"), cx);
    for name in ["", "Warlord farm"] {
        cx.update(|window, cx| {
            manager.update(cx, |manager, cx| {
                let daily = id_of("Daily", cx);
                crate::settings::set_redact(false, cx);
                manager.rename(daily, name, window, cx);
                assert!(manager.editing.is_some(), "{name:?}");

                crate::settings::set_redact(true, cx);
                manager.finish_edit(window, cx);
                assert!(manager.editing.is_none(), "{name:?}");
                assert_eq!(AccountsStore::read(cx).setup(daily).unwrap().name, "Daily");
            })
        });
        assert_eq!(
            notice(&manager, cx).as_deref(),
            Some(super::super::NAME_KEPT)
        );
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn leaving_a_setup_deleted_outside_mira_drops_what_was_picked_in_it(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_manager("deleted-view", Some("Daily"), cx);
    manager.update(cx, |manager, cx| {
        manager.set_filter(Some(super::super::view::Filter::Working), cx);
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
