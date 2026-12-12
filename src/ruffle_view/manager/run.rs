use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    rc::Rc,
    time::Instant,
};

use futures::future::Shared;
use gpui::{Global, Task};

use super::super::{
    account_card::{Presence, Status},
    client::Home,
    queue::EntryId,
    requests::{Claim, Progress, Receipt, Target},
};
use crate::{
    accounts::AccountId,
    setups::{Setup, SetupId},
};

pub(crate) type Reached = Shared<Task<bool>>;

#[derive(Default)]
pub(crate) struct Runs {
    started: HashMap<SetupId, Run>,
    starting: Rc<HashMap<SetupId, Starting>>,
}

pub(crate) struct Run {
    pub(super) script: PathBuf,
    pub(super) started: Instant,
    members: HashMap<AccountId, Receipt>,
}

impl Run {
    #[cfg(test)]
    pub(super) fn fixture(&mut self, member: AccountId, progress: Progress) {
        self.members.insert(member, Receipt::at(progress));
    }

    pub(super) fn request(&mut self, member: AccountId) -> (Rc<Claim>, Option<EntryId>) {
        let (receipt, claim) = Receipt::new();
        let previous = self.members.insert(member, receipt);
        (claim, previous.as_ref().and_then(Receipt::queued))
    }

    pub(super) fn queued(&self, account: &AccountId) -> Option<EntryId> {
        self.members.get(account)?.queued()
    }

    pub(super) fn into_queued(self) -> Vec<(AccountId, EntryId)> {
        self.members
            .into_iter()
            .filter_map(|(account, receipt)| Some((account, receipt.queued()?)))
            .collect()
    }

    pub(super) fn finished(&self, member: &AccountId) -> Option<Instant> {
        match self.members.get(member)?.progress() {
            Progress::Finished(at) => Some(at),
            _ => None,
        }
    }

    pub(super) fn work(&self, setup: &Setup) -> Stoppable {
        let mut found = Stoppable::default();
        for member in &setup.members {
            let id = member.id();
            let Some(receipt) = self.members.get(&id) else {
                continue;
            };
            match receipt.progress() {
                Progress::Running(_) => found.running.push(id),
                Progress::Waiting(_) | Progress::Held(_) | Progress::Opening => {
                    found.waiting.push(id)
                }
                _ => {}
            }
        }
        found
    }

    pub(super) fn targets(&self, accounts: Vec<AccountId>) -> Vec<(AccountId, Target)> {
        accounts
            .into_iter()
            .map(|id| {
                let target = self.members[&id].target();
                (id, target)
            })
            .collect()
    }
}

#[derive(Clone)]
pub(crate) struct Starting {
    pub(super) home: Home,
    pub(super) reached: Reached,
    pub(super) attempt: Rc<()>,
}

impl Global for Runs {}

impl Runs {
    pub(super) fn run(&self, setup: SetupId) -> Option<&Run> {
        self.started.get(&setup)
    }

    pub(super) fn started(&self, setup: SetupId) -> Option<Instant> {
        self.run(setup).map(|run| run.started)
    }

    pub(crate) fn latest_request_revision(&self, setup: SetupId) -> Option<u64> {
        self.run(setup)?
            .members
            .values()
            .map(Receipt::revision)
            .max()
    }

    pub(super) fn begin(
        &mut self,
        setup: SetupId,
        script: &Path,
        fresh: bool,
        now: Instant,
    ) -> (&mut Run, Option<Run>) {
        let previous = if fresh || self.run(setup).is_some_and(|run| run.script != script) {
            self.forget(setup)
        } else {
            None
        };
        let run = self.started.entry(setup).or_insert_with(|| Run {
            script: script.to_owned(),
            started: now,
            members: HashMap::new(),
        });
        (run, previous)
    }

    pub(super) fn forget(&mut self, setup: SetupId) -> Option<Run> {
        if self.starting.contains_key(&setup) {
            Rc::make_mut(&mut self.starting).remove(&setup);
        }
        self.started.remove(&setup)
    }

    pub(super) fn remove_member(&mut self, setup: SetupId, member: &AccountId) -> Option<EntryId> {
        let receipt = self.started.get_mut(&setup)?.members.remove(member)?;
        self.cancel_if_stopped(setup);
        receipt.queued()
    }

    pub(super) fn cancel_if_stopped(&mut self, setup: SetupId) {
        if self.starting.contains_key(&setup)
            && self.run(setup).is_none_or(|run| {
                !run.members
                    .values()
                    .any(|request| request.progress() == Progress::Opening)
            })
        {
            Rc::make_mut(&mut self.starting).remove(&setup);
        }
    }

    pub(crate) fn openings(&self) -> Rc<HashMap<SetupId, Starting>> {
        self.starting.clone()
    }

    pub(super) fn open(&mut self, setup: SetupId, starting: Starting) {
        Rc::make_mut(&mut self.starting).insert(setup, starting);
    }

    pub(super) fn land(&mut self, setup: SetupId, attempt: &Rc<()>) {
        if self
            .starting
            .get(&setup)
            .is_some_and(|start| Rc::ptr_eq(&start.attempt, attempt))
        {
            Rc::make_mut(&mut self.starting).remove(&setup);
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Start {
    Continue,
    Fresh,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Conflicts {
    Ask,
    Replace,
    Leave,
}

#[derive(Default, Debug, PartialEq, Eq)]
pub(super) struct Plan {
    pub(super) start: Vec<AccountId>,
    pub(super) conflicts: Vec<AccountId>,
    pub(super) join: Vec<AccountId>,
}

pub(super) fn plan(
    setup: &Setup,
    presences: &HashMap<AccountId, Presence>,
    done: &HashSet<AccountId>,
    start: Start,
) -> Plan {
    let mut plan = Plan::default();
    let Some(script) = setup.script.as_deref() else {
        return plan;
    };
    for member in &setup.members {
        let id = member.id();
        let Some(presence) = presences.get(&id) else {
            continue;
        };
        if presence.broken() || (start == Start::Continue && done.contains(&id)) {
            continue;
        }
        match reach(presence, script) {
            Reach::Start => plan.start.push(id),
            Reach::Replace(_) => plan.conflicts.push(id),
            Reach::LogIn | Reach::Leave => plan.join.push(id),
        }
    }
    plan
}

#[derive(Debug, PartialEq, Eq)]
pub(in crate::ruffle_view) enum Reach<'a> {
    Start,
    Replace(&'a Path),
    LogIn,
    Leave,
}

pub(in crate::ruffle_view) fn reach<'a>(presence: &'a Presence, script: &Path) -> Reach<'a> {
    match presence.busy_with() {
        None => Reach::Start,
        Some(kept) if kept != script => Reach::Replace(kept),
        Some(_) if presence.signed_out() => Reach::LogIn,
        Some(_) => Reach::Leave,
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Filter {
    Done,
    Running,
    Starting,
    Needs,
    Rest,
    NotOpen,
}

pub(super) const RUN_FILTERS: [Filter; 5] = [
    Filter::Done,
    Filter::Running,
    Filter::Starting,
    Filter::Needs,
    Filter::Rest,
];

pub(super) const ROSTER_FILTERS: [Filter; 4] = [
    Filter::Running,
    Filter::Starting,
    Filter::Needs,
    Filter::NotOpen,
];

impl Filter {
    pub(super) fn admits(self, status: Status) -> bool {
        match self {
            Filter::Done => status == Status::Done,
            Filter::Running => status == Status::Running,
            Filter::Starting => status == Status::Starting,
            Filter::Needs => status.needs_you(),
            Filter::Rest => matches!(status, Status::Idle | Status::NotOpen),
            Filter::NotOpen => status == Status::NotOpen,
        }
    }

    pub(super) fn name(self) -> &'static str {
        match self {
            Filter::Done => "Done",
            Filter::Running => "Running",
            Filter::Starting => "Starting",
            Filter::Needs => "Needs you",
            Filter::Rest => "Not started",
            Filter::NotOpen => "Not open",
        }
    }
}

pub(super) fn count(statuses: &[Status], filter: Filter) -> usize {
    statuses
        .iter()
        .filter(|status| filter.admits(**status))
        .count()
}

pub(super) fn any_failed(statuses: &[Status]) -> bool {
    statuses.contains(&Status::Failed)
}

#[derive(Default, Debug, PartialEq, Eq)]
pub(super) struct Stoppable {
    pub(super) running: Vec<AccountId>,
    pub(super) waiting: Vec<AccountId>,
}

impl Stoppable {
    pub(super) fn is_empty(&self) -> bool {
        self.running.is_empty() && self.waiting.is_empty()
    }

    pub(super) fn all(&self) -> Vec<AccountId> {
        self.running.iter().chain(&self.waiting).cloned().collect()
    }
}

pub(super) fn stoppable<'a>(
    presences: impl IntoIterator<Item = (AccountId, &'a Presence)>,
) -> Stoppable {
    let mut found = Stoppable::default();
    for (id, presence) in presences {
        if presence.running().is_some() {
            found.running.push(id);
        } else if presence.queued().is_some() {
            found.waiting.push(id);
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::{
        ruffle_view::{
            Login, ScriptPhase, ScriptStatus,
            account_card::{
                Waits,
                tests::{online, queued, signing_in},
            },
        },
        setups::Member,
    };

    fn id(username: &str) -> AccountId {
        AccountId::of(username)
    }

    fn setup(members: &[&str]) -> Setup {
        Setup::new(
            SetupId::numbered(1),
            "Daily".into(),
            Some("/s/daily.ts".into()),
            members
                .iter()
                .map(|username| Member {
                    assignment: None,
                    username: (*username).into(),
                })
                .collect(),
        )
    }

    #[test]
    fn continue_skips_accounts_done_this_run_and_a_fresh_start_includes_them() {
        let setup = setup(&["main", "alt1", "alt2", "gone"]);
        let presences = HashMap::from([
            (id("main"), online("/s/daily.ts", ScriptPhase::Finished)),
            (id("alt1"), Presence::Closed(None)),
            (id("alt2"), online("/s/daily.ts", ScriptPhase::Stopped)),
        ]);
        let done = HashSet::from([id("main")]);
        assert_eq!(
            plan(&setup, &presences, &done, Start::Continue).start,
            [id("alt1"), id("alt2")]
        );
        assert_eq!(
            plan(&setup, &presences, &done, Start::Fresh).start,
            [id("main"), id("alt1"), id("alt2")]
        );
    }

    #[test]
    fn starting_joins_the_same_script_and_asks_about_another() {
        let setup = setup(&["main", "alt1", "alt2", "alt3"]);
        let Presence::Open(mut dropped) = online("/s/daily.ts", ScriptPhase::Running) else {
            unreachable!()
        };
        dropped.login = Login::Disconnected;
        let presences = HashMap::from([
            (id("main"), online("/s/daily.ts", ScriptPhase::Running)),
            (id("alt1"), online("/s/hunt.ts", ScriptPhase::NeedsInput)),
            (id("alt2"), Presence::Waiting(Waits::ToLogIn(dropped))),
            (id("alt3"), online("/s/hunt.ts", ScriptPhase::Finished)),
        ]);
        assert_eq!(
            plan(&setup, &presences, &HashSet::new(), Start::Fresh),
            Plan {
                start: vec![id("alt3")],
                conflicts: vec![id("alt1")],
                join: vec![id("main"), id("alt2")],
            }
        );
    }

    #[test]
    fn starting_reaches_a_script_on_its_way_out_and_leaves_one_the_tab_will_restart() {
        let setup = setup(&["main", "alt1", "alt2", "alt3", "alt4", "alt5", "alt6"]);
        let Presence::Open(mut dropped) = online("/s/daily.ts", ScriptPhase::Held) else {
            unreachable!()
        };
        dropped.login = Login::Disconnected;
        let restarting = |entry: &str| {
            let Presence::Open(mut summary) = online(entry, ScriptPhase::Stopping) else {
                unreachable!()
            };
            summary.script = Arc::new(ScriptStatus {
                keeps: true,
                ..(*summary.script).clone()
            });
            Presence::Open(summary)
        };
        let presences = HashMap::from([
            (id("main"), online("/s/daily.ts", ScriptPhase::Stopping)),
            (id("alt1"), online("/s/hunt.ts", ScriptPhase::Stopping)),
            (id("alt2"), Presence::Open(dropped)),
            (id("alt3"), online("/s/hunt.ts", ScriptPhase::Held)),
            (id("alt4"), online("/s/hunt.ts", ScriptPhase::Queued)),
            (id("alt5"), restarting("/s/daily.ts")),
            (id("alt6"), restarting("/s/hunt.ts")),
        ]);
        assert_eq!(
            plan(&setup, &presences, &HashSet::new(), Start::Fresh),
            Plan {
                start: vec![id("main"), id("alt1"), id("alt4")],
                conflicts: vec![id("alt3"), id("alt6")],
                join: vec![id("alt2"), id("alt5")],
            }
        );
    }

    #[test]
    fn account_stop_includes_any_running_or_waiting_script() {
        let waiting = Presence::Waiting(Waits::ToOpen(Some(queued("/s/daily.ts"))));
        let queued = online("/s/daily.ts", ScriptPhase::Queued);
        let other = online("/s/hunt.ts", ScriptPhase::Running);
        let running = online("/s/daily.ts", ScriptPhase::Running);
        let idle = signing_in(Login::Online);
        let presences = HashMap::from([
            (id("main"), running),
            (id("alt1"), waiting),
            (id("alt2"), queued),
            (id("alt3"), other),
            (id("alt4"), idle),
        ]);
        let all = ["main", "alt1", "alt2", "alt3", "alt4"]
            .map(|username| (id(username), &presences[&id(username)]));
        assert_eq!(
            stoppable(all),
            Stoppable {
                running: vec![id("main"), id("alt3")],
                waiting: vec![id("alt1"), id("alt2")],
            }
        );
    }

    #[test]
    fn a_run_goes_on_until_a_fresh_start_or_a_start_of_another_script() {
        let daily = SetupId::numbered(1);
        let first = Instant::now();
        let later = first + std::time::Duration::from_secs(60);
        let mut runs = Runs::default();

        runs.begin(daily, Path::new("/s/daily.ts"), false, first);
        runs.begin(daily, Path::new("/s/daily.ts"), false, later);
        assert_eq!(runs.started(daily), Some(first));

        runs.begin(daily, Path::new("/s/hunt.ts"), false, later);
        let run = runs.run(daily).unwrap();
        assert_eq!(
            (run.script.as_path(), run.started),
            (Path::new("/s/hunt.ts"), later)
        );

        runs.begin(daily, Path::new("/s/hunt.ts"), true, first);
        assert_eq!(runs.started(daily), Some(first));
    }

    #[test]
    fn player_failure_leaves_the_broken_tab_out_of_a_setup_start() {
        let setup = setup(&["main", "alt"]);
        let presences = HashMap::from([
            (
                id("main"),
                signing_in(Login::Broken("Renderer failed".into())),
            ),
            (id("alt"), Presence::Closed(None)),
        ]);
        assert_eq!(
            plan(&setup, &presences, &HashSet::new(), Start::Fresh),
            Plan {
                start: vec![id("alt")],
                ..Plan::default()
            }
        );
    }

    #[test]
    fn filters_count_the_statuses_they_name() {
        let statuses = [
            Status::Done,
            Status::Running,
            Status::NeedsYou,
            Status::Failed,
            Status::Idle,
            Status::NotOpen,
        ];
        let counts: Vec<_> = RUN_FILTERS
            .iter()
            .map(|filter| count(&statuses, *filter))
            .collect();
        assert_eq!(counts, [1, 1, 0, 2, 2]);
        assert_eq!(count(&statuses, Filter::NotOpen), 1);
        assert!(any_failed(&statuses));
    }
}
