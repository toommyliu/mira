use std::{cell::RefCell, rc::Rc, sync::mpsc, time::SystemTime};

use futures::FutureExt as _;
use gpui::{TestAppContext, VisualTestContext};

use super::*;
use crate::{
    accounts::Draft,
    automation::packets::{self, Captured},
    bridge::{BridgeError, packets::Sender},
    domain::auth::Request as AuthRequest,
    fleet::{commands, view::FleetView},
    lite,
    ruffle::{self, Msg, view::ViewEvent},
    script_inputs::Supplied,
    scripting::Launch,
    session::{Command, Shutdown},
    tabs::{
        Runtime,
        access::{Rejected, TabCommand},
        jobs::{BatchMode, ResolvedStep},
        presence::{Login, TabSummaryChanged},
        queue::QueuedJobId,
        resume::{RestoredRow, RestoredWork, ResumeFile},
        setup::DispatchOutcome,
    },
    test_support::until,
    windows::{Mounted, NativeView, Outputs, TestMount},
    worker::Worker,
};

type Game = WindowHandle<Client>;
type Retreat = async_channel::Sender<Result<bool, BridgeError>>;

enum Inbox {
    Standard(mpsc::Receiver<Msg>),
    Lite(mpsc::Receiver<lite::Msg>),
}

struct Player {
    inbox: Inbox,
    window: gpui::AnyWindowHandle,
    _exit: tokio::sync::oneshot::Sender<anyhow::Result<Shutdown>>,
}

#[derive(Default)]
struct Players(Vec<Player>);

impl gpui::Global for Players {}

fn mount(mode: ClientMode, window: &Window, cx: &mut App) -> anyhow::Result<Mounted> {
    let (session, inbox, native, outputs) = match mode {
        ClientMode::Standard => {
            let (session, messages) = ruffle::Runtime::observed();
            (
                Runtime::Standard(session),
                Inbox::Standard(messages),
                Some(NativeView::detached()),
                Outputs::Standard(
                    async_channel::unbounded().1,
                    tokio::sync::watch::channel(None).1,
                ),
            )
        }
        ClientMode::Lite => {
            let (session, messages) = lite::Runtime::observed();
            (
                Runtime::Lite(session),
                Inbox::Lite(messages),
                None,
                Outputs::Lite(async_channel::unbounded().1),
            )
        }
    };
    let (exit, exited) = tokio::sync::oneshot::channel();
    cx.default_global::<Players>().0.push(Player {
        inbox,
        window: window.window_handle(),
        _exit: exit,
    });
    Ok(Mounted {
        session,
        native,
        worker: Task::ready(()).shared(),
        span: tracing::Span::none(),
        captured: packets::pending().1,
        exited,
        outputs,
    })
}

fn retreat(cx: &TestAppContext) -> Option<Retreat> {
    cx.read(|cx| match &cx.global::<Players>().0.last().unwrap().inbox {
        Inbox::Standard(rx) => rx.try_iter().find_map(|msg| match msg {
            Msg::Command(Command::Retreat(reply)) => Some(reply),
            _ => None,
        }),
        Inbox::Lite(rx) => rx.try_iter().find_map(|msg| match msg {
            lite::Msg::Command(Command::Retreat(reply)) => Some(reply),
            _ => None,
        }),
    })
}

fn mounts(cx: &TestAppContext) -> usize {
    cx.read(|cx| cx.global::<Players>().0.len())
}

fn setup(cx: &mut TestAppContext) -> (tempfile::TempDir, Game) {
    cx.executor().allow_parking();
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path();
    crate::accounts::write_accounts(folder, &["main", "alt", "third"]);
    cx.update(|cx| {
        mira_ui::init(cx);
        settings::init(folder.join("settings.json"), cx);
        settings::enable_lite_tabs(cx);
        script_inputs::init(folder.join("inputs"), cx);
        crate::packages::init_against(String::new(), folder.into(), folder.into(), cx);
        init(folder.into(), Armies::new(folder.join("armies")), cx);
        cx.set_global(TestMount(mount));
    });
    driver::open(Home::Shared, true, cx);
    let game = cx
        .read(|cx| Client::home_window(&Home::Shared, cx))
        .unwrap();
    (dir, game)
}

const DIRECTIONS: [(&str, ClientMode, ClientMode); 2] = [
    ("main", ClientMode::Standard, ClientMode::Lite),
    ("alt", ClientMode::Lite, ClientMode::Standard),
];

fn open(game: Game, name: &str, from: ClientMode, cx: &mut TestAppContext) -> Entity<PlayerView> {
    let account = account(name);
    cx.update(|cx| account_settings::change(&account.id(), cx, move |s| s.client_mode = from));
    cx.run_until_parked();
    let view = game
        .update(cx, |client, window, cx| {
            let view = client
                .open_session(Some(&account), Attention::Front, window, cx)
                .unwrap();
            view.update(cx, |view, cx| {
                assert_eq!(view.session.mode(), from);
                view.adopt(&account, Queue::default(), cx);
                view.use_account_settings(account.id(), cx);
            });
            view
        })
        .unwrap();
    cx.run_until_parked();
    view
}

fn switch(game: Game, view: &Entity<PlayerView>, to: ClientMode, cx: &mut TestAppContext) {
    game.update(cx, |client, _, cx| {
        client.request_switch(&[view.entity_id()], to, false, cx)
    })
    .unwrap();
    cx.run_until_parked();
}

fn stall(view: &Entity<PlayerView>, cx: &mut TestAppContext) -> mpsc::Sender<()> {
    let (resume, stalled) = mpsc::channel();
    view.update(cx, |view, cx| {
        let automation = view.automation.clone();
        let worker = Worker::spawn("player", move || {
            stalled.recv_timeout(Duration::from_secs(5)).unwrap();
            automation.set_online(true);
            automation.set_script_run(Some(Instant::now()));
            automation.update_spammer(|s| s.enabled = true);
        })
        .unwrap();
        view.worker = TabRegistry::track(worker, (), None, cx);
    });
    resume
}

fn assert_reopened(view: &Entity<PlayerView>, to: ClientMode, cx: &mut TestAppContext) {
    until(cx, |cx| view.read_with(cx, |view, _| !view.switching()));
    view.read_with(cx, |view, _| {
        assert_eq!(view.session.mode(), to);
        assert_eq!(view.native.is_some(), to == ClientMode::Standard);
        assert!(view.player_running());
    });
}

#[gpui::test]
fn switching_waits_for_the_worker_and_preserves_the_tab_and_logs(cx: &mut TestAppContext) {
    let (_dir, game) = setup(cx);
    for (name, from, to) in DIRECTIONS {
        let view = open(game, name, from, cx);
        let id = AccountId::of(name);
        let slot = game.read_with(cx, |client, _| client.active).unwrap();
        let (tab, log, packets, line, old) = view.update(cx, |view, cx| {
            view.automation.set_capture(true);
            view.automation.set_occluded(true);
            view.automation.set_unfocused(true);
            view.automation.update_game_settings(|s| s.anti_afk = true);
            view.automation
                .update_scripts(|s| s.safe_start_stop = false);
            let mut status = online_as(name);
            if let ConnectionStatus::Online { server, .. } = &mut status {
                *server = Some("Artix".into());
            }
            view.signed_in(status, cx);
            view.log_run(
                Path::new("hunt.ts"),
                crate::tabs::jobs::RunEvent::Started { place: None },
                cx,
            );
            view.packets.update(cx, |log, _| {
                log.extend([Captured::Packet {
                    at: SystemTime::UNIX_EPOCH,
                    from: Sender::Server,
                    text: "before".into(),
                }])
            });
            let line = view.packets.read(cx).line(0).unwrap().clone();
            (
                view.tab_id(),
                view.script_log.clone(),
                view.packets.clone(),
                line,
                view.session.exit().clone(),
            )
        });
        let resume = stall(&view, cx);
        let before = mounts(cx);
        switch(game, &view, to, cx);
        switch(game, &view, to, cx);
        assert_eq!(mounts(cx), before);
        assert!(old.stopped());
        view.read_with(cx, |view, cx| {
            assert!(view.switching());
            assert_eq!(view.summary(cx).login, Login::Switching);
            assert!(view.native.is_none());
            assert!(view.seat.viewer().get(name).is_none());
        });
        cx.update(|cx| {
            let mut draft = Draft::of(AccountsStore::read(cx).account(&id).unwrap());
            draft.password = "updated".into();
            draft.server = Some("Yorumi".into());
            AccountsStore::save_account(Some(&id), draft, cx).unwrap();
        });
        resume.send(()).unwrap();
        assert_reopened(&view, to, cx);
        assert_eq!(mounts(cx), before + 1);
        game.read_with(cx, |client, cx| {
            assert_eq!(client.active, slot);
            assert_eq!(client.sessions[slot].view, view);
            assert_eq!(client.sessions[slot].account(cx), Some(id.clone()));
            assert_eq!(account_settings::get(&id, cx).client_mode, to);
        })
        .unwrap();
        view.read_with(cx, |view, cx| {
            assert_eq!(view.tab_id(), tab);
            assert_eq!(view.script_log, log);
            assert_eq!(log.read(cx).page(None).lines[0].text, "hunt.ts started");
            assert_eq!(view.packets, packets);
            assert_eq!(packets.read(cx).line(0), Some(&line));
            assert!(view.automation.capturing());
            assert!(view.automation.game_settings().anti_afk);
            assert!(!view.automation.online());
            assert!(!view.automation.spammer().enabled);
            assert!(view.automation.watch_script_run().borrow().is_none());
            let player = cx.global::<Players>().0.last().unwrap();
            let mut logins = Vec::new();
            match &player.inbox {
                Inbox::Standard(rx) => {
                    let (mut resized, mut focused, mut throttled, mut fullscreen) =
                        (false, false, false, false);
                    for message in rx.try_iter() {
                        match message {
                            Msg::Resize(_, _) => resized = true,
                            Msg::View(ViewEvent::Focus(_)) => focused = true,
                            Msg::View(ViewEvent::Throttle(_)) => throttled = true,
                            Msg::FullScreen(_) => fullscreen = true,
                            Msg::Login(AuthRequest::SignIn {
                                credentials,
                                server,
                            }) => {
                                assert!(resized && focused && throttled && fullscreen);
                                logins.push((credentials.password, server));
                            }
                            _ => {}
                        }
                    }
                }
                Inbox::Lite(rx) => {
                    let presentation = *view.automation.watch_presentation().borrow();
                    assert!(!presentation.unfocused_tab && !presentation.occluded_window);
                    for message in rx.try_iter() {
                        if let lite::Msg::Login(AuthRequest::SignIn {
                            credentials,
                            server,
                        }) = message
                        {
                            logins.push((credentials.password, server));
                        }
                    }
                }
            }
            assert_eq!(logins, [("updated".to_string(), Some("Artix".to_string()))]);
        });
    }
}

fn hunt(dir: &Path) -> PathBuf {
    let file = dir.join("hunt.ts");
    std::fs::write(
        &file,
        r#"import { Script } from "mira";
export const inputs = { kills: { type: "number", label: "Kills" } };
export default function* () {
  yield* Script.status("Goal " + Script.inputs(inputs).kills);
  yield* Script.sleep("1 minute");
}"#,
    )
    .unwrap();
    file
}

#[gpui::test]
fn a_confirmed_switch_restarts_the_running_script_after_login(cx: &mut TestAppContext) {
    let (dir, game) = setup(cx);
    let file = hunt(dir.path());
    for (name, from, to) in DIRECTIONS {
        let view = open(game, name, from, cx);
        view.update(cx, |view, cx| {
            view.signed_in(online_as(name), cx);
            view.automation
                .update_scripts(|s| s.safe_start_stop = false);
            view.queue_script(file.clone(), kills(4), false, cx);
            view.queue_script("next.ts".into(), kills(8), false, cx);
            view.automation.update_scripts(|s| s.safe_start_stop = true);
        });
        let running = |cx: &mut TestAppContext| {
            view.read_with(cx, |view, _| {
                view.script_activity().as_deref() == Some("Goal 4")
            })
        };
        until(cx, running);
        let jobs = view.read_with(cx, |view, _| view.script.entries());
        let before = mounts(cx);
        switch(game, &view, to, cx);
        game.update(cx, |client, _, cx| {
            assert!(client.asking());
            client.dismiss_close(cx);
        })
        .unwrap();
        view.read_with(cx, |view, cx| {
            assert!(view.watched_run().is_some());
            assert!(!view.switching());
            assert_eq!(
                account_settings::get(&AccountId::of(name), cx).client_mode,
                from
            );
        });
        assert!(retreat(cx).is_none());
        switch(game, &view, to, cx);
        game.update(cx, Client::confirm_close).unwrap();
        let mut reply = None;
        until(cx, |cx| {
            reply = retreat(cx);
            reply.is_some()
        });
        assert_eq!(mounts(cx), before);
        assert!(view.read_with(cx, |view, _| view.player_running() && view.switching()));
        view.read_with(cx, |view, cx| {
            assert_eq!(view.summary(cx).login, Login::Switching);
        });
        reply.unwrap().try_send(Ok(true)).unwrap();
        assert_reopened(&view, to, cx);
        view.read_with(cx, |view, cx| {
            assert_eq!(view.summary(cx).login, Login::Loading(None));
            assert_eq!(view.script.entry(), Some(&file));
            assert!(!view.script.status().live);
            let lines = view.script_log.read(cx).page(None).lines;
            assert_eq!(
                lines
                    .iter()
                    .filter(|line| line.text == "hunt.ts stopped")
                    .count(),
                1
            );
        });
        view.update(cx, |view, cx| view.signed_in(online_as(name), cx));
        retreat(cx).unwrap().try_send(Ok(true)).unwrap();
        until(cx, running);
        view.read_with(cx, |view, _| assert_eq!(view.script.entries(), jobs));
    }
}

#[gpui::test]
fn switching_without_retreat_restarts_a_standalone_script_and_leaves_the_queue_paused(
    cx: &mut TestAppContext,
) {
    let (dir, game) = setup(cx);
    cx.update(|cx| settings::set_confirm_close(false, cx));
    let view = open(game, "main", ClientMode::Standard, cx);
    let launch = Launch {
        entry: hunt(dir.path()),
        inputs: Supplied::Values(kills(7)),
    };
    view.update(cx, |view, cx| {
        view.signed_in(online_as("main"), cx);
        view.automation
            .update_scripts(|s| s.safe_start_stop = false);
        view.start_script(launch, cx);
        view.edit_queue(cx, |queue| {
            queue.add("later.ts".into(), kills(8));
        });
    });
    let running = |cx: &mut TestAppContext| {
        view.read_with(cx, |view, _| {
            view.script_activity().as_deref() == Some("Goal 7")
        })
    };
    until(cx, running);
    switch(game, &view, ClientMode::Lite, cx);
    assert_reopened(&view, ClientMode::Lite, cx);
    view.update(cx, |view, cx| view.signed_in(online_as("main"), cx));
    until(cx, running);
    view.read_with(cx, |view, _| {
        assert!(!view.script.status().playing);
        let jobs = view.script.entries();
        assert_eq!(jobs.len(), 1);
        assert_eq!(jobs[0].script, Path::new("later.ts"));
        assert!(jobs[0].waiting());
    });
}

#[gpui::test]
fn switching_does_not_repeat_a_script_that_finished_before_the_tab_heard_back(
    cx: &mut TestAppContext,
) {
    let (dir, game) = setup(cx);
    let view = open(game, "main", ClientMode::Standard, cx);
    let file = dir.path().join("once.ts");
    std::fs::write(&file, "export default function* () {}").unwrap();
    game.update(cx, |client, _, cx| {
        view.update(cx, |view, cx| {
            view.signed_in(online_as("main"), cx);
            view.automation
                .update_scripts(|s| s.safe_start_stop = false);
            view.queue_script(file, Values::new(), false, cx);
        });
        let Inbox::Standard(rx) = &cx.global::<Players>().0.last().unwrap().inbox else {
            unreachable!()
        };
        loop {
            let msg = rx.recv_timeout(Duration::from_secs(5)).unwrap();
            if matches!(msg, Msg::Script(crate::scripting::ToPlayer::Ended(_))) {
                break;
            }
        }
        client.request_switch(&[view.entity_id()], ClientMode::Lite, true, cx);
    })
    .unwrap();
    assert_reopened(&view, ClientMode::Lite, cx);
    view.update(cx, |view, cx| {
        view.signed_in(online_as("main"), cx);
        assert!(!view.script.status().running);
    });
}

#[gpui::test]
fn switching_keeps_waiting_jobs_in_order_and_preserves_playback(cx: &mut TestAppContext) {
    let (_dir, game) = setup(cx);
    for ((name, from, to), playing) in DIRECTIONS.into_iter().zip([true, false]) {
        let view = open(game, name, from, cx);
        let first = view.update(cx, |view, cx| {
            view.queue_script("first.ts".into(), kills(4), false, cx);
            if !playing {
                view.edit_queue(cx, Queue::pause);
                view.signed_in(online_as(name), cx);
            }
            view.script.entries().remove(0)
        });
        let resume = stall(&view, cx);
        switch(game, &view, to, cx);
        if let Some(reply) = retreat(cx) {
            cx.update(|cx| {
                let tab = TabRegistry::find(view.read(cx).tab_id().number(), cx).unwrap();
                let enqueue = TabCommand::Enqueue("second.ts".into(), kills(8));
                assert!(tab.dispatch(enqueue, cx).is_ok());
            });
            reply.try_send(Ok(true)).unwrap();
        } else {
            view.update(cx, |view, cx| {
                view.edit_queue(cx, |queue| {
                    queue.add("second.ts".into(), kills(8));
                });
            });
        }
        resume.send(()).unwrap();
        assert_reopened(&view, to, cx);
        view.read_with(cx, |view, _| {
            let jobs = view.script.entries();
            assert_eq!(jobs.len(), 2);
            assert_eq!(jobs[0], first);
            assert_eq!(jobs[1].script, Path::new("second.ts"));
            assert_eq!(jobs[1].values.as_deref(), Some(&kills(8)));
            assert_eq!(view.script.status().playing, playing);
        });
    }
}

#[gpui::test]
async fn fleet_can_edit_the_waiting_queue_while_the_player_reopens(cx: &mut TestAppContext) {
    let (dir, game) = setup(cx);
    let view = open(game, "main", ClientMode::Standard, cx);
    let first = dir.path().join("first.ts");
    std::fs::write(&first, "export default function* () {}").unwrap();
    let restored = QueuedJobId::next();
    let number = view.update(cx, |view, cx| {
        view.restore_jobs(
            AccountId::of("main"),
            RestoredWork {
                current: None,
                playing: true,
                waiting: vec![RestoredRow {
                    id: restored,
                    script: first.clone(),
                    values: None,
                }],
            },
            cx,
        );
        view.tab_id().number()
    });
    let fleet = cx.update(FleetView::lease);
    let read = |cx: &TestAppContext| {
        fleet.read_with(cx, |fleet, _| {
            fleet
                .snapshot()
                .tabs
                .iter()
                .find(|tab| tab.id.number() == number)
                .unwrap()
                .clone()
        })
    };
    let resume = stall(&view, cx);
    switch(game, &view, ClientMode::Lite, cx);
    assert!(view.read_with(cx, |view, _| view.switching() && !view.player_running()));
    assert_eq!(read(cx).input_job, Some(restored));
    commands::run_script(
        commands::ScriptTarget::Tab(number),
        commands::RunMode::AnswerInputs(restored),
        commands::ScriptRef::Path(first),
        commands::RunInputs::Current,
        &mut cx.to_async(),
    )
    .await
    .unwrap();
    assert_eq!(read(cx).input_job, None);
    let dispatch =
        |command, cx: &mut App| TabRegistry::find(number, cx).unwrap().dispatch(command, cx);
    cx.update(|cx| {
        assert!(matches!(
            dispatch(TabCommand::Login, cx),
            Err(Rejected::Stopped)
        ));
        commands::pause_queue(number, cx).unwrap();
        assert!(dispatch(TabCommand::Enqueue("second.ts".into(), kills(8)), cx).is_ok());
    });
    let paused = read(cx);
    assert!(paused.queue_paused);
    assert_eq!(paused.status.script.waiting, 2);
    assert_eq!(paused.waiting_jobs[0].id, restored);
    let second = paused.waiting_jobs[1].id;
    cx.update(|cx| commands::move_queued(number, second, 0, cx).unwrap());
    assert_eq!(read(cx).waiting_jobs[0].id, second);
    cx.update(|cx| TabRegistry::stop_restored(&[restored].into(), cx));
    let remaining = read(cx);
    assert_eq!(remaining.waiting_jobs.len(), 1);
    assert_eq!(remaining.waiting_jobs[0].id, second);
    cx.update(|cx| commands::resume_queue(number, cx).unwrap());
    assert!(!read(cx).queue_paused);
    cx.update(|cx| commands::remove_queued(number, second, cx).unwrap());
    assert!(read(cx).waiting_jobs.is_empty());
    cx.update(|cx| assert!(dispatch(TabCommand::Enqueue("third.ts".into(), kills(1)), cx).is_ok()));
    assert_eq!(read(cx).waiting_jobs.len(), 1);
    cx.update(|cx| commands::clear_queue(number, cx).unwrap());
    assert!(read(cx).waiting_jobs.is_empty());
    resume.send(()).unwrap();
    assert_reopened(&view, ClientMode::Lite, cx);
    assert!(read(cx).waiting_jobs.is_empty());
}

#[gpui::test]
fn blank_tabs_and_repeated_requests_do_not_start_another_player(cx: &mut TestAppContext) {
    let (_dir, game) = setup(cx);
    let blank = cx.read(|cx| driver::tab(None, cx)).unwrap();
    switch(game, &blank, ClientMode::Lite, cx);
    assert_eq!(mounts(cx), 1);
    assert!(!blank.read_with(cx, |view, _| view.switching()));
    for (name, from, to) in DIRECTIONS {
        let view = open(game, name, from, cx);
        let before = mounts(cx);
        view.update(cx, |view, cx| view.signed_in(online_as(name), cx));
        switch(game, &view, from, cx);
        assert!(retreat(cx).is_none());
        switch(game, &view, to, cx);
        let reply = retreat(cx).unwrap();
        cx.update(|cx| {
            let tab = TabRegistry::find(view.read(cx).tab_id().number(), cx).unwrap();
            let select = TabCommand::SelectServer("Yorumi".into());
            assert!(tab.dispatch(select, cx).is_err());
        });
        view.update(cx, |view, cx| view.signed_in(online_as("other"), cx));
        switch(game, &view, to, cx);
        assert!(retreat(cx).is_none());
        assert_eq!(mounts(cx), before);
        reply.try_send(Ok(true)).unwrap();
        assert_reopened(&view, to, cx);
        assert_eq!(
            view.read_with(cx, |view, _| view.account_id()),
            Some(AccountId::of(name))
        );
        assert_eq!(mounts(cx), before + 1);
    }
}

#[gpui::test]
async fn closing_during_retreat_or_reopen_never_mounts_another_player(cx: &mut TestAppContext) {
    let (_dir, game) = setup(cx);
    for (name, from, to) in DIRECTIONS {
        for safe in [true, false] {
            let view = open(game, name, from, cx);
            let before = mounts(cx);
            view.update(cx, |view, cx| {
                view.signed_in(online_as(name), cx);
                view.automation.update_scripts(|s| s.safe_start_stop = safe);
            });
            let resume = stall(&view, cx);
            switch(game, &view, to, cx);
            let reply = retreat(cx);
            assert_eq!(reply.is_some(), safe);
            assert_eq!(view.read_with(cx, |view, _| view.player_running()), safe);
            game.update(cx, |client, window, cx| {
                client.close_tab(client.active, window, cx)
            })
            .unwrap();
            if let Some(reply) = reply {
                assert!(view.read_with(cx, |view, _| view.closing()));
                reply.try_send(Ok(true)).unwrap();
                cx.run_until_parked();
            }
            let worker = view.read_with(cx, |view, _| view.worker.clone());
            resume.send(()).unwrap();
            worker.await;
            cx.run_until_parked();
            assert_eq!(mounts(cx), before);
            assert!(!view.read_with(cx, |view, _| view.player_running() || view.switching()));
            assert_eq!(
                game.read_with(cx, |client, _| client.sessions.len())
                    .unwrap(),
                1
            );
        }
    }
}

#[gpui::test]
fn closing_a_tab_mid_switch_updates_its_status(cx: &mut TestAppContext) {
    let (_dir, game) = setup(cx);
    let view = open(game, "main", ClientMode::Standard, cx);
    view.update(cx, |view, cx| {
        view.signed_in(online_as("main"), cx);
        view.automation.update_scripts(|s| s.safe_start_stop = true);
    });
    let shown = Rc::new(RefCell::new(None));
    let _changes = cx.update(|cx| {
        let shown = shown.clone();
        cx.subscribe(&view, move |view, _: &TabSummaryChanged, cx| {
            shown.replace(Some(view.read(cx).summary(cx).login));
        })
    });
    switch(game, &view, ClientMode::Lite, cx);
    assert_eq!(shown.take(), Some(Login::Switching));
    game.update(cx, |client, window, cx| {
        client.close_tab(client.active, window, cx)
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(shown.take(), Some(Login::Online));
}

#[gpui::test]
fn a_tab_that_moves_while_the_player_stops_reopens_in_its_new_window(cx: &mut TestAppContext) {
    let (_dir, game) = setup(cx);
    for (name, from, to) in DIRECTIONS {
        let view = open(game, name, from, cx);
        let resume = stall(&view, cx);
        switch(game, &view, to, cx);
        game.update(cx, |client, _, cx| client.move_out(cx))
            .unwrap();
        cx.run_until_parked();
        let destination = view.read_with(cx, |view, _| view.window);
        assert_ne!(destination, game.into());
        resume.send(()).unwrap();
        assert_reopened(&view, to, cx);
        cx.read(|cx| {
            assert_eq!(cx.global::<Players>().0.last().unwrap().window, destination);
            assert_eq!(
                driver::tab(Some(&AccountId::of(name)), cx),
                Some(view.clone())
            );
        });
    }
}

#[gpui::test]
fn stopping_mid_switch_keeps_existing_and_later_jobs_paused_after_login(cx: &mut TestAppContext) {
    let (dir, game) = setup(cx);
    let view = open(game, "main", ClientMode::Standard, cx);
    let launch = Launch {
        entry: hunt(dir.path()),
        inputs: Supplied::Values(kills(3)),
    };
    view.update(cx, |view, cx| {
        view.signed_in(online_as("main"), cx);
        view.start_script(launch, cx);
    });
    switch(game, &view, ClientMode::Lite, cx);
    let reply = retreat(cx).unwrap();
    view.update(cx, |view, cx| {
        view.queue_script("first.ts".into(), kills(4), false, cx);
        assert_eq!(
            view.summary(cx).script.shown.as_ref().unwrap().phase,
            ScriptPhase::Held
        );
    });
    cx.update(|cx| {
        let number = view.read(cx).tab_id().number();
        for command in [
            TabCommand::Stop,
            TabCommand::Enqueue("second.ts".into(), kills(8)),
        ] {
            let tab = TabRegistry::find(number, cx).unwrap();
            assert!(tab.dispatch(command, cx).is_ok());
        }
    });
    reply.try_send(Ok(true)).unwrap();
    assert_reopened(&view, ClientMode::Lite, cx);
    view.update(cx, |view, cx| {
        view.signed_in(online_as("main"), cx);
        assert!(!view.script.status().running);
        assert!(!view.script.status().playing);
        assert_eq!(view.script.status().waiting, 2);
        let jobs = view.script.entries();
        assert_eq!(jobs[0].script, Path::new("first.ts"));
        assert_eq!(jobs[1].script, Path::new("second.ts"));
    });
}

#[gpui::test]
fn skipping_mid_switch_waits_for_login_to_start_the_next_job(cx: &mut TestAppContext) {
    let (_dir, game) = setup(cx);
    let view = open(game, "main", ClientMode::Standard, cx);
    let number = view.update(cx, |view, cx| {
        view.signed_in(online_as("main"), cx);
        view.queue_script("first.ts".into(), kills(4), false, cx);
        view.queue_script("second.ts".into(), kills(8), false, cx);
        view.tab_id().number()
    });
    switch(game, &view, ClientMode::Lite, cx);
    let reply = retreat(cx).unwrap();
    cx.update(|cx| commands::skip_current(number, cx).unwrap());
    assert!(retreat(cx).is_none());
    reply.try_send(Ok(true)).unwrap();
    assert_reopened(&view, ClientMode::Lite, cx);
    view.update(cx, |view, cx| {
        assert!(!view.script.status().running);
        view.signed_in(online_as("main"), cx);
        assert_eq!(
            view.script.entry().map(PathBuf::as_path),
            Some(Path::new("second.ts"))
        );
        assert!(view.script.status().running);
    });
}

#[gpui::test]
async fn fleet_reuses_the_switching_tab_and_each_held_job_runs_once(cx: &mut TestAppContext) {
    let (dir, game) = setup(cx);
    let [first, second] = ["first.ts", "second.ts"].map(|name| {
        let path = dir.path().join(name);
        std::fs::write(&path, "export default function* () {}").unwrap();
        path
    });
    for (name, from, to) in DIRECTIONS {
        let account = account(name);
        let id = account.id();
        let view = open(game, name, from, cx);
        let resume = stall(&view, cx);
        view.update(cx, |view, cx| view.signed_in(online_as(name), cx));
        switch(game, &view, to, cx);
        let reply = retreat(cx).unwrap();
        let before = mounts(cx);
        let launch = cx.update(|cx| commands::launch_account(&id, Attention::Front, cx).unwrap());
        assert_eq!(launch.await, DispatchOutcome::Reached);
        assert_eq!(cx.read(|cx| driver::tab(Some(&id), cx)), Some(view.clone()));
        assert!(!cx.read(|cx| driver::waiting(&id, cx)));
        game.update(cx, |client, window, cx| {
            client.run_script(
                &account,
                JobRequest {
                    script: first.clone(),
                    values: Values::new().into(),
                    preset: None,
                    replace: false,
                },
                Attention::Background,
                window,
                cx,
            );
        })
        .unwrap();
        reply.try_send(Ok(true)).unwrap();
        cx.run_until_parked();
        assert!(!view.read_with(cx, |view, _| view.player_running()));
        game.update(cx, |client, window, cx| {
            client.run_batch(
                &account,
                BatchMode::Enqueue,
                &[ResolvedStep {
                    script: second.clone(),
                    values: Values::new().into(),
                    preset: None,
                }],
                Attention::Background,
                window,
                cx,
            );
        })
        .unwrap();
        driver::next_login(cx);
        assert_eq!(mounts(cx), before);
        assert_eq!(cx.read(|cx| driver::tab(Some(&id), cx)), Some(view.clone()));
        resume.send(()).unwrap();
        assert_reopened(&view, to, cx);
        view.update(cx, |view, cx| {
            assert_eq!(view.script.status().waiting, 2);
            view.automation
                .update_scripts(|s| s.safe_start_stop = false);
            view.signed_in(online_as(name), cx);
        });
        until(cx, |cx| {
            view.read_with(cx, |view, _| !view.script.status().playing)
        });
        view.read_with(cx, |view, cx| {
            let started: Vec<_> = view
                .script_log
                .read(cx)
                .page(None)
                .lines
                .into_iter()
                .filter(|line| line.text.contains(" started"))
                .map(|line| line.text)
                .collect();
            assert_eq!(started.len(), 2);
            assert!(started[0].starts_with("first.ts started"));
            assert!(started[1].starts_with("second.ts started"));
            assert_eq!(view.script.status().waiting, 0);
        });
        assert_eq!(mounts(cx), before + 1);
    }
}

#[gpui::test]
fn a_failed_mount_keeps_the_account_and_held_queue(cx: &mut TestAppContext) {
    let (_dir, game) = setup(cx);
    for (name, from, to) in DIRECTIONS {
        let view = open(game, name, from, cx);
        let resume = stall(&view, cx);
        switch(game, &view, to, cx);
        view.update(cx, |view, cx| {
            view.queue_script("hunt.ts".into(), kills(4), false, cx)
        });
        cx.update(|cx| cx.set_global(TestMount(|_, _, _| anyhow::bail!("Player could not start"))));
        resume.send(()).unwrap();
        until(cx, |cx| view.read_with(cx, |view, _| !view.switching()));
        view.read_with(cx, |view, cx| {
            assert_eq!(
                view.summary(cx).login,
                Login::Broken("Close this tab and open a new one.".into())
            );
            assert_eq!(view.account_id(), Some(AccountId::of(name)));
            let jobs = view.script.entries();
            assert_eq!(jobs.len(), 1);
            assert_eq!(jobs[0].script, Path::new("hunt.ts"));
            assert_eq!(jobs[0].values.as_deref(), Some(&kills(4)));
            assert!(!view.script.status().playing);
        });
        cx.update(|cx| cx.set_global(TestMount(mount)));
        switch(game, &view, from, cx);
        assert_reopened(&view, from, cx);
        view.read_with(cx, |view, _| {
            assert_eq!(view.script.status().waiting, 1);
            assert!(!view.script.status().playing);
        });
    }
}

#[gpui::test]
fn removing_the_account_during_a_switch_prevents_a_new_mount(cx: &mut TestAppContext) {
    let (_dir, game) = setup(cx);
    let view = open(game, "main", ClientMode::Standard, cx);
    let before = mounts(cx);
    let resume = stall(&view, cx);
    switch(game, &view, ClientMode::Lite, cx);
    cx.update(|cx| AccountsStore::remove_account(&AccountId::of("main"), cx).unwrap());
    resume.send(()).unwrap();
    until(cx, |cx| view.read_with(cx, |view, _| !view.switching()));
    assert_eq!(mounts(cx), before);
    assert!(view.read_with(cx, |view, cx| matches!(
        view.summary(cx).login,
        Login::Broken(_)
    )));
}

#[gpui::test]
fn departure_timeout_lost_reply_and_player_failure_all_resume_the_switch(cx: &mut TestAppContext) {
    enum Exit {
        Timeout,
        Dropped,
        Failure,
    }

    let (_dir, game) = setup(cx);
    for (name, from, to) in DIRECTIONS {
        for reason in [Exit::Timeout, Exit::Dropped, Exit::Failure] {
            let view = open(game, name, from, cx);
            view.update(cx, |view, cx| view.signed_in(online_as(name), cx));
            switch(game, &view, to, cx);
            let before = mounts(cx);
            let reply = retreat(cx).unwrap();
            match reason {
                Exit::Timeout => cx.executor().advance_clock(Duration::from_secs(5)),
                Exit::Dropped => drop(reply),
                Exit::Failure => view.update(cx, |view, cx| {
                    view.player_failed("Player stopped".into(), cx)
                }),
            }
            assert_reopened(&view, to, cx);
            assert_eq!(mounts(cx), before + 1);
            game.update(cx, |client, window, cx| {
                client.close_session(client.active, window, cx)
            })
            .unwrap();
        }
    }
}

#[gpui::test]
fn switching_through_a_lite_worker_starts_login_and_joins_before_returning(
    cx: &mut TestAppContext,
) {
    let (_dir, game) = setup(cx);
    let view = open(game, "main", ClientMode::Standard, cx);
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}/game/", listener.local_addr().unwrap())
        .parse()
        .unwrap();
    game.update(cx, |client, _, cx| {
        client.resources.lite = std::sync::Arc::new(lite::Resources::for_server(base));
        cx.remove_global::<TestMount>();
    })
    .unwrap();
    VisualTestContext::from_window(game.into(), cx).dispatch_action(SwitchMode {
        view: view.entity_id(),
        to: ClientMode::Lite,
    });
    until(cx, |cx| {
        view.read_with(cx, |view, _| {
            matches!(
                view.login_status(),
                Ok(Some(ConnectionStatus::LoggingIn { .. }))
            )
        })
    });
    let worker = view.read_with(cx, |view, _| {
        assert_eq!(view.session.mode(), ClientMode::Lite);
        assert!(view.native.is_none());
        view.worker.clone()
    });
    cx.update(|cx| cx.set_global(TestMount(mount)));
    switch(game, &view, ClientMode::Standard, cx);
    assert_reopened(&view, ClientMode::Standard, cx);
    assert!(worker.peek().is_some());
}

#[gpui::test]
fn quitting_mid_switch_saves_current_and_waiting_jobs(cx: &mut TestAppContext) {
    cx.update(|cx| TabRegistry::on_quit(cx, || {}));
    let (dir, game) = setup(cx);
    cx.update(|cx| {
        settings::set_restart_scripts_at_launch(true, cx);
        TabRegistry::mark_resume_ready(cx);
    });
    for ((name, from, to), retreating) in DIRECTIONS.into_iter().zip([true, false]) {
        let view = open(game, name, from, cx);
        view.update(cx, |view, cx| {
            view.edit_queue(cx, |queue| {
                queue.add(format!("{name}.ts").into(), kills(4));
            });
            if retreating {
                view.signed_in(online_as(name), cx);
                view.queue_script("current.ts".into(), kills(2), true, cx);
            } else {
                view.worker = cx.spawn(async |_, _| std::future::pending().await).shared();
            }
        });
        switch(game, &view, to, cx);
        view.update(cx, |view, cx| {
            assert!(view.switching());
            assert_eq!(view.player_running(), retreating);
            view.queue_script("second.ts".into(), kills(8), false, cx);
        });
    }
    cx.quit();
    let saved = ResumeFile::claim(dir.path()).unwrap().unwrap();
    assert_eq!(saved.accounts.len(), 2);
    for plan in saved.accounts {
        assert!(plan.playing);
        if plan.account == AccountId::of("main") {
            let current = plan.current.unwrap();
            assert_eq!(current.script, Path::new("current.ts"));
            assert_eq!(current.values, kills(2));
            assert!(current.queued);
        } else {
            assert!(plan.current.is_none());
        }
        assert_eq!(plan.waiting.len(), 2);
        let first = format!("{}.ts", plan.account.as_str());
        assert_eq!(plan.waiting[0].script, Path::new(&first));
        assert_eq!(plan.waiting[0].values, Some(kills(4)));
        assert_eq!(plan.waiting[1].script, Path::new("second.ts"));
        assert_eq!(plan.waiting[1].values, Some(kills(8)));
    }
}

#[gpui::test]
async fn shutdown_cancels_the_pending_reopen_even_after_the_player_has_stopped(
    cx: &mut TestAppContext,
) {
    let (_dir, game) = setup(cx);
    for (name, from, to) in DIRECTIONS {
        let view = open(game, name, from, cx);
        let before = mounts(cx);
        let resume = stall(&view, cx);
        switch(game, &view, to, cx);
        let number = view.read_with(cx, |view, _| view.tab_id().number());
        let handle = cx.read(|cx| TabRegistry::find(number, cx).unwrap());
        let worker = view.update(cx, |view, _| {
            assert!(view.session.closing());
            view.shutdown();
            view.worker.clone()
        });
        cx.update(|cx| {
            assert!(matches!(
                handle.dispatch(TabCommand::PauseQueue, cx),
                Err(Rejected::Stopped)
            ));
            assert_eq!(
                commands::clear_queue(number, cx),
                Err(commands::TabRefusal::NotNow)
            );
        });
        resume.send(()).unwrap();
        worker.await;
        cx.run_until_parked();
        assert_eq!(mounts(cx), before);
        assert!(!view.read_with(cx, |view, _| view.switching()));
    }
}

#[gpui::test]
async fn switching_requires_saved_credentials_and_a_working_settings_folder(
    cx: &mut TestAppContext,
) {
    let (_dir, game) = setup(cx);
    let view = open(game, "main", ClientMode::Standard, cx);
    let id = AccountId::of("main");
    let before = mounts(cx);
    let pending = cx.update(|cx| {
        account_settings::rename(&AccountId::of("bad/name"), &id, cx);
        account_settings::pending_folders(cx).unwrap()
    });
    pending.await;
    assert!(cx.read(|cx| account_settings::move_failed(&id, cx)));
    switch(game, &view, ClientMode::Lite, cx);
    assert_eq!(mounts(cx), before);
    let missing = open(game, "unsaved", ClientMode::Standard, cx);
    switch(game, &missing, ClientMode::Lite, cx);
    assert_eq!(mounts(cx), before + 1);
}

#[gpui::test]
fn lite_shortcuts_leave_hidden_options_and_the_bank_alone(cx: &mut TestAppContext) {
    use crate::windows::game_bar::{
        GameOption, OpenBank, ToggleInterfaceRendering, ToggleMinimalRendering, ToggleOption,
    };

    let (_dir, game) = setup(cx);
    let view = open(game, "main", ClientMode::Lite, cx);
    let id = AccountId::of("main");
    view.update(cx, |view, _| {
        view.bar.located(Some(crate::domain::world::Arrival {
            location: crate::test_support::located("battleon"),
            identity: None,
            joined: true,
        }));
    });
    let mut window = VisualTestContext::from_window(game.into(), cx);
    window.update(|_, cx| cx.bind_keys([gpui::KeyBinding::new("cmd-b", OpenBank, None)]));
    let mut expected = cx.read(|cx| account_settings::get(&id, cx).options);
    for option in [
        GameOption::InfiniteRange,
        GameOption::EnemyMagnet,
        GameOption::HidePlayers,
        GameOption::SkipCutscenes,
        GameOption::Animations,
        GameOption::Collisions,
        GameOption::Ads,
    ] {
        window.dispatch_action(ToggleOption(option));
    }
    window.dispatch_action(ToggleMinimalRendering);
    window.dispatch_action(ToggleInterfaceRendering);
    window.simulate_keystrokes("cmd-b");
    window.dispatch_action(ToggleOption(GameOption::ProvokeCell));
    expected.game.provoke_cell = true;
    cx.run_until_parked();
    view.read_with(cx, |view, cx| {
        let Inbox::Lite(rx) = &cx.global::<Players>().0.last().unwrap().inbox else {
            unreachable!()
        };
        assert!(
            !rx.try_iter()
                .any(|msg| matches!(msg, lite::Msg::Command(_)))
        );
        assert_eq!(view.automation.game_settings(), expected.game);
        assert_eq!(account_settings::get(&id, cx).options, expected);
    });
}

#[gpui::test]
fn lite_canvas_signs_in_once_for_each_login_and_server_choice(cx: &mut TestAppContext) {
    let (_dir, game) = setup(cx);
    let view = open(game, "main", ClientMode::Lite, cx);
    let mut window = VisualTestContext::from_window(game.into(), cx);
    for (status, server) in [
        (ConnectionStatus::Disconnected(Relogin::Off), None),
        (ConnectionStatus::ChooseServer, Some("Yorumi")),
    ] {
        view.update(cx, |view, cx| {
            view.servers
                .write(cx, vec!["Artix".into(), "Yorumi".into()]);
            view.signed_in(status, cx);
        });
        cx.run_until_parked();
        let button = window.debug_bounds("panel-action").unwrap();
        window.simulate_click(button.center(), Modifiers::default());
        if server.is_some() {
            window.simulate_keystrokes("y enter");
        }
        cx.run_until_parked();
        cx.read(|cx| {
            let Inbox::Lite(rx) = &cx.global::<Players>().0.last().unwrap().inbox else {
                unreachable!()
            };
            let logins: Vec<_> = rx
                .try_iter()
                .filter_map(|msg| match msg {
                    lite::Msg::Login(AuthRequest::SignIn {
                        credentials,
                        server,
                    }) => Some((credentials.username, credentials.password, server)),
                    _ => None,
                })
                .collect();
            assert_eq!(
                logins,
                [("main".into(), "hunter2".into(), server.map(str::to_owned))]
            );
        });
    }
}

#[gpui::test]
fn disabling_lite_still_allows_switching_back_to_standard(cx: &mut TestAppContext) {
    let (_dir, game) = setup(cx);
    let view = open(game, "main", ClientMode::Lite, cx);
    view.update(cx, |view, cx| view.signed_in(online_as("main"), cx));
    cx.update(|cx| settings::set_lite_tabs(false, cx));
    cx.run_until_parked();
    let mut window = VisualTestContext::from_window(game.into(), cx);
    let button = window.debug_bounds("panel-action").unwrap();
    window.simulate_click(button.center(), Modifiers::default());
    cx.run_until_parked();
    assert!(window.debug_bounds("panel-action").is_none());
    retreat(cx).unwrap().try_send(Ok(true)).unwrap();
    assert_reopened(&view, ClientMode::Standard, cx);
    switch(game, &view, ClientMode::Lite, cx);
    assert!(!view.read_with(cx, |view, _| view.switching()));
    assert_eq!(
        view.read_with(cx, |view, _| view.session.mode()),
        ClientMode::Standard
    );
}

#[gpui::test]
fn a_disconnected_lite_tab_can_return_to_standard_after_disabling_lite(cx: &mut TestAppContext) {
    let (_dir, game) = setup(cx);
    let view = open(game, "main", ClientMode::Lite, cx);
    view.update(cx, |view, cx| {
        view.signed_in(ConnectionStatus::Disconnected(Relogin::Off), cx);
    });
    cx.update(|cx| settings::set_lite_tabs(false, cx));
    cx.run_until_parked();
    let mut window = VisualTestContext::from_window(game.into(), cx);
    window.simulate_accessibility_activation();
    let menu = open_tab_menu(game, 1, &mut window, cx);
    assert!(!menu.contains("Tab mode"));
    assert!(menu.contains("Switch to Standard"), "{menu}");
    window.simulate_keystrokes("s w i enter");
    assert_reopened(&view, ClientMode::Standard, cx);
    let menu = open_tab_menu(game, 1, &mut window, cx);
    assert!(menu.contains("Close tab"), "{menu}");
    assert!(!menu.contains("Tab mode"));
    assert!(!menu.contains("Switch to Standard"));
}

fn tab_center(game: Game, index: usize, cx: &TestAppContext) -> gpui::Point<Pixels> {
    game.read_with(cx, |client, _| {
        client.tab_scroll.bounds_for_item(index).unwrap().center()
    })
    .unwrap()
}

fn open_tab_menu(
    game: Game,
    index: usize,
    window: &mut VisualTestContext,
    cx: &mut TestAppContext,
) -> String {
    let at = tab_center(game, index, cx);
    window.simulate_mouse_down(at, MouseButton::Right, Modifiers::none());
    window.simulate_mouse_up(at, MouseButton::Right, Modifiers::none());
    crate::test_support::screen(window)
}

fn show_running_script(view: &Entity<PlayerView>, cx: &mut TestAppContext) {
    view.update(cx, |view, _| {
        view.script.jobs.publish_as(ScriptStatus::showing(
            "hunt.ts",
            ScriptPhase::Running,
            Some(Instant::now()),
        ));
    });
}

#[gpui::test]
fn picked_tabs_switch_only_the_accounts_that_need_the_chosen_mode(cx: &mut TestAppContext) {
    let (_dir, game) = setup(cx);
    let main = open(game, "main", ClientMode::Standard, cx);
    let alt = open(game, "alt", ClientMode::Lite, cx);
    let third = open(game, "third", ClientMode::Standard, cx);
    show_running_script(&alt, cx);
    let mut window = VisualTestContext::from_window(game.into(), cx);
    window.simulate_accessibility_activation();
    window.simulate_click(tab_center(game, 0, cx), Modifiers::shift());
    cx.run_until_parked();
    let menu = open_tab_menu(game, 1, &mut window, cx);
    assert!(menu.contains("Close 4 tabs"));
    assert!(menu.contains("Switch 1 tab to Standard"));
    assert!(menu.contains("Switch 2 tabs to Lite"));
    let before = mounts(cx);
    window.simulate_keystrokes("home down enter");
    assert_reopened(&main, ClientMode::Lite, cx);
    assert_reopened(&third, ClientMode::Lite, cx);
    assert_eq!(mounts(cx), before + 2);
    cx.update(|cx| {
        settings::set_lite_tabs(false, cx);
        settings::set_confirm_close(false, cx);
    });
    cx.run_until_parked();
    let menu = open_tab_menu(game, 2, &mut window, cx);
    assert!(menu.contains("Switch 3 tabs to Standard"));
    window.simulate_keystrokes("s w i enter");
    for view in [main, alt, third] {
        assert_reopened(&view, ClientMode::Standard, cx);
    }
    assert_eq!(mounts(cx), before + 5);
}

#[gpui::test]
fn picked_tabs_wait_for_one_confirmation_before_any_account_switches(cx: &mut TestAppContext) {
    let (_dir, game) = setup(cx);
    let main = open(game, "main", ClientMode::Standard, cx);
    let other = open(game, "third", ClientMode::Standard, cx);
    let alt = open(game, "alt", ClientMode::Standard, cx);
    show_running_script(&alt, cx);
    let mut window = VisualTestContext::from_window(game.into(), cx);
    window.simulate_accessibility_activation();
    window.simulate_click(tab_center(game, 1, cx), Modifiers::command());
    cx.run_until_parked();
    let before = mounts(cx);
    for cancel in [true, false] {
        let menu = open_tab_menu(game, 1, &mut window, cx);
        assert!(menu.contains("Switch 2 tabs to Lite"));
        window.simulate_keystrokes("s w i enter");
        let dialog = crate::test_support::screen(&mut window);
        assert!(dialog.contains("Switch 2 tabs to Lite?"));
        assert_eq!(mounts(cx), before);
        for name in ["main", "alt"] {
            assert_eq!(
                cx.read(|cx| account_settings::client_mode(&AccountId::of(name), cx)),
                ClientMode::Standard
            );
        }
        if cancel {
            window.simulate_keystrokes("escape");
            cx.executor().advance_clock(mira_ui::motion::LEAVE);
            window.update(|window, cx| window.simulate_next_frame(cx));
        }
    }
    crate::test_support::press(&mut window, "tab enter");
    assert_reopened(&main, ClientMode::Lite, cx);
    assert_reopened(&alt, ClientMode::Lite, cx);
    assert_eq!(mounts(cx), before + 2);
    assert_eq!(
        other.read_with(cx, |view, _| view.session.mode()),
        ClientMode::Standard
    );
    for name in ["main", "alt"] {
        assert_eq!(
            cx.read(|cx| account_settings::client_mode(&AccountId::of(name), cx)),
            ClientMode::Lite
        );
    }
}

#[gpui::test]
fn only_a_saved_tab_offers_a_mode_menu_and_selecting_it_switches_in_place(cx: &mut TestAppContext) {
    let (_dir, game) = setup(cx);
    let view = open(game, "main", ClientMode::Lite, cx);
    let mut window = VisualTestContext::from_window(game.into(), cx);
    window.simulate_accessibility_activation();
    for (index, saved) in [(0, false), (1, true)] {
        let menu = open_tab_menu(game, index, &mut window, cx);
        assert!(menu.contains("Close tab"), "{menu}");
        assert_eq!(menu.contains("Tab mode"), saved);
        if !saved {
            window.simulate_keystrokes("escape");
        }
    }
    window.simulate_keystrokes("t a b right home enter");
    assert_reopened(&view, ClientMode::Standard, cx);
    assert_eq!(
        cx.read(|cx| account_settings::get(&AccountId::of("main"), cx).client_mode),
        ClientMode::Standard
    );
}

#[gpui::test]
fn registry_updates_skip_player_redraws_while_updating_open_tools(cx: &mut TestAppContext) {
    use crate::{
        automation::quests::Registered,
        domain::inventory::ItemQuery,
        windows::{environment::Environment, loader_grabber::LoaderGrabber, single_window::shown},
    };

    let (_dir, game) = setup(cx);
    let view = open(game, "main", ClientMode::Lite, cx);
    cx.update(|cx| {
        let client = game.entity(cx).unwrap();
        Tool::Environment.open(client.clone(), ToolTarget::Selected, cx);
        Tool::LoaderGrabber.open(client, ToolTarget::Selected, cx);
    });
    cx.run_until_parked();
    let environment = cx.update(|cx| shown::<Environment>(cx).unwrap());
    let grabber = cx.update(|cx| shown::<LoaderGrabber>(cx).unwrap());
    let grabber_notifications = Rc::new(std::cell::Cell::new(0usize));
    let _observer = cx.update(|cx| {
        let grabber_count = grabber_notifications.clone();
        cx.observe(&grabber.entity(cx).unwrap(), move |_, _| {
            grabber_count.set(grabber_count.get() + 1)
        })
    });
    let mut env_window = VisualTestContext::from_window(environment.into(), cx);
    env_window.simulate_accessibility_activation();
    let before_env = crate::test_support::screen(&mut env_window);
    assert!(!before_env.contains("Dark Crystal Shard"));
    assert!(!before_env.contains("4570"));
    assert!(!before_env.contains("XP Boost"));
    cx.run_until_parked();

    let before_renders = game.update(cx, |client, _, _| client.renders).unwrap();
    grabber_notifications.set(0);

    let automation = view.read_with(cx, |view, _| view.automation.clone());
    automation.update_drops(|state| {
        state
            .items
            .push(ItemQuery::Name("Dark Crystal Shard".into()));
    });
    cx.run_until_parked();
    automation.update_quests(|state| {
        state.register([Registered {
            quest_id: 4570,
            reward_item_id: None,
        }]);
    });
    cx.run_until_parked();
    automation.update_boosts(|state| {
        state.items.push(ItemQuery::Name("XP Boost".into()));
    });
    cx.run_until_parked();

    assert_eq!(
        game.update(cx, |client, _, _| client.renders).unwrap(),
        before_renders
    );
    assert_eq!(grabber_notifications.get(), 2);
    let shown_env = crate::test_support::screen(&mut env_window);
    assert!(shown_env.contains("Dark Crystal Shard"), "{shown_env}");
    assert!(shown_env.contains("4570"), "{shown_env}");
    assert!(shown_env.contains("XP Boost"), "{shown_env}");
}

#[gpui::test]
fn game_settings_redraw_lite_tab_only_while_options_open(cx: &mut TestAppContext) {
    use crate::{
        automation::game_settings::RenderingMode,
        domain::world::{Arrival, Location},
        windows::game_bar::ToggleOptionsMenu,
    };

    let (_dir, game) = setup(cx);
    let view = open(game, "main", ClientMode::Lite, cx);
    let mut window = VisualTestContext::from_window(game.into(), cx);
    window.simulate_accessibility_activation();
    view.update(&mut window, |view, cx| {
        view.bar.located(Some(Arrival {
            location: Location {
                map: "battleon".into(),
                room: Some(1),
                house: None,
                cell: "Enter".into(),
                pad: "Spawn".into(),
            },
            joined: true,
            identity: None,
        }));
        cx.notify();
    });
    window.run_until_parked();

    let automation = view.read_with(&window, |view, _| view.automation.clone());
    let before_renders = game
        .update(&mut window, |client, _, _| client.renders)
        .unwrap();

    view.update(&mut window, |view, cx| {
        view.change_game_settings(|s| s.walk_speed = 14, cx);
    });
    window.run_until_parked();
    assert_eq!(
        game.update(&mut window, |client, _, _| client.renders)
            .unwrap(),
        before_renders
    );

    automation.update_game_settings(|s| {
        s.provoke_cell = true;
        s.walk_speed = 16;
        s.rendering.set(RenderingMode::Minimal);
    });
    window.run_until_parked();
    assert_eq!(
        game.update(&mut window, |client, _, _| client.renders)
            .unwrap(),
        before_renders
    );

    window.update(|window, cx| {
        window.focus(&view.focus_handle(cx), cx);
        window.dispatch_action(Box::new(ToggleOptionsMenu), cx);
    });
    window.run_until_parked();
    assert!(window.debug_bounds("options-form").is_some());
    let opened = crate::test_support::screen(&mut window);
    assert!(opened.contains("\"16\""), "{opened}");
    assert!(!opened.contains("\"20\""), "{opened}");

    automation.update_game_settings(|s| {
        s.provoke_cell = false;
        s.walk_speed = 20;
    });
    let updated = crate::test_support::screen(&mut window);
    assert!(updated.contains("\"20\""), "{updated}");

    window.update(|window, cx| {
        window.focus(&view.focus_handle(cx), cx);
        window.dispatch_action(Box::new(ToggleOptionsMenu), cx);
    });
    window.run_until_parked();
    assert!(window.debug_bounds("options-form").is_none());

    let after_close = game
        .update(&mut window, |client, _, _| client.renders)
        .unwrap();
    automation.update_game_settings(|s| s.walk_speed = 24);
    window.run_until_parked();
    assert_eq!(
        game.update(&mut window, |client, _, _| client.renders)
            .unwrap(),
        after_close
    );
}

#[gpui::test]
fn auto_relogin_redraws_only_for_selected_toggle_or_open_popover(cx: &mut TestAppContext) {
    use crate::windows::game_bar::ToggleOptionsMenu;

    let (_dir, game) = setup(cx);
    let background = open(game, "alt", ClientMode::Lite, cx);
    let selected = open(game, "main", ClientMode::Lite, cx);
    let mut window = VisualTestContext::from_window(game.into(), cx);
    window.simulate_accessibility_activation();
    window.run_until_parked();

    let bg_automation = background.read_with(&window, |view, _| view.automation.clone());
    let fg_automation = selected.read_with(&window, |view, _| view.automation.clone());

    let before_bg = game
        .update(&mut window, |client, _, _| client.renders)
        .unwrap();
    bg_automation.update_auto_relogin(|s| {
        s.enabled = true;
        s.server = Some("Twilly".into());
    });
    window.run_until_parked();
    assert_eq!(
        game.update(&mut window, |client, _, _| client.renders)
            .unwrap(),
        before_bg
    );

    let before_enable = game
        .update(&mut window, |client, _, _| client.renders)
        .unwrap();
    fg_automation.update_auto_relogin(|s| s.enabled = true);
    let enabled = crate::test_support::screen(&mut window);
    assert!(
        game.update(&mut window, |client, _, _| client.renders)
            .unwrap()
            > before_enable
    );
    assert!(enabled.contains("Auto-relogin, on"), "{enabled}");

    let before_fields = game
        .update(&mut window, |client, _, _| client.renders)
        .unwrap();
    fg_automation.update_auto_relogin(|s| {
        s.server = Some("Gravelyn".into());
        s.delay_seconds = 17;
        s.retries = 9;
    });
    window.run_until_parked();
    assert_eq!(
        game.update(&mut window, |client, _, _| client.renders)
            .unwrap(),
        before_fields
    );

    fg_automation.update_auto_relogin(|s| s.enabled = false);
    window.update(|window, _| window.refresh());
    let briefly_off = window
        .update(|window, _| window.debug_a11y_tree_json())
        .unwrap();
    assert!(briefly_off.contains("Auto-relogin, off"), "{briefly_off}");
    fg_automation.update_auto_relogin(|s| s.enabled = true);
    let recovered = crate::test_support::screen(&mut window);
    assert!(recovered.contains("Auto-relogin, on"), "{recovered}");

    window.update(|window, cx| {
        window.focus(&selected.focus_handle(cx), cx);
        window.dispatch_action(Box::new(ToggleOptionsMenu), cx);
    });
    window.run_until_parked();
    window.simulate_keystrokes("right");
    let opened = crate::test_support::screen(&mut window);
    assert!(opened.contains("Gravelyn"), "{opened}");
    assert!(!opened.contains("Yorumi"), "{opened}");

    fg_automation.update_auto_relogin(|s| s.server = Some("Yorumi".into()));
    let updated = crate::test_support::screen(&mut window);
    assert!(updated.contains("Yorumi"), "{updated}");

    window.simulate_keystrokes("escape");
    window.run_until_parked();
    let after_close = game
        .update(&mut window, |client, _, _| client.renders)
        .unwrap();
    fg_automation.update_auto_relogin(|s| s.server = Some("Artix".into()));
    window.run_until_parked();
    assert_eq!(
        game.update(&mut window, |client, _, _| client.renders)
            .unwrap(),
        after_close
    );

    let bg_id = background.entity_id();
    game.update(&mut window, |client, window, cx| {
        let index = client
            .sessions
            .iter()
            .position(|tab| tab.view.entity_id() == bg_id)
            .unwrap();
        client.select(index, window, cx);
    })
    .unwrap();
    let switched = crate::test_support::screen(&mut window);
    assert!(switched.contains("Auto-relogin, on"), "{switched}");

    game.update(&mut window, |client, window, cx| {
        client.toggle_grid(window, cx);
    })
    .unwrap();
    window.run_until_parked();
    let before_grid_unselected = game
        .update(&mut window, |client, _, _| client.renders)
        .unwrap();
    fg_automation.update_auto_relogin(|s| s.enabled = false);
    window.run_until_parked();
    assert_eq!(
        game.update(&mut window, |client, _, _| client.renders)
            .unwrap(),
        before_grid_unselected
    );

    let before_grid_selected = game
        .update(&mut window, |client, _, _| client.renders)
        .unwrap();
    bg_automation.update_auto_relogin(|s| s.enabled = false);
    let grid_off = crate::test_support::screen(&mut window);
    assert!(
        game.update(&mut window, |client, _, _| client.renders)
            .unwrap()
            > before_grid_selected
    );
    assert!(grid_off.contains("Auto-relogin, off"), "{grid_off}");
}
