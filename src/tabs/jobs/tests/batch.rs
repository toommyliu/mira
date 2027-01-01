use super::*;

fn steps(scripts: &[(&str, u32)]) -> Vec<ResolvedStep> {
    scripts
        .iter()
        .map(|(script, count)| ResolvedStep {
            script: script.into(),
            values: kills(*count).into(),
            preset: None,
        })
        .collect()
}

impl Scene {
    pub(super) fn daily(&mut self, scripts: &[(&str, u32)]) {
        let effects = self
            .jobs
            .batch(BatchMode::Interrupt, &steps(scripts), &self.tab);
        self.carry_out(effects);
    }

    fn replace_batch(&mut self, scripts: &[(&str, u32)]) {
        let effects = self
            .jobs
            .batch(BatchMode::Replace, &steps(scripts), &self.tab);
        self.carry_out(effects);
    }

    fn enqueue_batch(&mut self, scripts: &[(&str, u32)]) {
        let effects = self
            .jobs
            .batch(BatchMode::Enqueue, &steps(scripts), &self.tab);
        self.carry_out(effects);
    }
}

fn given_kills(count: u32) -> Supplied {
    Supplied::Values(kills(count))
}

#[test]
fn a_batch_runs_every_step_in_order_even_when_a_script_repeats() {
    let mut tab = Scene::online("main");
    tab.enqueue_batch(&[
        ("hunt.ts", 1),
        ("boss.ts", 2),
        ("hunt.ts", 3),
        ("hunt.ts", 3),
    ]);
    for _ in 0..4 {
        tab.end(Outcome::Completed);
    }
    assert_eq!(
        tab.ran(),
        [
            ("hunt.ts", given_kills(1)),
            ("boss.ts", given_kills(2)),
            ("hunt.ts", given_kills(3)),
            ("hunt.ts", given_kills(3)),
        ]
    );
    assert!(!tab.jobs.status.playing);
}

#[test]
fn an_added_batch_waits_behind_the_running_script_and_the_list() {
    let mut tab = Scene::online("main");
    tab.queue(&["own.ts", "later.ts"]);
    tab.enqueue_batch(&[("hunt.ts", 1), ("boss.ts", 1)]);
    assert_eq!(tab.launches.len(), 1);
    assert_eq!(
        tab.rows(),
        [
            "own.ts running",
            "later.ts waiting",
            "hunt.ts waiting",
            "boss.ts waiting"
        ]
    );
}

#[test]
fn an_added_batch_plays_a_paused_list() {
    let mut tab = Scene::online("main");
    tab.edit(|queue| {
        queue.add("own.ts".into(), kills(1));
    });
    assert!(tab.launches.is_empty());
    tab.enqueue_batch(&[("hunt.ts", 1)]);
    assert_eq!(tab.rows(), ["own.ts running", "hunt.ts waiting"]);
}

#[test]
fn a_replacing_batch_stops_the_running_script_and_drops_what_waited() {
    let mut tab = Scene::online("main");
    tab.queue(&["own.ts", "later.ts"]);
    tab.replace_batch(&[("hunt.ts", 1), ("boss.ts", 2)]);
    assert_eq!(tab.shows(), Some(("own.ts", ScriptPhase::Stopping)));
    assert_eq!(tab.done.last(), Some(&Effect::Stop));
    assert_eq!(tab.launches.len(), 1);
    tab.end(Outcome::Stopped);
    assert_eq!(
        tab.rows(),
        ["own.ts ended", "hunt.ts running", "boss.ts waiting"]
    );
    tab.end(Outcome::Completed);
    tab.end(Outcome::Completed);
    assert_eq!(
        tab.ran()[1..],
        [("hunt.ts", given_kills(1)), ("boss.ts", given_kills(2))]
    );
}

#[test]
fn a_replacing_batch_changes_nothing_in_a_tab_that_is_closing_or_whose_player_stopped() {
    let close = |tab: &mut Scene| tab.send(JobEvent::Close);
    let disable = |tab: &mut Scene| drop(tab.jobs.disable());
    for leave in [close, disable] {
        let left = |batch: bool| {
            let mut tab = Scene::online("main");
            tab.queue(&["own.ts", "later.ts"]);
            tab.send(JobEvent::Replace(launch("next.ts")));
            leave(&mut tab);
            if batch {
                tab.replace_batch(&[("hunt.ts", 1)]);
            }
            tab.end(Outcome::Stopped);
            let shown = tab
                .shows()
                .map(|(script, phase)| (script.to_owned(), phase));
            (tab.rows(), shown, tab.done.len(), tab.launches.len())
        };
        assert_eq!(left(true), left(false));
    }
}

#[test]
fn a_replacing_batch_wins_over_a_replacement_that_has_not_started() {
    let mut tab = Scene::online("main");
    tab.run("own.ts");
    tab.send(JobEvent::Replace(launch("next.ts")));
    tab.replace_batch(&[("hunt.ts", 1)]);
    tab.end(Outcome::Stopped);
    assert_eq!(tab.shows(), Some(("hunt.ts", ScriptPhase::Running)));
}

#[test]
fn a_replacing_batch_plays_on_after_the_person_stopped() {
    let mut tab = Scene::online("main");
    tab.queue(&["own.ts", "later.ts"]);
    tab.send(JobEvent::Stop);
    tab.replace_batch(&[("hunt.ts", 1)]);
    tab.end(Outcome::Stopped);
    assert_eq!(tab.rows(), ["own.ts ended", "hunt.ts running"]);
}

#[test]
fn a_replacing_batch_takes_the_place_of_a_script_waiting_to_reconnect() {
    let mut tab = Scene::online("main");
    tab.queue(&["own.ts"]);
    tab.lose_connection();
    tab.end(Outcome::Stopped);
    assert_eq!(tab.shows(), Some(("own.ts", ScriptPhase::Held)));
    tab.replace_batch(&[("hunt.ts", 1)]);
    tab.come_online("main");
    assert_eq!(tab.rows(), ["own.ts ended", "hunt.ts running"]);
}

#[test]
fn a_batch_given_to_a_signed_out_tab_starts_once_it_is_online() {
    let mut tab = Scene::offline();
    tab.send(JobEvent::SigningIn(AccountId::of("main")));
    tab.replace_batch(&[("hunt.ts", 1), ("boss.ts", 1)]);
    assert!(tab.launches.is_empty());
    tab.come_online("main");
    assert_eq!(tab.rows(), ["hunt.ts running", "boss.ts waiting"]);
}

#[test]
fn a_batch_leaves_with_its_account_in_order() {
    let mut tab = Scene::offline();
    tab.send(JobEvent::SigningIn(AccountId::of("main")));
    tab.edit(|queue| {
        queue.add("own.ts".into(), kills(1));
    });
    tab.enqueue_batch(&[("hunt.ts", 1), ("boss.ts", 2)]);
    tab.come_online("alt");
    let [
        Effect::Return {
            account,
            pending_jobs,
        },
    ] = &tab.done[..]
    else {
        panic!("the tab did {:?}", tab.done);
    };
    assert_eq!(account, &AccountId::of("main"));
    assert_eq!(
        waiting(pending_jobs),
        [("hunt.ts", Some(kills(1))), ("boss.ts", Some(kills(2)))]
    );
    assert_eq!(waiting(&tab.jobs.queue), [("own.ts", Some(kills(1)))]);
}

#[test]
fn the_running_steps_preset_shows_until_its_inputs_change() {
    let preset = Uuid::from_u128(7);
    let with_preset = |script: &str| ResolvedStep {
        preset: Some(preset),
        ..steps(&[(script, 1)]).remove(0)
    };
    let mut tab = Scene::online("main");
    assert_eq!(tab.jobs.preset(), None);
    let batch = [
        with_preset("a.ts"),
        with_preset("b.ts"),
        with_preset("c.ts"),
    ];
    let effects = tab.jobs.batch(BatchMode::Enqueue, &batch, &tab.tab);
    tab.carry_out(effects);
    assert_eq!(tab.jobs.preset(), Some(preset));

    let [_, same, changed] = tab.jobs.entries().try_into().unwrap();
    tab.edit(|queue| {
        queue.set_values(same.id, Some(kills(1)));
        queue.set_values(changed.id, Some(kills(2)));
    });
    tab.end(Outcome::Completed);
    assert_eq!(tab.jobs.preset(), Some(preset));
    tab.end(Outcome::Completed);
    assert_eq!(tab.jobs.preset(), None);
}

#[test]
fn queue_restarts_only_the_interrupted_step_with_original_inputs() {
    let mut tab = Scene::online("main");
    tab.enqueue_batch(&[("done.ts", 1), ("farm.cs", 25), ("farm.cs", 99)]);
    tab.end(Outcome::Completed);
    tab.daily(&[("daily.ts", 2), ("daily.cs", 3)]);
    assert_eq!(tab.shows(), Some(("farm.cs", ScriptPhase::Stopping)));
    assert_eq!(tab.launches.len(), 2);
    tab.end(Outcome::Stopped);
    for _ in 0..4 {
        tab.end(Outcome::Completed);
    }
    assert_eq!(
        tab.ran(),
        [
            ("done.ts", given_kills(1)),
            ("farm.cs", given_kills(25)),
            ("daily.ts", given_kills(2)),
            ("daily.cs", given_kills(3)),
            ("farm.cs", given_kills(25)),
            ("farm.cs", given_kills(99))
        ]
    );
}

#[test]
fn standalone_returns_after_an_error_without_unpausing_older_work() {
    let mut tab = Scene::online("main");
    tab.edit(|queue| {
        queue.add("later.ts".into(), kills(70));
    });
    tab.send(JobEvent::Run(Launch {
        entry: "farm.ts".into(),
        inputs: given_kills(33),
    }));
    tab.daily(&[("daily.ts", 5)]);
    tab.end(Outcome::Stopped);
    tab.end(Outcome::Failed {
        message: "disconnected".into(),
        stack: None,
    });
    assert_eq!(
        tab.ran(),
        [
            ("farm.ts", given_kills(33)),
            ("daily.ts", given_kills(5)),
            ("farm.ts", given_kills(33))
        ]
    );
    tab.end(Outcome::Completed);
    assert!(!tab.jobs.status().playing);
    assert_eq!(tab.rows(), ["daily.ts ended", "later.ts waiting"]);
}

#[test]
fn finishing_before_the_stop_takes_effect_does_not_replay_the_job() {
    let mut tab = Scene::online("main");
    tab.enqueue_batch(&[("farm.ts", 8), ("later.ts", 2)]);
    tab.daily(&[("daily.ts", 1)]);
    tab.end(Outcome::Completed);
    tab.end(Outcome::Completed);
    assert_eq!(
        tab.ran(),
        [
            ("farm.ts", given_kills(8)),
            ("daily.ts", given_kills(1)),
            ("later.ts", given_kills(2))
        ]
    );
}

#[test]
fn stop_close_logout_or_replacement_supersedes_a_return() {
    for action in [
        "stop",
        "close",
        "logout",
        "replace",
        "switch",
        "stop during handoff",
    ] {
        let mut tab = Scene::online("main");
        tab.run("farm.ts");
        tab.daily(&[("daily.ts", 1)]);
        if action == "stop during handoff" {
            tab.send(JobEvent::Stop);
        }
        tab.end(Outcome::Stopped);
        match action {
            "stop" => tab.send(JobEvent::Stop),
            "close" => tab.send(JobEvent::Close),
            "logout" => tab.end(Outcome::Exited {
                logout: true,
                close_tab: false,
            }),
            "replace" => tab.replace_batch(&[("manual.ts", 7)]),
            "switch" => tab.come_online("alt"),
            _ => {}
        }
        tab.end(Outcome::Stopped);
        if action == "replace" {
            assert_eq!(tab.shows(), Some(("manual.ts", ScriptPhase::Running)));
        }
        tab.end(Outcome::Completed);
        assert_eq!(
            tab.ran()
                .iter()
                .filter(|(name, _)| *name == "farm.ts")
                .count(),
            1,
            "{action}"
        );
        if action == "stop during handoff" {
            assert_eq!(tab.launches.len(), 1);
        }
    }
}

#[test]
fn another_schedule_runs_after_the_first_then_returns_once() {
    let mut tab = Scene::online("main");
    tab.run("farm.ts");
    tab.daily(&[("daily.ts", 2), ("daily.ts", 3)]);
    tab.end(Outcome::Stopped);
    tab.daily(&[("weekly.ts", 4)]);
    for _ in 0..4 {
        tab.end(Outcome::Completed);
    }
    assert_eq!(
        tab.ran(),
        [
            ("farm.ts", given()),
            ("daily.ts", given_kills(2)),
            ("daily.ts", given_kills(3)),
            ("weekly.ts", given_kills(4)),
            ("farm.ts", given())
        ]
    );
}

#[test]
fn disconnect_mid_daily_retries_only_on_the_original_account() {
    let mut tab = Scene::online("main");
    tab.run("farm.ts");
    tab.daily(&[("daily.ts", 2)]);
    tab.end(Outcome::Stopped);
    tab.lose_connection();
    tab.end(Outcome::Stopped);
    assert_eq!(tab.launches.len(), 2);
    tab.come_online("main");
    tab.end(Outcome::Completed);
    assert_eq!(
        tab.ran(),
        [
            ("farm.ts", given()),
            ("daily.ts", given_kills(2)),
            ("daily.ts", given_kills(2)),
            ("farm.ts", given())
        ]
    );
}

#[test]
fn a_schedule_runs_before_a_farm_waiting_to_reconnect() {
    let mut tab = Scene::online("main");
    tab.queue(&["farm.ts", "later.ts"]);
    tab.lose_connection();
    tab.end(Outcome::Stopped);
    tab.daily(&[("daily.ts", 1)]);
    assert_eq!(tab.launches.len(), 1);
    tab.come_online("main");
    tab.end(Outcome::Completed);
    assert_eq!(
        tab.rows(),
        ["daily.ts ended", "farm.ts running", "later.ts waiting"]
    );
}

#[test]
fn scheduled_steps_arriving_at_sign_in_leave_a_paused_queue_alone() {
    let mut tab = Scene::offline();
    tab.send(JobEvent::SigningIn(AccountId::of("main")));
    tab.edit(|queue| {
        queue.add("later.ts".into(), kills(4));
    });
    let mut pending = Queue::default();
    pending.batch(BatchMode::Interrupt, &steps(&[("daily.ts", 1)]));
    let effects = tab.jobs.take(pending, &tab.tab);
    tab.carry_out(effects);
    tab.come_online("main");
    tab.end(Outcome::Completed);
    assert_eq!(tab.ran(), [("daily.ts", given_kills(1))]);
    assert_eq!(tab.rows(), ["daily.ts ended", "later.ts waiting"]);
    assert!(!tab.jobs.status().playing);
}

#[test]
fn an_account_signing_in_for_a_schedule_never_restarts_another_accounts_farm() {
    let mut tab = Scene::online("main");
    tab.queue(&["farm.ts", "later.ts"]);
    tab.lose_connection();
    tab.end(Outcome::Stopped);
    tab.send(JobEvent::SigningIn(AccountId::of("alt")));
    tab.daily(&[("daily.ts", 2)]);
    tab.come_online("alt");
    tab.end(Outcome::Completed);
    assert_eq!(
        tab.ran(),
        [("farm.ts", given()), ("daily.ts", given_kills(2))]
    );
}

#[test]
fn work_enqueued_during_a_schedule_runs_after_the_interrupted_script() {
    let mut tab = Scene::online("main");
    tab.run("farm.ts");
    tab.daily(&[("daily.ts", 2)]);
    tab.end(Outcome::Stopped);
    tab.enqueue_batch(&[("boss.ts", 3)]);
    tab.end(Outcome::Completed);
    tab.end(Outcome::Completed);
    assert_eq!(
        tab.ran(),
        [
            ("farm.ts", given()),
            ("daily.ts", given_kills(2)),
            ("farm.ts", given()),
            ("boss.ts", given_kills(3))
        ]
    );
}

#[test]
fn a_schedule_during_the_move_to_safety_delays_the_original_launch() {
    let mut tab = Scene::online("main");
    tab.tab.safe = true;
    tab.run("farm.ts");
    let first = tab.walk();
    tab.daily(&[("daily.ts", 2)]);
    assert!(tab.recalled(first));
    tab.answer(first);
    assert!(tab.launches.is_empty());
    tab.arrive();
    tab.end(Outcome::Completed);
    assert_eq!(
        tab.ran(),
        [("daily.ts", given_kills(2)), ("farm.ts", given())]
    );
}

#[test]
fn pausing_during_a_schedule_keeps_the_interrupted_script_for_resume() {
    let mut tab = Scene::online("main");
    tab.run("farm.ts");
    tab.daily(&[("daily.ts", 1)]);
    tab.end(Outcome::Stopped);
    tab.edit(Queue::pause);
    tab.end(Outcome::Completed);
    assert_eq!(tab.rows(), ["daily.ts ended", "farm.ts waiting"]);
    assert!(!tab.jobs.status().playing);
    tab.edit(|queue| queue.resume(false));
    assert_eq!(tab.shows(), Some(("farm.ts", ScriptPhase::Running)));
}

#[test]
fn a_schedule_waits_for_a_watchdog_relogin_before_running() {
    let mut tab = Scene::online("main");
    tab.run("farm.ts");
    tab.watchdog(WatchdogAction::Relogin);
    tab.daily(&[("daily.ts", 1)]);
    tab.end(Outcome::Stopped);
    assert!(tab.done.contains(&Effect::Relog));
    assert_eq!(tab.runs, 1);
    tab.go_offline();
    tab.come_online("main");
    assert_eq!(tab.shows(), Some(("daily.ts", ScriptPhase::Running)));
    tab.end(Outcome::Completed);
    assert_eq!(tab.shows(), Some(("farm.ts", ScriptPhase::Running)));
}

#[test]
fn moving_a_waiting_script_cannot_split_a_schedule() {
    let mut tab = Scene::online("main");
    tab.queue(&["farm.ts", "later.ts"]);
    tab.daily(&[("first.ts", 1), ("second.ts", 2)]);
    tab.end(Outcome::Stopped);
    let [_, second, later] = tab.jobs.entries().try_into().unwrap();
    assert_eq!(tab.jobs.movable_target(later.id, 1), None);
    assert_eq!(tab.jobs.movable_target(second.id, 2), None);
    tab.edit(|queue| queue.move_entry(later.id, second.id));
    tab.end(Outcome::Completed);
    assert_eq!(tab.shows(), Some(("second.ts", ScriptPhase::Running)));
    tab.end(Outcome::Completed);
    assert_eq!(tab.shows(), Some(("farm.ts", ScriptPhase::Running)));
    tab.end(Outcome::Completed);
    assert_eq!(tab.shows(), Some(("later.ts", ScriptPhase::Running)));
}

#[test]
fn a_pending_replacement_runs_after_the_schedule_instead_of_the_old_script() {
    let mut tab = Scene::online("main");
    tab.run("old.ts");
    tab.send(JobEvent::Replace(Launch {
        entry: "next.ts".into(),
        inputs: given_kills(42),
    }));
    tab.daily(&[("daily.ts", 1)]);
    tab.end(Outcome::Stopped);
    tab.end(Outcome::Completed);
    assert_eq!(
        tab.ran(),
        [
            ("old.ts", given()),
            ("daily.ts", given_kills(1)),
            ("next.ts", given_kills(42))
        ]
    );
}

#[test]
fn a_pending_load_checks_saved_inputs_only_after_the_schedule() {
    let mut tab = Scene::online("main");
    tab.run("old.ts");
    tab.send(load("next.ts", true));
    tab.daily(&[("daily.ts", 1)]);
    tab.end(Outcome::Stopped);
    assert_eq!(tab.shows(), Some(("daily.ts", ScriptPhase::Running)));
    tab.end(Outcome::Completed);
    tab.answer_check(Some(given_kills(7)));
    assert_eq!(tab.ran().last(), Some(&("next.ts", given_kills(7))));
}
