use super::*;
use futures::FutureExt as _;

#[gpui::test]
async fn relaunch_waits_for_final_saves_but_can_share_storage_with_a_live_player(
    cx: &mut gpui::TestAppContext,
) {
    use crate::{
        ruffle::{Msg, Runtime},
        worker::Worker,
    };
    use std::{fs, sync::mpsc};

    cx.executor().allow_parking();
    let (client, cx, folder) = launching("relaunch-saving", cx);
    let shared = shared_objects::seed(&folder);
    let separate = shared_objects::seed(&folder.join("characters/main"));
    for storage in [shared, separate] {
        fs::create_dir_all(&storage).unwrap();
        let options = storage.join("options.sol");
        fs::write(&options, "old").unwrap();
        let (finish, pending) = mpsc::channel();
        let tab = opened_by_hand(&client, cx);
        tab.update(cx, |tab, cx| {
            tab.adopt(&account("main"), Queue::default(), cx);
            let (session, player) = Runtime::observed();
            tab.session = session;
            let save = options.clone();
            TabRegistry::track(
                Worker::spawn("player", move || {
                    assert!(player.into_iter().any(|msg| matches!(msg, Msg::Stop)));
                    pending.recv_timeout(Duration::from_secs(5)).unwrap();
                    fs::write(save, "saved").unwrap();
                })
                .unwrap(),
                (),
                Some((storage.clone(), tab.session.until_stop().unwrap())),
                cx,
            );
            tab.signed_in(online_as("alt"), cx);
        });
        let (next, _) = Runtime::observed();
        let open = |path: &Path, cx: &mut gpui::VisualTestContext| {
            cx.update(|_, cx| TabRegistry::storage(path.to_owned(), None, cx))
                .open(next.until_stop().unwrap())
        };
        assert_eq!(
            open(&storage, cx).now_or_never().unwrap().unwrap(),
            Some(storage.clone())
        );
        cx.update(|window, cx| client.update(cx, |client, cx| client.close_session(0, window, cx)));
        let waiting = open(&storage, cx);
        futures::pin_mut!(waiting);
        assert!(futures::poll!(&mut waiting).is_pending());
        let other = shared_objects::seed(&folder.join("characters/other"));
        assert_eq!(
            open(&other, cx).now_or_never().unwrap().unwrap(),
            Some(other)
        );
        let (mut cancelled, _) = Runtime::observed();
        let pending = cx
            .update(|_, cx| TabRegistry::storage(storage.clone(), None, cx))
            .open(cancelled.until_stop().unwrap());
        futures::pin_mut!(pending);
        assert!(futures::poll!(&mut pending).is_pending());
        cancelled.stop();
        assert_eq!(pending.now_or_never().unwrap().unwrap(), None);
        finish.send(()).unwrap();
        let reopened = waiting.await.unwrap().unwrap();
        assert_eq!(
            fs::read_to_string(reopened.join("options.sol")).unwrap(),
            "saved"
        );
    }
    fs::remove_dir_all(folder).unwrap();
}

#[gpui::test]
fn a_late_change_cannot_put_a_closed_tab_back_on_the_roster(cx: &mut gpui::TestAppContext) {
    let (client, cx, folder) = launching("closed-roster", cx);
    let tab = opened_by_hand(&client, cx);
    let roster = tab.update(cx, |tab, cx| {
        tab.signed_in(online_as("main"), cx);
        tab.seat.viewer()
    });
    assert!(roster.get("main").unwrap().own);
    cx.update(|window, cx| client.update(cx, |client, cx| client.close_session(0, window, cx)));
    assert!(roster.get("main").is_none());
    tab.update(cx, |tab, cx| tab.changed(cx));
    assert!(roster.get("main").is_none());
    std::fs::remove_dir_all(folder).unwrap();
}

#[gpui::test]
fn another_window_can_switch_tabs_while_a_player_is_stopping(cx: &mut gpui::TestAppContext) {
    use crate::ruffle::{Msg, Runtime};
    use std::sync::mpsc;

    cx.executor().allow_parking();
    let mut app = cx.clone();
    let (client, cx, folder) = launching("slow-shutdown", cx);
    app.update(bind_keys);
    let other = app.add_window(|window, cx| {
        let client = Client::empty_for_tests(&folder, cx);
        client.update(cx, |client, cx| {
            for _ in 0..2 {
                let tab = cx.new(|cx| PlayerView::detached(window, cx));
                client.hold(tab, window, cx);
            }
            client.show(window, cx);
        });
        Shown(client)
    });
    app.run_until_parked();

    let (session, player) = Runtime::observed();
    let (stopping, stopped) = mpsc::channel();
    let (resume, stalled) = mpsc::channel();
    let (exited, exit) = mpsc::channel();
    let worker = crate::worker::Worker::spawn("player", move || {
        if player.into_iter().any(|msg| matches!(msg, Msg::Stop)) {
            stopping.send(()).unwrap();
            let result = stalled.recv_timeout(Duration::from_secs(5));
            exited.send(result).unwrap();
        }
    })
    .unwrap();
    let retained = Rc::new(());
    let resource = Rc::downgrade(&retained);
    app.update(|cx| {
        TabRegistry::on_quit(cx, move || assert_eq!(exit.try_recv(), Ok(Ok(()))));
        TabRegistry::track(worker, retained, None, cx);
    });
    let tab = opened_by_hand(&client, cx);
    tab.update(cx, |tab, _| tab.session = session);
    let closed = tab.downgrade();
    drop(tab);
    cx.update(|window, cx| client.update(cx, |client, cx| client.close_session(0, window, cx)));
    stopped.recv_timeout(Duration::from_secs(2)).unwrap();
    assert!(closed.upgrade().is_none());

    app.simulate_keystrokes(other.into(), "ctrl-tab");
    assert_eq!(
        other
            .read_with(&app, |other, cx| other.0.read(cx).active)
            .unwrap(),
        1
    );
    assert!(resource.upgrade().is_some());
    resume.send(()).unwrap();
    app.quit();
    assert!(resource.upgrade().is_none());
    std::fs::remove_dir_all(folder).unwrap();
}

struct OpenMenu(async_channel::Sender<()>);

impl gpui::Global for OpenMenu {}

pub(super) fn player_channels(
    tab: &Entity<PlayerView>,
    cx: &mut gpui::VisualTestContext,
) -> (
    tokio::sync::oneshot::Sender<anyhow::Result<crate::ruffle::Shutdown>>,
    async_channel::Sender<crate::ruffle::Output>,
    tokio::sync::watch::Sender<Option<crate::ruffle::stats::Report>>,
) {
    let (exit, exited) = tokio::sync::oneshot::channel();
    let (send, outputs) = async_channel::unbounded();
    let (sample, stats) = tokio::sync::watch::channel(None);
    tab.update(cx, |tab, cx| {
        tab.outputs = Some(PlayerView::watch_player(
            tab.session.exit.clone(),
            exited,
            outputs,
            stats,
            |_, _, cx| {
                let (close, selection) = async_channel::bounded(1);
                cx.set_global(OpenMenu(close));
                cx.spawn(async move |_, _| {
                    let _ = selection.recv().await;
                })
            },
            cx,
        ));
    });
    (exit, send, sample)
}

#[gpui::test]
fn a_connection_change_reaches_the_tab_while_its_context_menu_is_open(
    cx: &mut gpui::TestAppContext,
) {
    use crate::ruffle::{Output, context_menu::ContextMenu, view::StagePoint};

    let (client, cx, folder) = launching("open-player-menu", cx);
    let tab = opened_by_hand(&client, cx);
    let (exit, send, _stats) = player_channels(&tab, cx);
    send.try_send(Output::Menu(ContextMenu {
        items: Vec::new(),
        at: StagePoint { x: 0.5, y: 0.5 },
        smooth_motion: false,
        stats: false,
    }))
    .unwrap();
    cx.run_until_parked();

    send.try_send(Output::Connection(online_as("main")))
        .unwrap();
    cx.run_until_parked();
    assert!(tab.read_with(cx, |tab, _| tab.online()));
    let menu = cx.update(|_, cx| cx.global::<OpenMenu>().0.clone());
    assert!(!menu.is_closed());

    assert!(exit.send(Ok(crate::ruffle::Shutdown)).is_ok());
    cx.run_until_parked();
    assert!(menu.is_closed());
    std::fs::remove_dir_all(folder).unwrap();
}

#[gpui::test]
fn review_player_failure(cx: &mut gpui::TestAppContext) {
    use crate::ruffle::Output;
    use crate::tabs::presence::Login;

    let (client, cx, folder) = launching("player-failure", cx);
    let tab = opened_by_hand(&client, cx);
    let (exit, send, _) = player_channels(&tab, cx);
    send.try_send(Output::Connection(online_as("main")))
        .unwrap();
    cx.run_until_parked();
    let revision = tab.read_with(cx, |tab, cx| {
        assert!(tab.online() && tab.can_run());
        assert!(tab.seat.viewer().get("main").is_some());
        assert_eq!(
            crate::remote::sent(tab, cx)["actions"],
            serde_json::json!(["run"])
        );
        tab.control_revision()
    });
    send.try_send(Output::Connection(online_as("alt"))).unwrap();
    assert!(exit.send(Err(anyhow::anyhow!("Renderer failed"))).is_ok());
    cx.run_until_parked();
    tab.read_with(cx, |tab, cx| {
        let summary = tab.summary(cx);
        assert_eq!(summary.login, Login::Broken("Renderer failed".into()));
        assert!(summary.place.is_none() && summary.character.is_none());
        assert!(!tab.online() && !tab.can_run() && !tab.signed_out());
        assert!(!summary.script.can_run && !summary.script.can_stop);
        let glance = tab.glance(Instant::now(), cx);
        assert!(glance.standing.needs_you());
        assert_eq!(glance.detail.as_deref(), Some("Renderer failed"));
        assert_eq!(tab.account_id(), Some(account("main").id()));
        assert!(tab.seat.viewer().get("main").is_none());
        assert!(tab.seat.viewer().get("alt").is_none());
        let row = crate::remote::sent(tab, cx);
        assert_eq!(row["login"], "broken");
        assert!(row.get("actions").is_none());
        assert!(tab.control_revision() > revision);
    });
    assert!(send.is_closed());
    run(&client, &account("main"), Path::new("hunt.ts"), true, cx);
    assert!(listed(&client, &account("main"), cx).is_empty());
    std::fs::remove_dir_all(folder).unwrap();
}

#[gpui::test]
fn player_failure_rejects_buffered_presence_and_stats_before_exit(cx: &mut gpui::TestAppContext) {
    use crate::domain::world::{Arrival, Location};
    use crate::ruffle::{Output, stats::Report};

    let (client, cx, folder) = launching("player-failure-outputs", cx);
    let tab = opened_by_hand(&client, cx);
    let (exit, send, sample) = player_channels(&tab, cx);
    send.try_send(Output::Connection(online_as("main")))
        .unwrap();
    cx.run_until_parked();
    let ConnectionStatus::Online { player, .. } = online_as("alt") else {
        unreachable!()
    };
    send.try_send(Output::Location(Some(Arrival {
        location: Location {
            map: "battleon".into(),
            room: None,
            house: None,
            cell: "Enter".into(),
            pad: "Spawn".into(),
        },
        identity: Some(player),
        joined: true,
    })))
    .unwrap();
    sample.send(Some(Report::sample())).unwrap();
    tab.update(cx, |tab, cx| {
        tab.player_failed("Renderer failed".into(), cx)
    });
    cx.run_until_parked();
    tab.read_with(cx, |tab, _| {
        assert!(tab.seat.viewer().get("alt").is_none());
        assert!(tab.seat.viewer().get("main").is_none());
        assert!(tab.bar.location().is_none());
        assert!(tab.stats.is_none());
    });
    assert!(exit.send(Err(anyhow::anyhow!("Renderer failed"))).is_ok());
    cx.run_until_parked();
    tab.read_with(cx, |tab, _| assert!(tab.bar.identity().is_none()));
    std::fs::remove_dir_all(folder).unwrap();
}

#[gpui::test]
fn player_failure_before_initial_sign_in_keeps_the_account_and_its_queue(
    cx: &mut gpui::TestAppContext,
) {
    let (client, cx, folder) = launching("failed-initial-sign-in", cx);
    let tab = opened_by_hand(&client, cx);
    let (session, player) = crate::ruffle::Runtime::observed();
    let main = account("main");
    let hunt = folder.join("hunt.ts");
    let mut queue = Queue::default();
    queue.enqueue_request(JobRequest {
        preset: None,
        script: hunt.clone(),
        values: kills(3).into(),
        replace: false,
    });
    tab.update(cx, |tab, cx| {
        tab.session = session;
        tab.session.exit.fail("Renderer failed");
        tab.sign_in(&main, queue, cx);
    });
    tab.read_with(cx, |tab, cx| {
        assert_eq!(tab.account_id(), Some(main.id()));
        assert!(matches!(
            tab.summary(cx).login,
            crate::tabs::presence::Login::Broken(_)
        ));
        assert!(!tab.script.status().playing);
        assert_eq!(tab.script.status().waiting, 1);
    });
    assert_eq!(listed(&client, &main, cx), [(hunt, Some(kills(3)))]);
    assert!(
        !player
            .try_iter()
            .any(|msg| matches!(msg, crate::ruffle::Msg::SignIn { .. }))
    );
    std::fs::remove_dir_all(folder).unwrap();
}

#[gpui::test]
fn closing_a_tab_cannot_cancel_a_new_run_for_the_same_account(cx: &mut gpui::TestAppContext) {
    let (client, cx, folder) = launching("run-during-close", cx);
    let main = account("main");
    let old = opened_by_hand(&client, cx);
    old.update(cx, |tab, cx| {
        tab.adopt(&main, Queue::default(), cx);
        tab.signed_in(online_as("main"), cx);
    });
    cx.update(|window, cx| {
        client.update(cx, |client, cx| {
            client.close_account(&main.id(), window, cx);
            assert!(!Client::presences_across(&[client], [main.id()], cx)[&main.id()].opened());
            client.launch(&main, Attention::Background, window, cx);
            assert!(client.waiting(&main.id()).is_some());
        })
    });
    assert!(old.read_with(cx, |tab, _| tab.player_running()));

    let hunt = folder.join("hunt.ts");
    run(&client, &main, &hunt, false, cx);
    old.update(cx, |tab, cx| {
        tab.player_failed("Renderer failed".into(), cx)
    });
    cx.run_until_parked();
    assert!(!old.read_with(cx, |tab, _| tab.player_running()));
    take_turn(&client, cx);
    assert_eq!(listed(&client, &main, cx), [(hunt, Some(Values::new()))]);
    std::fs::remove_dir_all(folder).unwrap();
}

#[gpui::test]
fn player_failure_during_a_paced_login_cancels_the_retry(cx: &mut gpui::TestAppContext) {
    let (client, cx, folder) = launching("player-failure-login", cx);
    let tab = opened_by_hand(&client, cx);
    let main = account("main");
    tab.update(cx, |tab, cx| {
        tab.adopt(&main, Queue::default(), cx);
        tab.signed_in(ConnectionStatus::Disconnected(Relogin::Off), cx);
    });
    run(&client, &main, Path::new("hunt.ts"), false, cx);
    assert!(client.read_with(cx, |client, _| client.waiting(&main.id()).is_some()));
    let (exit, _, _) = player_channels(&tab, cx);
    drop(exit);
    cx.run_until_parked();
    assert!(client.read_with(cx, |client, _| client.waiting(&main.id()).is_none()));
    tab.read_with(cx, |tab, cx| {
        assert!(matches!(
            tab.summary(cx).login,
            crate::tabs::presence::Login::Broken(_)
        ));
        assert!(!tab.script.status().playing);
        assert!(crate::remote::sent(tab, cx).get("actions").is_none());
    });
    std::fs::remove_dir_all(folder).unwrap();
}

#[gpui::test]
fn player_failure_distinguishes_panics_from_shutdown(cx: &mut gpui::TestAppContext) {
    use crate::tabs::presence::Login;
    let (client, cx, folder) = launching("player-failure-panic", cx);
    let stopped = opened_by_hand(&client, cx);
    let (exit, _, _) = player_channels(&stopped, cx);
    let before = stopped.read_with(cx, |tab, cx| tab.summary(cx));
    assert!(exit.send(Ok(crate::ruffle::Shutdown)).is_ok());

    let crashed = opened_by_hand(&client, cx);
    let (exit, _, _) = player_channels(&crashed, cx);
    let worker = std::thread::spawn(move || {
        let _exit = exit;
        panic!("player panic");
    });
    assert!(worker.join().is_err());
    cx.run_until_parked();
    assert_eq!(stopped.read_with(cx, |tab, cx| tab.summary(cx)), before);
    assert!(matches!(
        crashed.read_with(cx, |tab, cx| tab.summary(cx).login),
        Login::Broken(_)
    ));
    std::fs::remove_dir_all(folder).unwrap();
}

#[gpui::test]
fn closing_a_tab_before_its_start_began_leaves_what_the_manager_showed(
    cx: &mut gpui::TestAppContext,
) {
    use crate::{domain::player::Identity, scripting};

    let (client, cx) = client_window(cx);
    let folder = std::env::temp_dir().join(format!("mira-unbegun-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let hunt = folder.join("hunt.ts");
    let kills = r#"export const inputs = { kills: { type: "number", label: "Kills" } };"#;
    std::fs::write(&hunt, kills).unwrap();
    cx.update(|_, cx| {
        account_settings::init(folder.join("characters"), cx);
        script_inputs::init(folder.join("inputs.json"), cx);
    });
    let main = Account {
        name: "main".into(),
        username: "main".into(),
        password: "hunter2".into(),
        server: None,
    };
    let open = |cx: &mut gpui::VisualTestContext| {
        let tab = cx.update(|window, cx| cx.new(|cx| PlayerView::detached(window, cx)));
        let player = Identity {
            name: "main".into(),
            guild: None,
            level: Some(100),
            class: None,
        };
        tab.update(cx, |tab, cx| {
            tab.adopt(&main, Queue::default(), cx);
            let server = None;
            tab.signed_in(ConnectionStatus::Online { server, player }, cx);
        });
        tab
    };
    let close = |tab: Entity<PlayerView>, cx: &mut gpui::VisualTestContext| {
        cx.update(|window, cx| {
            client.update(cx, |client, cx| {
                client.group.ended.clear();
                client.sessions.push(session(tab));
                client.close_session(0, window, cx);
                client.group.ended.get(&main.id()).cloned()
            })
        })
    };

    let tab = open(cx);
    tab.update(cx, |tab, cx| tab.load_script(hunt.clone(), true, cx));
    let checking = close(tab, cx);

    let tab = open(cx);
    tab.update(cx, |tab, cx| tab.load_script(hunt.clone(), true, cx));
    cx.run_until_parked();
    assert!(tab.read_with(cx, |tab, cx| tab.asking_inputs(cx)));
    let asking = close(tab, cx);

    let tab = open(cx);
    let earlier = tab.update(cx, |tab, cx| {
        let inputs = script_inputs::Supplied::Values(script_inputs::Values::new());
        let entry = hunt.clone();
        tab.automation
            .update_scripts(|scripts| scripts.safe_start_stop = true);
        tab.start_script(scripting::Launch { entry, inputs }, cx);
        tab.stop_script(cx);
        let earlier = tab.closed(cx);
        tab.request_start(cx);
        earlier
    });
    cx.run_until_parked();
    assert!(tab.read_with(cx, |tab, cx| tab.asking_inputs(cx)));
    let asking_again = close(tab, cx);

    assert_eq!(checking, None, "closed while it checked the inputs");
    assert_eq!(asking, None, "closed while it asked for the inputs");
    let stopped = earlier.as_ref().map(|script| &script.shown.phase);
    assert_eq!(stopped, Some(&ScriptPhase::Stopped));
    assert_eq!(asking_again, earlier, "closed while it asked again");
    std::fs::remove_dir_all(folder).unwrap();
}

#[gpui::test]
fn closing_a_tab_asks_first_exactly_while_a_run_is_live(cx: &mut gpui::TestAppContext) {
    use crate::{domain::player::Identity, scripting};

    cx.executor().allow_parking();
    let (client, cx) = client_window(cx);
    let folder = std::env::temp_dir().join(format!("mira-close-asks-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let (kills, forever) = (folder.join("kills.ts"), folder.join("forever.ts"));
    let inputs = r#"export const inputs = { kills: { type: "number", label: "Kills" } };"#;
    std::fs::write(&kills, inputs).unwrap();
    let never = "import { Effect } from \"effect\";\nexport default function* () {\n  yield* Effect.never;\n}\n";
    std::fs::write(&forever, never).unwrap();
    cx.update(|_, cx| {
        account_settings::init(folder.join("characters"), cx);
        script_inputs::init(folder.join("inputs.json"), cx);
        crate::packages::init_against(String::new(), folder.clone(), folder.clone(), cx);
    });
    let open = |name: &str, cx: &mut gpui::VisualTestContext| {
        let tab = cx.update(|window, cx| cx.new(|cx| PlayerView::detached(window, cx)));
        let account = Account {
            name: name.into(),
            username: name.into(),
            password: "hunter2".into(),
            server: None,
        };
        let player = Identity {
            name: name.into(),
            guild: None,
            level: Some(100),
            class: None,
        };
        tab.update(cx, |tab, cx| {
            tab.adopt(&account, Queue::default(), cx);
            let server = None;
            tab.signed_in(ConnectionStatus::Online { server, player }, cx);
            tab.automation.update_scripts(|scripts| {
                scripts.safe_start_stop = false;
                scripts.restart_after_reconnect = true;
            });
        });
        tab
    };
    let settle = |cx: &mut gpui::VisualTestContext, done: &dyn Fn(&App) -> bool| {
        for _ in 0..1000 {
            cx.run_until_parked();
            if cx.update(|_, cx| done(cx)) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        panic!("the tab never settled");
    };
    let asks = |tab: &Entity<PlayerView>, cx: &mut gpui::VisualTestContext| {
        let tab = tab.clone();
        cx.update(|window, cx| {
            client.update(cx, |client, cx| {
                client.closing = None;
                client.sessions.clear();
                let idle = cx.new(|cx| PlayerView::detached(window, cx));
                client.sessions.push(session(idle));
                let asked = tab.entity_id();
                client.sessions.push(session(tab));
                client.active = 0;
                client.request_close(vec![asked], window, cx);
                client.closing.as_ref().is_some_and(|closing| closing.open)
            })
        })
    };
    let launch = |entry: &PathBuf| scripting::Launch {
        entry: entry.clone(),
        inputs: script_inputs::Supplied::Values(script_inputs::Values::new()),
    };

    let asking = open("asking", cx);
    asking.update(cx, |tab, cx| tab.load_script(kills.clone(), true, cx));
    settle(cx, &|cx| asking.read(cx).asking_inputs(cx));
    assert!(!asks(&asking, cx), "a start that has not launched");

    let running = open("running", cx);
    running.update(cx, |tab, cx| tab.start_script(launch(&forever), cx));
    settle(cx, &|cx| running.read(cx).watched_run().is_some());
    assert!(asks(&running, cx), "a run");

    let stopping = open("stopping", cx);
    stopping.update(cx, |tab, cx| tab.start_script(launch(&forever), cx));
    settle(cx, &|cx| stopping.read(cx).watched_run().is_some());
    stopping.update(cx, |tab, cx| tab.stop_script(cx));
    assert!(asks(&stopping, cx), "a run that was told to stop");

    let held = open("held", cx);
    held.update(cx, |tab, cx| tab.start_script(launch(&forever), cx));
    settle(cx, &|cx| held.read(cx).watched_run().is_some());
    held.update(cx, |tab, cx| {
        tab.signed_in(ConnectionStatus::Disconnected(Relogin::Off), cx)
    });
    settle(cx, &|cx| {
        let lines = held.read(cx).script_log().read(cx).page(None).lines;
        lines
            .iter()
            .any(|line| line.text.contains("restarts after reconnecting"))
    });
    assert!(!asks(&held, cx), "a script waiting to restart");

    let second = open("second", cx);
    second.update(cx, |tab, cx| tab.start_script(launch(&forever), cx));
    settle(cx, &|cx| second.read(cx).watched_run().is_some());
    let several = [&running, &held, &second].map(|tab| tab.clone());
    cx.update(|window, cx| {
        client.update(cx, |client, cx| {
            client.closing = None;
            client.sessions = several.clone().map(session).into();
            let tabs = several.iter().map(Entity::entity_id).collect();
            client.request_close(tabs, window, cx);
            assert_eq!(client.sessions.len(), 3, "closed before asking");
            let Some(CloseTarget::Tabs { views, description }) =
                client.closing.as_ref().map(|closing| &closing.target)
            else {
                panic!("closing several tabs didn't ask");
            };
            assert_eq!(client.close_title(views, cx), "Close 3 tabs?");
            assert_eq!(
                description,
                "This stops 2 running scripts and logs out all accounts in these tabs."
            );
            client.confirm_close(window, cx);
        })
    });
    settle(cx, &|cx| client.read(cx).sessions.is_empty());
    assert!(client.read_with(cx, |client, _| client.sessions.is_empty()));

    for tab in [running, stopping, held, second] {
        tab.update(cx, |tab, cx| tab.stop_script(cx));
    }
    cx.run_until_parked();
    std::fs::remove_dir_all(folder).unwrap();
}

#[gpui::test]
async fn cmd_w_closes_an_empty_client(cx: &mut gpui::TestAppContext) {
    let folder = std::env::temp_dir().join(format!("mira-finished-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    cx.update(|cx| {
        mira_ui::init(cx);
        bind_keys(cx);
        crate::settings::init(folder.join("settings.json"), cx);
        init(
            folder.clone(),
            reqwest::header::HeaderValue::from_static("test"),
            Armies::new(folder.join("armies")),
            cx,
        );
    });
    let window = cx
        .update(|cx| Client::open(daily(), false, Attention::Front, cx))
        .await
        .unwrap();
    cx.simulate_keystrokes(window.into(), "cmd-w");
    assert!(!cx.windows().contains(&window.into()));
    assert!(cx.update(|cx| Client::clients(cx).is_empty()));
    std::fs::remove_dir_all(folder).unwrap();
}
