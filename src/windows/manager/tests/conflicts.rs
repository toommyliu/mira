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
        cx.global_mut::<Fake>()
            .presences
            .insert(id("main"), online("main", "battleon", "Enter", Some(state)));
    };
    manager.update(cx, |manager, cx| {
        cx.default_global::<TabRegistry>().detached = true;
        account_settings::init(dir.join("characters"), cx);
        cx.global_mut::<Fake>().presences.clear();
        crate::script_inputs::save(&hunt, kills(500), cx);
        manager.run(accounts(manager, &["main"]), hunt.clone(), cx);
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
    cx.update(|window, cx| {
        crate::script_inputs::save(&hunt, kills(750), cx);
        running("warlord.ts", cx);
        manager.update(cx, |m, cx| m.confirm(true, window, cx));
    });
    cx.run_until_parked();
    check_prompt(cx);
    cx.update(|window, cx| manager.update(cx, |m, cx| m.confirm(true, window, cx)));
    cx.run_until_parked();
    let [client] = cx.update(|_, cx| Client::clients(cx)).try_into().unwrap();
    assert_eq!(listed_in(&client, cx), [(hunt, Some(kills(500)))]);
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
        cx.global_mut::<Fake>()
            .presences
            .insert(id("main"), Presence::Open(summary));
        manager.run(accounts(manager, &["main"]), hunt.clone(), cx);
    });
    cx.run_until_parked();
    manager.update(cx, |manager, cx| {
        assert!(manager.confirm.is_none());
        crate::script_inputs::save(&hunt, kills(750), cx);
        manager.run(accounts(manager, &["main"]), hunt.clone(), cx);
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
        let mut original = manager.setup().unwrap().clone();
        original.members.retain(|member| member.id() == id("alt4"));
        let saved = manager.accounts.as_ref().ok().unwrap();
        cx.global_mut::<Fake>().presences.insert(
            id("alt4"),
            online(
                "alt4",
                "yulgar",
                "Enter",
                Some(ended("other.ts", ScriptPhase::Running, Instant::now())),
            ),
        );
        for change_default in [false, true] {
            start_run(
                manager,
                "Daily",
                Instant::now() - Duration::from_secs(3600),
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
                    saved,
                    StartMode::Continue,
                    Conflicts::Leave,
                    Attention::Background,
                    cx
                )
                .is_ok()
            );
            assert!(setup_done(&changed, cx).is_empty());
            assert!(setup_done(&original, cx).contains(&id("alt4")));
            let work = super::prepare_saved_setup(
                &original,
                saved,
                StartMode::Continue,
                Conflicts::Ask,
                cx,
            );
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
        cx.global_mut::<Fake>().presences = HashMap::from([
            (id("main"), running("hunt.ts")),
            (id("alt2"), running("warlord.ts")),
        ]);
        crate::script_inputs::save(&farm, kills(500), cx);
        m.start_current(cx);
    });
    for (expected, next) in [(1, None), (2, Some("daily.ts")), (2, None)] {
        cx.run_until_parked();
        cx.update(|window, cx| {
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
                    cx.global_mut::<Fake>()
                        .presences
                        .insert(id("main"), running(next));
                }
                m.confirm(true, window, cx);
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
        cx.set_global(Fake {
            presences: HashMap::from([(
                id("main"),
                online("main", "yulgar", "Enter", Some(hunting)),
            )]),
            finished: HashMap::new(),
        });
    });
    let saved = Accounts::open(dir.join("accounts.json")).unwrap();
    let farm = saved.setup_named("Warlord farm").unwrap();
    let mut runs = |conflicts| {
        cx.update(|_, cx| {
            super::prepare_saved_setup(farm, &saved, StartMode::Fresh, conflicts, cx)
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
        unfake(cx);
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
    cx.update(|cx| start_one(setup, &saved, cx));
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
        start_one(setup, &saved, cx);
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
        unfake(cx);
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
    overlapping_setups("overlap", cx, |[first, second], saved, _, cx| {
        cx.update(|_, cx| {
            let work = |cx: &gpui::App| {
                (
                    super::setup_at_work(first, cx),
                    super::setup_at_work(second, cx),
                )
            };
            start_one(first, saved, cx);
            start_one(second, saved, cx);
            assert_eq!(work(cx), ((0, 1), (0, 1)));
            crate::tabs::setup::stop_saved_setup(second, cx);
            assert_eq!(work(cx), ((0, 1), (0, 0)));
            assert!(Client::holding(&id("main"), cx).is_some());
            crate::tabs::setup::stop_saved_setup(first, cx);
            assert!(Client::holding(&id("main"), cx).is_none());

            start_one(first, saved, cx);
            start_one(second, saved, cx);
            crate::tabs::setup::stop_saved_setup(first, cx);
            assert_eq!(work(cx), ((0, 0), (0, 1)));
        });
        cx.run_until_parked();
        cx.update(|_, cx| {
            let tab = open_main(cx);
            let entries = tab.read(cx).script.entries();
            assert_eq!(entries.len(), 1);
            assert_eq!(Some(&entries[0].script), second.script.as_ref());
            crate::tabs::setup::stop_saved_setup(second, cx);
            assert!(tab.read(cx).script.entries().is_empty());
        });
    });
}

#[gpui::test]
fn setup_stop_during_an_account_read_only_withdraws_the_requested_job(
    cx: &mut gpui::TestAppContext,
) {
    use crate::accounts::READS;

    overlapping_setups("overlap-read", cx, |[first, second], saved, _, cx| {
        let before = READS.get();
        cx.update(|_, cx| {
            start_one(first, saved, cx);
            start_one(second, saved, cx);
        });
        while READS.get() == before {
            assert!(cx.executor().tick());
        }
        cx.update(|_, cx| {
            assert_eq!(TabRegistry::open_tabs(cx), 0);
            crate::tabs::setup::stop_saved_setup(first, cx);
        });
        cx.run_until_parked();
        cx.update(|_, cx| {
            let entries = open_main(cx).read(cx).script.entries();
            assert_eq!(entries.len(), 1);
            assert_eq!(Some(&entries[0].script), second.script.as_ref());
            assert_eq!(super::setup_at_work(second, cx), (0, 1));
        });
        assert_eq!(READS.get() - before, 1);
    });
}

#[gpui::test]
fn setup_job_changing_script_keeps_its_login_position(cx: &mut gpui::TestAppContext) {
    overlapping_setups("changed-script", cx, |[first, second], saved, _, cx| {
        cx.update(|_, cx| {
            let main = id("main");
            start_one(first, saved, cx);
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
            start_one(&changed, saved, cx);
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
        |[first, second], saved, manager, cx| {
            cx.update(|_, cx| {
                start_one(second, saved, cx);
                start_one(first, saved, cx);
                manager.update(cx, |manager, cx| manager.stop_setup(cx));
            });
            cx.run_until_parked();
            cx.update(|window, cx| {
                let tab = open_main(cx);
                assert_eq!(tab.read(cx).script.entries().len(), 2);
                manager.update(cx, |manager, cx| manager.confirm(true, window, cx));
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
    overlapping_setups("stale-stop", cx, |[first, _], saved, manager, cx| {
        cx.update(|window, cx| {
            start_one(first, saved, cx);
            manager.update(cx, |manager, cx| {
                manager.stop_setup(cx);
                assert!(manager.confirm.as_ref().unwrap().open);
            });
            start_one(first, saved, cx);
            manager.update(cx, |manager, cx| manager.confirm(true, window, cx));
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

    overlapping_setups("tab-login", cx, |[setup, _], saved, _, cx| {
        cx.update(|_, cx| start_one(setup, saved, cx));
        cx.run_until_parked();
        let game = cx.update(|_, cx| {
            let tab = open_main(cx);
            let game = Client::holding(&id("main"), cx).unwrap();
            crate::tabs::setup::stop_saved_setup(setup, cx);
            tab.update(cx, |tab, cx| tab.signed_in(SignInStatus::Offline, cx));
            assert!(Client::log_in(&tab, cx));
            tab.update(cx, |tab, cx| {
                tab.edit_queue(cx, |queue| {
                    queue.add("own.ts".into(), crate::script_inputs::Values::new());
                });
            });
            start_one(setup, saved, cx);
            assert_eq!(super::setup_at_work(setup, cx), (0, 1));
            crate::tabs::setup::stop_saved_setup(setup, cx);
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
                start_one(first, saved, cx);
                start_one(&second, saved, cx);
                let main = id("main");
                let game = Client::holding(&main, cx).unwrap();
                if login {
                    game.update(cx, |client, window, cx| {
                        client.launch(saved.get(&main).unwrap(), Attention::Front, window, cx);
                    })
                    .unwrap();
                }
                crate::tabs::setup::stop_saved_setup(first, cx);
                assert_eq!(super::setup_at_work(first, cx), (0, 0));
                assert_eq!(super::setup_at_work(&second, cx), (0, 1));
                assert_eq!(Client::holding(&main, cx), Some(game));
                crate::tabs::setup::stop_saved_setup(&second, cx);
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
            cx.update(|_, cx| {
                let mut second = second.clone();
                second.script.clone_from(&first.script);
                let main = id("main");
                let account = saved.get(&main).unwrap();
                for shared in [true, false] {
                    start_one(first, saved, cx);
                    if shared {
                        start_one(&second, saved, cx);
                    }
                    manager.update(cx, |manager, cx| {
                        manager.toggle_member(first.id(), account, cx);
                    });
                    assert_eq!(Client::holding(&main, cx).is_some(), shared);
                    if shared {
                        assert_eq!(super::setup_at_work(&second, cx), (0, 1));
                        crate::tabs::setup::stop_saved_setup(&second, cx);
                        assert!(Client::holding(&main, cx).is_none());
                    }
                    manager.update(cx, |manager, cx| {
                        manager.toggle_member(first.id(), account, cx);
                    });
                    assert_eq!(super::setup_at_work(first, cx), (0, 0));
                }
            });
        },
    );
}

#[gpui::test]
fn setup_job_only_leaves_the_queue_once_its_removal_is_saved(cx: &mut gpui::TestAppContext) {
    overlapping_setups(
        "failed-removal",
        cx,
        |[first, second], saved, manager, cx| {
            cx.update(|window, cx| {
                let main = id("main");
                start_one(first, saved, cx);
                start_one(second, saved, cx);
                let blocked = block_replacement(saved.path());
                manager.update(cx, |manager, cx| {
                    manager.toggle_member(first.id(), saved.get(&main).unwrap(), cx);
                });
                assert_eq!(super::setup_at_work(first, cx), (0, 1));
                drop(blocked);
                manager.update(cx, |manager, cx| {
                    manager.delete_setup(first.id(), window, cx)
                });
                assert_eq!(super::setup_at_work(second, cx), (0, 1));
                crate::tabs::setup::stop_saved_setup(second, cx);
                assert!(Client::holding(&main, cx).is_none());
            });
        },
    );
}
