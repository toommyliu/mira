use super::*;
use crate::{scripting::RunTerminal, tabs::resume::SavedPlan};

fn main() -> AccountId {
    AccountId::of("main")
}

fn ended(outcome: Outcome, shutdown: bool) -> Terminal {
    let terminal = Terminal::default();
    terminal.set(RunTerminal { outcome, shutdown }).unwrap();
    terminal
}

fn shut_down() -> Terminal {
    ended(Outcome::Stopped, true)
}

fn failed() -> Outcome {
    Outcome::Failed {
        message: "broken".into(),
        stack: None,
    }
}

fn job(script: &str, count: u32, queued: bool) -> SavedCurrentJob {
    SavedCurrentJob {
        script: script.into(),
        values: kills(count),
        queued,
    }
}

fn row(script: &str, count: u32) -> SavedQueuedJob {
    SavedQueuedJob {
        script: script.into(),
        values: Some(kills(count)),
    }
}

fn plan(
    current: Option<SavedCurrentJob>,
    playing: bool,
    waiting: Vec<SavedQueuedJob>,
) -> SavedPlan {
    SavedPlan {
        account: main(),
        current,
        playing,
        waiting,
    }
}

fn run_kills(script: &str, count: u32) -> JobEvent<u32> {
    JobEvent::Run(Launch {
        entry: script.into(),
        inputs: Supplied::Values(kills(count)),
    })
}

impl Scene {
    fn list(&mut self, rows: &[(&str, u32)], play: bool) {
        self.edit(|queue| {
            for (script, count) in rows {
                queue.add(script.into(), kills(*count));
            }
            if play {
                queue.play();
            }
        });
    }

    fn quit(&self, terminal: Terminal) -> Option<SavedPlan> {
        self.jobs.capture(&main(), |_| terminal)?.settle(main())
    }

    fn restore(&mut self, plan: SavedPlan) -> Vec<QueuedJobId> {
        let work = RestoredWork::from(plan);
        let ids = work.jobs().map(|(id, _)| id).collect();
        let effects = self.jobs.restore(main(), work, &self.tab);
        self.carry_out(effects);
        ids
    }

    fn stop_restored(&mut self, ids: &[QueuedJobId]) {
        let ids = ids.iter().copied().collect();
        let effects = self.jobs.stop_restored(&ids, &self.tab);
        self.carry_out(effects);
    }
}

#[test]
fn a_running_job_restarts_only_when_the_quit_ended_it() {
    let mut tab = Scene::online("main");
    tab.list(&[("farm.ts", 20), ("farm.ts", 50), ("boss.ts", 1)], true);
    let rest = || vec![row("farm.ts", 50), row("boss.ts", 1)];
    assert_eq!(
        tab.quit(shut_down()),
        Some(plan(Some(job("farm.ts", 20, true)), true, rest()))
    );
    for finished in [
        ended(Outcome::Completed, true),
        ended(failed(), true),
        ended(Outcome::Killed(Limit::Turn), true),
        ended(Outcome::Killed(Limit::Memory), false),
        ended(
            Outcome::Exited {
                logout: false,
                close_tab: false,
            },
            true,
        ),
        ended(Outcome::Stopped, false),
    ] {
        assert_eq!(tab.quit(finished), Some(plan(None, true, rest())));
    }
    for (logout, close_tab) in [(true, false), (false, true), (true, true)] {
        let exited = Outcome::Exited { logout, close_tab };
        assert_eq!(tab.quit(ended(exited, true)), None);
    }
    assert_eq!(tab.quit(Terminal::default()), None);
}

#[test]
fn quitting_mid_switch_restarts_only_a_script_the_switch_interrupted() {
    for (outcome, current) in [
        (Outcome::Completed, None),
        (Outcome::Stopped, Some(job("farm.ts", 20, true))),
    ] {
        let mut tab = Scene::online("main");
        tab.list(&[("farm.ts", 20), ("boss.ts", 1)], true);
        let terminal = Terminal::default();
        let held = tab.jobs.take_for_switch(|_| terminal.clone());
        let work = held.capture(&main(), |_| terminal.clone()).unwrap();
        terminal
            .set(RunTerminal {
                outcome,
                shutdown: false,
            })
            .unwrap();
        assert_eq!(
            work.settle(main()),
            Some(plan(current, true, vec![row("boss.ts", 1)]))
        );
    }
}

#[test]
fn a_standalone_run_stays_standalone_and_leaves_nothing_once_it_ends() {
    let mut tab = Scene::online("main");
    tab.send(run_kills("hunt.ts", 3));
    assert_eq!(
        tab.quit(shut_down()),
        Some(plan(Some(job("hunt.ts", 3, false)), false, Vec::new()))
    );
    assert_eq!(tab.quit(ended(Outcome::Completed, true)), None);
}

#[test]
fn a_paused_queue_is_kept_only_behind_a_script_that_restarts() {
    let mut tab = Scene::online("main");
    tab.list(&[("farm.ts", 50)], false);
    assert_eq!(tab.quit(shut_down()), None);
    tab.send(run_kills("hunt.ts", 3));
    assert_eq!(
        tab.quit(shut_down()),
        Some(plan(
            Some(job("hunt.ts", 3, false)),
            false,
            vec![row("farm.ts", 50)]
        ))
    );
    assert_eq!(tab.quit(ended(Outcome::Completed, true)), None);
}

#[test]
fn a_job_restarts_once_its_inputs_are_confirmed() {
    let mut tab = Scene::online("main");
    tab.send(load("hunt.ts", true));
    assert_eq!(tab.quit(shut_down()), None, "still checking its inputs");
    tab.answer_check(None);
    assert_eq!(tab.quit(shut_down()), None, "asking for its inputs");

    tab.tab.safe = true;
    tab.send(run_kills("hunt.ts", 3));
    assert!(tab.launches.is_empty(), "walking somewhere safe first");
    assert_eq!(
        tab.quit(Terminal::default()),
        Some(plan(Some(job("hunt.ts", 3, false)), false, Vec::new()))
    );
}

#[test]
fn a_run_without_readable_inputs_leaves_only_its_queue() {
    let mut tab = Scene::online("main");
    tab.send(JobEvent::Run(Launch {
        entry: "hunt.ts".into(),
        inputs: Supplied::StoreUnreadable,
    }));
    assert_eq!(tab.quit(shut_down()), None);
    tab.list(&[("farm.ts", 50)], true);
    assert_eq!(
        tab.quit(shut_down()),
        Some(plan(None, true, vec![row("farm.ts", 50)]))
    );
}

#[test]
fn a_job_waiting_to_reconnect_restarts() {
    let mut tab = Scene::online("main");
    tab.send(run_kills("hunt.ts", 3));
    let restarts = Some(plan(Some(job("hunt.ts", 3, false)), false, Vec::new()));
    tab.lose_connection();
    assert_eq!(tab.quit(ended(Outcome::Stopped, false)), restarts);
    assert_eq!(tab.quit(shut_down()), restarts);
    assert_eq!(tab.quit(ended(failed(), false)), None);
    let logout = Outcome::Exited {
        logout: true,
        close_tab: false,
    };
    assert_eq!(tab.quit(ended(logout, false)), None);
    tab.end(Outcome::Stopped);
    assert_eq!(tab.rows(), Vec::<String>::new());
    assert_eq!(tab.quit(Terminal::default()), restarts);
}

#[test]
fn quitting_before_reconnect_keeps_the_schedule_ahead_of_the_old_queue() {
    let mut tab = Scene::online("main");
    tab.list(&[("farm.ts", 20), ("later.ts", 50)], true);
    tab.lose_connection();
    tab.daily(&[("daily.ts", 1)]);
    let expected = Some(plan(
        None,
        true,
        vec![row("daily.ts", 1), row("later.ts", 50)],
    ));
    assert_eq!(tab.quit(ended(Outcome::Stopped, false)), expected);
    tab.end(Outcome::Stopped);
    assert_eq!(tab.quit(Terminal::default()), expected);
}

#[test]
fn quitting_before_reconnect_keeps_an_interrupted_scheduled_step() {
    let mut tab = Scene::online("main");
    tab.run("farm.ts");
    tab.daily(&[("daily.ts", 1), ("boss.ts", 2)]);
    tab.end(Outcome::Stopped);
    tab.lose_connection();
    tab.end(Outcome::Stopped);
    assert_eq!(
        tab.quit(Terminal::default()),
        Some(plan(
            Some(job("daily.ts", 1, true)),
            true,
            vec![row("boss.ts", 2)]
        ))
    );
}

#[test]
fn quitting_during_sign_in_keeps_pending_schedules_ahead_of_restored_work() {
    let restored = RestoredWork::from(plan(
        Some(job("farm.ts", 20, true)),
        true,
        vec![row("later.ts", 50)],
    ));
    let scheduled = |script: &str| {
        let step = ResolvedStep {
            script: script.into(),
            values: kills(1).into(),
            preset: None,
        };
        Queue::of_steps(BatchMode::Interrupt, &[step]).capture()
    };
    let captured = restored
        .capture()
        .followed_by(scheduled("daily.ts"))
        .followed_by(scheduled("boss.ts"));
    let mut relaunched = Scene::online("main");
    relaunched.restore(captured.settle(main()).unwrap());
    assert_eq!(
        relaunched.rows(),
        ["daily.ts running", "boss.ts waiting", "later.ts waiting"]
    );
}

#[test]
fn a_job_the_watchdog_is_restarting_restarts() {
    let mut tab = Scene::online("main");
    tab.send(run_kills("hunt.ts", 3));
    tab.watchdog(WatchdogAction::Relogin);
    let restarts = Some(plan(Some(job("hunt.ts", 3, false)), false, Vec::new()));
    assert_eq!(tab.quit(ended(Outcome::Stopped, false)), restarts);
    tab.end(Outcome::Stopped);
    assert_eq!(tab.quit(Terminal::default()), restarts);
}

#[test]
fn a_skipped_job_is_dropped_and_the_queue_continues() {
    let mut tab = Scene::online("main");
    tab.list(&[("farm.ts", 20), ("farm.ts", 50)], true);
    tab.send(JobEvent::Skip);
    assert_eq!(
        tab.quit(shut_down()),
        Some(plan(None, true, vec![row("farm.ts", 50)]))
    );
}

#[test]
fn a_replacement_restarts_only_with_confirmed_inputs() {
    let mut tab = Scene::online("main");
    tab.list(&[("farm.ts", 20), ("farm.ts", 50)], true);
    tab.send(load("boss.ts", true));
    assert_eq!(tab.quit(shut_down()), None);

    tab.send(JobEvent::Replace(Launch {
        entry: "boss.ts".into(),
        inputs: Supplied::Values(kills(1)),
    }));
    assert_eq!(
        tab.quit(shut_down()),
        Some(plan(
            Some(job("boss.ts", 1, false)),
            false,
            vec![row("farm.ts", 50)]
        ))
    );
    let logout = Outcome::Exited {
        logout: true,
        close_tab: false,
    };
    assert_eq!(tab.quit(ended(logout, false)), None);
}

#[test]
fn stopped_closing_failed_and_mismatched_tabs_are_left_out() {
    let playing = || {
        let mut tab = Scene::online("main");
        tab.list(&[("farm.ts", 20), ("farm.ts", 50)], true);
        tab
    };
    let mut stopped = playing();
    stopped.send(JobEvent::Stop);
    assert_eq!(stopped.quit(shut_down()), None);
    let mut closing = playing();
    closing.send(JobEvent::Close);
    assert_eq!(closing.quit(shut_down()), None);
    let mut broken = playing();
    broken.jobs.disable();
    assert_eq!(broken.quit(shut_down()), None);
    let mut mismatched = playing();
    mismatched.send(JobEvent::Identified(AccountId::of("alt")));
    assert_eq!(mismatched.quit(shut_down()), None);
    mismatched.send(JobEvent::Identified(main()));
    assert_eq!(mismatched.quit(shut_down()), None);
    assert_eq!(Scene::online("main").quit(shut_down()), None);
}

#[test]
fn a_restored_plan_waits_for_its_character_and_keeps_every_row() {
    let mut tab = Scene::offline();
    let saved = plan(
        Some(job("farm.ts", 20, true)),
        true,
        vec![
            row("farm.ts", 50),
            SavedQueuedJob {
                script: "boss.ts".into(),
                values: None,
            },
            row("daily.ts", 1),
        ],
    );
    tab.restore(saved.clone());
    assert!(tab.launches.is_empty());
    assert_eq!(tab.quit(Terminal::default()), Some(saved));
    assert_eq!(
        tab.rows(),
        [
            "farm.ts held",
            "farm.ts waiting",
            "boss.ts waiting",
            "daily.ts waiting"
        ]
    );

    tab.come_online("main");
    assert_eq!(tab.ran(), [("farm.ts", Supplied::Values(kills(20)))]);
    tab.end(Outcome::Completed);
    assert_eq!(tab.ran()[1], ("farm.ts", Supplied::Values(kills(50))));
    tab.end(Outcome::Completed);
    assert_eq!(tab.ran().len(), 2, "the row without inputs waits");
    let stuck = tab.quit(shut_down()).unwrap();
    assert_eq!((stuck.playing, stuck.waiting.len()), (true, 2));
    assert_eq!(stuck.waiting[0].values, None);

    let blocked = tab.jobs.queue.waiting[0].id;
    tab.edit(|queue| queue.remove(blocked));
    assert_eq!(tab.ran()[2], ("daily.ts", Supplied::Values(kills(1))));
}

#[test]
fn a_restored_standalone_run_leaves_its_paused_queue_paused() {
    let mut tab = Scene::offline();
    tab.restore(plan(
        Some(job("hunt.ts", 3, false)),
        false,
        vec![row("farm.ts", 50)],
    ));
    tab.come_online("main");
    tab.end(Outcome::Completed);
    assert_eq!(tab.ran(), [("hunt.ts", Supplied::Values(kills(3)))]);
    assert_eq!(tab.rows(), ["farm.ts waiting"]);
}

#[test]
fn a_restored_plan_never_runs_on_another_character() {
    let mut tab = Scene::offline();
    tab.restore(plan(
        Some(job("farm.ts", 20, true)),
        true,
        vec![row("farm.ts", 50)],
    ));
    tab.come_online("alt");
    assert!(tab.launches.is_empty());
    assert!(!tab.jobs.status.playing);
}

#[test]
fn a_restored_plan_yields_to_work_already_on_the_tab() {
    let mut tab = Scene::online("main");
    tab.send(run_kills("hunt.ts", 3));
    tab.restore(plan(None, true, vec![row("farm.ts", 50)]));
    tab.end(Outcome::Completed);
    assert_eq!(tab.ran().len(), 1);
    assert!(!tab.jobs.status.playing);
}

#[test]
fn stopping_restored_work_ends_it_before_and_after_it_starts() {
    let saved = || {
        plan(
            Some(job("farm.ts", 20, true)),
            true,
            vec![row("farm.ts", 50)],
        )
    };
    let mut waiting = Scene::offline();
    let ids = waiting.restore(saved());
    waiting.stop_restored(&ids);
    waiting.come_online("main");
    assert!(waiting.launches.is_empty());
    assert_eq!(waiting.quit(shut_down()), None);

    let mut running = Scene::offline();
    let ids = running.restore(saved());
    running.come_online("main");
    running.stop_restored(&ids);
    assert!(running.done.contains(&Effect::Stop));
    running.end(Outcome::Stopped);
    assert_eq!(running.ran().len(), 1);
    assert!(!running.jobs.status.playing);

    let mut second = Scene::offline();
    let ids = second.restore(saved());
    second.come_online("main");
    second.end(Outcome::Completed);
    second.stop_restored(&ids);
    second.end(Outcome::Stopped);
    assert_eq!(second.ran().len(), 2);
}

#[test]
fn stopping_restored_work_leaves_newer_work_alone() {
    let restored = || {
        let mut tab = Scene::offline();
        let ids = tab.restore(plan(
            Some(job("farm.ts", 20, true)),
            true,
            vec![row("farm.ts", 50)],
        ));
        tab.come_online("main");
        (tab, ids)
    };
    let (mut queued, ids) = restored();
    queued.list(&[("boss.ts", 1)], false);
    queued.stop_restored(&ids);
    queued.end(Outcome::Stopped);
    assert_eq!(
        queued.ran().last(),
        Some(&("boss.ts", Supplied::Values(kills(1))))
    );

    let (mut replaced, ids) = restored();
    replaced.send(JobEvent::Replace(Launch {
        entry: "boss.ts".into(),
        inputs: Supplied::Values(kills(1)),
    }));
    replaced.stop_restored(&ids);
    replaced.end(Outcome::Stopped);
    assert_eq!(
        replaced.ran().last(),
        Some(&("boss.ts", Supplied::Values(kills(1))))
    );
    replaced.stop_restored(&ids);
    assert_eq!(replaced.shows(), Some(("boss.ts", ScriptPhase::Running)));
    assert_eq!(replaced.rows(), ["farm.ts ended"]);
}

#[test]
fn stopping_restored_work_during_a_schedule_cancels_only_its_restart() {
    for stopping in [true, false] {
        let mut tab = Scene::online("main");
        let ids = tab.restore(plan(Some(job("farm.ts", 20, false)), false, vec![]));
        tab.daily(&[("daily.ts", 1)]);
        if !stopping {
            tab.end(Outcome::Stopped);
        }
        assert!(tab.jobs.has_any(&ids.iter().copied().collect()));
        tab.stop_restored(&ids);
        if stopping {
            tab.end(Outcome::Stopped);
        }
        assert_eq!(tab.shows(), Some(("daily.ts", ScriptPhase::Running)));
        tab.end(Outcome::Completed);
        assert_eq!(tab.ran().len(), 2);
    }
}

#[test]
fn quitting_with_a_paused_schedule_keeps_a_manually_started_script() {
    let mut tab = Scene::online("main");
    tab.run("farm.ts");
    tab.daily(&[("daily.ts", 1), ("boss.ts", 2)]);
    tab.end(Outcome::Stopped);
    tab.edit(Queue::pause);
    tab.end(Outcome::Completed);
    tab.send(run_kills("solo.ts", 5));
    let expected = Some(plan(
        Some(job("solo.ts", 5, false)),
        false,
        vec![row("boss.ts", 2)],
    ));
    assert_eq!(tab.quit(shut_down()), expected);
    tab.lose_connection();
    tab.end(Outcome::Stopped);
    assert_eq!(tab.quit(Terminal::default()), expected);
    tab.come_online("main");
    assert_eq!(tab.shows(), Some(("solo.ts", ScriptPhase::Running)));
    tab.end(Outcome::Completed);
    tab.edit(Queue::play);
    assert_eq!(tab.shows(), Some(("boss.ts", ScriptPhase::Running)));
    tab.end(Outcome::Completed);
    assert_eq!(tab.shows(), Some(("farm.ts", ScriptPhase::Running)));
}

#[test]
fn quitting_during_a_schedule_does_not_start_the_paused_queue_on_relaunch() {
    let mut tab = Scene::online("main");
    tab.list(&[("later.ts", 50)], false);
    tab.daily(&[("daily.ts", 1), ("boss.ts", 2)]);
    assert_eq!(
        tab.quit(shut_down()),
        Some(plan(
            Some(job("daily.ts", 1, true)),
            true,
            vec![row("boss.ts", 2)]
        ))
    );
}
