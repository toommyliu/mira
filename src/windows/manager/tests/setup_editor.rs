use super::*;
use crate::tabs::setup::setup_activity;

#[gpui::test]
fn setup_rows_open_their_overview_and_card_lines_preview_their_paths(
    cx: &mut gpui::TestAppContext,
) {
    let (manager, cx, dir) = open_manager("setup-row-hover", None, cx);
    cx.simulate_resize(size(px(720.0), px(420.0)));
    cx.update(|_, cx| cx.set_reduce_motion(true));
    cx.run_until_parked();
    let mods = gpui::Modifiers::none();
    let line = cx.debug_bounds("card-job-main-line").unwrap().center();
    cx.simulate_mouse_move(line, None, mods);
    cx.run_until_parked();
    assert!(cx.debug_bounds("card-job-main-card").is_none());
    cx.executor().advance_clock(Duration::from_secs(1));
    cx.run_until_parked();
    assert!(cx.debug_bounds("card-job-main-card").is_some());
    cx.simulate_mouse_move(gpui::point(px(8.0), px(300.0)), None, mods);
    cx.executor().advance_clock(Duration::from_secs(1));
    cx.run_until_parked();

    for (row, name) in [("setup-0", "Daily"), ("setup-1", "Warlord farm")] {
        let at = cx.debug_bounds(row).unwrap().center();
        cx.simulate_mouse_move(at, None, mods);
        cx.simulate_click(at, mods);
        cx.run_until_parked();
        assert!(manager.read_with(cx, |m, cx| {
            m.page == Page::Overview(Scope::Setup(id_of(name, cx)))
        }));
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn start_with_remembers_the_script_only_once_the_start_goes_ahead(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_manager("start-with", None, cx);
    let remembered = |cx: &mut gpui::VisualTestContext| {
        cx.read(|cx| {
            AccountsStore::read(cx)
                .setup(id_of("Daily", cx))
                .and_then(|setup| setup.script.clone())
        })
    };
    let start_with_hunt = |cx: &mut gpui::VisualTestContext| {
        manager.update(cx, |manager, cx| {
            manager.start_with(id_of("Daily", cx), dir.join("hunt.ts"), cx);
        });
        cx.run_until_parked();
    };
    let path = dir.join("accounts.json");
    let farm = cx.read(|cx| id_of("Warlord farm", cx));
    cx.update(|_, cx| AccountsStore::edit_setup(farm, |setup| setup.launch.grid = false, cx))
        .unwrap();
    let before = crate::accounts::READS.get();
    start_with_hunt(cx);
    manager.update(cx, |manager, cx| manager.dismiss(cx));
    assert_eq!(remembered(cx), Some(dir.join("daily.ts")));
    start_with_hunt(cx);
    manager.update(cx, |manager, cx| manager.confirm(false, cx));
    cx.run_until_parked();
    assert_eq!(remembered(cx), Some(dir.join("hunt.ts")));
    assert_eq!(crate::accounts::READS.get() - before, 0);
    let reopened = Accounts::open(path).unwrap();
    assert!(!reopened.setup(farm).unwrap().launch.grid);
    assert_eq!(
        reopened.setup_named("Daily").unwrap().script,
        Some(dir.join("hunt.ts"))
    );
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn option_arrows_reorder_the_members_being_edited_and_saving_keeps_the_order(
    cx: &mut gpui::TestAppContext,
) {
    let (manager, cx, dir) = open_manager("edit-keys", Some("Daily"), cx);
    let order = |cx: &mut gpui::VisualTestContext| {
        cx.read(|cx| {
            let setup = AccountsStore::read(cx).setup(id_of("Daily", cx)).unwrap();
            setup.members[..3]
                .iter()
                .map(|member| member.username.clone())
                .collect::<Vec<_>>()
        })
    };
    let focus = |members: bool, cx: &mut gpui::VisualTestContext| {
        cx.update(|window, cx| {
            let form = manager.read(cx).setup_form.as_ref().unwrap();
            let handle = if members {
                form.members_focus.clone()
            } else {
                gpui::Focusable::focus_handle(form.name.read(cx), cx)
            };
            window.focus(&handle, cx);
        });
        cx.run_until_parked();
    };
    let drafted = |cx: &mut gpui::VisualTestContext| {
        manager.read_with(cx, |manager, _| {
            let form = manager.setup_form.as_ref().unwrap();
            form.members[..3]
                .iter()
                .map(|member| member.account.clone())
                .collect::<Vec<_>>()
        })
    };
    manager.update(cx, |manager, cx| {
        manager.edit_setup(id_of("Daily", cx), cx);
        manager.setup_form.as_mut().unwrap().cursor = Some(id("main"));
    });
    cx.run_until_parked();
    focus(false, cx);
    cx.simulate_keystrokes("alt-down");
    assert_eq!(drafted(cx), [id("main"), id("alt2"), id("alt5")]);
    focus(true, cx);
    cx.simulate_keystrokes("alt-down alt-down");
    assert_eq!(drafted(cx), [id("alt2"), id("alt5"), id("main")]);
    assert_eq!(order(cx), ["main", "alt2", "alt5"]);
    manager.update(cx, |manager, cx| manager.save_setup_form(cx));
    cx.run_until_parked();
    assert_eq!(order(cx), ["alt2", "alt5", "main"]);
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn a_new_setup_starts_from_the_marked_accounts_and_the_script_they_share(
    cx: &mut gpui::TestAppContext,
) {
    let (manager, cx, dir) = open_manager("new-from-marked", None, cx);
    manager.update(cx, |manager, cx| {
        manager.marked.ids = [id("alt2"), id("main")].into();
        manager.new_setup(cx);
        let form = manager.setup_form.as_ref().unwrap();
        let members: Vec<_> = form.members.iter().map(|m| m.account.clone()).collect();
        assert_eq!(members, [id("main"), id("alt2")]);
        assert_eq!(form.script, Some(dir.join("daily.ts")));
        manager.save_setup_form(cx);
    });
    cx.run_until_parked();
    manager.read_with(cx, |manager, _| {
        let form = manager.setup_form.as_ref().unwrap();
        assert!(form.open);
        assert_eq!(form.error.as_deref(), Some("Enter a name."));
    });
    manager.update(cx, |manager, cx| {
        let name = manager.setup_form.as_ref().unwrap().name.clone();
        set_text(&name, "Bosses", cx);
        manager.save_setup_form(cx);
    });
    cx.run_until_parked();
    manager.read_with(cx, |manager, cx| {
        assert!(!manager.setup_form.as_ref().unwrap().open);
        let bosses = id_of("Bosses", cx);
        assert_eq!(manager.page, Page::Overview(Scope::Setup(bosses)));
        let setup = AccountsStore::read(cx).setup(bosses).unwrap();
        assert_eq!(setup.script, Some(dir.join("daily.ts")));
        let members: Vec<_> = setup.members.iter().map(|m| m.id()).collect();
        assert_eq!(members, [id("main"), id("alt2")]);
    });
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn an_edit_changes_the_setup_only_once_it_is_saved(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_manager("edit-draft", Some("Warlord farm"), cx);
    let members = |cx: &mut gpui::VisualTestContext| {
        cx.read(|cx| {
            let setup = AccountsStore::read(cx)
                .setup(id_of("Warlord farm", cx))
                .unwrap();
            setup.members.iter().map(|m| m.id()).collect::<Vec<_>>()
        })
    };
    manager.update(cx, |manager, cx| {
        manager.edit_setup(id_of("Warlord farm", cx), cx);
        manager.include_member(id("main"), false, cx);
        manager.include_member(id("alt8"), true, cx);
        manager.close_setup_form(cx);
    });
    cx.run_until_parked();
    manager.read_with(cx, |manager, _| {
        assert!(manager.setup_form.as_ref().is_none_or(|form| !form.open));
    });
    assert_eq!(members(cx), [id("main"), id("alt2")]);
    manager.update(cx, |manager, cx| {
        let farm = id_of("Warlord farm", cx);
        manager.edit_and_save(farm, cx, |manager, cx| {
            manager.include_member(id("main"), false, cx);
            manager.include_member(id("alt8"), true, cx);
        });
    });
    cx.run_until_parked();
    assert_eq!(members(cx), [id("alt2"), id("alt8")]);
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn a_finished_setup_with_a_long_script_name_still_says_again(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_manager("start-again", Some("Daily"), cx);
    manager.update(cx, |_, cx| {
        let (mut state, started) = scene_state(Scene::Done, Instant::now(), &dir);
        let long = script("daily-quests-weekly-bosses-and-the-seasonal-event-farm.ts");
        let with_long = |((account, _), at)| ((account, long.clone()), at);
        state.finished = state.finished.into_iter().map(with_long).collect();
        supply(state.presences, cx);
        let daily = id_of("Daily", cx);
        AccountsStore::edit_setup(daily, |setup| setup.set_script(Some(long)), cx).unwrap();
        start_run("Daily", started.unwrap(), &state.finished, cx);
        cx.notify();
    });
    cx.simulate_resize(size(px(720.0), px(420.0)));
    cx.run_until_parked();
    let end = cx.debug_bounds("overview-actions").unwrap();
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
            let setup = manager.setup(cx).unwrap();
            let work = super::prepare_saved_setup(setup, StartMode::Continue, Conflicts::Leave, cx);
            let starts = work.ok().unwrap().runs;
            let starts_alt4 = starts.iter().any(|run| run.account.id() == id("alt4"));
            let at_work = setup_activity(AccountsStore::read(cx).setups(), cx)
                .map(|(_, running, waiting)| (running, waiting))
                .collect::<Vec<_>>();
            (at_work, setup_done(setup, cx), starts_alt4)
        })
    };
    cx.update(|_, cx| {
        start_run(
            "Daily",
            began,
            &HashMap::from([((id("alt4"), dir.join("daily.ts")), Instant::now())]),
            cx,
        )
    });
    let (at_work, done, starts_alt4) = read(cx);
    assert_eq!(at_work, [(3, 1), (0, 0)]);
    assert_eq!(done, std::collections::HashSet::from([id("alt4")]));
    assert!(!starts_alt4);

    manager.update(cx, |manager, cx| {
        manager.choose_setup_script(id_of("Daily", cx), dir.join("hunt.ts"), cx);
    });
    cx.run_until_parked();

    assert_eq!(read(cx), (at_work, Default::default(), true));
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn a_chosen_script_that_cannot_be_saved_starts_nothing_and_the_manager_says_why(
    cx: &mut gpui::TestAppContext,
) {
    let (manager, cx, dir) = open_manager("unkept", None, cx);
    init_client(&dir, cx);
    let farm = cx.read(|cx| id_of("Warlord farm", cx));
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
        manager.duplicate_setup(id_of("Daily", cx), cx)
    });
    cx.run_until_parked();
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
        manager.duplicate_setup(id_of("Daily", cx), cx)
    });
    cx.run_until_parked();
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
    let id = cx.read(|cx| id_of("Warlord farm", cx));
    let alt = manager.update(cx, |m, cx| {
        cx.default_global::<TabRegistry>().detached = true;
        account_settings::init(dir.join("characters"), cx);
        for (script, count) in [(&farm, 500), (&hunt, 300)] {
            script_inputs::edit(script, cx, |i| i.create("Daily", kills(count)));
            script_inputs::save(script, kills(750), cx);
        }
        let daily = script_inputs::inputs(&farm, cx).unwrap().selected_preset_id;
        let alt = script_inputs::inputs(&hunt, cx).unwrap().selected_preset_id;
        AccountsStore::edit_setup(
            id,
            |s| {
                s.preset = daily;
                s.members[1].assignment = Some(Assignment {
                    script: hunt.clone(),
                    preset: Some(uuid::Uuid::new_v4()),
                });
            },
            cx,
        )
        .unwrap();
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
        AccountsStore::edit_setup(
            id,
            |s| s.members[1].assignment.as_mut().unwrap().preset = alt,
            cx,
        )
        .unwrap();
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

#[gpui::test]
fn a_member_on_the_default_preset_can_switch_to_saved_values_and_back(
    cx: &mut gpui::TestAppContext,
) {
    use super::super::setup_form::Slot;
    let (manager, cx, dir) = open_manager("member-saved-values", None, cx);
    let script = dir.join("daily.ts");
    std::fs::write(&script, NEEDS_KILLS).unwrap();
    let daily = cx.update(|_, cx| {
        crate::tabs::script_catalog::ScriptCatalog::supply(Vec::new(), Vec::new(), cx);
        crate::script_inputs::edit(&script, cx, |inputs| inputs.create("Fast", kills(5)));
        let preset = crate::script_inputs::inputs(&script, cx)
            .unwrap()
            .selected_preset_id;
        assert!(preset.is_some());
        let daily = id_of("Daily", cx);
        AccountsStore::edit_setup(daily, |setup| setup.preset = preset, cx).unwrap();
        daily
    });
    let assignment = |cx: &mut gpui::VisualTestContext| {
        cx.read(|cx| {
            let setup = AccountsStore::read(cx).setup(daily).unwrap();
            let member = setup.members.iter().find(|m| m.id() == id("alt2"));
            member.unwrap().assignment.clone()
        })
    };
    assert_eq!(assignment(cx), None);

    manager.update(cx, |manager, cx| {
        manager.edit_setup(daily, cx);
        manager.set_member_preset(&id("alt2"), None, cx);
        manager.save_setup_form(cx);
    });
    cx.run_until_parked();
    assert_eq!(
        assignment(cx),
        Some(Assignment {
            script: script.clone(),
            preset: None
        })
    );

    cx.update(|window, cx| {
        manager.update(cx, |manager, cx| {
            manager.edit_setup(daily, cx);
            manager.start_picking(Slot::Member(id("alt2")), window, cx);
            manager.pick_setup_script(None, window, cx);
            manager.save_setup_form(cx);
        })
    });
    cx.run_until_parked();
    assert_eq!(assignment(cx), None);
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn saving_keeps_a_member_added_elsewhere_until_the_setup_is_reloaded(
    cx: &mut gpui::TestAppContext,
) {
    use super::super::setup_form::Conflict;
    use crate::accounts::setups::Member;
    let (manager, cx, dir) = open_manager("setup-conflict", None, cx);
    let farm = cx.read(|cx| id_of("Warlord farm", cx));
    let members = |cx: &mut gpui::VisualTestContext| {
        cx.read(|cx| {
            let setup = AccountsStore::read(cx).setup(farm).unwrap();
            setup.members.iter().map(|m| m.id()).collect::<Vec<_>>()
        })
    };
    let conflict = |cx: &mut gpui::VisualTestContext| {
        manager.read_with(cx, |manager, cx| {
            manager
                .setup_form
                .as_ref()
                .and_then(|form| form.conflict(cx))
        })
    };
    let save = |cx: &mut gpui::VisualTestContext| {
        manager.update(cx, |manager, cx| manager.save_setup_form(cx));
        cx.run_until_parked();
    };
    assert_eq!(members(cx), [id("main"), id("alt2")]);

    manager.update(cx, |manager, cx| {
        manager.edit_setup(farm, cx);
        manager.include_member(id("alt8"), true, cx);
    });
    cx.update(|_, cx| {
        let daily = id_of("Daily", cx);
        AccountsStore::edit_setup(daily, |setup| setup.launch.grid = !setup.launch.grid, cx)
            .unwrap();
    });
    save(cx);
    assert_eq!(members(cx), [id("main"), id("alt2"), id("alt8")]);

    manager.update(cx, |manager, cx| {
        manager.edit_setup(farm, cx);
        manager.include_member(id("alt3"), true, cx);
    });
    cx.update(|_, cx| {
        AccountsStore::edit_setup(
            farm,
            |setup| {
                setup.members.push(Member {
                    username: "alt5".into(),
                    assignment: None,
                })
            },
            cx,
        )
        .unwrap();
    });
    cx.run_until_parked();
    assert_eq!(conflict(cx), Some(Conflict::Changed));
    save(cx);
    save(cx);
    assert_eq!(
        members(cx),
        [id("main"), id("alt2"), id("alt8"), id("alt5")]
    );
    assert!(manager.read_with(cx, |manager, _| manager.setup_form.as_ref().unwrap().open));

    manager.update(cx, |manager, cx| {
        manager.edit_setup(farm, cx);
        manager.include_member(id("alt3"), true, cx);
    });
    assert_eq!(conflict(cx), None);
    save(cx);
    assert_eq!(
        members(cx),
        [id("main"), id("alt2"), id("alt8"), id("alt5"), id("alt3")]
    );
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn deleting_keeps_a_setup_that_changed_after_the_question(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_manager("delete-changed", None, cx);
    let (farm, daily) = cx.read(|cx| (id_of("Warlord farm", cx), id_of("Daily", cx)));
    let flip_grid = |setup: SetupId, cx: &mut gpui::VisualTestContext| {
        cx.update(|_, cx| {
            AccountsStore::edit_setup(setup, |setup| setup.launch.grid = !setup.launch.grid, cx)
                .unwrap()
        });
    };
    let delete_after = |changed: SetupId, cx: &mut gpui::VisualTestContext| {
        manager.update(cx, |manager, cx| manager.ask_delete(farm, cx));
        flip_grid(changed, cx);
        manager.update(cx, |manager, cx| manager.confirm(true, cx));
        cx.run_until_parked();
        cx.read(|cx| AccountsStore::read(cx).setup(farm).is_some())
    };

    assert!(delete_after(farm, cx));
    assert_eq!(
        notice(&manager, cx).as_deref(),
        Some("Warlord farm changed while you were deciding. Check it, then delete it again.")
    );
    assert!(!delete_after(daily, cx));
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn deleting_a_setup_that_is_already_gone_says_so_unless_its_editor_does(
    cx: &mut gpui::TestAppContext,
) {
    use super::super::setup_form::Conflict;
    let (manager, cx, dir) = open_manager("delete-gone", None, cx);
    let (farm, daily) = cx.read(|cx| (id_of("Warlord farm", cx), id_of("Daily", cx)));
    let confirm_once_gone = |setup: SetupId, cx: &mut gpui::VisualTestContext| {
        cx.update(|_, cx| AccountsStore::remove_setup(setup, cx).unwrap());
        cx.run_until_parked();
        let removed = cx.read(|cx| AccountsStore::read(cx).generation());
        manager.update(cx, |manager, cx| manager.confirm(true, cx));
        cx.run_until_parked();
        assert_eq!(cx.read(|cx| AccountsStore::read(cx).generation()), removed);
        notice(&manager, cx)
    };
    manager.update(cx, |manager, cx| manager.ask_delete(farm, cx));
    assert_eq!(
        confirm_once_gone(farm, cx).as_deref(),
        Some(super::super::SETUP_GONE)
    );

    manager.update(cx, |manager, cx| {
        manager.settle(Topic::Edits);
        manager.edit_setup(daily, cx);
        manager.ask_delete_editing(cx);
    });
    assert_eq!(confirm_once_gone(daily, cx), None);
    manager.update(cx, |manager, cx| {
        let form = manager.setup_form.as_ref().unwrap();
        assert!(form.open);
        assert_eq!(form.conflict(cx), Some(Conflict::Deleted));
        manager.ask_delete_editing(cx);
        assert!(!manager.confirm.as_ref().is_some_and(|confirm| confirm.open));
    });
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn the_editor_asks_to_delete_only_while_it_is_open_and_not_saving(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_manager("delete-while-saving", None, cx);
    manager.update(cx, |manager, cx| {
        let farm = id_of("Warlord farm", cx);
        manager.edit_setup(farm, cx);
        manager.save_setup_form(cx);
        manager.ask_delete_editing(cx);
        assert!(manager.confirm.is_none());

        manager.edit_setup(farm, cx);
        manager.close_setup_form(cx);
        manager.ask_delete_editing(cx);
        assert!(manager.confirm.is_none());

        manager.edit_setup(farm, cx);
        manager.ask_delete_editing(cx);
        assert!(manager.confirm.is_some());
    });
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn an_accounts_file_mira_cannot_read_does_not_mark_the_setup_as_deleted(
    cx: &mut gpui::TestAppContext,
) {
    let (manager, cx, dir) = open_manager("conflict-unreadable", None, cx);
    manager.update(cx, |manager, cx| {
        manager.edit_setup(id_of("Warlord farm", cx), cx);
        std::fs::write(dir.join("accounts.json"), "{ not json").unwrap();
        AccountsStore::reload(cx);
        assert!(AccountsStore::read(cx).open_error().is_some());
        let form = manager.setup_form.as_ref().unwrap();
        assert_eq!(form.conflict(cx), None);
    });
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn the_keyboard_stays_in_the_setup_dialog_after_the_picker_and_after_a_reload(
    cx: &mut gpui::TestAppContext,
) {
    let (manager, cx, dir) = open_manager("setup-dialog-focus", None, cx);
    cx.simulate_resize(size(px(900.0), px(800.0)));
    let farm = cx.read(|cx| id_of("Warlord farm", cx));
    let open = |cx: &mut gpui::VisualTestContext| {
        cx.update(|_, cx| {
            supply_library(&dir, None, cx);
            manager.update(cx, |manager, cx| manager.edit_setup(farm, cx));
        });
        cx.run_until_parked();
    };
    let form = |cx: &mut gpui::VisualTestContext| {
        manager.read_with(cx, |manager, _| {
            let form = manager.setup_form.as_ref().unwrap();
            (form.open, form.picking.is_some())
        })
    };
    let tab_then_escape_closes = |cx: &mut gpui::VisualTestContext| {
        assert_eq!(form(cx), (true, false));
        cx.simulate_keystrokes("tab");
        cx.run_until_parked();
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        !manager.read_with(cx, |manager, _| {
            manager.setup_form.as_ref().is_some_and(|form| form.open)
        })
    };

    for button in ["setup-script", "member-script-main"] {
        for leave in ["escape", "enter"] {
            open(cx);
            press_button(button, cx);
            assert_eq!(form(cx), (true, true));
            if leave == "enter" {
                cx.simulate_keystrokes("down");
            }
            cx.simulate_keystrokes(leave);
            cx.run_until_parked();
            assert!(tab_then_escape_closes(cx), "{leave} from {button}");
        }
    }

    open(cx);
    cx.update(|_, cx| {
        AccountsStore::edit_setup(farm, |setup| setup.launch.grid = !setup.launch.grid, cx).unwrap()
    });
    press_button("setup-reload", cx);
    cx.update(|window, cx| {
        let name = manager.read(cx).setup_form.as_ref().unwrap().name.clone();
        assert!(gpui::Focusable::focus_handle(&name, cx).is_focused(window));
    });
    assert!(tab_then_escape_closes(cx));
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn the_default_script_picker_can_clear_the_default_script_and_preset(
    cx: &mut gpui::TestAppContext,
) {
    let (manager, cx, dir) = open_manager("clear-default-script", None, cx);
    cx.simulate_resize(size(px(900.0), px(800.0)));
    let farm = cx.read(|cx| id_of("Warlord farm", cx));
    let warlord = dir.join("warlord.ts");
    let preset = cx.update(|_, cx| {
        supply_library(&dir, None, cx);
        crate::script_inputs::edit(&warlord, cx, |inputs| inputs.create("Fast", kills(5)));
        let id = crate::script_inputs::inputs(&warlord, cx)
            .unwrap()
            .selected_preset_id
            .unwrap();
        AccountsStore::edit_setup(farm, |setup| setup.preset = Some(id), cx).unwrap();
        id
    });
    cx.read(|cx| {
        let setup = AccountsStore::read(cx).setup(farm).unwrap();
        assert_eq!(setup.script.as_deref(), Some(warlord.as_path()));
        assert_eq!(setup.preset, Some(preset));
    });

    manager.update(cx, |manager, cx| manager.edit_setup(farm, cx));
    cx.run_until_parked();
    press_button("setup-script", cx);
    press_button("setup-clear-default", cx);
    manager.update(cx, |manager, cx| manager.save_setup_form(cx));
    cx.run_until_parked();
    cx.read(|cx| {
        let setup = AccountsStore::read(cx).setup(farm).unwrap();
        assert_eq!(setup.script, None);
        assert_eq!(setup.preset, None);
    });
    std::fs::remove_dir_all(dir).unwrap();
}
