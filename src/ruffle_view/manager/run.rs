use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    rc::{Rc, Weak},
    sync::Arc,
    time::Instant,
};

use futures::future::Shared;
use gpui::{App, BorrowAppContext as _, Global, Subscription, Task};

use super::super::{
    InputRead,
    account_card::{Presence, Status},
    client::Home,
};
use crate::{
    accounts::{
        AccountId,
        setups::{Assignment, Setup, SetupId},
    },
    schedules,
    script_inputs::{self, Definition},
    tabs::{
        jobs::{ScriptStatus, input_hash},
        queue::EntryId,
        requests::{CancelTarget, JobClaim, MemberProgress, ProgressHandle},
    },
};

pub(crate) type Reached = Shared<Task<bool>>;

#[derive(Default)]
pub(crate) struct Runs {
    started: HashMap<SetupId, Run>,
    starting: HashMap<SetupId, Starting>,
    inputs: Option<Subscription>,
    refreshes: RefCell<HashMap<PathBuf, Task<()>>>,
}

pub(crate) struct Run {
    pub(super) script: PathBuf,
    pub(super) started: Instant,
    pub(super) latest_opening: Weak<Attempt>,
    members: HashMap<AccountId, MemberRun>,
    pub(super) inputs: HashMap<Assignment, Inputs>,
}

struct MemberRun {
    handle: ProgressHandle,
    assignment: Assignment,
    hash: u64,
}

pub(super) struct Inputs {
    definition: Option<Rc<Definition>>,
    pub(super) hash: Option<u64>,
}

impl Inputs {
    pub(super) fn new(inputs: &schedules::ResolvedInputs) -> Self {
        Self {
            definition: inputs.definition.clone(),
            hash: Some(input_hash(&inputs.values)),
        }
    }

    fn current(&self, assignment: &Assignment, cx: &App) -> Option<u64> {
        let inputs = script_inputs::cached_inputs(&assignment.script, cx)?;
        let values = match assignment.preset {
            Some(id) => &inputs.preset(id)?.values,
            None => &inputs.current,
        };
        Some(match &self.definition {
            Some(definition) => input_hash(&definition.resolve(values).ok()?),
            None if assignment.preset.is_some() => return None,
            None => input_hash(values),
        })
    }
}

impl Run {
    #[cfg(test)]
    pub(super) fn fixture(&mut self, member: AccountId, progress: MemberProgress) {
        let assignment = Assignment {
            script: self.script.clone(),
            preset: None,
        };
        let hash = input_hash(&Default::default());
        self.inputs.insert(
            assignment.clone(),
            Inputs {
                definition: None,
                hash: Some(hash),
            },
        );
        self.members.insert(
            member,
            MemberRun {
                handle: ProgressHandle::at(progress),
                assignment,
                hash,
            },
        );
    }

    pub(super) fn request(
        &mut self,
        member: AccountId,
        assignment: Assignment,
        hash: u64,
    ) -> (Rc<JobClaim>, Option<EntryId>) {
        let (handle, claim) = ProgressHandle::with_preset(assignment.preset);
        let previous = self.members.insert(
            member,
            MemberRun {
                handle,
                assignment,
                hash,
            },
        );
        (claim, previous.and_then(|m| m.handle.queued()))
    }

    pub(super) fn retain_inputs(&mut self) {
        let used: HashSet<_> = self.members.values().map(|m| &m.assignment).collect();
        self.inputs
            .retain(|assignment, _| used.contains(assignment));
    }

    pub(super) fn queued(&self, account: &AccountId) -> Option<EntryId> {
        self.members.get(account)?.handle.queued()
    }

    pub(super) fn reusable(
        &self,
        account: &AccountId,
        script: &Path,
        hash: u64,
    ) -> Option<EntryId> {
        let old = self.members.get(account)?;
        let entry = old.handle.queued()?;
        (old.assignment.script == script && old.hash == hash).then_some(entry)
    }

    pub(super) fn into_queued(self) -> Vec<(AccountId, EntryId)> {
        self.members
            .into_iter()
            .filter_map(|(account, member)| Some((account, member.handle.queued()?)))
            .collect()
    }

    pub(super) fn finished(&self, member: &AccountId) -> Option<Instant> {
        match self.members.get(member)?.handle.progress() {
            MemberProgress::Finished(at) => Some(at),
            _ => None,
        }
    }

    pub(super) fn done(
        &self,
        setup: &Setup,
        inputs: &HashMap<Assignment, Inputs>,
    ) -> HashSet<AccountId> {
        setup
            .members
            .iter()
            .filter_map(|member| {
                let id = member.id();
                let old = self.members.get(&id)?;
                if !matches!(old.handle.progress(), MemberProgress::Finished(_)) {
                    return None;
                }
                let matches = match &member.assignment {
                    Some(assignment) => assignment == &old.assignment,
                    None => {
                        setup.script.as_ref() == Some(&old.assignment.script)
                            && setup.preset == old.assignment.preset
                    }
                };
                (matches && inputs.get(&old.assignment)?.hash == Some(old.hash)).then_some(id)
            })
            .collect()
    }

    pub(super) fn work(&self, setup: &Setup) -> Stoppable {
        let mut found = Stoppable::default();
        for member in &setup.members {
            let id = member.id();
            let Some(member) = self.members.get(&id) else {
                continue;
            };
            match member.handle.progress() {
                MemberProgress::Running(_) => found.running.push(id),
                MemberProgress::Waiting(_) | MemberProgress::Held(_) | MemberProgress::Opening => {
                    found.waiting.push(id)
                }
                _ => {}
            }
        }
        found
    }

    pub(super) fn targets(&self, accounts: Vec<AccountId>) -> Vec<(AccountId, CancelTarget)> {
        accounts
            .into_iter()
            .map(|id| {
                let target = self.members[&id].handle.target();
                (id, target)
            })
            .collect()
    }
}

type Attempt = HashMap<AccountId, (Assignment, u64)>;

#[derive(Clone)]
pub(crate) struct Starting {
    pub(super) home: Home,
    pub(super) reached: Reached,
    pub(super) attempt: Rc<Attempt>,
}

impl Global for Runs {}

impl Runs {
    pub(crate) fn refresh_finished(cx: &App) {
        let Some(runs) = cx.try_global::<Self>() else {
            return;
        };
        // Describing Skua scripts launches the compiler. Reuse their normal input reads.
        let scripts: HashSet<_> = runs
            .started
            .values()
            .flat_map(|run| run.members.values())
            .filter(|member| matches!(member.handle.progress(), MemberProgress::Finished(_)))
            .map(|member| &member.assignment.script)
            .filter(|path| !crate::packages::is_skua_script(path))
            .collect();
        for script in scripts {
            let path = script.clone();
            let read = super::super::inputs_form::read_static(path.clone(), cx);
            let task = cx.spawn(async move |cx| {
                let read = read.await;
                cx.update(|cx| Self::refresh_script(&path, &read, cx));
            });
            runs.refreshes.borrow_mut().insert(script.clone(), task);
        }
    }

    pub(crate) fn refresh_script(path: &Path, read: &InputRead, cx: &mut App) {
        let Some(runs) = cx.try_global::<Self>() else {
            return;
        };
        runs.refreshes.borrow_mut().remove(path);
        let Some(definition) = read
            .as_ref()
            .ok()
            .and_then(|read| read.inputs.as_ref().ok())
        else {
            return;
        };
        let changed = runs.started.values().any(|run| {
            run.inputs.iter().any(|(assignment, inputs)| {
                assignment.script == path && inputs.definition.as_deref() != definition.as_ref()
            })
        });
        if !changed {
            return;
        }
        let definition = definition.clone().map(Rc::new);
        cx.update_global::<Self, _>(|runs, cx| {
            for run in runs.started.values_mut() {
                for (assignment, inputs) in &mut run.inputs {
                    if assignment.script == path {
                        inputs.definition = definition.clone();
                        inputs.hash = inputs.current(assignment, cx);
                    }
                }
            }
        });
    }

    pub(super) fn watching<'a>(
        cx: &'a mut App,
        current: &HashMap<Assignment, Inputs>,
    ) -> &'a mut Self {
        if cx.default_global::<Self>().inputs.is_none() {
            let watch = cx.observe_global::<script_inputs::ScriptInputStore>(|cx| {
                let mut changed = Vec::new();
                for (id, run) in &cx.global::<Self>().started {
                    for (assignment, inputs) in &run.inputs {
                        let hash = inputs.current(assignment, cx);
                        if hash != inputs.hash {
                            changed.push((*id, assignment.clone(), hash));
                        }
                    }
                }
                if changed.is_empty() {
                    return;
                }
                let runs = cx.global_mut::<Self>();
                for (id, assignment, hash) in changed {
                    let run = runs.started.get_mut(&id).unwrap();
                    run.inputs.get_mut(&assignment).unwrap().hash = hash;
                }
            });
            cx.global_mut::<Self>().inputs = Some(watch);
        }
        let runs = cx.global_mut::<Self>();
        // A new launch already read these scripts. Discard any older background reads.
        for assignment in current.keys() {
            runs.refreshes.get_mut().remove(&assignment.script);
        }
        runs
    }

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
            .map(|m| m.handle.revision())
            .max()
    }

    pub(super) fn begin(
        &mut self,
        setup: SetupId,
        script: &Path,
        fresh: bool,
        now: Instant,
    ) -> (&mut Run, Option<Run>) {
        let opening = self.starting.remove(&setup);
        let mut previous = if fresh || self.run(setup).is_some_and(|run| run.script != script) {
            self.started.remove(&setup)
        } else {
            None
        };
        let run = self.started.entry(setup).or_insert_with(|| Run {
            script: script.to_owned(),
            started: now,
            latest_opening: Weak::new(),
            members: HashMap::new(),
            inputs: HashMap::new(),
        });
        run.latest_opening = Weak::new();
        if opening.is_some() {
            run.members
                .retain(|_, member| member.handle.progress() != MemberProgress::Opening);
        }
        if !fresh && let Some(old) = &mut previous {
            run.inputs = std::mem::take(&mut old.inputs);
            run.members.extend(old.members.extract_if(|_, member| {
                matches!(member.handle.progress(), MemberProgress::Finished(_))
            }));
        }
        (run, previous)
    }

    pub(super) fn forget(&mut self, setup: SetupId) -> Option<Run> {
        self.starting.remove(&setup);
        self.started.remove(&setup)
    }

    pub(super) fn remove_member(&mut self, setup: SetupId, member: &AccountId) -> Option<EntryId> {
        let run = self.started.get_mut(&setup)?;
        let handle = run.members.remove(member)?.handle;
        run.retain_inputs();
        self.cancel_if_stopped(setup);
        handle.queued()
    }

    pub(super) fn cancel_if_stopped(&mut self, setup: SetupId) {
        if self.starting.contains_key(&setup)
            && self.run(setup).is_none_or(|run| {
                !run.members
                    .values()
                    .any(|m| m.handle.progress() == MemberProgress::Opening)
            })
        {
            self.starting.remove(&setup);
        }
    }

    pub(super) fn opening(&self, setup: SetupId) -> Option<Starting> {
        self.starting.get(&setup).cloned()
    }

    pub(super) fn open(&mut self, setup: SetupId, starting: Starting) {
        if let Some(run) = self.started.get_mut(&setup) {
            run.latest_opening = Rc::downgrade(&starting.attempt);
        }
        self.starting.insert(setup, starting);
    }

    pub(super) fn land(&mut self, setup: SetupId, attempt: &Rc<Attempt>) {
        if self
            .starting
            .get(&setup)
            .is_some_and(|start| Rc::ptr_eq(&start.attempt, attempt))
        {
            self.starting.remove(&setup);
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Start {
    Continue,
    Fresh,
}

pub(crate) enum Conflicts {
    Ask,
    Confirmed(super::Jobs),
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
    hash: impl Fn(&AccountId) -> Option<u64>,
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
        let script = member
            .assignment
            .as_ref()
            .map_or(script, |a| a.script.as_path());
        match reach_with_inputs(presence, script, hash(&id)) {
            Reach::Start => plan.start.push(id),
            Reach::Replace(..) => plan.conflicts.push(id),
            Reach::LogIn | Reach::Leave => plan.join.push(id),
        }
    }
    plan
}

#[derive(Debug, PartialEq)]
pub(in crate::ruffle_view) enum Reach<'a> {
    Start,
    Replace(&'a Path, &'a Arc<ScriptStatus>),
    LogIn,
    Leave,
}

#[cfg(test)]
pub(in crate::ruffle_view) fn reach<'a>(presence: &'a Presence, script: &Path) -> Reach<'a> {
    reach_with_inputs(presence, script, None)
}

pub(super) fn reach_with_inputs<'a>(
    presence: &'a Presence,
    script: &Path,
    hash: Option<u64>,
) -> Reach<'a> {
    let (Some(kept), Some(live)) = (presence.busy_with(), presence.live()) else {
        return Reach::Start;
    };
    let different = live
        .script
        .input_hash
        .zip(hash)
        .is_some_and(|(live, requested)| live != requested);
    if kept != script || different {
        Reach::Replace(kept, &live.script)
    } else if presence.signed_out() {
        Reach::LogIn
    } else {
        Reach::Leave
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
        accounts::setups::Member,
        ruffle_view::{
            Login,
            account_card::{
                Waits,
                tests::{online, queued, signing_in},
            },
        },
        tabs::jobs::ScriptPhase,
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

    #[gpui::test]
    fn rereading_changed_defaults_updates_completion_before_continue(
        cx: &mut gpui::TestAppContext,
    ) {
        let dir = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        let path = dir.join("daily.ts");
        let mut setup = setup(&["main", "alt"]);
        setup.set_script(Some(path.clone()));
        let assignment = setup.assignment(&setup.members[0]).unwrap();
        let source = |kills| {
            format!(
                r#"export const inputs = {{ kills: {{ type: "number", label: "Kills", default: {kills} }} }};"#
            )
        };
        cx.update(|cx| {
            script_inputs::init(dir.join("inputs.json"), cx);
            let declared = crate::script_inputs::extract("daily.ts", &path, &source(5)).unwrap();
            let definition = declared.inputs.unwrap().unwrap();
            let values = definition
                .resolve(&script_inputs::values(&path, cx).unwrap())
                .unwrap();
            let hash = input_hash(&values);
            let current = HashMap::from([(
                assignment.clone(),
                Inputs {
                    definition: Some(Rc::new(definition)),
                    hash: Some(hash),
                },
            )]);
            let (run, _) =
                Runs::watching(cx, &current).begin(setup.id(), &path, true, Instant::now());
            run.inputs = current;
            let (claim, _) = run.request(id("main"), assignment, hash);
            claim.update(MemberProgress::Finished(Instant::now()));
            assert_eq!(crate::ruffle_view::setup_done(&setup, cx).len(), 1);
        });
        for (kills, done) in [(6, 0), (5, 1)] {
            std::fs::write(&path, source(kills)).unwrap();
            cx.update(|cx| Runs::refresh_finished(cx));
            cx.run_until_parked();
            cx.read(|cx| assert_eq!(crate::ruffle_view::setup_done(&setup, cx).len(), done));
        }
        // Scripts already loaded a newer definition while the focus refresh was pending.
        cx.update(|cx| {
            Runs::refresh_finished(cx);
            let newer = crate::script_inputs::extract("daily.ts", &path, &source(7)).unwrap();
            Runs::refresh_script(&path, &Ok(newer), cx);
        });
        cx.run_until_parked();
        cx.read(|cx| assert!(crate::ruffle_view::setup_done(&setup, cx).is_empty()));
        std::fs::remove_dir_all(dir).unwrap();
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
            plan(&setup, &presences, &done, Start::Continue, |_| None).start,
            [id("alt1"), id("alt2")]
        );
        assert_eq!(
            plan(&setup, &presences, &done, Start::Fresh, |_| None).start,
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
            plan(&setup, &presences, &HashSet::new(), Start::Fresh, |_| None),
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
            plan(&setup, &presences, &HashSet::new(), Start::Fresh, |_| None),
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
            plan(&setup, &presences, &HashSet::new(), Start::Fresh, |_| None),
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
