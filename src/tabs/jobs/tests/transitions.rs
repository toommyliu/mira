use super::*;

#[test]
fn a_file_loaded_to_start_still_starts_when_the_list_plays_before_the_run_ends() {
    let mut tab = Scene::online("main");
    tab.run("a.ts");
    tab.send(load("b.ts", true));
    tab.queue(&["c.ts"]);
    tab.end(Outcome::Stopped);
    tab.answer_check(Some(given()));
    tab.end(Outcome::Completed);
    tab.end(Outcome::Completed);

    assert_eq!(
        tab.log,
        [
            "a.ts started",
            "a.ts ended Stopped",
            "b.ts started",
            "b.ts ended Completed",
            "c.ts started 1 of 1",
            "c.ts ended Completed",
        ]
    );
}

#[test]
fn stopping_a_start_that_asks_for_inputs_takes_the_question_away() {
    let mut tab = Scene::online("main");
    tab.send(load("hunt.ts", true));
    tab.answer_check(None);
    assert_eq!(tab.shows(), Some(("hunt.ts", ScriptPhase::NeedsInput)));
    assert!(tab.can_stop());

    tab.send(JobEvent::Stop);

    assert!(tab.done.contains(&Effect::Unask));
    assert_eq!(tab.shows(), Some(("hunt.ts", ScriptPhase::Loaded)));
    assert!(!tab.can_stop());
    assert!(tab.log.is_empty());
    assert_eq!(tab.runs, 0);
}

#[test]
fn closing_the_question_leaves_the_file_loaded_and_answering_it_runs_the_script() {
    let mut tab = Scene::online("main");
    tab.send(load("hunt.ts", true));
    tab.answer_check(None);
    tab.send(JobEvent::Unasked("hunt.ts".into()));
    assert_eq!(tab.shows(), Some(("hunt.ts", ScriptPhase::Loaded)));
    assert!(tab.log.is_empty());
    let ended = |effect: &Effect| matches!(effect, Effect::Ended { .. });
    assert!(!tab.done.iter().any(ended));

    tab.send(JobEvent::Start { again: false });
    tab.answer_check(None);
    tab.run("hunt.ts");
    assert_eq!(tab.shows(), Some(("hunt.ts", ScriptPhase::Running)));
    assert_eq!(tab.log, ["hunt.ts started"]);
}

#[test]
fn an_answer_to_an_earlier_check_does_not_start_the_file_loaded_since() {
    let mut tab = Scene::online("main");
    tab.send(load("old.ts", true));
    let earlier = tab.checking();
    tab.send(load("new.ts", true));

    tab.send(JobEvent::Checked {
        id: earlier,
        inputs: Some(given()),
    });
    assert_eq!(tab.shows(), Some(("new.ts", ScriptPhase::Running)));
    assert!(tab.can_stop());
    assert_eq!(tab.runs, 0);

    tab.answer_check(Some(given()));
    assert_eq!(tab.runs, 1);
}

#[test]
fn starting_again_reruns_the_inputs_the_run_had_and_starting_reads_the_saved_ones() {
    let mut tab = Scene::online("main");
    tab.run("hunt.ts");
    tab.end(Outcome::Completed);

    tab.send(JobEvent::Start { again: true });
    assert_eq!(tab.launches[1], tab.launches[0]);
    tab.end(Outcome::Completed);

    tab.send(JobEvent::Start { again: false });
    assert_eq!(tab.shows(), Some(("hunt.ts", ScriptPhase::Running)));
    assert_eq!(tab.runs, 2);
    tab.answer_check(Some(Supplied::StoreUnreadable));
    assert_eq!(tab.launches[2].inputs, Supplied::StoreUnreadable);
}

#[test]
fn a_loaded_file_replaces_the_run_once_it_ends_and_starts_only_when_asked() {
    let mut tab = Scene::online("main");
    tab.run("old.ts");
    tab.send(load("new.ts", false));
    assert_eq!(tab.shows(), Some(("old.ts", ScriptPhase::Stopping)));
    assert_eq!(tab.jobs.upcoming(), Some(&PathBuf::from("new.ts")));
    assert!(!tab.can_stop());

    tab.end(Outcome::Stopped);
    assert_eq!(tab.shows(), Some(("new.ts", ScriptPhase::Loaded)));
    assert_eq!(tab.runs, 1);

    tab.send(JobEvent::Start { again: false });
    tab.answer_check(Some(given()));
    assert_eq!(tab.runs, 2);
}

#[test]
fn loading_another_file_while_the_run_stops_replaces_the_status() {
    let mut tab = Scene::online("main");
    tab.run("old.ts");
    tab.send(load("next.ts", true));
    let stopping = tab.jobs.status().clone();
    tab.send(load("other.ts", true));
    assert_eq!(tab.shows(), Some(("old.ts", ScriptPhase::Stopping)));
    assert_eq!(tab.jobs.upcoming(), Some(&PathBuf::from("other.ts")));
    assert!(!Arc::ptr_eq(tab.jobs.status(), &stopping));
}

#[test]
fn a_tab_set_to_start_and_stop_safely_retreats_around_a_run() {
    let mut tab = Scene::online("main");
    tab.tab.safe = true;
    tab.send(load("hunt.ts", true));
    assert!(!tab.jobs.can_switch_mode());
    tab.answer_check(Some(given()));
    assert_eq!(tab.shows(), Some(("hunt.ts", ScriptPhase::Running)));
    assert_eq!(tab.runs, 0);

    tab.arrive();
    assert_eq!(tab.shows(), Some(("hunt.ts", ScriptPhase::Running)));

    tab.end(Outcome::Completed);
    assert_eq!(tab.shows(), Some(("hunt.ts", ScriptPhase::Stopping)));
    assert!(tab.jobs.status.can_run);
    assert!(!tab.jobs.can_switch_mode());

    tab.arrive();
    assert!(tab.jobs.can_switch_mode());
    assert_eq!(
        tab.shows(),
        Some(("hunt.ts", ScriptPhase::ended(&Outcome::Completed)))
    );
}

#[test]
fn the_walk_after_a_run_still_counts_from_when_the_run_began() {
    let mut tab = Scene::online("main");
    tab.tab.safe = true;
    tab.run("hunt.ts");
    tab.arrive();
    let began = tab.tab.now;
    assert_eq!(tab.since(), Some(began));

    tab.tab.now.instant += Duration::from_secs(14 * 60);
    tab.tab.now.unix_ms += 74 * 60 * 1_000; // The Mac also slept for an hour.
    let effects = tab
        .jobs
        .handle(JobEvent::RunEnded(Outcome::Completed), &tab.tab);
    let ended = tab.tab.now;
    assert_eq!(tab.shows(), Some(("hunt.ts", ScriptPhase::Stopping)));
    assert_eq!(tab.since(), Some(began));
    assert!(effects.contains(&Effect::Log(
        "hunt.ts".into(),
        RunEvent::Ended {
            outcome: Outcome::Completed,
            took: Duration::from_secs(14 * 60),
        },
    )));

    tab.carry_out(effects);
    tab.arrive();
    assert_eq!(tab.since(), Some(ended));
}

#[test]
fn the_walk_before_closing_a_tab_that_runs_nothing_has_no_run_to_time() {
    let mut finished = Scene::online("main");
    finished.tab.safe = true;
    finished.run("hunt.ts");
    finished.arrive();
    finished.end(Outcome::Completed);
    finished.arrive();
    finished.tab.now.instant += Duration::from_secs(2 * 3600);

    let mut relogging = Scene::online("main");
    relogging.tab.safe = true;
    relogging.run("hunt.ts");
    relogging.arrive();
    relogging.watchdog(WatchdogAction::Relogin);
    relogging.end(Outcome::Stopped);
    assert_eq!(relogging.shows(), Some(("hunt.ts", ScriptPhase::Held)));

    for mut tab in [finished, relogging] {
        tab.send(JobEvent::Close);
        assert_eq!(tab.shows(), Some(("hunt.ts", ScriptPhase::Stopping)));
        assert_eq!(tab.since(), None);
    }
}

#[test]
fn closing_a_queue_waits_for_the_run_then_for_one_retreat() {
    let mut tab = Scene::online("main");
    tab.tab.safe = true;
    tab.queue(&["hunt.ts", "next.ts"]);
    let start = tab.walk();
    tab.arrive();

    tab.send(JobEvent::Close);
    assert!(tab.done.contains(&Effect::Stop));
    assert_eq!(tab.walks(), 1);
    assert!(!tab.jobs.ready_to_close(&tab.tab));

    tab.end(Outcome::Stopped);
    tab.send(JobEvent::Close);
    tab.answer(start);
    assert_eq!(tab.runs, 1);
    assert_eq!(tab.walks(), 2);
    assert!(!tab.jobs.ready_to_close(&tab.tab));

    tab.arrive();
    assert!(tab.jobs.ready_to_close(&tab.tab));
}

#[test]
fn a_list_goes_from_one_entry_to_the_next_without_retreating_between() {
    let mut tab = Scene::online("main");
    tab.tab.safe = true;
    tab.queue(&["a.ts", "b.ts"]);
    tab.arrive();

    tab.end(Outcome::Completed);
    assert_eq!(tab.shows(), Some(("b.ts", ScriptPhase::Running)));

    tab.end(Outcome::Completed);
    assert_eq!(tab.shows(), Some(("b.ts", ScriptPhase::Stopping)));
}

#[test]
fn stopping_during_the_retreat_before_a_run_recalls_it() {
    let mut tab = Scene::online("main");
    tab.tab.safe = true;
    tab.run("hunt.ts");
    let walk = tab.walk();
    assert!(!tab.recalled(walk));

    tab.send(JobEvent::Stop);

    assert!(tab.recalled(walk));
    let stopped = ScriptPhase::ended(&Outcome::Stopped);
    assert_eq!(tab.shows(), Some(("hunt.ts", stopped)));
}

#[test]
fn the_walk_after_a_run_goes_on_until_the_next_run_begins() {
    let mut tab = Scene::online("main");
    tab.tab.safe = true;
    tab.run("hunt.ts");
    tab.arrive();
    tab.end(Outcome::Completed);
    let walk = tab.walk();

    tab.send(load("farm.ts", true));
    tab.answer_check(None);
    assert_eq!(tab.shows(), Some(("farm.ts", ScriptPhase::NeedsInput)));
    assert!(!tab.recalled(walk), "a question leaves the player walking");

    tab.run("farm.ts");
    assert!(tab.recalled(walk));
    assert_eq!(tab.shows(), Some(("farm.ts", ScriptPhase::Running)));
}

fn no_thread() -> Outcome {
    Outcome::Failed {
        message: "no thread".into(),
        stack: None,
    }
}

#[test]
fn the_player_walks_after_a_run_when_the_next_in_the_list_fails_to_launch() {
    let mut tab = Scene::online("main");
    tab.tab.safe = true;
    tab.unlaunchable = vec!["broken.ts".into()];
    tab.queue(&["quick.ts", "broken.ts"]);
    tab.arrive();

    tab.end(Outcome::Completed);

    assert_eq!(tab.rows(), ["quick.ts ended", "broken.ts ended"]);
    assert_eq!(tab.walks(), 2, "one before quick.ts and one after it");
    assert_eq!(tab.shows(), Some(("broken.ts", ScriptPhase::Stopping)));

    let (walk, failed) = (tab.walk(), Some("no way out".to_owned()));
    tab.send(JobEvent::Retreated { walk, failed });
    let last = tab.log.last().map(String::as_str);
    assert_eq!(last, Some(r#"quick.ts RetreatFailed("no way out")"#));
    let failed = no_thread();
    assert_eq!(
        tab.shows(),
        Some(("broken.ts", ScriptPhase::ended(&failed)))
    );
}

#[test]
fn the_entry_behind_one_that_fails_to_launch_starts_after_a_walk_of_its_own() {
    let mut tab = Scene::online("main");
    tab.tab.safe = true;
    tab.unlaunchable = vec!["broken.ts".into()];
    tab.queue(&["quick.ts", "broken.ts", "hunt.ts"]);
    tab.arrive();

    tab.end(Outcome::Completed);
    assert_eq!(tab.shows(), Some(("hunt.ts", ScriptPhase::Running)));
    assert_eq!((tab.walks(), tab.runs), (2, 1));

    tab.arrive();
    assert_eq!(tab.shows(), Some(("hunt.ts", ScriptPhase::Running)));
    assert_eq!((tab.walks(), tab.runs), (2, 2));
}

#[test]
fn a_start_that_fails_to_launch_after_its_own_walk_is_not_followed_by_another() {
    let mut tab = Scene::online("main");
    tab.tab.safe = true;
    tab.unlaunchable = vec!["broken.ts".into()];
    tab.run("broken.ts");

    tab.arrive();

    let failed = no_thread();
    assert_eq!(
        tab.shows(),
        Some(("broken.ts", ScriptPhase::ended(&failed)))
    );
    assert_eq!(tab.walks(), 1);
}

#[test]
fn a_walk_that_fails_before_a_run_is_logged_for_that_run_and_the_run_launches() {
    let mut tab = Scene::online("main");
    tab.tab.safe = true;
    tab.run("hunt.ts");

    let (walk, failed) = (tab.walk(), Some("no way out".to_owned()));
    tab.send(JobEvent::Retreated { walk, failed });

    let failed = r#"hunt.ts RetreatFailed("no way out")"#;
    assert_eq!(tab.log, ["hunt.ts started", failed]);
    assert_eq!(tab.runs, 1);
}

#[test]
fn a_walk_that_fails_is_logged_for_the_script_it_followed() {
    let mut tab = Scene::online("main");
    tab.tab.safe = true;
    tab.run("hunt.ts");
    tab.arrive();
    tab.end(Outcome::Completed);
    tab.send(load("farm.ts", false));

    let (walk, failed) = (tab.walk(), Some("no way out".to_owned()));
    tab.send(JobEvent::Retreated { walk, failed });

    let last = tab.log.last().map(String::as_str);
    assert_eq!(last, Some(r#"hunt.ts RetreatFailed("no way out")"#));
}

fn cut_short(script: &str) -> Option<ScriptSummary> {
    Some(ScriptSummary {
        entry: script.into(),
        phase: ScriptPhase::Stopped,
        since: None,
    })
}

#[test]
fn a_start_that_has_not_begun_keeps_what_the_file_showed_before_it() {
    const KILLED: Outcome = Outcome::Killed(Limit::Turn);
    let mut tab = Scene::online("main");
    tab.run("hunt.ts");
    tab.end(KILLED);
    let killed = tab.jobs.status.shown.clone();
    assert_eq!(tab.shows(), Some(("hunt.ts", ScriptPhase::ended(&KILLED))));

    tab.send(JobEvent::Start { again: false });
    tab.answer_check(None);
    assert_eq!(tab.shows(), Some(("hunt.ts", ScriptPhase::NeedsInput)));
    assert_eq!(tab.jobs.status.left, killed);

    tab.send(JobEvent::Stop);
    assert_eq!(tab.jobs.status.shown, killed);
    assert_eq!(tab.jobs.status.left, killed);

    tab.send(load("farm.ts", true));
    assert_eq!(tab.jobs.status.left, None);
    tab.answer_check(Some(given()));
    assert_eq!(
        tab.jobs.status.left,
        cut_short("farm.ts"),
        "the run has begun"
    );
}

#[test]
fn a_run_that_ended_has_settled_before_the_walk_after_it_arrives() {
    let mut tab = Scene::online("main");
    tab.tab.safe = true;
    tab.run("hunt.ts");
    tab.arrive();
    assert_eq!(
        tab.jobs.status.left,
        cut_short("hunt.ts"),
        "the run is live"
    );

    tab.end(Outcome::Completed);
    assert_eq!(tab.shows(), Some(("hunt.ts", ScriptPhase::Stopping)));
    let completed = tab.jobs.status.shown.clone().map(|walking| ScriptSummary {
        phase: ScriptPhase::Finished,
        since: Some(tab.tab.now),
        ..walking
    });
    assert_eq!(tab.jobs.status.left, completed);

    tab.arrive();
    assert_eq!(tab.jobs.status.shown, completed);
    assert_eq!(tab.jobs.status.left, completed);
}

#[test]
fn a_file_loaded_to_start_keeps_the_result_it_showed_if_the_start_never_begins() {
    const KILLED: Outcome = Outcome::Killed(Limit::Turn);
    let mut tab = Scene::online("main");
    tab.run("hunt.ts");
    tab.end(KILLED);
    let killed = tab.jobs.status.shown.clone();
    assert_eq!(tab.shows(), Some(("hunt.ts", ScriptPhase::ended(&KILLED))));

    tab.send(load("hunt.ts", true));
    tab.answer_check(None);
    assert_eq!(tab.shows(), Some(("hunt.ts", ScriptPhase::NeedsInput)));
    tab.send(JobEvent::Unasked("hunt.ts".into()));
    assert_eq!(tab.jobs.status.shown, killed);

    tab.send(load("hunt.ts", true));
    tab.send(load("hunt.ts", true));
    tab.send(JobEvent::Stop);
    assert_eq!(tab.jobs.status.shown, killed);

    tab.send(load("farm.ts", true));
    tab.send(JobEvent::Stop);
    assert_eq!(tab.shows(), Some(("farm.ts", ScriptPhase::Loaded)));
}

#[test]
fn a_run_replaced_by_its_own_file_keeps_how_it_ended_if_the_start_never_begins() {
    let mut tab = Scene::online("main");
    tab.run("hunt.ts");
    tab.send(load("hunt.ts", true));
    tab.end(Outcome::Completed);
    tab.answer_check(None);
    assert_eq!(tab.shows(), Some(("hunt.ts", ScriptPhase::NeedsInput)));

    tab.send(JobEvent::Stop);

    let completed = ScriptPhase::ended(&Outcome::Completed);
    assert_eq!(tab.shows(), Some(("hunt.ts", completed)));
}

#[test]
fn a_script_that_logs_out_or_closes_its_tab_is_not_followed_by_a_retreat_or_the_list() {
    for (logout, close_tab) in [(true, false), (false, true)] {
        let mut tab = Scene::online("main");
        tab.tab.safe = true;
        tab.queue(&["a.ts", "b.ts"]);
        tab.arrive();
        let before = tab.done.len();

        tab.end(Outcome::Exited { logout, close_tab });

        assert_eq!(tab.rows(), ["a.ts ended", "b.ts waiting"]);
        assert!(!tab.jobs.status.playing);
        let retreated = |effect: &Effect| matches!(effect, Effect::Retreat(_));
        assert!(!tab.done[before..].iter().any(retreated));
        assert_eq!(tab.runs, 1);
    }
}

#[test]
fn a_list_runs_its_entries_in_order_and_keeps_how_each_ended() {
    let mut tab = Scene::online("main");
    tab.queue(&["a.ts", "b.ts", "c.ts"]);
    tab.end(Outcome::Completed);
    assert_eq!(tab.rows(), ["a.ts ended", "b.ts running", "c.ts waiting"]);

    tab.end(Outcome::Killed(Limit::Turn));
    tab.end(Outcome::Completed);

    assert_eq!(tab.rows(), ["a.ts ended", "b.ts ended", "c.ts ended"]);
    assert!(!tab.jobs.status.playing);
    assert_eq!(
        tab.log,
        [
            "a.ts started 1 of 3",
            "a.ts ended Completed",
            "b.ts started 2 of 3",
            "b.ts ended Killed(Turn)",
            "c.ts started 3 of 3",
            "c.ts ended Completed",
        ]
    );
}

#[test]
fn an_entry_without_inputs_holds_the_list_until_it_gets_them() {
    let mut tab = Scene::online("main");
    let mut first = None;
    tab.edit(|queue| {
        first = Some(queue.add("a.ts".into(), Values::new()));
        queue.add("b.ts".into(), Values::new());
    });
    let first = first.unwrap();

    tab.edit(|queue| {
        queue.set_values(first, None);
        queue.play();
    });
    assert_eq!(tab.runs, 0);
    assert!(tab.jobs.status.playing);

    tab.edit(|queue| queue.set_values(first, Some(Values::new())));
    assert_eq!(tab.rows(), ["a.ts running", "b.ts waiting"]);
}

#[test]
fn emptying_a_queue_offline_does_not_start_new_entries_at_login() {
    for clear in [true, false] {
        let mut tab = Scene::offline();
        tab.queue(&["hunt.ts"]);
        tab.edit(|queue| {
            if clear {
                queue.clear();
            } else {
                queue.remove(queue.waiting[0].id);
            }
        });
        tab.edit(|queue| {
            queue.add("boss.ts".into(), Values::new());
        });
        tab.come_online("main");
        assert_eq!(tab.rows(), ["boss.ts waiting"]);
        assert_eq!(tab.runs, 0);
    }
}

#[test]
fn skipping_goes_on_with_the_list_and_stopping_pauses_it() {
    let mut tab = Scene::online("main");
    tab.queue(&["a.ts", "b.ts", "c.ts"]);

    tab.send(JobEvent::Skip);
    tab.end(Outcome::Stopped);
    assert_eq!(tab.rows(), ["a.ts ended", "b.ts running", "c.ts waiting"]);

    tab.send(JobEvent::Stop);
    tab.end(Outcome::Stopped);
    assert_eq!(tab.rows(), ["a.ts ended", "b.ts ended", "c.ts waiting"]);
    assert_eq!(tab.runs, 2);

    tab.edit(Queue::play);
    assert_eq!(tab.rows(), ["a.ts ended", "b.ts ended", "c.ts running"]);
}

#[test]
fn two_entries_for_one_script_each_run_with_the_values_they_hold_when_they_start() {
    let kills = |kills: u64| -> Values {
        let values = serde_json::json!({ "kills": kills });
        values.as_object().unwrap().clone()
    };
    let mut tab = Scene::online("main");
    let mut second = None;
    tab.edit(|queue| {
        queue.add("hunt.ts".into(), kills(1));
        second = Some(queue.add("hunt.ts".into(), kills(2)));
        queue.play();
    });
    assert_eq!(tab.jobs.status.waiting, 1, "the running entry isn't ahead");

    tab.edit(|queue| queue.set_values(second.unwrap(), Some(kills(3))));
    tab.end(Outcome::Completed);

    let ran: Vec<_> = tab.launches.iter().map(|launch| &launch.inputs).collect();
    assert_eq!(
        ran,
        [&Supplied::Values(kills(1)), &Supplied::Values(kills(3))]
    );
    assert_eq!(tab.jobs.status.waiting, 0);
}

#[test]
fn entries_in_different_tabs_never_share_an_id() {
    let (mut one, mut other) = (Queue::default(), Queue::default());
    assert_ne!(
        one.add("hunt.ts".into(), Values::new()),
        other.add("hunt.ts".into(), Values::new())
    );
}

#[test]
fn every_ask_waits_its_turn_and_a_replacing_ask_runs_first() {
    let mut queue = Queue::default();
    queue.enqueue_request(request("a.ts", 1, false));
    queue.enqueue_request(request("b.ts", 1, false));
    queue.enqueue_request(request("a.ts", 1, false));
    queue.enqueue_request(request("b.ts", 1, true));
    queue.enqueue_request(request("c.ts", 1, true));
    assert_eq!(
        waiting(&queue),
        [
            ("c.ts", Some(kills(1))),
            ("b.ts", Some(kills(1))),
            ("a.ts", Some(kills(1))),
            ("b.ts", Some(kills(1))),
            ("a.ts", Some(kills(1)))
        ]
    );
    assert!(queue.playing);
}

#[test]
fn a_list_takes_another_lists_scripts_after_its_own_and_plays() {
    let mut queue = Queue::default();
    queue.enqueue_request(request("a.ts", 1, false));
    queue.pause();
    let mut other = Queue::default();
    other.enqueue_request(request("b.ts", 1, false));
    other.enqueue_request(request("a.ts", 2, false));

    queue.take(other);

    assert_eq!(
        waiting(&queue),
        [
            ("a.ts", Some(kills(1))),
            ("b.ts", Some(kills(1))),
            ("a.ts", Some(kills(2)))
        ]
    );
    assert!(queue.playing);
}

#[test]
fn a_list_takes_a_replacing_ask_ahead_of_its_own_scripts() {
    let mut queue = Queue::default();
    queue.add("own.ts".into(), kills(1));
    queue.add("farm.ts".into(), kills(1));
    let mut carried = Queue::default();
    carried.enqueue_request(request("hunt.ts", 2, false));
    carried.enqueue_request(request("farm.ts", 3, true));

    queue.take(carried);

    assert_eq!(
        waiting(&queue),
        [
            ("farm.ts", Some(kills(3))),
            ("own.ts", Some(kills(1))),
            ("farm.ts", Some(kills(1))),
            ("hunt.ts", Some(kills(2)))
        ]
    );
}

#[test]
fn editing_the_list_leaves_the_entry_that_runs_alone() {
    let mut tab = Scene::online("main");
    tab.queue(&["a.ts", "b.ts", "c.ts", "d.ts"]);
    tab.end(Outcome::Completed);
    let ids: Vec<QueuedJobId> = tab.jobs.entries().iter().map(|entry| entry.id).collect();

    tab.edit(|queue| queue.move_entry(ids[3], ids[2]));
    tab.edit(|queue| queue.move_entry(ids[1], ids[3]));
    assert_eq!(
        tab.rows(),
        ["a.ts ended", "b.ts running", "d.ts waiting", "c.ts waiting"]
    );

    tab.edit(|queue| queue.remove(ids[1]));
    tab.edit(|queue| queue.remove(ids[2]));
    tab.edit(Queue::clear_finished);
    assert_eq!(tab.rows(), ["b.ts running", "d.ts waiting"]);

    tab.edit(Queue::clear);
    assert_eq!(tab.rows(), ["b.ts running"]);
}

#[test]
fn a_script_run_by_hand_is_not_a_row_in_the_list() {
    let mut tab = Scene::online("main");
    tab.run("hunt.ts");
    assert!(tab.rows().is_empty());

    tab.end(Outcome::Completed);
    assert!(tab.rows().is_empty());
    assert!(tab.jobs.status.can_run);
}

#[test]
fn replacement_keeps_its_inputs_while_the_previous_run_stops() {
    let mut tab = Scene::online("main");
    tab.run("first.ts");
    tab.send(JobEvent::Replace(Launch {
        entry: "next.ts".into(),
        inputs: Supplied::Values(kills(17)),
    }));
    assert_eq!(tab.launches.len(), 1);
    tab.end(Outcome::Stopped);
    assert_eq!(tab.launches[1].entry, Path::new("next.ts"));
    assert_eq!(tab.launches[1].inputs, Supplied::Values(kills(17)));
}

#[test]
fn the_queue_plays_on_after_a_replacement_answers_the_question() {
    for (replacement, then) in [("hunt.ts", "running"), ("boss.ts", "waiting")] {
        let mut tab = Scene::online("main");
        tab.send(load("hunt.ts", true));
        tab.answer_check(None);
        tab.queue(&["later.ts"]);
        tab.send(JobEvent::Replace(launch(replacement)));
        assert!(tab.done.contains(&Effect::Unask));
        assert_eq!(tab.shows(), Some((replacement, ScriptPhase::Running)));
        tab.end(Outcome::Completed);
        assert_eq!(tab.rows(), [format!("later.ts {then}")], "{replacement}");
    }
}
