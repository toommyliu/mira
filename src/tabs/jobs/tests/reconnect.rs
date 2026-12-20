use super::*;

#[test]
fn a_script_held_for_its_character_is_not_started_by_a_start_request() {
    let mut tab = Scene::online("main");
    tab.run("hunt.ts");
    tab.lose_connection();
    tab.end(Outcome::Stopped);

    tab.send(JobEvent::Start { again: true });
    tab.run("hunt.ts");

    assert_eq!(tab.shows(), Some(("hunt.ts", ScriptPhase::Held)));
    assert_eq!(tab.runs, 1);
}

#[test]
fn a_list_waiting_for_the_tab_to_come_online_can_be_stopped() {
    let mut tab = Scene::offline();
    tab.queue(&["hunt.ts"]);
    assert!(tab.can_stop());

    tab.send(JobEvent::Stop);
    assert!(!tab.can_stop());
    tab.come_online("main");

    assert_eq!(tab.rows(), ["hunt.ts waiting"]);
    assert_eq!(tab.runs, 0);
}

#[test]
fn a_script_held_for_its_character_is_shown_over_the_next_in_the_list() {
    let mut tab = Scene::online("main");
    tab.queue(&["hunt.ts", "farm.ts"]);
    tab.lose_connection();
    tab.end(Outcome::Stopped);

    assert_eq!(tab.shows(), Some(("hunt.ts", ScriptPhase::Held)));
    assert!(tab.can_stop());

    tab.come_online("main");
    assert_eq!(tab.rows(), ["hunt.ts running", "farm.ts waiting"]);
}

#[test]
fn stopping_a_held_script_ends_it_and_nothing_restarts() {
    let mut tab = Scene::online("main");
    tab.queue(&["hunt.ts", "farm.ts"]);
    tab.lose_connection();
    tab.end(Outcome::Stopped);

    tab.send(JobEvent::Stop);
    tab.come_online("main");

    assert_eq!(tab.rows(), ["hunt.ts ended", "farm.ts waiting"]);
    assert_eq!(tab.runs, 1);
}

#[test]
fn a_script_stopped_by_a_lost_connection_starts_again_when_its_character_returns() {
    let mut tab = Scene::online("main");
    tab.run("hunt.ts");
    tab.lose_connection();
    tab.end(Outcome::Stopped);
    assert!(!tab.done.contains(&Effect::Relog));

    tab.come_online("main");

    assert_eq!(tab.shows(), Some(("hunt.ts", ScriptPhase::Running)));
    assert_eq!(
        tab.log,
        ["hunt.ts started", "hunt.ts Interrupted", "hunt.ts started"]
    );
}

#[test]
fn a_held_script_ends_and_pauses_the_list_when_another_character_comes_online() {
    let mut tab = Scene::online("main");
    tab.queue(&["hunt.ts", "farm.ts"]);
    tab.lose_connection();
    tab.end(Outcome::Stopped);

    tab.come_online("alt");

    assert_eq!(
        tab.shows(),
        Some(("hunt.ts", ScriptPhase::ended(&Outcome::Stopped)))
    );
    assert_eq!(tab.log.last().unwrap(), "hunt.ts NotRestarted");
    assert_eq!(tab.rows(), ["hunt.ts ended", "farm.ts waiting"]);
    assert!(!tab.jobs.status.playing);
    assert_eq!(tab.runs, 1);
}

#[test]
fn a_run_stops_for_good_when_another_character_signs_in() {
    let mut tab = Scene::online("main");
    tab.queue(&["hunt.ts", "farm.ts"]);
    tab.go_offline();

    tab.come_online("alt");
    assert!(tab.done.contains(&Effect::Refuse));
    assert_eq!(tab.shows(), Some(("hunt.ts", ScriptPhase::Stopping)));
    assert!(!tab.can_stop());

    tab.end(Outcome::Stopped);
    assert_eq!(tab.rows(), ["hunt.ts ended", "farm.ts waiting"]);
    assert_eq!(tab.log.last().unwrap(), "hunt.ts ended Stopped");
    assert_eq!(tab.runs, 1);
}

#[test]
fn a_list_played_for_one_character_does_not_start_for_another() {
    let mut tab = Scene::online("main");
    tab.go_offline();
    tab.queue(&["hunt.ts"]);
    tab.come_online("alt");

    assert_eq!(tab.shows(), None);
    assert!(!tab.jobs.status.playing);
    assert_eq!(tab.runs, 0);

    tab.go_offline();
    tab.edit(Queue::play);
    tab.come_online("alt");

    assert_eq!(tab.shows(), Some(("hunt.ts", ScriptPhase::Running)));
}

#[test]
fn a_script_listed_while_signing_in_starts_for_that_account_and_no_other() {
    for (who, runs) in [("main", 1), ("alt", 0)] {
        let mut tab = Scene::offline();
        tab.send(JobEvent::SigningIn(AccountId::of("main")));
        tab.queue(&["hunt.ts"]);
        tab.come_online(who);

        assert_eq!(tab.runs, runs, "online as {who}");
    }
}

#[test]
fn an_answer_to_a_retreat_from_before_a_lost_connection_does_not_launch_the_restart() {
    let mut tab = Scene::online("main");
    tab.tab.safe = true;
    tab.run("hunt.ts");
    let earlier = tab.walk();
    tab.lose_connection();
    assert!(tab.recalled(earlier));
    tab.come_online("main");
    assert_eq!(tab.shows(), Some(("hunt.ts", ScriptPhase::Starting)));

    tab.answer(earlier);
    assert_eq!(tab.runs, 0, "the restart waits for its own retreat");

    tab.arrive();
    assert_eq!(tab.shows(), Some(("hunt.ts", ScriptPhase::Running)));
}

#[test]
fn scripts_asked_for_an_account_leave_with_it_and_the_tabs_own_stay_paused() {
    let mut tab = Scene::offline();
    tab.send(JobEvent::SigningIn(AccountId::of("main")));
    tab.edit(|queue| {
        queue.add("own.ts".into(), kills(1));
    });
    tab.edit(|queue| queue.enqueue_request(request("hunt.ts", 2, false)));
    let mut carried = Queue::default();
    carried.enqueue_request(request("farm.ts", 3, false));
    tab.edit(|queue| queue.take(carried));

    tab.send(JobEvent::Identified(AccountId::of("main")));
    assert_eq!(tab.done, []);
    assert_eq!(tab.jobs.queue.waiting.len(), 3);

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
    assert_eq!(*account, AccountId::of("main"));
    assert_eq!(
        waiting(pending_jobs),
        [("hunt.ts", Some(kills(2))), ("farm.ts", Some(kills(3)))]
    );
    assert_eq!(waiting(&tab.jobs.queue), [("own.ts", Some(kills(1)))]);
    assert!(!tab.jobs.queue.playing);
    assert_eq!(tab.runs, 0);
    assert_eq!(*tab.jobs.status, tab.jobs.fresh());
}

#[test]
fn a_script_the_tab_already_lists_leaves_with_the_account_it_is_then_asked_for() {
    let mut tab = Scene::offline();
    tab.send(JobEvent::SigningIn(AccountId::of("main")));
    tab.edit(|queue| {
        queue.add("farm.ts".into(), kills(1));
        queue.add("hunt.ts".into(), kills(1));
        queue.add("own.ts".into(), kills(1));
    });
    tab.edit(|queue| queue.enqueue_request(request("farm.ts", 1, false)));
    let mut carried = Queue::default();
    carried.enqueue_request(request("hunt.ts", 1, false));
    tab.edit(|queue| queue.take(carried));

    tab.come_online("alt");

    let [Effect::Return { pending_jobs, .. }] = &tab.done[..] else {
        panic!("the tab did {:?}", tab.done);
    };
    assert_eq!(
        waiting(pending_jobs),
        [("farm.ts", Some(kills(1))), ("hunt.ts", Some(kills(1)))]
    );
    assert_eq!(waiting(&tab.jobs.queue), [("own.ts", Some(kills(1)))]);
}
