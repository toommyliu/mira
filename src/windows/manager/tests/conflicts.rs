use super::*;
use crate::tabs::jobs::JobRequest;

#[gpui::test]
fn a_manual_run_checks_live_work_after_reading_and_again_at_confirmation(
    cx: &mut gpui::TestAppContext,
) {
    let (manager, cx, dir) = open_manager("manual-conflicts", None, cx);
    init_client(&dir, cx);
    let hunt = dir.join("hunt.ts");
    let running = |script: &str, cx: &mut gpui::App| {
        let state = ScriptState::test(
            dir.join(script).to_str().unwrap(),
            ScriptPhase::Running,
            None,
        );
        set_presence(
            id("main"),
            online("main", "battleon", "Enter", Some(state)),
            cx,
        );
    };
    manager.update(cx, |manager, cx| {
        cx.default_global::<TabRegistry>().detached = true;
        account_settings::init(dir.join("characters"), cx);
        supply(HashMap::new(), cx);
        crate::script_inputs::save(&hunt, kills(500), cx);
        manager.run(accounts(cx, &["main"]), hunt.clone(), cx);
        running("daily.ts", cx);
    });
    cx.run_until_parked();
    let check_prompt = |cx: &mut gpui::VisualTestContext| {
        manager.read_with(cx, |manager, cx| {
            assert!(Client::clients(cx).is_empty());
            assert!(
                manager
                    .confirm
                    .as_ref()
                    .is_some_and(|c| c.open && matches!(c.ask, Ask::Run { .. }))
            );
        });
    };
    check_prompt(cx);
    cx.update(|_, cx| {
        crate::script_inputs::save(&hunt, kills(750), cx);
        running("warlord.ts", cx);
        manager.update(cx, |m, cx| m.confirm(true, cx));
    });
    cx.run_until_parked();
    check_prompt(cx);
    cx.update(|_, cx| manager.update(cx, |m, cx| m.confirm(true, cx)));
    cx.run_until_parked();
    let [client] = cx.update(|_, cx| Client::clients(cx)).try_into().unwrap();
    assert_eq!(listed_in(&client, cx), [(hunt, Some(kills(500)))]);
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn a_run_with_saved_values_checks_the_script_on_disk_before_and_after_asking(
    cx: &mut gpui::TestAppContext,
) {
    use super::super::{refusal, run::Submit};
    use crate::fleet::commands::TabRefusal;
    const NEEDS_ROUNDS_TOO: &str = r#"export const inputs = {
    kills: { type: "number", label: "Kills" },
    rounds: { type: "number", label: "Rounds" },
};
export default function* () {}"#;
    let (manager, cx, dir) = open_manager("run-saved-on-disk", None, cx);
    init_client(&dir, cx);
    let hunt = dir.join("hunt.ts");
    let write = |text: &str| std::fs::write(&hunt, text).unwrap();
    write(NEEDS_KILLS);
    cx.update(|_, cx| {
        cx.default_global::<TabRegistry>().detached = true;
        account_settings::init(dir.join("characters"), cx);
        supply_library(&dir, None, cx);
        crate::script_inputs::save(&hunt, kills(5), cx);
        let running = ended("daily.ts", ScriptPhase::Running, Instant::now());
        set_presence(
            id("main"),
            online("main", "battleon", "Enter", Some(running)),
            cx,
        );
    });
    let asking = |cx: &mut gpui::VisualTestContext| {
        cx.run_until_parked();
        manager.read_with(cx, |manager, cx| {
            assert!(Client::clients(cx).is_empty());
            manager.confirm.as_ref().is_some_and(|confirm| confirm.open)
        })
    };
    let submit = |edit: &str, cx: &mut gpui::VisualTestContext| {
        manager.update(cx, |manager, cx| {
            manager.settle(Topic::Actions);
            manager.open_run(vec![id("main")], cx);
            manager.pick_run_script(hunt.clone(), false, cx);
        });
        cx.run_until_parked();
        write(edit);
        manager.update(cx, |manager, cx| manager.submit_run(Submit::Run, cx));
        asking(cx)
    };
    let confirm = |cx: &mut gpui::VisualTestContext| {
        manager.update(cx, |manager, cx| manager.confirm(true, cx));
    };
    for (edit, refused) in [
        (BROKEN, TabRefusal::Broken),
        (NEEDS_ROUNDS_TOO, TabRefusal::Inputs),
    ] {
        write(NEEDS_KILLS);
        assert!(!submit(edit, cx));
        assert_eq!(notice(&manager, cx).as_deref(), Some(refusal(&refused)));

        write(NEEDS_KILLS);
        assert!(submit(NEEDS_KILLS, cx));
        assert_eq!(notice(&manager, cx), None);
        write(edit);
        confirm(cx);
        assert!(!asking(cx));
        assert_eq!(notice(&manager, cx).as_deref(), Some(refusal(&refused)));
    }

    write(NEEDS_KILLS);
    assert!(submit(NEEDS_KILLS, cx));
    confirm(cx);
    cx.run_until_parked();
    let [client] = cx.update(|_, cx| Client::clients(cx)).try_into().unwrap();
    assert_eq!(listed_in(&client, cx), [(hunt, Some(kills(5)))]);
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn a_manual_run_matches_effective_inputs_and_asks_before_replacing_different_values(
    cx: &mut gpui::TestAppContext,
) {
    let (manager, cx, dir) = open_manager("manual-values", None, cx);
    init_client(&dir, cx);
    let hunt = dir.join("hunt.ts");
    std::fs::write(
        &hunt,
        r#"export const inputs = { kills: {type: "number", label: "Kills", default: 500} };"#,
    )
    .unwrap();
    manager.update(cx, |manager, cx| {
        let state = ScriptState::test(hunt.to_str().unwrap(), ScriptPhase::Running, None);
        let mut summary = Summary::test(Login::Online, Some(state));
        std::sync::Arc::make_mut(&mut summary.script).effective_inputs = Some(kills(500).into());
        set_presence(id("main"), Presence::Open(summary), cx);
        manager.run(accounts(cx, &["main"]), hunt.clone(), cx);
    });
    cx.run_until_parked();
    manager.update(cx, |manager, cx| {
        assert!(manager.confirm.is_none());
        crate::script_inputs::save(&hunt, kills(750), cx);
        manager.run(accounts(cx, &["main"]), hunt.clone(), cx);
    });
    cx.run_until_parked();
    manager.read_with(cx, |manager, cx| {
        assert!(Client::clients(cx).is_empty());
        assert!(
            manager
                .confirm
                .as_ref()
                .is_some_and(|c| c.open && matches!(c.ask, Ask::Run { .. }))
        );
    });
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn leaving_a_conflict_keeps_the_completion_of_the_original_assignment(
    cx: &mut gpui::TestAppContext,
) {
    let (manager, cx, dir) = open_manager("leave-finished", Some("Daily"), cx);
    manager.update(cx, |manager, cx| {
        let mut original = manager.setup(cx).unwrap().clone();
        original.members.retain(|member| member.id() == id("alt4"));
        set_presence(
            id("alt4"),
            online(
                "alt4",
                "yulgar",
                "Enter",
                Some(ended("other.ts", ScriptPhase::Running, Instant::now())),
            ),
            cx,
        );
        for change_default in [false, true] {
            start_run(
                "Daily",
                Instant::now() - Duration::from_secs(3600),
                &HashMap::from([((id("alt4"), dir.join("daily.ts")), Instant::now())]),
                cx,
            );
            assert!(setup_done(&original, cx).contains(&id("alt4")));
            let mut changed = original.clone();
            if change_default {
                changed.set_script(Some(dir.join("hunt.ts")));
            } else {
                changed.members[0].assignment = Some(Assignment {
                    script: dir.join("hunt.ts"),
                    preset: None,
                });
            }
            assert!(
                super::start_saved_setup(
                    &changed,
                    StartMode::Continue,
                    Conflicts::Leave,
                    Attention::Background,
                    cx
                )
                .is_ok()
            );
            assert!(setup_done(&changed, cx).is_empty());
            assert!(setup_done(&original, cx).contains(&id("alt4")));
            let work =
                super::prepare_saved_setup(&original, StartMode::Continue, Conflicts::Ask, cx);
            assert!(work.is_ok_and(|work| work.runs.is_empty()));
        }
    });
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn a_setup_only_replaces_the_jobs_confirmed_by_the_user(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_manager("setup-confirm-jobs", Some("Warlord farm"), cx);
    init_client(&dir, cx);
    let farm = dir.join("warlord.ts");
    let running = |name: &str| {
        let state = ScriptState::test(dir.join(name).to_str().unwrap(), ScriptPhase::Running, None);
        let mut summary = Summary::test(Login::Online, Some(state));
        std::sync::Arc::make_mut(&mut summary.script).effective_inputs = Some(kills(500).into());
        Presence::Open(summary)
    };
    manager.update(cx, |m, cx| {
        cx.default_global::<TabRegistry>().detached = true;
        account_settings::init(dir.join("characters"), cx);
        supply(
            HashMap::from([
                (id("main"), running("hunt.ts")),
                (id("alt2"), running("warlord.ts")),
            ]),
            cx,
        );
        crate::script_inputs::save(&farm, kills(500), cx);
        m.start_current(cx);
    });
    for (expected, next) in [(1, None), (2, Some("daily.ts")), (2, None)] {
        cx.run_until_parked();
        cx.update(|_, cx| {
            manager.update(cx, |m, cx| {
                assert!(Client::clients(cx).is_empty());
                let prompt = m.confirm.as_ref().filter(|c| c.open).unwrap();
                let Ask::Start { conflicts, .. } = &prompt.ask else {
                    panic!()
                };
                assert_eq!(conflicts.names.len(), expected);
                if expected == 1 {
                    crate::script_inputs::save(&farm, kills(750), cx);
                } else if let Some(next) = next {
                    set_presence(id("main"), running(next), cx);
                }
                m.confirm(true, cx);
            })
        });
    }
    cx.run_until_parked();
    cx.update(|_, cx| assert_eq!(Client::clients(cx).len(), 1));
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn an_account_keeping_another_script_is_asked_about_replaced_or_left(
    cx: &mut gpui::TestAppContext,
) {
    let (_, cx, dir) = open_manager("conflicts", None, cx);
    cx.update(|_, cx| {
        let hunting = ended("hunt.ts", ScriptPhase::Running, Instant::now());
        supply(
            HashMap::from([(id("main"), online("main", "yulgar", "Enter", Some(hunting)))]),
            cx,
        );
    });
    let saved = Accounts::open(dir.join("accounts.json")).unwrap();
    let farm = saved.setup_named("Warlord farm").unwrap();
    let mut runs = |conflicts| {
        cx.update(|_, cx| {
            super::prepare_saved_setup(farm, StartMode::Fresh, conflicts, cx)
                .map(|work| {
                    let runs = work.runs.iter();
                    runs.map(|run| (run.account.id(), run.replace))
                        .collect::<Vec<_>>()
                })
                .map_err(|unstartable| match unstartable {
                    Unstarted::Conflicts(conflicts) => conflicts.names,
                    _ => panic!("only the conflict can refuse this start"),
                })
        })
    };
    assert_eq!(runs(Conflicts::Ask), Err(vec!["main".to_owned()]));
    assert_eq!(
        runs(Conflicts::Replace),
        Ok(vec![(id("alt2"), false), (id("main"), true)])
    );
    assert_eq!(runs(Conflicts::Leave), Ok(vec![(id("alt2"), false)]));
    std::fs::remove_dir_all(dir).unwrap();
}

fn dashboard_farm(name: &str, cx: &mut gpui::TestAppContext) -> Scheduled {
    let scheduled = open_with_schedules(name, serde_json::json!({}), cx);
    cx.update(|cx| {
        Client::bind(cx);
        cx.default_global::<TabRegistry>().detached = true;
        account_settings::init(scheduled.dir.join("characters"), cx);
        let phone = [("Phone", "https://phone.test", 0)];
        crate::remote::fake(&scheduled.dir, &phone, None, None, cx);
    });
    cx.run_until_parked();
    scheduled
}

#[gpui::test]
fn a_dashboard_start_refuses_a_replacement_while_reading_inputs(cx: &mut gpui::TestAppContext) {
    let scheduled = dashboard_farm("dashboard-start-reuse", cx);
    let mut sent = cx.update(|cx| crate::remote::start_fresh(scheduled.farm, "Warlord farm", cx));
    assert!(cx.executor().tick());
    assert_eq!(sent.reply(), None);
    let replacement = SetupId::numbered(41);
    scheduled.save_setups(&[(replacement, "Warlord farm", &scheduled.warlord, &["alt3"])]);
    cx.update(AccountsStore::reload);
    cx.run_until_parked();
    assert_eq!(sent.reply(), Some(Err("Gone".into())));
    assert_warlord_farm_never_starts(&scheduled, cx);
    cx.read(|cx| {
        assert_eq!(setup_started(replacement, cx), None);
        assert_eq!(Client::holding(&id("alt3"), cx), None);
    });
    std::fs::remove_dir_all(scheduled.dir).unwrap();
}

#[gpui::test]
fn a_stale_dashboard_stop_is_refused_when_a_member_joins_manual_work(
    cx: &mut gpui::TestAppContext,
) {
    let scheduled = dashboard_farm("dashboard-stop-joined", cx);
    let saved = Accounts::open(scheduled.dir.join("accounts.json")).unwrap();
    let setup = saved.setup(scheduled.farm).unwrap();
    cx.update(|cx| start_one(setup, cx));
    cx.run_until_parked();
    let pending = queued("alt2", cx).unwrap();
    let mut stale = cx.update(|cx| {
        assert_eq!(super::setup_at_work(setup, cx), (0, 2));
        let stop = crate::remote::stop_setup(setup.id(), &setup.name, cx);
        pending
            .0
            .update(cx, |client, window, cx| {
                client.run_script(
                    saved.get(&id("alt2")).unwrap(),
                    JobRequest {
                        script: scheduled.warlord.clone(),
                        values: Default::default(),
                        replace: true,
                        claim: None,
                    },
                    Attention::Background,
                    window,
                    cx,
                );
            })
            .unwrap();
        assert_eq!(super::setup_at_work(setup, cx), (0, 1));
        stop
    });
    cx.run_until_parked();
    assert_eq!(stale.reply(), Some(Err("Stale".into())));
    assert!(queued("main", cx).is_some());
    let mut current = cx.update(|cx| crate::remote::stop_setup(setup.id(), &setup.name, cx));
    cx.run_until_parked();
    assert_eq!(current.reply(), Some(Ok(())));
    assert_eq!(queued("main", cx), None);
    assert_eq!(queued("alt2", cx), Some(pending));
    std::fs::remove_dir_all(scheduled.dir).unwrap();
}

#[gpui::test]
fn a_stale_dashboard_stop_leaves_the_replacements_launch_queued(cx: &mut gpui::TestAppContext) {
    let scheduled = dashboard_farm("dashboard-stop-reuse", cx);
    let replacement = SetupId::numbered(41);
    scheduled.save_setups(&[(
        replacement,
        "Warlord farm",
        &scheduled.warlord,
        &["main", "alt3"],
    )]);
    cx.update(AccountsStore::reload);
    let mut start = cx.update(|cx| crate::remote::start_fresh(replacement, "Warlord farm", cx));
    cx.run_until_parked();
    assert_eq!(start.reply(), Some(Ok(())));
    let pending = queued("alt3", cx).unwrap();
    assert_eq!(pending.1, scheduled.warlord);

    let mut stale = cx.update(|cx| crate::remote::stop_setup(scheduled.farm, "Warlord farm", cx));
    cx.run_until_parked();
    assert_eq!(stale.reply(), Some(Err("Gone".into())));
    assert_eq!(queued("alt3", cx), Some(pending.clone()));

    let saved = Accounts::open(scheduled.dir.join("accounts.json")).unwrap();
    let setup = saved.setup(replacement).unwrap();
    let mut stale = cx.update(|cx| {
        let stop = crate::remote::stop_setup(replacement, "Warlord farm", cx);
        start_one(setup, cx);
        stop
    });
    cx.run_until_parked();
    assert_eq!(stale.reply(), Some(Err("Stale".into())));
    assert_eq!(queued("alt3", cx), Some(pending));

    let mut current = cx.update(|cx| crate::remote::stop_setup(replacement, "Warlord farm", cx));
    cx.run_until_parked();
    assert_eq!(current.reply(), Some(Ok(())));
    assert_eq!(queued("alt3", cx), None);
    std::fs::remove_dir_all(scheduled.dir).unwrap();
}

fn overlapping_setups(
    name: &str,
    cx: &mut gpui::TestAppContext,
    check: impl FnOnce(&[Setup; 2], &Accounts, &gpui::Entity<Manager>, &mut gpui::VisualTestContext),
) {
    let (manager, cx, dir) = open_manager(name, Some("Daily"), cx);
    init_client(&dir, cx);
    cx.update(|_, cx| {
        cx.default_global::<TabRegistry>().detached = true;
        account_settings::init(dir.join("characters"), cx);
        Client::open(Home::Shared, false, Attention::Front, cx).detach();
    });
    cx.run_until_parked();
    let saved = Accounts::open(dir.join("accounts.json")).unwrap();
    let setups = ["Daily", "Warlord farm"].map(|name| {
        let mut setup = saved.setup_named(name).unwrap().clone();
        setup.members.truncate(1);
        setup.launch.new_window = false;
        setup
    });
    check(&setups, &saved, &manager, cx);
    std::fs::remove_dir_all(dir).unwrap();
}

fn open_main(cx: &mut gpui::App) -> gpui::Entity<crate::windows::PlayerView> {
    Client::holding(&id("main"), cx)
        .unwrap()
        .update(cx, |client, _, _| {
            let [tab] = client.views().try_into().expect("one tab opened");
            tab
        })
        .unwrap()
}

#[gpui::test]
fn setup_stop_keeps_the_other_setups_launch_on_the_same_account(cx: &mut gpui::TestAppContext) {
    overlapping_setups("overlap", cx, |[first, second], _, _, cx| {
        cx.update(|_, cx| {
            let work = |cx: &gpui::App| {
                (
                    super::setup_at_work(first, cx),
                    super::setup_at_work(second, cx),
                )
            };
            start_one(first, cx);
            start_one(second, cx);
            assert_eq!(work(cx), ((0, 1), (0, 1)));
            crate::fleet::commands::stop_setup(second, cx);
            assert_eq!(work(cx), ((0, 1), (0, 0)));
            assert!(Client::holding(&id("main"), cx).is_some());
            crate::fleet::commands::stop_setup(first, cx);
            assert!(Client::holding(&id("main"), cx).is_none());

            start_one(first, cx);
            start_one(second, cx);
            crate::fleet::commands::stop_setup(first, cx);
            assert_eq!(work(cx), ((0, 0), (0, 1)));
        });
        cx.run_until_parked();
        cx.update(|_, cx| {
            let tab = open_main(cx);
            let entries = tab.read(cx).script.entries();
            assert_eq!(entries.len(), 1);
            assert_eq!(Some(&entries[0].script), second.script.as_ref());
            crate::fleet::commands::stop_setup(second, cx);
            assert!(tab.read(cx).script.entries().is_empty());
        });
    });
}

#[gpui::test]
fn setup_job_changing_script_keeps_its_login_position(cx: &mut gpui::TestAppContext) {
    overlapping_setups("changed-script", cx, |[first, second], saved, _, cx| {
        cx.update(|_, cx| {
            let main = id("main");
            start_one(first, cx);
            let game = Client::holding(&main, cx).unwrap();
            game.update(cx, |client, window, cx| {
                client.launch(
                    saved.get(&id("alt2")).unwrap(),
                    Attention::Background,
                    window,
                    cx,
                );
            })
            .unwrap();
            let mut changed = first.clone();
            changed.script.clone_from(&second.script);
            start_one(&changed, cx);
            assert_eq!(game.read(cx).unwrap().waiting(&main), Some((1, 2)));
        });
        cx.run_until_parked();
        cx.update(|_, cx| {
            let tab = open_main(cx);
            let entries = tab.read(cx).script.entries();
            assert_eq!(entries.len(), 1);
            assert_eq!(Some(&entries[0].script), second.script.as_ref());
        });
    });
}

#[gpui::test]
fn setup_stop_follows_a_waiting_entry_into_the_tab_and_spares_the_other_entry(
    cx: &mut gpui::TestAppContext,
) {
    overlapping_setups(
        "stop-after-transfer",
        cx,
        |[first, second], _, manager, cx| {
            cx.update(|_, cx| {
                start_one(second, cx);
                start_one(first, cx);
                manager.update(cx, |manager, cx| manager.stop_setup(cx));
            });
            cx.run_until_parked();
            cx.update(|_, cx| {
                let tab = open_main(cx);
                assert_eq!(tab.read(cx).script.entries().len(), 2);
                manager.update(cx, |manager, cx| manager.confirm(true, cx));
                let entries = tab.read(cx).script.entries();
                assert_eq!(entries.len(), 1);
                assert_eq!(Some(&entries[0].script), second.script.as_ref());
                assert!(tab.read(cx).script.status().playing);
            });
        },
    );
}

#[gpui::test]
fn setup_stop_confirmation_expires_on_a_fresh_run_even_when_the_entry_is_reused(
    cx: &mut gpui::TestAppContext,
) {
    overlapping_setups("stale-stop", cx, |[first, _], _, manager, cx| {
        cx.update(|_, cx| {
            start_one(first, cx);
            manager.update(cx, |manager, cx| {
                manager.stop_setup(cx);
                assert!(manager.confirm.as_ref().unwrap().open);
            });
            start_one(first, cx);
            manager.update(cx, |manager, cx| manager.confirm(true, cx));
            assert_eq!(super::setup_at_work(first, cx), (0, 1));
        });
        cx.run_until_parked();
        cx.update(|_, cx| {
            let tab = open_main(cx);
            assert_eq!(tab.read(cx).script.entries().len(), 1);
        });
    });
}

#[gpui::test]
fn stopping_a_setup_keeps_a_tab_login_bound_to_its_original_tab(cx: &mut gpui::TestAppContext) {
    use crate::{automation::sign_in::SignInStatus, domain::player::Identity};

    overlapping_setups("tab-login", cx, |[setup, _], _, _, cx| {
        cx.update(|_, cx| start_one(setup, cx));
        cx.run_until_parked();
        let game = cx.update(|_, cx| {
            let tab = open_main(cx);
            let game = Client::holding(&id("main"), cx).unwrap();
            crate::fleet::commands::stop_setup(setup, cx);
            tab.update(cx, |tab, cx| tab.signed_in(SignInStatus::Offline, cx));
            assert!(Client::log_in(&tab, cx));
            tab.update(cx, |tab, cx| {
                tab.edit_queue(cx, |queue| {
                    queue.add("own.ts".into(), crate::script_inputs::Values::new());
                });
            });
            start_one(setup, cx);
            assert_eq!(super::setup_at_work(setup, cx), (0, 1));
            crate::fleet::commands::stop_setup(setup, cx);
            assert!(game.read(cx).unwrap().waiting(&id("main")).is_some());

            let player = Identity {
                name: "alt1".into(),
                guild: None,
                level: Some(100),
                class: None,
            };
            tab.update(cx, |tab, cx| {
                tab.signed_in(
                    SignInStatus::Online {
                        server: None,
                        player,
                    },
                    cx,
                );
            });
            game
        });
        game.update(cx, |client, window, cx| client.take_turn(window, cx))
            .unwrap();
        cx.run_until_parked();
        cx.update(|_, cx| {
            assert_eq!(Client::holding(&id("alt1"), cx), Some(game));
            assert_eq!(TabRegistry::open_tabs(cx), 1);
            assert!(Client::holding(&id("main"), cx).is_none());
        });
    });
}

#[gpui::test]
fn setup_stop_releases_only_its_share_of_a_script_and_preserves_an_explicit_login(
    cx: &mut gpui::TestAppContext,
) {
    overlapping_setups("share-login", cx, |[first, second], saved, _, cx| {
        cx.update(|_, cx| {
            let mut second = second.clone();
            second.script.clone_from(&first.script);
            for login in [false, true] {
                start_one(first, cx);
                start_one(&second, cx);
                let main = id("main");
                let game = Client::holding(&main, cx).unwrap();
                if login {
                    game.update(cx, |client, window, cx| {
                        client.launch(saved.get(&main).unwrap(), Attention::Front, window, cx);
                    })
                    .unwrap();
                }
                crate::fleet::commands::stop_setup(first, cx);
                assert_eq!(super::setup_at_work(first, cx), (0, 0));
                assert_eq!(super::setup_at_work(&second, cx), (0, 1));
                assert_eq!(Client::holding(&main, cx), Some(game));
                crate::fleet::commands::stop_setup(&second, cx);
                assert_eq!(Client::holding(&main, cx).is_some(), login);
            }
        });
    });
}

#[gpui::test]
fn setup_job_removing_a_member_releases_only_its_share_of_the_launch(
    cx: &mut gpui::TestAppContext,
) {
    overlapping_setups(
        "remove-member",
        cx,
        |[first, second], saved, manager, cx| {
            manager.update(cx, |manager, cx| {
                manager.launch(accounts(cx, &["alt8"]), cx)
            });
            cx.run_until_parked();
            let mut second = second.clone();
            second.script.clone_from(&first.script);
            let main = id("main");
            let account = saved.get(&main).unwrap();
            for shared in [true, false] {
                cx.update(|_, cx| {
                    start_one(first, cx);
                    if shared {
                        start_one(&second, cx);
                    }
                    manager.update(cx, |manager, cx| {
                        manager.include(first.id(), account, false, cx);
                    });
                });
                cx.run_until_parked();
                cx.update(|_, cx| {
                    assert_eq!(Client::holding(&main, cx).is_some(), shared);
                    if shared {
                        assert_eq!(super::setup_at_work(&second, cx), (0, 1));
                        crate::fleet::commands::stop_setup(&second, cx);
                        assert!(Client::holding(&main, cx).is_none());
                    }
                    manager.update(cx, |manager, cx| {
                        manager.include(first.id(), account, true, cx);
                    });
                    assert_eq!(super::setup_at_work(first, cx), (0, 0));
                });
                cx.run_until_parked();
            }
        },
    );
}

#[gpui::test]
fn setup_job_only_leaves_the_queue_once_its_removal_is_saved(cx: &mut gpui::TestAppContext) {
    overlapping_setups(
        "failed-removal",
        cx,
        |[first, second], saved, manager, cx| {
            manager.update(cx, |manager, cx| {
                manager.launch(accounts(cx, &["alt8"]), cx)
            });
            cx.run_until_parked();
            let main = id("main");
            let blocked = cx.update(|_, cx| {
                start_one(first, cx);
                start_one(second, cx);
                crate::schedules::save(
                    first.id(),
                    crate::schedules::ScheduleTrigger::Reset {
                        days: crate::schedules::Days::default(),
                    },
                    cx,
                )
                .unwrap();
                let blocked = block_replacement(AccountsStore::read(cx).path().to_owned());
                manager.update(cx, |manager, cx| {
                    manager.include(first.id(), saved.get(&main).unwrap(), false, cx);
                });
                blocked
            });
            cx.run_until_parked();
            drop(blocked);
            cx.update(|_, cx| {
                assert_eq!(super::setup_at_work(first, cx), (0, 1));
                assert!(crate::schedules::planned(first.id(), cx).is_some());
                manager.update(cx, |manager, cx| {
                    manager.ask_delete(first.id(), cx);
                    manager.confirm(true, cx);
                });
            });
            cx.run_until_parked();
            cx.update(|_, cx| {
                assert!(crate::tabs::setup::setup_run(first.id(), cx).is_none());
                assert!(crate::schedules::planned(first.id(), cx).is_none());
                assert!(AccountsStore::read(cx).setup(first.id()).is_none());
                assert_eq!(super::setup_at_work(second, cx), (0, 1));
                crate::fleet::commands::stop_setup(second, cx);
                assert!(Client::holding(&main, cx).is_none());
            });
        },
    );
}

#[gpui::test]
fn a_confirmed_stop_leaves_a_launch_that_a_setup_started_again(cx: &mut gpui::TestAppContext) {
    overlapping_setups(
        "stop-started-again",
        cx,
        |[first, second], _, manager, cx| {
            for again in [first, second] {
                cx.update(|_, cx| {
                    let stop = |cx: &mut gpui::App| {
                        manager.update(cx, |manager, cx| {
                            manager.stop(accounts(cx, &["main"]), cx);
                            assert!(manager.confirm.as_ref().is_some_and(|confirm| confirm.open));
                        });
                    };
                    let confirm = |cx: &mut gpui::App| {
                        manager.update(cx, |manager, cx| manager.confirm(true, cx));
                        Client::holding(&id("main"), cx).is_some()
                    };
                    start_one(first, cx);
                    stop(cx);
                    start_one(again, cx);
                    assert!(confirm(cx));
                    assert_eq!(super::setup_at_work(again, cx), (0, 1));

                    stop(cx);
                    assert!(!confirm(cx));
                    assert_eq!(super::setup_at_work(again, cx), (0, 0));
                });
            }
        },
    );
}

#[gpui::test]
fn a_confirmed_stop_follows_a_launch_into_a_tab_that_is_still_loading(
    cx: &mut gpui::TestAppContext,
) {
    overlapping_setups("stop-loading", cx, |[first, _], _, manager, cx| {
        cx.update(|_, cx| {
            start_one(first, cx);
            manager.update(cx, |manager, cx| manager.stop(accounts(cx, &["main"]), cx));
        });
        cx.run_until_parked();
        cx.update(|_, cx| {
            let tab = open_main(cx);
            assert_eq!(super::setup_at_work(first, cx), (0, 1));
            tab.update(cx, |tab, cx| tab.changed(cx));
            manager.update(cx, |manager, cx| manager.confirm(true, cx));
            assert_eq!(super::setup_at_work(first, cx), (0, 0));
        });
    });
}
