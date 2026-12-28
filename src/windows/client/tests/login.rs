use super::*;

fn queued(tab: &Entity<PlayerView>, cx: &mut gpui::VisualTestContext) -> Option<PathBuf> {
    tab.read_with(cx, |tab, _| {
        let shown = tab.script.status().shown.clone()?;
        (shown.phase == ScriptPhase::Queued).then_some(shown.entry)
    })
}

#[gpui::test]
fn a_signed_out_tab_lists_a_script_as_soon_as_it_is_asked_for(cx: &mut gpui::TestAppContext) {
    let (client, cx, folder) = launching("signed-out-entry", cx);
    let main = account("main");
    let hunt = folder.join("hunt.ts");
    let tab = signed_out_tab(&client, &main, cx);

    run(&client, &main, &hunt, false, cx);

    let asked = [(hunt.clone(), Some(Values::new()))];
    assert_eq!(listed(&client, &main, cx), asked);
    assert_eq!(queued(&tab, cx), Some(hunt.clone()));
    assert!(tab.read_with(cx, |tab, _| tab.signed_out()));
    let waits = client.read_with(cx, |client, _| client.waiting(&main.id()));
    assert_eq!(waits, Some((1, 1)), "the login waits for its turn");

    take_turn(&client, cx);

    assert!(!tab.read_with(cx, |tab, _| tab.signed_out()));
    assert_eq!(listed(&client, &main, cx), asked);
    assert_eq!(queued(&tab, cx), Some(hunt));
    std::fs::remove_dir_all(folder).unwrap();
}

#[gpui::test]
fn a_script_that_waits_for_a_login_reads_the_same_in_a_launch_and_in_a_signed_out_tab(
    cx: &mut gpui::TestAppContext,
) {
    use crate::windows::glance::Glance;

    let (client, cx, folder) = launching("waiting-readers", cx);
    let (main, alt) = (account("main"), account("alt"));
    let hunt = folder.join("hunt.ts");
    let tab = signed_out_tab(&client, &alt, cx);

    run(&client, &main, &hunt, false, cx);
    run(&client, &alt, &hunt, false, cx);

    let read = |account: &Account, cx: &mut gpui::VisualTestContext| {
        client.read_with(cx, |client, cx| {
            let states = Client::presences_across(&[client], [account.id()], cx);
            let presence = &states[&account.id()];
            let row = Glance::of(presence, None, Instant::now());
            (
                (row.standing, row.full_detail(), row.script),
                presence.queued().map(Path::to_path_buf),
                presence.busy_with().map(Path::to_path_buf),
                presence.has_work(),
            )
        })
    };
    let in_a_launch = read(&main, cx);
    assert_eq!(in_a_launch.1, Some(hunt.clone()));
    assert_eq!(in_a_launch.0.2.as_deref(), Some("hunt.ts"));
    assert_eq!(read(&alt, cx), in_a_launch);

    let (dashboard, sidebar) = tab.read_with(cx, |tab, cx| {
        (crate::remote::sent(tab, cx), tab.glance(Instant::now(), cx))
    });
    assert_eq!(dashboard["script"]["name"], "hunt.ts");
    assert_eq!(dashboard["script"]["phase"], "queued");
    assert_eq!(sidebar.behind, 0);
    let (row, tally) = client.read_with(cx, |client, cx| {
        let row = client.rows(cx)[0].glance.standing;
        (row, client.standing(&client.sessions[0], cx))
    });
    assert_eq!((row, tally), (in_a_launch.0.0, in_a_launch.0.0));

    let finished = ScriptStatus::showing(&hunt, ScriptPhase::Finished, Some(Instant::now()));
    tab.update(cx, |tab, _| tab.script.jobs.publish_as(finished));
    let manager = read(&alt, cx).0;
    assert_eq!(manager.0, Standing::Starting);
    assert_eq!(manager.2, None);
    client.read_with(cx, |client, cx| {
        let row = &client.rows(cx)[0].glance;
        assert_eq!(
            (row.standing, row.full_detail(), &row.script),
            (manager.0, manager.1, &manager.2)
        );
    });

    let asking = ScriptStatus::showing(&hunt, ScriptPhase::NeedsInput, None);
    tab.update(cx, |tab, _| tab.script.jobs.publish_as(asking));
    let manager = read(&alt, cx).0.0;
    let (row, tally) = client.read_with(cx, |client, cx| {
        let row = client.rows(cx)[0].glance.standing;
        (row, client.standing(&client.sessions[0], cx))
    });
    assert!(
        [manager, row, tally]
            .iter()
            .all(|standing| standing.needs_you())
    );
    std::fs::remove_dir_all(folder).unwrap();
}

fn request_tab_login(
    tab: &Entity<PlayerView>,
    client: &Entity<Client>,
    cx: &mut gpui::VisualTestContext,
) {
    cx.update(|window, cx| {
        let account = tab.read(cx).account_id().unwrap();
        let login = launches::Login::Tab(tab.read(cx).tab_id());
        client.update(cx, |client, cx| {
            client.wait_to_launch(account, Some(login), Attention::Front, window, cx);
        });
    });
}

#[gpui::test]
fn lite_retry_rechecks_which_tab_holds_the_character(cx: &mut gpui::TestAppContext) {
    use crate::ruffle::{Msg, Runtime};
    let (client, cx, folder) = launching("lite-retry", cx);
    let main = account("main");
    let saved = opened_by_hand(&client, cx);
    let (runtime, requests) = Runtime::observed_lite();
    saved.update(cx, |tab, cx| {
        tab.session = runtime;
        tab.adopt(&main, Queue::default(), cx);
        tab.signed_in(online_as("main"), cx);
        tab.captured_login = Some(main.id());
        tab.signed_in(ConnectionStatus::Disconnected(Relogin::Off), cx);
    });
    let manual = opened_by_hand(&client, cx);
    manual.update(cx, |tab, cx| tab.signed_in(online_as("main"), cx));
    saved.update(cx, |_, cx| cx.emit(TabRequest::RetryLogin(main.id())));
    cx.run_until_parked();
    assert!(
        !requests
            .try_iter()
            .any(|r| matches!(r, Msg::Relog | Msg::SignIn { .. }))
    );
    manual.update(cx, |tab, cx| tab.signed_in(ConnectionStatus::LoggedOut, cx));
    saved.update(cx, |_, cx| cx.emit(TabRequest::RetryLogin(main.id())));
    cx.run_until_parked();
    assert!(requests.try_iter().any(|r| matches!(r, Msg::Relog)));
    std::fs::remove_dir_all(folder).unwrap();
}

#[gpui::test]
fn switching_modes_cannot_reconnect_a_character_linked_to_another_tab(
    cx: &mut gpui::TestAppContext,
) {
    let (client, cx, folder) = launching("switch-linked", cx);
    let main = account("main");
    let saved = signed_out_tab(&client, &main, cx);
    saved.update(cx, |tab, cx| {
        tab.signed_in(online_as("main"), cx);
        tab.captured_login = Some(main.id());
        tab.signed_in(ConnectionStatus::Disconnected(Relogin::Off), cx);
        assert!(tab.switch_character(cx).is_some());
    });
    let manual = opened_by_hand(&client, cx);
    use crate::automation::auto_relogin::Recovery;
    manual.update(cx, |tab, _| {
        assert!(tab.settings_account.is_none());
        tab.captured_login = Some(main.id());
    });
    for status in [
        Some(ConnectionStatus::Joining { server: None }),
        Some(online_as("Main")),
        None, // Starting the replacement player with captured credentials.
        Some(ConnectionStatus::Disconnected(Relogin::On)),
        Some(ConnectionStatus::Reconnecting(Recovery::Attempt {
            attempt: 1,
            of: 3,
        })),
        Some(ConnectionStatus::LoggingIn { attempt: 1, of: 3 }),
        Some(ConnectionStatus::ChooseServer),
        Some(ConnectionStatus::Joining { server: None }),
    ] {
        manual.update(cx, |tab, cx| match status.clone() {
            Some(status) => tab.signed_in(status, cx),
            None => tab.status = Ok(None),
        });
        assert!(manual.read_with(cx, |tab, _| tab.account_id().is_none()));
        cx.update(|window, cx| {
            client.update(cx, |client, cx| {
                client.request_switch(saved.entity_id(), window, cx);
                assert!(!client.asking(), "manual session: {status:?}");
            });
        });
    }
    manual.update(cx, |tab, cx| tab.signed_in(ConnectionStatus::LoggedOut, cx));
    request_tab_login(&saved, &client, cx);
    take_turn(&client, cx);
    saved.update(cx, |tab, cx| tab.signed_in(online_as("main"), cx));

    for captured in [false, true] {
        manual.update(cx, |tab, _| {
            tab.captured_login = captured.then(|| main.id())
        });
        cx.update(|window, cx| {
            client.update(cx, |client, cx| {
                client.request_switch(manual.entity_id(), window, cx);
                assert!(!client.asking(), "captured login: {captured}");
            });
        });
    }
    cx.update(|window, cx| {
        client.update(cx, |client, cx| {
            client.request_switch(saved.entity_id(), window, cx);
            assert!(client.asking(), "the owning tab can still switch");
        });
    });
    std::fs::remove_dir_all(folder).unwrap();
}

#[gpui::test]
fn a_stopped_script_cannot_redirect_a_tab_login(cx: &mut gpui::TestAppContext) {
    let (client, cx, folder) = launching("stopped-tab-login", cx);
    let main = account("main");
    let tab = opened_by_hand(&client, cx);
    drops_while_signing_in(&tab, "main", cx);
    run(&client, &main, &folder.join("hunt.ts"), false, cx);
    client.update(cx, |client, cx| client.stop_script(&main.id(), cx));
    request_tab_login(&tab, &client, cx);
    tab.update(cx, |tab, cx| tab.signed_in(online_as("alt"), cx));

    take_turn(&client, cx);

    assert!(!client.read_with(cx, |client, cx| client.holds(&main.id(), cx)));
    assert_eq!(
        tab.read_with(cx, |tab, _| tab.account_id()),
        Some(account("alt").id())
    );
    std::fs::remove_dir_all(folder).unwrap();
}

#[gpui::test]
fn an_account_script_keeps_its_login_when_another_tab_adopts_it(cx: &mut gpui::TestAppContext) {
    let (client, cx, folder) = launching("adopted-tab-login", cx);
    let main = account("main");
    let hunt = folder.join("hunt.ts");
    let first = opened_by_hand(&client, cx);
    drops_while_signing_in(&first, "main", cx);
    request_tab_login(&first, &client, cx);
    run(&client, &main, &hunt, false, cx);
    first.update(cx, |tab, cx| tab.signed_in(online_as("alt"), cx));
    let second = opened_by_hand(&client, cx);
    drops_while_signing_in(&second, "main", cx);
    assert_eq!(queued(&second, cx), Some(hunt.clone()));

    take_turn(&client, cx);

    assert!(!second.read_with(cx, |tab, _| tab.signed_out()));
    assert_eq!(listed(&client, &main, cx), [(hunt, Some(Values::new()))]);
    std::fs::remove_dir_all(folder).unwrap();
}

fn break_accounts(folder: &Path) {
    std::fs::write(folder.join("accounts.json"), "{").unwrap();
}

#[gpui::test]
fn a_paced_login_uses_the_latest_edit_without_rereading_accounts(cx: &mut gpui::TestAppContext) {
    let (client, cx, folder) = launching("login-edited", cx);
    let alt = account("alt");
    let tab = signed_out_tab(&client, &alt, cx);
    let (player, received) = crate::ruffle::Runtime::observed();
    tab.update(cx, |tab, _| tab.session = player);
    let script = folder.join("hunt.ts");
    run(&client, &account("main"), &script, false, cx);
    run(&client, &alt, &script, false, cx);
    take_turn(&client, cx);

    let mut draft = crate::accounts::Draft::of(&alt);
    draft.password = "updated".into();
    draft.server = Some("Twig".into());
    cx.update(|_, cx| crate::accounts::AccountsStore::save_account(Some(&alt.id()), draft, cx))
        .unwrap();
    let before = crate::accounts::READS.get();
    take_turn(&client, cx);
    assert_eq!(crate::accounts::READS.get(), before);

    let (credentials, server) = received
        .try_iter()
        .find_map(|message| match message {
            crate::ruffle::Msg::SignIn {
                credentials,
                server,
            } => Some((credentials, server)),
            _ => None,
        })
        .unwrap();
    assert_eq!(credentials.username, "alt");
    assert_eq!(credentials.password, "updated");
    assert_eq!(server.as_deref(), Some("Twig"));
    std::fs::remove_dir_all(folder).unwrap();
}

#[gpui::test]
fn a_paced_login_skips_removed_accounts_and_recovers_after_a_bad_file(
    cx: &mut gpui::TestAppContext,
) {
    let (client, cx, folder) = launching("login-removed", cx);
    let path = folder.join("accounts.json");
    let removed = cx.update(|_, cx| {
        let save = |name, cx: &mut gpui::App| {
            crate::accounts::AccountsStore::save_account(
                None,
                crate::accounts::Draft::of(&account(name)),
                cx,
            )
            .unwrap()
        };
        let removed = save("removed", cx);
        save("last", cx);
        removed
    });
    let script = folder.join("hunt.ts");
    for name in ["main", "removed", "alt", "last"] {
        run(&client, &account(name), &script, false, cx);
    }
    take_turn(&client, cx);

    cx.update(|_, cx| crate::accounts::AccountsStore::remove_account(&removed, cx))
        .unwrap();
    take_turn(&client, cx);
    assert!(!client.read_with(cx, |client, cx| client.holds(&removed, cx)));

    let valid = std::fs::read(&path).unwrap();
    break_accounts(&folder);
    cx.update(|_, cx| crate::accounts::AccountsStore::reload(cx));
    take_turn(&client, cx);
    let alt = AccountId::of("alt");
    assert!(!client.read_with(cx, |client, cx| client.holds(&alt, cx)));
    assert!(cx.update(|_, cx| TabRegistry::unopened(&alt, cx)).is_some());

    std::fs::write(&path, valid).unwrap();
    cx.update(|_, cx| crate::accounts::AccountsStore::reload(cx));
    take_turn(&client, cx);
    assert_eq!(
        listed(&client, &account("last"), cx),
        [(script, Some(Values::new()))]
    );
    std::fs::remove_dir_all(folder).unwrap();
}

#[gpui::test]
fn a_paced_login_can_be_stopped_before_its_turn(cx: &mut gpui::TestAppContext) {
    let (client, cx, folder) = launching("login-cancelled", cx);
    let main = account("main");
    run(&client, &main, &folder.join("hunt.ts"), false, cx);
    client.update(cx, |client, cx| {
        assert!(client.waiting(&main.id()).is_some());
        client.stop_script(&main.id(), cx);
    });
    cx.run_until_parked();
    assert!(!client.read_with(cx, |client, cx| client.holds(&main.id(), cx)));
    std::fs::remove_dir_all(folder).unwrap();
}

fn login_of(
    tab: &Entity<PlayerView>,
    cx: &mut gpui::VisualTestContext,
) -> crate::tabs::presence::Login {
    tab.read_with(cx, |tab, cx| tab.summary(cx).login)
}

#[gpui::test]
fn a_tab_that_cannot_be_logged_in_says_why_and_leaves_no_error_behind(
    cx: &mut gpui::TestAppContext,
) {
    use crate::tabs::presence::Login;

    let (client, cx, folder) = launching("login-error", cx);
    let main = account("main");
    let tab = signed_out_tab(&client, &main, cx);
    break_accounts(&folder);
    cx.update(|_, cx| crate::accounts::AccountsStore::reload(cx));

    cx.update(|window, cx| {
        client.update(cx, |client, cx| {
            client.launch(&main, Attention::Background, window, cx);
        })
    });
    take_turn(&client, cx);

    let Login::Failed(error) = login_of(&tab, cx) else {
        panic!("the tab shows {:?}", login_of(&tab, cx));
    };
    assert!(error.contains("accounts.json is damaged"), "{error}");
    assert_eq!(
        cx.update(|_, cx| TabRegistry::unopened(&main.id(), cx)),
        None
    );
    std::fs::remove_dir_all(folder).unwrap();
}

#[gpui::test]
fn an_error_opening_an_account_lasts_until_it_is_asked_for_again_or_a_tab_holds_it(
    cx: &mut gpui::TestAppContext,
) {
    let (client, cx, folder) = launching("open-error", cx);
    let main = account("main");
    let valid = std::fs::read(folder.join("accounts.json")).unwrap();
    let fail_to_open = |cx: &mut gpui::VisualTestContext| {
        break_accounts(&folder);
        cx.update(|_, cx| crate::accounts::AccountsStore::reload(cx));
        cx.update(|window, cx| {
            client.update(cx, |client, cx| {
                client.launch(&main, Attention::Background, window, cx);
            })
        });
        take_turn(&client, cx);
        std::fs::write(folder.join("accounts.json"), &valid).unwrap();
        cx.update(|_, cx| crate::accounts::AccountsStore::reload(cx));
        let error = cx.update(|_, cx| TabRegistry::unopened(&main.id(), cx));
        assert!(error.is_some_and(|error| error.contains("accounts.json is damaged")));
    };
    let error =
        |cx: &mut gpui::VisualTestContext| cx.update(|_, cx| TabRegistry::unopened(&main.id(), cx));

    fail_to_open(cx);
    cx.update(|window, cx| {
        client.update(cx, |client, cx| {
            client.launch(&main, Attention::Background, window, cx);
        })
    });
    assert_eq!(error(cx), None, "asked for again");
    cx.update(|_, cx| client.update(cx, |client, cx| client.stop_script(&main.id(), cx)));

    fail_to_open(cx);
    let other = cx.update(|_, cx| Client::empty_for_tests(&folder, cx));
    cx.update(|window, cx| {
        other.update(cx, |other, cx| {
            other.group.launches.pacing = Some(Task::ready(()));
            other.launch(&main, Attention::Background, window, cx);
        })
    });
    assert_eq!(error(cx), None, "asked for in another window");
    cx.update(|_, cx| other.update(cx, |other, cx| other.stop_script(&main.id(), cx)));

    fail_to_open(cx);
    let tab = cx.update(|window, cx| cx.new(|cx| PlayerView::detached(window, cx)));
    cx.update(|_, cx| {
        client.update(cx, |client, cx| {
            client.sessions.push(session(tab.clone()));
            client.link(&tab, "main", cx);
        })
    });
    assert_eq!(
        tab.read_with(cx, |tab, _| tab.account_id()),
        Some(main.id())
    );
    assert_eq!(error(cx), None, "a tab holds the account");
    std::fs::remove_dir_all(folder).unwrap();
}
