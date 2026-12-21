use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    rc::{Rc, Weak},
    sync::Arc,
    time::Instant,
};

use futures::{FutureExt as _, future::Shared};
use gpui::{App, AsyncApp, BorrowAppContext as _, Global, SharedString, Subscription, Task};

use crate::{
    accounts::{
        Account, AccountId, AccountsStore,
        setups::{Assignment, Setup, SetupId},
    },
    script_inputs::{self, Definition, Values},
    scripting,
    tabs::{
        inspector::{self, InputError, InputRead},
        jobs::{JobRequest, ScriptStatus},
        launches::Attention,
        presence::{Home, Presence},
        queue::QueuedJobId,
        registry::TabRegistry,
        requests::{CancelTarget, JobClaim, MemberProgress, ProgressHandle},
    },
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DispatchOutcome {
    Reached,
    Unreached,
}

pub(crate) type DispatchFuture = Shared<Task<DispatchOutcome>>;

pub(crate) enum Unstarted {
    Withdrawn,
    SaveScript(std::io::Error),
    Unreadable,
    Gone,
    NoScript,
    PlayersFailed,
    ScriptBroken(Option<String>),
    DotnetUnavailable(scripting::RuntimeFailure),
    NeedsInputs(Option<String>),
    InputsUnreadable(Option<String>),
    Conflicts(ConflictingJobs),
}

pub(crate) struct ResolvedInputs {
    pub(crate) values: Arc<Values>,
    pub(crate) definition: Option<Rc<Definition>>,
}

pub(crate) type Resolved = HashMap<Assignment, ResolvedInputs>;

pub(crate) enum Check {
    Schedule,
    Start,
}

type InputDefinition = Result<Option<Rc<Definition>>, InputError>;

#[derive(Default)]
pub(crate) struct Definitions(HashMap<PathBuf, InputDefinition>);

impl Definitions {
    pub(crate) fn next(&self, setup: &Setup) -> Option<PathBuf> {
        setup
            .assignments()
            .map(|(_, assignment)| assignment.script)
            .find(|s| !self.0.contains_key(s))
    }

    pub(crate) fn insert(&mut self, script: PathBuf, read: InputRead) {
        let definition = read
            .and_then(|read| read.inputs.map_err(InputError::invalid))
            .map(|inputs| inputs.map(Rc::new));
        self.0.insert(script, definition);
    }

    pub(crate) fn resolve(
        &self,
        setup: &Setup,
        check: Check,
        cx: &App,
    ) -> Result<Resolved, Unstarted> {
        let mut resolved = HashMap::new();
        let mut saved = HashMap::new();
        for (member, target) in setup.assignments() {
            if resolved.contains_key(&target) {
                continue;
            }
            let script = &target.script;
            let name = script.file_name().unwrap_or_default().to_string_lossy();
            let detail = |message: &str| {
                setup
                    .customized()
                    .then(|| format!("{member} · {name} — {message}"))
            };
            let definition = match self.0.get(script) {
                Some(Ok(definition)) => definition,
                Some(Err(InputError::DotnetUnavailable(message))) => {
                    return Err(Unstarted::DotnetUnavailable(message.clone()));
                }
                Some(Err(InputError::Script(..))) | None => {
                    return Err(Unstarted::ScriptBroken(detail(
                        "Check the script for errors in Scripts.",
                    )));
                }
            };
            let inputs = saved
                .entry(script.clone())
                .or_insert_with(|| script_inputs::for_launch(script, cx))
                .ok_or_else(|| {
                    Unstarted::InputsUnreadable(detail(
                        "Saved inputs couldn’t be read. Open Scripts to recover them.",
                    ))
                })?;
            let (label, values) = if let Some(id) = target.preset {
                let preset = inputs.preset(id).ok_or_else(|| {
                    Unstarted::NeedsInputs(detail("Preset missing. Choose another preset."))
                })?;
                (preset.name.as_str(), &preset.values)
            } else {
                ("Current inputs", &inputs.current)
            };
            let values = match definition {
                Some(definition) => definition.resolve(values).map_err(|problems| {
                    Unstarted::NeedsInputs(detail(&script_inputs::describe(label, &problems)))
                })?,
                None if matches!(check, Check::Schedule)
                    && crate::packages::is_skua_script(script) =>
                {
                    values.clone()
                }
                None if target.preset.is_some() => {
                    return Err(Unstarted::NeedsInputs(detail(&format!(
                        "“{label}” needs a script with inputs."
                    ))));
                }
                None => values.clone(),
            };
            resolved.insert(
                target,
                ResolvedInputs {
                    values: Arc::new(values),
                    definition: definition.clone(),
                },
            );
        }
        Ok(resolved)
    }
}

#[derive(Clone, Copy)]
pub(crate) enum SavedSetup<'a> {
    Id(SetupId),
    Displayed { id: SetupId, name: &'a str },
}

impl SavedSetup<'_> {
    pub(crate) fn resolve(self, cx: &App) -> Result<Option<&Setup>, &SharedString> {
        let library = AccountsStore::read(cx);
        if let Some(error) = library.open_error() {
            return Err(error);
        }
        Ok(match self {
            SavedSetup::Id(id) => library.setup(id),
            SavedSetup::Displayed { id, name } => library
                .saved_setups()
                .iter()
                .find(|setup| setup.id() == id && setup.name == name),
        })
    }
}

pub(crate) struct SetupWindows {
    pub(crate) reveal: fn(&Home, &mut App),
    pub(crate) withdraw: fn(&AccountId, QueuedJobId, bool, &mut App),
    pub(crate) dispatch: fn(Dispatch, &mut App) -> Task<DispatchOutcome>,
}

pub(crate) struct Dispatch {
    pub(crate) setup: SetupId,
    pub(crate) home: Home,
    pub(crate) grid: bool,
    pub(crate) attention: Attention,
    pub(crate) targets: Vec<Account>,
    pub(crate) requests: HashMap<AccountId, JobRequest>,
}

pub(crate) struct SetupLaunchRequest<'a> {
    pub(crate) setup: SavedSetup<'a>,
    pub(crate) start: StartMode,
    pub(crate) conflicts: Conflicts,
    pub(crate) attention: Attention,
    pub(crate) script: Option<PathBuf>,
}

pub(crate) type ReplacedJobs = HashMap<AccountId, Arc<ScriptStatus>>;

pub(crate) fn confirmed_all(confirmed: &ReplacedJobs, replacing: &ReplacedJobs) -> bool {
    replacing
        .iter()
        .all(|(id, job)| confirmed.get(id).is_some_and(|old| Arc::ptr_eq(old, job)))
}

#[derive(Clone)]
pub(crate) struct ConflictingJobs {
    pub(crate) names: Vec<String>,
    pub(crate) jobs: ReplacedJobs,
}

pub(crate) struct Work {
    setup: SetupId,
    fresh: bool,
    script: PathBuf,
    current: HashMap<Assignment, SetupInputs>,
    home: Home,
    grid: bool,
    pub(crate) runs: Vec<MemberStart>,
}

pub(crate) struct MemberStart {
    pub(crate) account: Account,
    pub(crate) replace: bool,
    assignment: Assignment,
    values: Arc<Values>,
}

#[derive(Default)]
pub(crate) struct SetupCoordinator {
    started: HashMap<SetupId, SetupRun>,
    starting: HashMap<SetupId, PendingLaunch>,
    inputs: Option<Subscription>,
    refreshes: RefCell<HashMap<PathBuf, Task<()>>>,
}

pub(crate) struct SetupRun {
    script: PathBuf,
    pub(crate) started: Instant,
    latest_opening: Weak<LaunchAttempt>,
    members: HashMap<AccountId, MemberRun>,
    inputs: HashMap<Assignment, SetupInputs>,
}

struct MemberRun {
    handle: ProgressHandle,
    assignment: Assignment,
    values: Arc<Values>,
}

struct SetupInputs {
    definition: Option<Rc<Definition>>,
    values: Option<Arc<Values>>,
}

impl SetupInputs {
    fn new(inputs: &ResolvedInputs) -> Self {
        Self {
            definition: inputs.definition.clone(),
            values: Some(inputs.values.clone()),
        }
    }

    fn current(&self, assignment: &Assignment, cx: &App) -> Option<Arc<Values>> {
        let inputs = script_inputs::cached_inputs(&assignment.script, cx)?;
        let values = match assignment.preset {
            Some(id) => &inputs.preset(id)?.values,
            None => &inputs.current,
        };
        let resolved = match &self.definition {
            Some(definition) => definition.resolve(values).ok()?,
            None if assignment.preset.is_some() => return None,
            None => {
                return Some(match &self.values {
                    Some(kept) if kept.as_ref() == values => kept.clone(),
                    _ => Arc::new(values.clone()),
                });
            }
        };
        Some(match &self.values {
            Some(kept) if kept.as_ref() == &resolved => kept.clone(),
            _ => Arc::new(resolved),
        })
    }
}

impl SetupRun {
    #[cfg(test)]
    pub(crate) fn fixture(&mut self, member: AccountId, progress: MemberProgress) {
        let assignment = Assignment {
            script: self.script.clone(),
            preset: None,
        };
        let values = Arc::<Values>::default();
        self.inputs.insert(
            assignment.clone(),
            SetupInputs {
                definition: None,
                values: Some(values.clone()),
            },
        );
        self.members.insert(
            member,
            MemberRun {
                handle: ProgressHandle::at(progress),
                assignment,
                values,
            },
        );
    }

    fn request(
        &mut self,
        member: AccountId,
        assignment: Assignment,
        values: Arc<Values>,
    ) -> (Rc<JobClaim>, Option<QueuedJobId>) {
        let (handle, claim) = ProgressHandle::with_preset(assignment.preset);
        let previous = self.members.insert(
            member,
            MemberRun {
                handle,
                assignment,
                values,
            },
        );
        (claim, previous.and_then(|m| m.handle.queued()))
    }

    fn retain_inputs(&mut self) {
        let used: HashSet<_> = self.members.values().map(|m| &m.assignment).collect();
        self.inputs
            .retain(|assignment, _| used.contains(assignment));
    }

    fn queued(&self, account: &AccountId) -> Option<QueuedJobId> {
        self.members.get(account)?.handle.queued()
    }

    fn reusable(
        &self,
        account: &AccountId,
        script: &Path,
        values: &Arc<Values>,
    ) -> Option<QueuedJobId> {
        let old = self.members.get(account)?;
        let entry = old.handle.queued()?;
        (old.assignment.script == script && &old.values == values).then_some(entry)
    }

    pub(crate) fn into_queued(self) -> Vec<(AccountId, QueuedJobId)> {
        self.members
            .into_iter()
            .filter_map(|(account, member)| Some((account, member.handle.queued()?)))
            .collect()
    }

    pub(crate) fn finished(&self, member: &AccountId) -> Option<Instant> {
        match self.members.get(member)?.handle.progress() {
            MemberProgress::Finished(at) => Some(at),
            _ => None,
        }
    }

    fn done(&self, setup: &Setup, inputs: &HashMap<Assignment, SetupInputs>) -> HashSet<AccountId> {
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
                (matches && inputs.get(&old.assignment)?.values.as_ref() == Some(&old.values))
                    .then_some(id)
            })
            .collect()
    }

    pub(crate) fn work(&self, setup: &Setup) -> StoppableMembers {
        let mut found = StoppableMembers::default();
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

    pub(crate) fn targets(&self, accounts: Vec<AccountId>) -> Vec<(AccountId, CancelTarget)> {
        accounts
            .into_iter()
            .map(|id| {
                let target = self.members[&id].handle.target();
                (id, target)
            })
            .collect()
    }
}

type LaunchAttempt = HashMap<AccountId, (Assignment, Arc<Values>)>;

#[derive(Clone)]
pub(crate) struct PendingLaunch {
    home: Home,
    pub(crate) reached: DispatchFuture,
    attempt: Rc<LaunchAttempt>,
}

impl Global for SetupCoordinator {}

impl SetupCoordinator {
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
            let read = inspector::read_static(path.clone(), cx);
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
                        inputs.values = inputs.current(assignment, cx);
                    }
                }
            }
        });
    }

    fn watching<'a>(cx: &'a mut App, current: &HashMap<Assignment, SetupInputs>) -> &'a mut Self {
        if cx.default_global::<Self>().inputs.is_none() {
            let watch = cx.observe_global::<script_inputs::ScriptInputStore>(|cx| {
                let mut changed = Vec::new();
                for (id, run) in &cx.global::<Self>().started {
                    for (assignment, inputs) in &run.inputs {
                        let values = inputs.current(assignment, cx);
                        if values != inputs.values {
                            changed.push((*id, assignment.clone(), values));
                        }
                    }
                }
                if changed.is_empty() {
                    return;
                }
                let runs = cx.global_mut::<Self>();
                for (id, assignment, values) in changed {
                    let run = runs.started.get_mut(&id).unwrap();
                    run.inputs.get_mut(&assignment).unwrap().values = values;
                }
            });
            cx.global_mut::<Self>().inputs = Some(watch);
        }
        let runs = cx.global_mut::<Self>();
        for assignment in current.keys() {
            runs.refreshes.get_mut().remove(&assignment.script);
        }
        runs
    }

    pub(crate) fn run(&self, setup: SetupId) -> Option<&SetupRun> {
        self.started.get(&setup)
    }

    pub(crate) fn started(&self, setup: SetupId) -> Option<Instant> {
        self.run(setup).map(|run| run.started)
    }

    pub(crate) fn latest_request_revision(&self, setup: SetupId) -> Option<u64> {
        self.run(setup)?
            .members
            .values()
            .map(|m| m.handle.revision())
            .max()
    }

    pub(crate) fn begin(
        &mut self,
        setup: SetupId,
        script: &Path,
        fresh: bool,
        now: Instant,
    ) -> (&mut SetupRun, Option<SetupRun>) {
        let opening = self.starting.remove(&setup);
        let mut previous = if fresh || self.run(setup).is_some_and(|run| run.script != script) {
            self.started.remove(&setup)
        } else {
            None
        };
        let run = self.started.entry(setup).or_insert_with(|| SetupRun {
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

    pub(crate) fn forget(&mut self, setup: SetupId) -> Option<SetupRun> {
        self.starting.remove(&setup);
        self.started.remove(&setup)
    }

    pub(crate) fn remove_member(
        &mut self,
        setup: SetupId,
        member: &AccountId,
    ) -> Option<QueuedJobId> {
        let run = self.started.get_mut(&setup)?;
        let handle = run.members.remove(member)?.handle;
        run.retain_inputs();
        self.cancel_if_stopped(setup);
        handle.queued()
    }

    pub(crate) fn cancel_if_stopped(&mut self, setup: SetupId) {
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

    fn opening(&self, setup: SetupId) -> Option<PendingLaunch> {
        self.starting.get(&setup).cloned()
    }

    fn open(&mut self, setup: SetupId, starting: PendingLaunch) {
        if let Some(run) = self.started.get_mut(&setup) {
            run.latest_opening = Rc::downgrade(&starting.attempt);
        }
        self.starting.insert(setup, starting);
    }

    fn land(&mut self, setup: SetupId, attempt: &Rc<LaunchAttempt>) {
        if self
            .starting
            .get(&setup)
            .is_some_and(|start| Rc::ptr_eq(&start.attempt, attempt))
        {
            self.starting.remove(&setup);
        }
    }
}

pub(crate) fn stop_saved_setup(setup: &Setup, cx: &mut App) {
    if let Some(run) = setup_run(setup.id(), cx) {
        stop_requests(setup.id(), run.targets(run.work(setup).all()), cx);
    }
}

pub(crate) fn stop_requests(
    setup: SetupId,
    requests: Vec<(AccountId, CancelTarget)>,
    cx: &mut App,
) {
    for (account, request) in requests {
        if let Some(id) = request.cancel() {
            (TabRegistry::setup_windows(cx).withdraw)(&account, id, false, cx);
        }
    }
    cx.global_mut::<SetupCoordinator>().cancel_if_stopped(setup);
}

pub(crate) fn setup_started(setup: SetupId, cx: &App) -> Option<Instant> {
    cx.try_global::<SetupCoordinator>()?.started(setup)
}

pub(crate) fn setup_run(setup: SetupId, cx: &App) -> Option<&SetupRun> {
    cx.try_global::<SetupCoordinator>()?.run(setup)
}

pub(crate) fn join_saved_setup(setup: SetupId, cx: &App) -> Option<PendingLaunch> {
    cx.try_global::<SetupCoordinator>()?.opening(setup)
}

pub(crate) fn home_of(setup: &Setup) -> Home {
    if setup.launch.new_window {
        Home::Setup {
            id: setup.id(),
            name: setup.name.clone().into(),
        }
    } else {
        Home::Shared
    }
}

#[cfg(test)]
pub(crate) fn setup_activity<'a>(
    setups: &'a [Setup],
    cx: &App,
) -> impl Iterator<Item = (&'a Setup, usize, usize)> {
    setups.iter().map(move |setup| {
        let work = work_of(setup, cx);
        (setup, work.running.len(), work.waiting.len())
    })
}

pub(crate) fn work_of(setup: &Setup, cx: &App) -> StoppableMembers {
    setup_run(setup.id(), cx)
        .map(|run| run.work(setup))
        .unwrap_or_default()
}

pub(crate) fn setup_done(setup: &Setup, cx: &App) -> HashSet<AccountId> {
    setup_run(setup.id(), cx)
        .map(|run| run.done(setup, &run.inputs))
        .unwrap_or_default()
}

impl PendingLaunch {
    fn join(self, attention: Attention, windows: &SetupWindows, cx: &mut App) -> DispatchFuture {
        let Self { home, reached, .. } = self;
        if attention == Attention::Background {
            return reached;
        }
        let reveal = windows.reveal;
        cx.spawn(async move |cx| {
            let reached = reached.await;
            cx.update(|cx| reveal(&home, cx));
            reached
        })
        .shared()
    }

    pub(crate) fn matches(&self, work: &Work, cx: &App) -> bool {
        setup_run(work.setup, cx)
            .is_some_and(|run| run.latest_opening.ptr_eq(&Rc::downgrade(&self.attempt)))
            && self.attempt.len() == work.runs.len()
            && work.runs.iter().all(|member| {
                self.attempt
                    .get(&member.account.id())
                    .is_some_and(|(assignment, values)| {
                        assignment == &member.assignment && values == &member.values
                    })
            })
    }
}

enum LaunchStep {
    Saving,
    Read(PathBuf),
    Started(DispatchFuture),
}

pub(crate) async fn start_as_saved(
    request: SetupLaunchRequest<'_>,
    wanted: impl Fn(&App) -> bool,
    cx: &mut AsyncApp,
) -> Result<DispatchFuture, Unstarted> {
    let SetupLaunchRequest {
        setup,
        start,
        conflicts,
        attention,
        script: mut chosen,
    } = request;
    let mut definitions = Definitions::default();
    let (SavedSetup::Id(id) | SavedSetup::Displayed { id, .. }) = setup;
    let mut opening = cx.update(|cx| join_saved_setup(id, cx));
    let mut committed_chosen = false;
    loop {
        let _ = AccountsStore::sync(cx).await;
        let step = cx.update(|cx| {
            if !committed_chosen && !wanted(cx) {
                return Err(Unstarted::Withdrawn);
            }
            let setup = setup
                .resolve(cx)
                .map_err(|error| {
                    tracing::error!(%error, "couldn't read the saved setups");
                    Unstarted::Unreadable
                })?
                .ok_or(Unstarted::Gone)?;
            opening = join_saved_setup(setup.id(), cx).or(opening.take());
            let mut edited;
            let setup = if let Some(script) = &chosen {
                edited = setup.clone();
                edited.set_script(Some(script.clone()));
                &edited
            } else {
                setup
            };
            setup.script.as_ref().ok_or(Unstarted::NoScript)?;
            if let Some(script) = definitions.next(setup) {
                return Ok(LaunchStep::Read(script));
            }
            let inputs = definitions.resolve(setup, Check::Start, cx)?;
            let presences = TabRegistry::presences(setup.members.iter().map(|m| m.id()), cx);
            let work = prepare_with_inputs(setup, start, &conflicts, inputs, &presences, cx)?;
            if let Some(script) = &chosen {
                AccountsStore::edit_setup(
                    setup.id(),
                    |setup| setup.set_script(Some(script.clone())),
                    cx,
                )
                .map_err(Unstarted::SaveScript)?;
                chosen = None;
                return Ok(LaunchStep::Saving);
            }
            if let Some(opening) = opening.take().filter(|opening| opening.matches(&work, cx)) {
                return Ok(LaunchStep::Started(opening.join(
                    attention,
                    TabRegistry::setup_windows(cx),
                    cx,
                )));
            }
            Ok(LaunchStep::Started(begin_saved_setup(work, attention, cx)))
        })?;
        match step {
            LaunchStep::Saving => {
                AccountsStore::flush(cx)
                    .await
                    .map_err(Unstarted::SaveScript)?;
                committed_chosen = true;
                continue;
            }
            LaunchStep::Read(script) => {
                let inputs = cx
                    .update(|cx| inspector::read_for_start(script.clone(), cx))
                    .await;
                definitions.insert(script, inputs);
            }
            LaunchStep::Started(reached) => return Ok(reached),
        }
    }
}

pub(crate) fn prepare_with_inputs(
    setup: &Setup,
    start: StartMode,
    conflicts: &Conflicts,
    inputs: Resolved,
    presences: &HashMap<AccountId, Presence>,
    cx: &App,
) -> Result<Work, Unstarted> {
    let script = setup.script.clone().ok_or(Unstarted::NoScript)?;
    if !presences.is_empty() && presences.values().all(Presence::broken) {
        return Err(Unstarted::PlayersFailed);
    }
    let mut targets = HashMap::new();
    for member in &setup.members {
        let assignment = setup.assignment(member).ok_or(Unstarted::NoScript)?;
        if targets.insert(member.id(), assignment).is_some() {
            return Err(Unstarted::Unreadable);
        }
    }
    let current = inputs
        .iter()
        .map(|(assignment, values)| (assignment.clone(), SetupInputs::new(values)))
        .collect();
    let done = setup_run(setup.id(), cx)
        .map(|run| run.done(setup, &current))
        .unwrap_or_default();
    let plan = plan(setup, presences, &done, start, |id| {
        Some(&inputs[&targets[id]].values)
    });
    let accounts = AccountsStore::read(cx);
    let replaced = match conflicts {
        Conflicts::Leave => Vec::new(),
        Conflicts::Replace => accounts.named(&plan.conflicts),
        Conflicts::Ask | Conflicts::Confirmed(_) => {
            let replaced = accounts.named(&plan.conflicts);
            let jobs: ReplacedJobs = plan
                .conflicts
                .iter()
                .map(|id| (id.clone(), presences[id].live().unwrap().script.clone()))
                .collect();
            if !jobs.is_empty()
                && !matches!(conflicts, Conflicts::Confirmed(old) if confirmed_all(old, &jobs))
            {
                let names = replaced.into_iter().map(|account| account.name).collect();
                return Err(Unstarted::Conflicts(ConflictingJobs { names, jobs }));
            }
            replaced
        }
    };
    let runs = accounts
        .named(&plan.start)
        .into_iter()
        .map(|account| (account, false))
        .chain(replaced.into_iter().map(|account| (account, true)))
        .chain(
            accounts
                .named(&plan.join)
                .into_iter()
                .map(|account| (account, false)),
        )
        .map(|(account, replace)| {
            let assignment = targets.remove(&account.id()).ok_or(Unstarted::Unreadable)?;
            let values = inputs[&assignment].values.clone();
            Ok(MemberStart {
                account,
                replace,
                assignment,
                values,
            })
        })
        .collect::<Result<_, _>>()?;

    Ok(Work {
        setup: setup.id(),
        fresh: start == StartMode::Fresh,
        script,
        current,
        home: home_of(setup),
        grid: setup.launch.grid,
        runs,
    })
}

pub(crate) fn begin_saved_setup(work: Work, attention: Attention, cx: &mut App) -> DispatchFuture {
    let windows = TabRegistry::setup_windows(cx);
    let (run, previous) = SetupCoordinator::watching(cx, &work.current).begin(
        work.setup,
        &work.script,
        work.fresh,
        Instant::now(),
    );
    let Work {
        setup,
        current,
        home,
        grid,
        runs,
        ..
    } = work;
    for (assignment, mut next) in current {
        if let Some(existing) = run.inputs.get(&assignment)
            && let (Some(kept), Some(fresh)) = (&existing.values, &next.values)
            && kept == fresh
        {
            next.values = Some(kept.clone());
        }
        run.inputs.insert(assignment, next);
    }
    let mut requests = HashMap::new();
    let mut queued = Vec::new();
    let mut reused = HashSet::new();
    let mut attempt = HashMap::with_capacity(runs.len());
    let mut targets = Vec::with_capacity(runs.len());
    for member in runs {
        let id = member.account.id();
        let script = member.assignment.script.clone();
        let values = run
            .inputs
            .get(&member.assignment)
            .and_then(|inputs| inputs.values.clone())
            .filter(|kept| kept == &member.values)
            .unwrap_or(member.values);
        let prior = previous.as_ref().unwrap_or(run);
        if let Some(entry) = prior.reusable(&id, &script, &values) {
            reused.insert(entry);
        }
        attempt.insert(id.clone(), (member.assignment.clone(), values.clone()));
        let (claim, old) = run.request(id.clone(), member.assignment, values.clone());
        if let Some(entry) = old {
            queued.push((id.clone(), entry));
        }
        requests.insert(
            id,
            JobRequest {
                claim: Some(claim),
                replace: member.replace,
                script,
                values,
            },
        );
        targets.push(member.account);
    }
    run.retain_inputs();
    if let Some(previous) = previous {
        queued.extend(previous.into_queued());
    }
    queued.retain(|(account, id)| {
        if reused.contains(id) {
            return true;
        }
        (windows.withdraw)(account, *id, requests.contains_key(account), cx);
        false
    });
    let acted = (windows.dispatch)(
        Dispatch {
            setup,
            home: home.clone(),
            grid,
            attention,
            targets,
            requests,
        },
        cx,
    );
    for (account, id) in queued {
        if setup_run(setup, cx).and_then(|run| run.queued(&account)) != Some(id) {
            (windows.withdraw)(&account, id, false, cx);
        }
    }
    if acted.is_ready() {
        return acted.shared();
    }
    let attempt = Rc::new(attempt);
    let opening = attempt.clone();
    let reached = cx
        .spawn(async move |cx| {
            let reached = acted.await;
            cx.update(|cx| cx.global_mut::<SetupCoordinator>().land(setup, &opening));
            reached
        })
        .shared();
    let starting = PendingLaunch {
        home,
        attempt,
        reached: reached.clone(),
    };
    cx.global_mut::<SetupCoordinator>().open(setup, starting);
    reached
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum StartMode {
    Continue,
    Fresh,
}

pub(crate) enum Conflicts {
    Ask,
    Confirmed(ReplacedJobs),
    Replace,
    Leave,
}

#[derive(Default, Debug, PartialEq, Eq)]
struct Plan {
    start: Vec<AccountId>,
    conflicts: Vec<AccountId>,
    join: Vec<AccountId>,
}

fn plan<'a>(
    setup: &Setup,
    presences: &HashMap<AccountId, Presence>,
    done: &HashSet<AccountId>,
    start: StartMode,
    values: impl Fn(&AccountId) -> Option<&'a Values>,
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
        if presence.broken() || (start == StartMode::Continue && done.contains(&id)) {
            continue;
        }
        let script = member
            .assignment
            .as_ref()
            .map_or(script, |a| a.script.as_path());
        match reach_with_inputs(presence, script, values(&id)) {
            MemberAction::Start => plan.start.push(id),
            MemberAction::Replace(..) => plan.conflicts.push(id),
            MemberAction::LogIn | MemberAction::Leave => plan.join.push(id),
        }
    }
    plan
}

#[derive(Debug, PartialEq)]
pub(crate) enum MemberAction<'a> {
    Start,
    Replace(&'a Path, &'a Arc<ScriptStatus>),
    LogIn,
    Leave,
}

pub(crate) fn reach_with_inputs<'a>(
    presence: &'a Presence,
    script: &Path,
    values: Option<&Values>,
) -> MemberAction<'a> {
    let (Some(kept), Some(live)) = (presence.busy_with(), presence.live()) else {
        return MemberAction::Start;
    };
    if kept != script
        || live
            .script
            .effective_inputs
            .as_deref()
            .zip(values)
            .is_some_and(|(live, requested)| live != requested)
    {
        MemberAction::Replace(kept, &live.script)
    } else if presence.signed_out() {
        MemberAction::LogIn
    } else {
        MemberAction::Leave
    }
}

#[derive(Default, Debug, PartialEq, Eq)]
pub(crate) struct StoppableMembers {
    pub(crate) running: Vec<AccountId>,
    pub(crate) waiting: Vec<AccountId>,
}

impl StoppableMembers {
    pub(crate) fn is_empty(&self) -> bool {
        self.running.is_empty() && self.waiting.is_empty()
    }

    pub(crate) fn all(&self) -> Vec<AccountId> {
        self.running.iter().chain(&self.waiting).cloned().collect()
    }
}

pub(crate) fn stoppable<'a>(
    presences: impl IntoIterator<Item = (AccountId, &'a Presence)>,
) -> StoppableMembers {
    let mut found = StoppableMembers::default();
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
        tabs::jobs::ScriptPhase,
        tabs::presence::{
            Login, Waits,
            fixtures::{online, queued, signing_in},
        },
    };

    fn id(username: &str) -> AccountId {
        AccountId::of(username)
    }

    #[gpui::test]
    async fn a_launch_rereads_only_changed_accounts(cx: &mut gpui::TestAppContext) {
        use crate::accounts::READS;
        use std::fs;

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("accounts.json");
        fs::write(
            &path,
            r#"{"accounts":[],"setups":[{"id":1,"name":"Daily","members":[]}]}"#,
        )
        .unwrap();
        cx.update(|cx| AccountsStore::open(path.clone()).install(cx));
        let start = async || {
            let request = SetupLaunchRequest {
                setup: SavedSetup::Id(SetupId::numbered(1)),
                start: StartMode::Fresh,
                conflicts: Conflicts::Ask,
                attention: Attention::Background,
                script: None,
            };
            start_as_saved(request, |_| true, &mut cx.to_async()).await
        };
        let before = READS.get();
        assert!(matches!(start().await, Err(Unstarted::NoScript)));
        assert_eq!(READS.get(), before);

        fs::write(&path, r#"{"accounts":[],"setups":[]}"#).unwrap();
        assert!(matches!(start().await, Err(Unstarted::Gone)));
        fs::remove_file(&path).unwrap();
        std::os::unix::fs::symlink(&path, &path).unwrap();
        assert!(matches!(start().await, Err(Unstarted::Unreadable)));
        fs::remove_file(&path).unwrap();
        assert!(matches!(start().await, Err(Unstarted::Gone)));
        fs::write(&path, "{").unwrap();
        assert!(matches!(start().await, Err(Unstarted::Unreadable)));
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

    fn kills(count: u32) -> Values {
        [("kills".to_owned(), count.into())].into_iter().collect()
    }

    #[test]
    fn queued_and_finished_members_distinguish_hash_colliding_effective_inputs() {
        use std::hash::{DefaultHasher, Hash as _, Hasher as _};

        use crate::tabs::{
            jobs::ScriptPhase,
            presence::{ScriptState, Summary},
        };

        let one = Arc::new(
            [("n".to_owned(), serde_json::json!(1))]
                .into_iter()
                .collect::<Values>(),
        );
        let subnormal = Arc::new(
            [("n".to_owned(), serde_json::json!(f64::from_bits(1)))]
                .into_iter()
                .collect::<Values>(),
        );
        assert_ne!(one, subnormal);
        let hash = |values: &Values| {
            let mut hasher = DefaultHasher::new();
            values.hash(&mut hasher);
            hasher.finish()
        };
        assert_eq!(hash(&one), hash(&subnormal));

        let setup = setup(&["main"]);
        let assignment = setup.assignment(&setup.members[0]).unwrap();
        let mut coordinator = SetupCoordinator::default();
        let (run, _) = coordinator.begin(setup.id(), &assignment.script, true, Instant::now());
        let (claim, _) = run.request(id("main"), assignment.clone(), one.clone());
        let entry = QueuedJobId::next();
        claim.update(MemberProgress::Waiting(entry));

        assert_eq!(
            run.reusable(&id("main"), &assignment.script, &one),
            Some(entry)
        );
        assert_eq!(
            run.reusable(&id("main"), &assignment.script, &subnormal),
            None
        );
        assert_eq!(
            run.reusable(&id("main"), Path::new("/s/other.ts"), &one),
            None
        );

        claim.update(MemberProgress::Finished(Instant::now()));
        let done = |values: &Arc<Values>| {
            let inputs = SetupInputs {
                definition: None,
                values: Some(values.clone()),
            };
            run.done(&setup, &HashMap::from([(assignment.clone(), inputs)]))
        };
        assert_eq!(done(&one), HashSet::from([id("main")]));
        assert!(done(&subnormal).is_empty());

        let mut summary = Summary::test(
            Login::Online,
            Some(ScriptState::test("daily.ts", ScriptPhase::Running, None)),
        );
        summary.script = Arc::new(ScriptStatus {
            effective_inputs: Some(one.clone()),
            ..(*summary.script).clone()
        });
        let presence = Presence::Open(summary);
        let script = Path::new("daily.ts");
        assert_eq!(
            reach_with_inputs(&presence, script, Some(&one)),
            MemberAction::Leave
        );
        assert!(matches!(
            reach_with_inputs(&presence, script, Some(&subnormal)),
            MemberAction::Replace(..)
        ));
    }

    #[test]
    fn a_setup_joins_manual_work_only_with_matching_effective_inputs() {
        use crate::{
            script_inputs::Supplied,
            scripting::Launch,
            tabs::{
                jobs::{JobEvent, Jobs, Tab},
                presence::Summary,
            },
        };

        let setup = setup(&["main", "alt"]);
        let script = setup.script.as_ref().unwrap();
        let tab = Tab {
            now: Instant::now(),
            online: true,
            safe: false,
        };
        let mut jobs = Jobs::<()>::default();
        jobs.handle(
            JobEvent::Run(Launch {
                entry: script.clone(),
                inputs: Supplied::Values(kills(5)),
            }),
            &tab,
        );
        jobs.handle(JobEvent::Launched(Ok(())), &tab);
        let presence = |login| {
            Presence::Open(Summary {
                script: jobs.status().clone(),
                ..Summary::test(login, None)
            })
        };
        let online = presence(Login::Online);
        let offline = presence(Login::Disconnected);
        assert_eq!(
            reach_with_inputs(&online, script, Some(&kills(5))),
            MemberAction::Leave
        );
        assert_eq!(
            reach_with_inputs(&offline, script, Some(&kills(5))),
            MemberAction::LogIn
        );
        for presence in [&online, &offline] {
            assert!(matches!(
                reach_with_inputs(presence, script, Some(&kills(6))),
                MemberAction::Replace(..)
            ));
        }
        let presences = HashMap::from([(id("main"), online), (id("alt"), offline)]);
        let same = kills(5);
        let different = kills(6);
        let plan = plan(
            &setup,
            &presences,
            &HashSet::new(),
            StartMode::Fresh,
            |account| {
                Some(if *account == id("main") {
                    &same
                } else {
                    &different
                })
            },
        );
        assert_eq!(plan.join, [id("main")]);
        assert_eq!(plan.conflicts, [id("alt")]);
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
            let values = Arc::new(values);
            let current = HashMap::from([(
                assignment.clone(),
                SetupInputs {
                    definition: Some(Rc::new(definition)),
                    values: Some(values.clone()),
                },
            )]);
            let (run, _) = SetupCoordinator::watching(cx, &current).begin(
                setup.id(),
                &path,
                true,
                Instant::now(),
            );
            run.inputs = current;
            let (claim, _) = run.request(id("main"), assignment, values);
            claim.update(MemberProgress::Finished(Instant::now()));
            assert_eq!(setup_done(&setup, cx).len(), 1);
        });
        for (kills, done) in [(6, 0), (5, 1)] {
            std::fs::write(&path, source(kills)).unwrap();
            cx.update(|cx| SetupCoordinator::refresh_finished(cx));
            cx.run_until_parked();
            cx.read(|cx| assert_eq!(setup_done(&setup, cx).len(), done));
        }
        cx.update(|cx| {
            SetupCoordinator::refresh_finished(cx);
            let newer = crate::script_inputs::extract("daily.ts", &path, &source(7)).unwrap();
            SetupCoordinator::refresh_script(&path, &Ok(newer), cx);
        });
        cx.run_until_parked();
        cx.read(|cx| assert!(setup_done(&setup, cx).is_empty()));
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
            plan(&setup, &presences, &done, StartMode::Continue, |_| None).start,
            [id("alt1"), id("alt2")]
        );
        assert_eq!(
            plan(&setup, &presences, &done, StartMode::Fresh, |_| None).start,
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
            plan(
                &setup,
                &presences,
                &HashSet::new(),
                StartMode::Fresh,
                |_| None
            ),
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
            plan(
                &setup,
                &presences,
                &HashSet::new(),
                StartMode::Fresh,
                |_| None
            ),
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
            StoppableMembers {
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
        let mut runs = SetupCoordinator::default();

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
            plan(
                &setup,
                &presences,
                &HashSet::new(),
                StartMode::Fresh,
                |_| None
            ),
            Plan {
                start: vec![id("alt")],
                ..Plan::default()
            }
        );
    }
}
