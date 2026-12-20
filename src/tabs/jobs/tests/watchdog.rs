use super::*;

const EXITED: Outcome = Outcome::Exited {
    logout: false,
    close_tab: false,
};

#[test]
fn a_run_that_ends_by_itself_while_a_restart_is_planned_does_not_restart() {
    for outcome in [Outcome::Completed, EXITED, Outcome::Killed(Limit::Turn)] {
        let mut tab = Scene::online("main");
        tab.run("hunt.ts");
        tab.watchdog(WatchdogAction::Restart);
        tab.end(outcome.clone());

        assert_eq!(tab.shows(), Some(("hunt.ts", ScriptPhase::ended(&outcome))));
        assert_eq!(tab.runs, 1);
    }
}

#[test]
fn a_run_the_watchdog_is_stopping_can_still_be_stopped_for_good() {
    let mut tab = Scene::online("main");
    tab.run("hunt.ts");
    tab.watchdog(WatchdogAction::Restart);
    assert!(tab.can_stop());

    tab.send(JobEvent::Stop);
    assert!(!tab.can_stop());
    tab.end(Outcome::Stopped);

    assert_eq!(
        tab.shows(),
        Some(("hunt.ts", ScriptPhase::ended(&Outcome::Stopped)))
    );
    assert_eq!(tab.runs, 1);
}

#[test]
fn a_watchdog_fire_for_an_earlier_run_is_ignored() {
    let mut tab = Scene::online("main");
    tab.run("hunt.ts");
    let fired = Fired {
        run: tab.tab.now - Duration::from_secs(60),
        trigger: WatchdogTrigger::Stalled,
        action: WatchdogAction::Restart,
        minutes: 15,
    };
    tab.send(JobEvent::Watchdog {
        fired,
        action: WatchdogAction::Restart,
    });

    assert_eq!(tab.shows(), Some(("hunt.ts", ScriptPhase::Running)));
}

#[test]
fn a_watchdog_fire_without_a_live_run_is_ignored() {
    let mut idle = Scene::online("main");
    idle.watchdog(WatchdogAction::Restart);
    assert_eq!(idle.shows(), None);

    let mut starting = Scene::online("main");
    starting.tab.safe = true;
    starting.run("hunt.ts");
    starting.watchdog(WatchdogAction::Restart);
    assert_eq!(starting.shows(), Some(("hunt.ts", ScriptPhase::Starting)));

    let mut stopping = Scene::online("main");
    stopping.run("hunt.ts");
    stopping.send(JobEvent::Stop);
    stopping.watchdog(WatchdogAction::Restart);
    stopping.end(Outcome::Stopped);
    assert_eq!(
        stopping.log,
        ["hunt.ts started", "hunt.ts ended Stopped"],
        "no watchdog line and no restart"
    );
}

#[test]
fn a_watchdog_fire_is_ignored_while_the_tab_is_offline() {
    let mut tab = Scene::online("main");
    tab.run("hunt.ts");
    tab.go_offline();
    tab.watchdog(WatchdogAction::Restart);

    assert_eq!(tab.shows(), Some(("hunt.ts", ScriptPhase::Running)));
}

#[test]
fn a_run_waiting_for_an_answer_needs_the_person_and_is_not_watched() {
    let mut tab = Scene::online("main");
    tab.run("hunt.ts");
    assert!(tab.jobs.status.watched.is_some());

    tab.jobs.ask(true);
    assert_eq!(tab.shows(), Some(("hunt.ts", ScriptPhase::NeedsInput)));
    assert_eq!(tab.jobs.status.watched, None);
}

#[test]
fn a_watchdog_restart_starts_the_script_again_as_soon_as_the_run_ends() {
    let mut tab = Scene::online("main");
    tab.run("hunt.ts");
    tab.watchdog(WatchdogAction::Restart);
    assert_eq!(tab.shows(), Some(("hunt.ts", ScriptPhase::Stopping)));

    tab.end(Outcome::Stopped);

    assert_eq!(tab.shows(), Some(("hunt.ts", ScriptPhase::Running)));
    assert_eq!(
        tab.log,
        ["hunt.ts started", "hunt.ts watchdog", "hunt.ts started"]
    );
    assert_eq!(tab.launches[1], tab.launches[0]);
}

#[test]
fn naming_the_character_of_a_run_the_watchdog_is_restarting_publishes_that_it_stays() {
    let mut tab = Scene::offline();
    tab.tab.online = true;
    tab.run("hunt.ts");
    tab.watchdog(WatchdogAction::Restart);
    assert!(!tab.jobs.status.keeps);

    tab.send(JobEvent::Identified(AccountId::of("main")));

    assert!(tab.jobs.status.keeps);
    assert_eq!(*tab.jobs.status, tab.jobs.fresh());
    tab.end(Outcome::Stopped);
    assert_eq!(tab.shows(), Some(("hunt.ts", ScriptPhase::Running)));
}

#[test]
fn a_watchdog_relog_starts_the_script_again_only_after_the_tab_dropped_and_returned() {
    let mut tab = Scene::online("main");
    tab.run("hunt.ts");
    tab.watchdog(WatchdogAction::Relogin);
    tab.end(Outcome::Stopped);
    assert!(tab.done.contains(&Effect::Relog));

    tab.send(JobEvent::Online);
    assert_eq!(tab.shows(), Some(("hunt.ts", ScriptPhase::Held)));
    assert_eq!(tab.runs, 1);

    tab.go_offline();
    tab.come_online("main");
    assert_eq!(tab.shows(), Some(("hunt.ts", ScriptPhase::Running)));
    assert_eq!(tab.runs, 2);
}
