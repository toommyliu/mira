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
    fn replace_batch(&mut self, scripts: &[(&str, u32)]) {
        let effects = self.jobs.replace_batch(&steps(scripts), &self.tab);
        self.carry_out(effects);
    }

    fn enqueue_batch(&mut self, scripts: &[(&str, u32)]) {
        let effects = self.jobs.enqueue_batch(&steps(scripts), &self.tab);
        self.carry_out(effects);
    }

    fn ran(&self) -> Vec<(&str, Supplied)> {
        self.launches
            .iter()
            .map(|launch| (launch.entry.to_str().unwrap(), launch.inputs.clone()))
            .collect()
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
    let effects = tab.jobs.enqueue_batch(&batch, &tab.tab);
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
