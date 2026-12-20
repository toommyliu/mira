use super::*;
use crate::tabs::requests::ProgressHandle;

#[test]
fn setup_job_during_manual_preflight_joins_only_matching_inputs() {
    for supplied in [5, 6] {
        let mut tab = Scene::online("main");
        tab.send(load("hunt.ts", true));
        let (handle, claim) = ProgressHandle::new();
        let effects = tab.jobs.enqueue(
            JobRequest {
                claim: Some(claim),
                ..request("hunt.ts", 5, false)
            },
            &tab.tab,
        );
        tab.carry_out(effects);
        tab.answer_check(Some(Supplied::Values(kills(supplied))));
        tab.end(Outcome::Completed);
        assert_eq!(tab.runs, if supplied == 5 { 1 } else { 2 });
        assert_eq!(
            matches!(handle.progress(), MemberProgress::Finished(_)),
            supplied == 5
        );
    }
}

#[test]
fn setup_job_promoted_to_the_front_keeps_existing_requests() {
    for carried in [false, true] {
        for manual in [false, true] {
            let (first, earlier) = ProgressHandle::new();
            let (second, later) = ProgressHandle::new();
            let mut queue = Queue::default();
            queue.enqueue_request(request("other.ts", 1, false));
            queue.enqueue_request(JobRequest {
                claim: (!manual).then_some(earlier),
                ..request("hunt.ts", 3, false)
            });
            let replace = JobRequest {
                claim: Some(later),
                ..request("hunt.ts", 3, true)
            };
            if carried {
                let mut launch = Queue::default();
                launch.enqueue_request(replace);
                queue.take(launch);
            } else {
                queue.enqueue_request(replace);
            }
            queue.withdraw(second.target().cancel().unwrap());
            assert_eq!(
                waiting(&queue),
                [("hunt.ts", Some(kills(3))), ("other.ts", Some(kills(1)))]
            );
            if !manual {
                queue.withdraw(first.target().cancel().unwrap());
                assert_eq!(waiting(&queue), [("other.ts", Some(kills(1)))]);
            }
        }
    }
}

#[test]
fn setup_job_joining_an_unnamed_manual_run_only_finishes_for_the_right_account() {
    for who in ["main", "alt"] {
        let (handle, claim) = ProgressHandle::new();
        let mut tab = Scene::offline();
        tab.send(JobEvent::SigningIn(AccountId::of("main")));
        tab.run("hunt.ts");
        let request = JobRequest {
            claim: Some(claim),
            values: Default::default(),
            ..request("hunt.ts", 1, false)
        };
        assert!(tab.jobs.enqueue(request, &tab.tab).is_empty());
        tab.come_online(who);
        assert_eq!(tab.shows(), Some(("hunt.ts", ScriptPhase::Running)));
        tab.end(Outcome::Completed);
        assert_eq!(tab.runs, 1);
        assert_eq!(
            matches!(handle.progress(), MemberProgress::Finished(_)),
            who == "main"
        );
    }
}

#[test]
fn setup_job_adopted_over_another_characters_held_run_stays_queued() {
    let (handle, claim) = ProgressHandle::new();
    let mut tab = Scene::online("alt");
    tab.run("hunt.ts");
    tab.lose_connection();
    tab.end(Outcome::Stopped);

    let mut pending = Queue::default();
    pending.enqueue_request(JobRequest {
        claim: Some(claim),
        ..request("hunt.ts", 1, false)
    });
    tab.send(JobEvent::Identified(AccountId::of("main")));
    tab.send(JobEvent::SigningIn(AccountId::of("main")));
    let effects = tab.jobs.take(pending, &tab.tab);
    tab.carry_out(effects);
    tab.tab.online = true;
    tab.send(JobEvent::Online);
    assert_eq!(tab.rows(), ["hunt.ts waiting"]);
    assert!(matches!(handle.progress(), MemberProgress::Paused(_)));

    tab.edit(Queue::play);
    tab.end(Outcome::Completed);
    assert!(matches!(handle.progress(), MemberProgress::Finished(_)));
}

#[test]
fn setup_job_returned_from_a_paused_tab_can_be_stopped_in_a_playing_queue() {
    let (handle, claim) = ProgressHandle::new();
    let mut tab = Scene::offline();
    tab.send(JobEvent::SigningIn(AccountId::of("main")));
    tab.edit(|queue| {
        queue.enqueue_request(JobRequest {
            claim: Some(claim),
            ..request("hunt.ts", 1, false)
        })
    });
    tab.send(JobEvent::Stop);
    tab.come_online("alt");
    let Some(Effect::Return {
        pending_jobs: returned,
        ..
    }) = tab.done.pop()
    else {
        panic!("the job should return to the original account");
    };
    let mut pending = Queue::default();
    pending.enqueue_request(request("other.ts", 1, false));
    pending.take(returned);
    assert!(pending.withdraw(handle.target().cancel().unwrap()));
    assert_eq!(waiting(&pending), [("other.ts", Some(kills(1)))]);
}

#[test]
fn setup_job_returning_a_replacement_joins_the_new_tabs_matching_run() {
    let (handle, claim) = ProgressHandle::new();
    let mut first = Scene::offline();
    first.send(JobEvent::SigningIn(AccountId::of("main")));
    first.edit(|queue| {
        queue.enqueue_request(JobRequest {
            claim: Some(claim),
            values: Default::default(),
            ..request("hunt.ts", 1, true)
        })
    });
    first.come_online("alt");
    let Some(Effect::Return {
        account,
        pending_jobs,
    }) = first.done.pop()
    else {
        panic!("the job should return to the original account");
    };
    assert_eq!(account, AccountId::of("main"));
    let mut next = Scene::online("main");
    next.run("hunt.ts");
    assert!(next.jobs.take(pending_jobs, &next.tab).is_empty());
    next.end(Outcome::Completed);
    assert_eq!(next.runs, 1);
    assert!(matches!(handle.progress(), MemberProgress::Finished(_)));
}

#[test]
fn setup_job_restoring_a_failure_after_switching_accounts_drops_its_claims() {
    for asking in [false, true] {
        let (handle, claim) = ProgressHandle::new();
        let mut tab = Scene::online("main");
        tab.edit(|queue| {
            queue.enqueue_request(JobRequest {
                claim: Some(claim),
                ..request("hunt.ts", 1, false)
            })
        });
        tab.end(Outcome::Killed(Limit::Turn));
        tab.send(JobEvent::Start { again: false });
        if asking {
            tab.answer_check(None);
        }
        tab.come_online("alt");
        assert!(tab.jobs.status.can_retry);
        tab.send(JobEvent::Start { again: true });
        tab.end(Outcome::Completed);
        assert_eq!(handle.progress(), MemberProgress::Inactive);
    }
}

#[test]
fn setup_job_retry_expires_old_confirmations_and_stays_with_its_account() {
    for who in ["main", "alt"] {
        let (handle, claim) = ProgressHandle::new();
        let mut tab = Scene::online("main");
        tab.edit(|queue| {
            queue.enqueue_request(JobRequest {
                claim: Some(claim),
                ..request("hunt.ts", 1, false)
            });
        });
        let stale = handle.target();
        tab.end(Outcome::Killed(Limit::Turn));
        tab.come_online(who);
        tab.send(JobEvent::Start { again: true });
        assert_eq!(stale.cancel(), None);
        assert_eq!(tab.runs, 2);
        if who == "main" {
            let id = handle.target().cancel().unwrap();
            assert_eq!(tab.jobs.withdraw(id, &tab.tab), [Effect::Stop]);
        } else {
            assert_eq!(handle.target().cancel(), None);
            tab.end(Outcome::Completed);
            assert_eq!(handle.progress(), MemberProgress::Inactive);
        }
    }
}

#[test]
fn setup_job_stopped_offline_only_resumes_work_still_queued_at_stop() {
    for (queued, withdrawn) in [(false, false), (true, false), (true, true)] {
        let (first, current) = ProgressHandle::new();
        let (second, next) = ProgressHandle::new();
        let mut tab = Scene::online("main");
        tab.edit(|queue| {
            queue.enqueue_request(JobRequest {
                claim: Some(current),
                ..request("first.ts", 1, false)
            });
            if queued {
                queue.enqueue_request(JobRequest {
                    claim: Some(next),
                    ..request("second.ts", 1, false)
                });
            }
        });
        tab.lose_connection();
        let id = first.target().cancel().unwrap();
        tab.jobs.withdraw(id, &tab.tab);
        if withdrawn {
            let id = second.target().cancel().unwrap();
            tab.jobs.withdraw(id, &tab.tab);
        }
        tab.end(Outcome::Stopped);
        tab.edit(|queue| {
            queue.add("manual.ts".into(), Values::new());
        });
        tab.come_online("main");
        if queued && !withdrawn {
            assert_eq!(
                tab.rows(),
                ["first.ts ended", "second.ts running", "manual.ts waiting"]
            );
        } else {
            assert_eq!(tab.rows(), ["first.ts ended", "manual.ts waiting"]);
        }
    }
}

#[test]
fn setup_job_withdrawing_the_last_waiter_keeps_the_running_list_playing() {
    let (handle, claim) = ProgressHandle::new();
    let mut tab = Scene::offline();
    tab.edit(|queue| {
        queue.enqueue_request(request("first.ts", 1, false));
        queue.enqueue_request(JobRequest {
            claim: Some(claim),
            ..request("second.ts", 1, false)
        });
    });
    tab.come_online("main");
    let id = handle.target().cancel().unwrap();
    assert!(tab.jobs.withdraw(id, &tab.tab).is_empty());
    assert!(tab.jobs.status.can_skip);
    tab.edit(|queue| {
        queue.add("third.ts".into(), Values::new());
    });
    tab.end(Outcome::Completed);
    assert_eq!(tab.rows(), ["first.ts ended", "third.ts running"]);
}

#[test]
fn stopping_one_running_setup_advances_to_the_next_job() {
    let (handle, claim) = ProgressHandle::new();
    let mut tab = Scene::online("main");
    tab.edit(|queue| {
        queue.enqueue_request(JobRequest {
            claim: Some(claim),
            ..request("first.ts", 1, false)
        });
        queue.enqueue_request(request("next.ts", 1, false));
    });
    let id = handle.target().cancel().unwrap();
    let effects = tab.jobs.withdraw(id, &tab.tab);
    assert_eq!(effects, [Effect::Stop]);
    tab.end(Outcome::Stopped);
    assert_eq!(tab.rows(), ["first.ts ended", "next.ts running"]);
}

#[test]
fn a_launch_merging_into_a_manual_entry_cannot_cancel_it_or_claim_its_later_completion() {
    let (handle, claim) = ProgressHandle::new();
    let mut tab = Scene::offline();
    let mut launch = Queue::default();
    launch.enqueue_request(JobRequest {
        claim: Some(claim),
        ..request("same.ts", 1, false)
    });
    tab.edit(|queue| {
        queue.add("same.ts".into(), kills(2));
        queue.take(launch);
    });
    let id = handle.target().cancel().unwrap();
    assert!(tab.jobs.withdraw(id, &tab.tab).is_empty());
    tab.come_online("main");
    assert_eq!(tab.rows(), ["same.ts running"]);
    tab.end(Outcome::Completed);
    assert_eq!(handle.progress(), MemberProgress::Inactive);
}
