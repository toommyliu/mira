use futures::{
    FutureExt as _,
    future::{BoxFuture, Shared},
};
use gpui::{App, AppContext as _, AsyncApp, SharedString, Task};
use serde::Serialize;
use std::{
    collections::{HashMap, HashSet},
    io,
    path::PathBuf,
    sync::{Arc, OnceLock},
};
use uuid::Uuid;

use super::{
    run::{RunPlan, RunTarget},
    servers::ServerDirectory,
};
use crate::{
    accounts::{
        Account, AccountId, AccountsStore,
        setups::{self, Setup, SetupError, SetupId, Step},
    },
    packages::is_skua_script,
    schedules::{self, RunResult, ScheduleError, ScheduleOverlap},
    script_inputs::{self, Definition, Preset, Supplied, Values},
    scripting::{DialogId, Launch, RuntimeFailure},
    tabs::{
        access::{
            Accepted, AccountCommand, PendingRun, PendingRuns, Rejected, TabCommand, TabControls,
            TabHandle, Target, Validated, Validation,
        },
        dialogs::DialogReply,
        inspector::{self, InputRead, StartBlocker, ready_to_run},
        jobs::{BatchMode, JobRequest, Queue, ResolvedStep},
        presence::Presence,
        queue::QueuedJobId,
        registry::TabRegistry,
        script_catalog::{ScriptCatalog, ScriptIdentity, script_identity},
        setup::{self, Check, Definitions, DispatchOutcome},
    },
};

pub(crate) use crate::schedules::forget as clear_schedule;
pub(crate) use crate::tabs::{
    access::stop_accounts,
    launches::Attention,
    setup::{Conflicts, Unstarted},
};

#[derive(Clone, PartialEq)]
pub(crate) enum ScriptRef {
    CatalogId(String),
    Path(PathBuf),
}

#[derive(Default)]
struct CatalogChecks(HashMap<String, (PathBuf, ScriptIdentity)>);

impl CatalogChecks {
    fn resolve(&mut self, script: ScriptRef, cx: &App) -> Option<PathBuf> {
        match script {
            ScriptRef::Path(path) => Some(path),
            ScriptRef::CatalogId(id) => {
                if let Some((path, _)) = self.0.get(&id) {
                    return Some(path.clone());
                }
                let (path, identity) = ScriptCatalog::resolve_id(&id, cx)?;
                self.0.insert(id, (path.clone(), identity));
                Some(path)
            }
        }
    }

    async fn verify(&self, cx: &AsyncApp) -> bool {
        if self.0.is_empty() {
            return true;
        }
        let files: Vec<_> = self.0.values().cloned().collect();
        cx.background_spawn(async move {
            files
                .iter()
                .all(|(path, identity)| script_identity(path) == Some(*identity))
        })
        .await
    }

    fn current(&self, cx: &App) -> bool {
        self.0.iter().all(|(id, (path, identity))| {
            ScriptCatalog::resolve_id(id, cx)
                .is_some_and(|(entry, file)| entry == *path && file == *identity)
        })
    }
}

#[derive(Clone, PartialEq)]
pub(crate) struct SetupDraft {
    pub(crate) name: String,
    pub(crate) members: Vec<AccountId>,
    pub(crate) queue: Vec<(ScriptRef, Option<Uuid>)>,
    pub(crate) launch: setups::Launch,
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum SetupUpdateError {
    #[error("Accounts or setups changed. Close this and open it again.")]
    Stale,
    #[error("This setup was deleted.")]
    Gone,
    #[error("The script changed or moved. Choose it again from the library.")]
    Script,
    #[error("Choose each saved account only once.")]
    Member,
    #[error(transparent)]
    Save(#[from] SetupError),
    #[error(transparent)]
    Overlap(#[from] ScheduleOverlap),
    #[error(
        "Mira can't check for schedule conflicts. Check that Mira is up to date and can read schedules.json, then try again."
    )]
    CheckSchedules(#[from] ScheduleError),
}

fn check_revision(expected: Option<u64>, cx: &App) -> Result<&AccountsStore, SetupUpdateError> {
    let store = AccountsStore::read(cx);
    if let Some(error) = store.open_error() {
        return Err(SetupError::from(io::Error::other(error.to_string())).into());
    }
    if expected.is_some_and(|expected| expected != store.generation()) {
        return Err(SetupUpdateError::Stale);
    }
    Ok(store)
}

fn check_members(members: &[AccountId], cx: &App) -> Result<(), SetupUpdateError> {
    let library = AccountsStore::read(cx);
    let mut seen = HashSet::new();
    if members
        .iter()
        .all(|id| library.account(id).is_some() && seen.insert(id))
    {
        Ok(())
    } else {
        Err(SetupUpdateError::Member)
    }
}

fn check_additions(
    id: SetupId,
    members: &[AccountId],
    cx: &mut App,
) -> Result<(), SetupUpdateError> {
    let store = AccountsStore::read(cx);
    let saved = store.setup(id).ok_or(SetupUpdateError::Gone)?;
    let newly_shared: Vec<_> = members
        .iter()
        .filter(|member| !saved.has(member))
        .filter(|member| store.setups().iter().any(|other| other.has(member)))
        .cloned()
        .collect();
    if !newly_shared.is_empty()
        && let Some(trigger) = schedules::saved_trigger(id, cx)?
        && let Some(overlap) = schedule_overlap(id, &newly_shared, trigger, cx)
    {
        return Err(overlap.into());
    }
    Ok(())
}

pub(crate) async fn add_to_setup(
    id: SetupId,
    members: Vec<AccountId>,
    cx: &mut AsyncApp,
) -> Result<(), SetupUpdateError> {
    AccountsStore::sync(cx).await.map_err(SetupError::from)?;
    cx.update(|cx| {
        check_revision(None, cx)?;
        check_members(&members, cx)?;
        check_additions(id, &members, cx)?;
        AccountsStore::edit_setup(id, |setup| setup.add(members), cx).map_err(SetupError::from)?;
        Ok(())
    })
}

pub(crate) async fn create_setup(
    draft: SetupDraft,
    expected_revision: Option<u64>,
    cx: &mut AsyncApp,
) -> Result<SetupId, SetupUpdateError> {
    save_setup(None, draft, expected_revision, cx).await
}

pub(crate) async fn update_setup(
    id: SetupId,
    draft: SetupDraft,
    expected_revision: Option<u64>,
    cx: &mut AsyncApp,
) -> Result<(), SetupUpdateError> {
    save_setup(Some(id), draft, expected_revision, cx)
        .await
        .map(|_| ())
}

async fn save_setup(
    id: Option<SetupId>,
    draft: SetupDraft,
    expected_revision: Option<u64>,
    cx: &mut AsyncApp,
) -> Result<SetupId, SetupUpdateError> {
    let SetupDraft {
        name,
        members,
        queue,
        launch,
    } = draft;
    let name = name.trim().to_owned();
    let mut checks = CatalogChecks::default();
    let (generation, renamed, adding, queue) = cx.update(|cx| {
        let store = check_revision(expected_revision, cx)?;
        let previous = id
            .map(|id| store.setup(id).ok_or(SetupUpdateError::Gone))
            .transpose()?;
        let renamed = previous.is_some_and(|setup| setup.name != name);
        let adding = previous.is_some_and(|setup| members.iter().any(|member| !setup.has(member)));
        check_members(&members, cx)?;
        let queue = queue
            .into_iter()
            .map(|(script, preset)| {
                let script = checks.resolve(script, cx).ok_or(SetupUpdateError::Script)?;
                Ok(Step { script, preset })
            })
            .collect::<Result<Vec<_>, SetupUpdateError>>()?;
        Ok::<_, SetupUpdateError>((store.generation(), renamed, adding, queue))
    })?;
    if !checks.verify(cx).await {
        return Err(SetupUpdateError::Script);
    }
    if adding {
        AccountsStore::sync(cx).await.map_err(SetupError::from)?;
    }
    let (id, saved) = cx.update(|cx| {
        if !checks.current(cx) {
            return Err(SetupUpdateError::Script);
        }
        check_revision(Some(generation), cx)?;
        check_members(&members, cx)?;
        if let Some(id) = id {
            check_additions(id, &members, cx)?;
        }
        let (id, saved) = AccountsStore::save_setup(
            id,
            &name,
            move |setup| {
                setup.members = members;
                setup.queue = queue;
                setup.launch = launch;
            },
            cx,
        )?;
        if renamed {
            AccountsStore::after_save(cx, move |cx| TabRegistry::rename_setup(id, &name, cx));
        }
        Ok((id, saved))
    })?;
    AccountsStore::wait(saved, cx)
        .await
        .map_err(SetupError::from)?;
    Ok(id)
}

#[derive(Clone, PartialEq)]
pub(crate) enum RunInputs {
    Current,
    Preset(Uuid),
    Overrides(Values),
}

impl RunInputs {
    fn resolve(
        self,
        entry: PathBuf,
        read: &inspector::InputRead,
        cx: &App,
    ) -> Result<Launch, TabRefusal> {
        let inputs = match self {
            Self::Current => ready_to_run(read, &script_inputs::saved(&entry, cx))?,
            Self::Preset(id) => {
                let definition = inspector::input_definition(read)?;
                if definition.is_none() && !is_skua_script(&entry) {
                    return Err(TabRefusal::Inputs);
                }
                let preset = script_inputs::for_launch(&entry, cx)
                    .and_then(|inputs| inputs.preset(id))
                    .ok_or(TabRefusal::Inputs)?;
                ready_to_run(read, &Supplied::Values(preset.values.clone()))?
            }
            Self::Overrides(values) => Supplied::Values(launch_values(read, values, true)?),
        };
        Ok(Launch { entry, inputs })
    }
}

pub(crate) fn launch_values(
    read: &InputRead,
    values: Values,
    typed: bool,
) -> Result<Values, TabRefusal> {
    let definition = inspector::input_definition(read)?;
    let fields = definition.map_or(&[][..], Definition::fields);
    let declared = |key: &String| fields.iter().any(|field| field.key == *key);
    if typed && !values.keys().all(declared) {
        return Err(TabRefusal::Inputs);
    }
    match definition {
        Some(definition) => definition.resolve(&values).map_err(|_| TabRefusal::Inputs),
        None => Ok(values),
    }
}

#[derive(Serialize)]
pub(crate) struct PresetSummary {
    pub(crate) id: Uuid,
    pub(crate) name: String,
}

pub(crate) enum ScriptInputsSnapshot {
    Read {
        definition: Option<Definition>,
        unread: Option<SharedString>,
        presets: Vec<Preset>,
        current: Values,
        defaults: Values,
    },
    Broken(String),
    DotnetUnavailable(RuntimeFailure),
    Unreadable,
}

pub(crate) async fn inspect_script_inputs(
    path: PathBuf,
    cx: &mut AsyncApp,
) -> ScriptInputsSnapshot {
    let inspected = cx
        .update(|cx| inspector::read_for_remote(path.clone(), cx))
        .await;
    let Some((read, unread)) = inspected else {
        return ScriptInputsSnapshot::Broken("The input check stopped.".into());
    };
    let definition = match read {
        Ok(declared) => match declared.inputs {
            Ok(definition) => definition,
            Err(message) => return ScriptInputsSnapshot::Broken(message),
        },
        Err(inspector::InputError::Script(_, message)) => {
            return ScriptInputsSnapshot::Broken(message);
        }
        Err(inspector::InputError::DotnetUnavailable(failure)) => {
            return ScriptInputsSnapshot::DotnetUnavailable(failure);
        }
    };
    cx.update(|cx| {
        let Some(inputs) = script_inputs::for_launch(&path, cx) else {
            return ScriptInputsSnapshot::Unreadable;
        };
        let defaults = definition
            .iter()
            .flat_map(Definition::fields)
            .filter_map(|field| {
                let value = field.initial().filter(|value| field.check(value).is_ok())?;
                Some((field.key.clone(), value))
            })
            .collect();
        ScriptInputsSnapshot::Read {
            definition,
            unread,
            presets: inputs.presets.clone(),
            current: inputs.current.clone(),
            defaults,
        }
    })
}

pub(crate) enum ScriptTarget {
    Tab(u64),
    Account(AccountId, Attention),
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum RunMode {
    Run,
    Replace,
    AnswerInputs(QueuedJobId),
    Enqueue,
}

impl ScriptTarget {
    fn tab(&self, cx: &App) -> Result<Option<u64>, TabRefusal> {
        match self {
            Self::Tab(tab) => Ok(Some(*tab)),
            Self::Account(id, _) => {
                AccountsStore::read(cx)
                    .account(id)
                    .ok_or(TabRefusal::Gone)?;
                Ok(TabRegistry::account_tab(id, cx))
            }
        }
    }
}

impl RunMode {
    fn check_closed(self, id: &AccountId, cx: &App) -> Result<(), TabRefusal> {
        if matches!(self, Self::AnswerInputs(_) | Self::Replace) {
            return Err(TabRefusal::NotNow);
        }
        if self == Self::Run
            && TabRegistry::presences([id.clone()], cx)[id]
                .queued()
                .is_some()
        {
            return Err(TabRefusal::NotNow);
        }
        Ok(())
    }

    fn check(self, number: u64, cx: &App) -> Result<TabHandle, TabRefusal> {
        let tab = TabRegistry::find(number, cx).ok_or(TabRefusal::Gone)?;
        match self {
            Self::Run if !tab.controls.run => Err(TabRefusal::NotNow),
            Self::Replace if !tab.controls.replace => Err(TabRefusal::NotNow),
            Self::AnswerInputs(_)
                if !tab.switching && !tab.controls.run && !tab.controls.replace =>
            {
                Err(TabRefusal::NotNow)
            }
            _ => Ok(tab),
        }
    }
}

struct RunTicket {
    target: ScriptTarget,
    mode: RunMode,
    tab: Option<(u64, u64)>,
    wanted: Option<PendingRun>,
}

impl RunTicket {
    fn current(&self, checks: &CatalogChecks, cx: &App) -> Result<Option<TabHandle>, TabRefusal> {
        if self.wanted.as_ref().is_some_and(|run| !run.wanted())
            || self.target.tab(cx)? != self.tab.map(|(number, _)| number)
        {
            return Err(TabRefusal::Stale);
        }
        if !checks.current(cx) {
            return Err(TabRefusal::Script);
        }
        let Some((number, revision)) = self.tab else {
            if let ScriptTarget::Account(id, _) = &self.target {
                self.mode.check_closed(id, cx)?;
            }
            return Ok(None);
        };
        let view = self.mode.check(number, cx)?;
        if self.mode != RunMode::Enqueue && view.controls.revision != revision {
            return Err(TabRefusal::Stale);
        }
        Ok(Some(view))
    }
}

pub(crate) async fn run_script(
    target: ScriptTarget,
    mode: RunMode,
    script: ScriptRef,
    inputs: RunInputs,
    cx: &mut AsyncApp,
) -> Result<(), TabRefusal> {
    let ran = check_and_run(target, mode, script, inputs, cx).await;
    cx.update(PendingRuns::settle);
    ran
}

async fn check_and_run(
    target: ScriptTarget,
    mode: RunMode,
    script: ScriptRef,
    inputs: RunInputs,
    cx: &mut AsyncApp,
) -> Result<(), TabRefusal> {
    let mut checks = CatalogChecks::default();
    let (entry, ticket) = cx.update(|cx| {
        let entry = checks.resolve(script, cx).ok_or(TabRefusal::Script)?;
        let number = target.tab(cx)?;
        let view = number.map(|n| mode.check(n, cx)).transpose()?;
        let account = match &target {
            ScriptTarget::Account(id, _) => {
                if view.is_none() {
                    mode.check_closed(id, cx)?;
                }
                Some(id)
            }
            ScriptTarget::Tab(_) => view.as_ref().and_then(|view| view.account.as_ref()),
        };
        let wanted = account.map(|id| {
            let pending = PendingRuns::edit(cx);
            if matches!(mode, RunMode::AnswerInputs(_)) {
                return pending.track_script(id);
            }
            let accepted = pending.accept();
            match mode {
                RunMode::Enqueue => pending.append_accepted(id, accepted),
                _ => pending.start_accepted(id, accepted),
            }
        });
        let ticket = RunTicket {
            target,
            mode,
            tab: number.zip(view.map(|tab| tab.controls.revision)),
            wanted,
        };
        Ok::<_, TabRefusal>((entry, ticket))
    })?;
    if !checks.verify(cx).await {
        return Err(TabRefusal::Script);
    }
    let read = cx
        .update(|cx| {
            Ok::<_, TabRefusal>(match ticket.current(&checks, cx)? {
                Some(view) if !view.switching => view.check_inputs(entry.clone(), cx).left_future(),
                _ => inspector::read_for_start(entry.clone(), cx)
                    .map(Some)
                    .right_future(),
            })
        })?
        .await
        .ok_or(TabRefusal::NotNow)?;
    if !checks.verify(cx).await {
        return Err(TabRefusal::Script);
    }
    let dispatched = cx.update(|cx| {
        let view = ticket.current(&checks, cx)?;
        let launch = inputs.resolve(entry, &read, cx)?;
        if let Some(view) = view {
            let command = match mode {
                RunMode::Run => TabCommand::Run(launch),
                RunMode::Replace => TabCommand::ReplaceWith(launch),
                RunMode::AnswerInputs(job) => TabCommand::AnswerInputs { job, launch },
                RunMode::Enqueue => {
                    let Supplied::Values(values) = launch.inputs else {
                        return Err(TabRefusal::Inputs);
                    };
                    TabCommand::Enqueue(launch.entry, values)
                }
            };
            view.dispatch(command, cx)?;
            return Ok(None);
        }
        let (ScriptTarget::Account(id, attention), Some(pending)) =
            (&ticket.target, &ticket.wanted)
        else {
            return Err(TabRefusal::Gone);
        };
        let Supplied::Values(values) = launch.inputs else {
            return Err(TabRefusal::Inputs);
        };
        let request = JobRequest {
            script: launch.entry,
            values: values.into(),
            preset: None,
            replace: false,
        };
        let target = Target::running(
            account(id, cx)?,
            pending.clone(),
            Queue::requested(request.clone()),
        );
        Ok(Some(TabRegistry::account_command(
            vec![target],
            AccountCommand::Run {
                job: request,
                require_idle: mode == RunMode::Run,
            },
            *attention,
            cx,
        )))
    })?;
    if let Some(task) = dispatched
        && task.await != DispatchOutcome::Reached
    {
        if let ScriptTarget::Account(id, _) = &ticket.target {
            cx.update(|cx| mode.check_closed(id, cx))?;
        }
        return Err(TabRefusal::Gone);
    }
    Ok(())
}

fn account(id: &AccountId, cx: &App) -> Result<Account, TabRefusal> {
    AccountsStore::read(cx)
        .account(id)
        .cloned()
        .ok_or(TabRefusal::Gone)
}

fn login_targets(
    accounts: Vec<Account>,
    pending: &mut PendingRuns,
) -> impl Iterator<Item = Target> + '_ {
    accounts.into_iter().map(move |account| {
        let run = pending.log_in(&account.id());
        Target::logging_in(account, run)
    })
}

pub(crate) fn launch_accounts(
    accounts: Vec<Account>,
    attention: Attention,
    cx: &mut App,
) -> Task<DispatchOutcome> {
    TabRegistry::account_command(
        login_targets(accounts, PendingRuns::edit(cx)).collect(),
        AccountCommand::Launch,
        attention,
        cx,
    )
}

pub(crate) fn launch_account(
    id: &AccountId,
    attention: Attention,
    cx: &mut App,
) -> Result<Task<DispatchOutcome>, TabRefusal> {
    Ok(launch_accounts(vec![account(id, cx)?], attention, cx))
}

impl RunTarget {
    fn check(&self, cx: &App) -> Result<(), TabRefusal> {
        let id = &self.account_id;
        if AccountsStore::read(cx).generation() != self.accounts_revision
            || TabRegistry::account_tab(id, cx) != self.tab_id
            || PendingRuns::pending_script(id, cx).is_some()
        {
            return Err(TabRefusal::Stale);
        }
        match (self.tab_id, self.revision) {
            (Some(tab), Some(revision)) => {
                check_tab(tab, revision, cx)?;
            }
            (None, None) => {}
            _ => return Err(TabRefusal::Stale),
        }
        Ok(())
    }
}

type Declaration = Shared<BoxFuture<'static, Arc<InputRead>>>;

#[derive(Default)]
pub(crate) struct BulkRead(OnceLock<((PathBuf, ScriptIdentity), Declaration)>);

pub(crate) async fn run_account(
    target: RunTarget,
    script: ScriptRef,
    inputs: RunInputs,
    batch: Option<&BulkRead>,
    cx: &mut AsyncApp,
) -> Result<Task<DispatchOutcome>, TabRefusal> {
    let id = &target.account_id;
    let mut checks = CatalogChecks::default();
    let (entry, validation) = cx.update(|cx| {
        target.check(cx)?;
        let entry = checks.resolve(script, cx).ok_or(TabRefusal::Script)?;
        let pending = PendingRuns::edit(cx);
        let accepted = pending.accept();
        Ok::<_, TabRefusal>((entry, pending.validate(id, accepted)))
    })?;
    if !checks.verify(cx).await {
        return Err(TabRefusal::Script);
    }
    let read = cx
        .update(|cx| {
            let inspect = || inspector::read_for_start(entry.clone(), cx).map(Arc::new);
            if let Some(batch) = batch
                && !is_skua_script(&entry)
                && let Some(file) = checks.0.values().next()
            {
                let (seen, task) = batch
                    .0
                    .get_or_init(|| (file.clone(), inspect().boxed().shared()));
                if seen == file {
                    return task.clone().left_future();
                }
            }
            inspect().right_future()
        })
        .await;
    if !checks.verify(cx).await {
        return Err(TabRefusal::Script);
    }
    cx.update(|cx| {
        let accepted = validation.accepted;
        drop(validation);
        if PendingRuns::edit(cx).superseded_replace(id, accepted) {
            return Err(TabRefusal::Stale);
        }
        target.check(cx)?;
        if !checks.current(cx) {
            return Err(TabRefusal::Script);
        }
        let account = account(id, cx)?;
        let presences = TabRegistry::presences([id.clone()], cx);
        let presence = &presences[id];
        if presence.broken() || presence.launch_job() != target.launch_job {
            return Err(TabRefusal::Stale);
        }
        let Launch { entry, inputs } = inputs.resolve(entry, &read, cx)?;
        let Supplied::Values(values) = inputs else {
            return Err(TabRefusal::Inputs);
        };
        if script_inputs::revision(&entry, cx) != target.inputs_revision {
            return Err(TabRefusal::Stale);
        }
        let plan = RunPlan::of(
            &account,
            presence,
            &entry,
            Some(&values),
            target.same,
            accepted,
            cx,
        );
        if plan.effect(presence) != target.effect {
            return Err(TabRefusal::Stale);
        }
        let step = ResolvedStep {
            script: entry,
            values: values.into(),
            preset: None,
        };
        Ok(match plan {
            RunPlan::Leave => Task::ready(DispatchOutcome::Reached),
            RunPlan::LogIn => launch_accounts(vec![account], Attention::Background, cx),
            RunPlan::Start(_) => run_accounts(
                vec![account],
                vec![],
                &presences,
                accepted,
                step,
                Attention::Background,
                cx,
            ),
        })
    })
}

pub(crate) fn run_accounts(
    runs: Vec<Account>,
    logins: Vec<Account>,
    presences: &HashMap<AccountId, Presence>,
    accepted: Accepted,
    step: ResolvedStep,
    attention: Attention,
    cx: &mut App,
) -> Task<DispatchOutcome> {
    let pending = PendingRuns::edit(cx);
    let mut modes = HashMap::with_capacity(runs.len());
    let mut targets = Vec::with_capacity(runs.len() + logins.len());
    for account in runs {
        let id = account.id();
        let mode = if presences[&id].opened() {
            BatchMode::Replace
        } else {
            BatchMode::Enqueue
        };
        targets.push(Target::running(
            account,
            pending.start_accepted(&id, accepted),
            Queue::of_steps(mode, std::slice::from_ref(&step)),
        ));
        modes.insert(id, mode);
    }
    targets.extend(login_targets(logins, pending));
    TabRegistry::account_command(
        targets,
        AccountCommand::RunBatch { modes, step },
        attention,
        cx,
    )
}

pub(crate) fn close_accounts(accounts: Vec<Account>, cx: &mut App) -> Task<DispatchOutcome> {
    let pending = PendingRuns::edit(cx);
    for account in &accounts {
        pending.cancel(&account.id());
    }
    dispatch_close(accounts, cx)
}

fn dispatch_close(accounts: Vec<Account>, cx: &mut App) -> Task<DispatchOutcome> {
    TabRegistry::account_command(
        accounts.into_iter().map(Target::from).collect(),
        AccountCommand::Close,
        Attention::Background,
        cx,
    )
}

pub(crate) fn close_account(
    id: &AccountId,
    cx: &mut App,
) -> Result<Task<DispatchOutcome>, TabRefusal> {
    if let Some(tab) = TabRegistry::account_tab(id, cx) {
        close_tab(tab, cx)?;
        return Ok(Task::ready(DispatchOutcome::Reached));
    }
    PendingRuns::edit(cx).cancel(id);
    Ok(dispatch_close(vec![account(id, cx)?], cx))
}

pub(crate) fn show_account(account: Account, cx: &mut App) -> Task<DispatchOutcome> {
    TabRegistry::account_command(
        vec![account.into()],
        AccountCommand::Show,
        Attention::Front,
        cx,
    )
}

pub(crate) fn restart_script(target: ScriptTarget, cx: &mut App) -> Result<(), TabRefusal> {
    let tab = target.tab(cx)?.ok_or(TabRefusal::NotNow)?;
    dispatch(tab, TabCommand::RestartScript, cx)
}

fn dispatch(tab: u64, command: TabCommand, cx: &mut App) -> Result<(), TabRefusal> {
    Ok(TabRegistry::find(tab, cx)
        .ok_or(TabRefusal::Gone)?
        .dispatch(command, cx)?)
}

pub(crate) fn close_tab(tab: u64, cx: &mut App) -> Result<(), TabRefusal> {
    dispatch(tab, TabCommand::Close, cx)
}

pub(crate) fn reply_dialog(
    tab: u64,
    reply_id: DialogId,
    reply: DialogReply,
    cx: &mut App,
) -> Result<(), TabRefusal> {
    dispatch(tab, TabCommand::ReplyDialog { reply_id, reply }, cx)
}

pub(crate) fn pause_queue(tab: u64, cx: &mut App) -> Result<(), TabRefusal> {
    dispatch(tab, TabCommand::PauseQueue, cx)
}

pub(crate) fn resume_queue(tab: u64, cx: &mut App) -> Result<(), TabRefusal> {
    dispatch(tab, TabCommand::ResumeQueue, cx)
}

pub(crate) fn skip_current(tab: u64, cx: &mut App) -> Result<(), TabRefusal> {
    dispatch(tab, TabCommand::SkipCurrent, cx)
}

pub(crate) fn move_queued(
    tab: u64,
    id: QueuedJobId,
    to_index: usize,
    cx: &mut App,
) -> Result<(), TabRefusal> {
    dispatch(tab, TabCommand::MoveQueued { id, to_index }, cx)
}

pub(crate) fn remove_queued(tab: u64, id: QueuedJobId, cx: &mut App) -> Result<(), TabRefusal> {
    dispatch(tab, TabCommand::RemoveQueued(id), cx)
}

pub(crate) fn clear_queue(tab: u64, cx: &mut App) -> Result<(), TabRefusal> {
    dispatch(tab, TabCommand::ClearQueue, cx)
}

pub(crate) enum ServerSelection {
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "only desktop account editors can change the preferred server"
        )
    )]
    Preference {
        account: AccountId,
        server: Option<String>,
    },
    Connect {
        tab: u64,
        server: String,
    },
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum ServerSelectionError {
    #[error("This tab is no longer open.")]
    Gone,
    #[error("A saved account is required to connect to a server.")]
    NoAccount,
    #[error("The server is not in the current server list.")]
    UnknownServer,
    #[error("Choose a server while online or at the server list.")]
    NotReady,
    #[error(transparent)]
    Save(#[from] io::Error),
}

pub(crate) fn select_server(
    selection: ServerSelection,
    cx: &mut App,
) -> Result<(), ServerSelectionError> {
    match selection {
        ServerSelection::Preference { account, server } => {
            let saved = AccountsStore::read(cx)
                .account(&account)
                .ok_or(ServerSelectionError::NoAccount)?;
            if saved.server != server {
                AccountsStore::set_server(&HashSet::from([account]), server, cx)?;
            }
        }
        ServerSelection::Connect { tab, server } => {
            let view = TabRegistry::find(tab, cx).ok_or(ServerSelectionError::Gone)?;
            if view
                .account
                .as_ref()
                .and_then(|id| AccountsStore::read(cx).account(id))
                .is_none()
            {
                return Err(ServerSelectionError::NoAccount);
            }
            let server = server.trim();
            if server.is_empty() {
                return Err(ServerSelectionError::NotReady);
            }
            let servers = ServerDirectory::fresh_servers(cx);
            if !servers.is_empty()
                && !servers
                    .iter()
                    .any(|entry| entry.name.eq_ignore_ascii_case(server))
            {
                return Err(ServerSelectionError::UnknownServer);
            }
            view.dispatch(TabCommand::SelectServer(server.to_owned()), cx)
                .map_err(|_| ServerSelectionError::NotReady)?;
        }
    }
    Ok(())
}

pub(crate) fn schedule_overlap(
    id: SetupId,
    members: &[AccountId],
    trigger: schedules::ScheduleTrigger,
    cx: &App,
) -> Option<ScheduleOverlap> {
    let store = AccountsStore::read(cx);
    schedules::sharing_a_start(id, trigger, cx)
        .into_iter()
        .filter_map(|other| store.setup(other))
        .find_map(|other| {
            let account = members
                .iter()
                .filter(|member| other.has(member))
                .find_map(|member| store.account(member))?;
            Some(ScheduleOverlap {
                account: account.id(),
                account_name: account.display_name().to_owned(),
                setup: other.id(),
                setup_name: other.name.clone(),
            })
        })
}

pub(crate) async fn check_schedule(setup: &Setup, cx: &AsyncApp) -> Result<(), Unstarted> {
    let mut definitions = Definitions::default();
    let scripts = definitions.unread(setup);
    definitions.read(scripts, inspector::read_static, cx).await;
    cx.update(|cx| definitions.resolve(setup, Check::Schedule, cx))?;
    Ok(())
}

pub(crate) async fn set_schedule(
    checked: &Setup,
    trigger: schedules::ScheduleTrigger,
    cx: &mut AsyncApp,
) -> Result<(), ScheduleError> {
    loop {
        AccountsStore::sync(cx)
            .await
            .map_err(ScheduleError::SetupUnsaved)?;
        let saved = cx.update(|cx| {
            match AccountsStore::read(cx).setup(checked.id()) {
                None => return Err(ScheduleError::Unsaved),
                Some(saved) if saved != checked => return Err(ScheduleError::SetupChanged),
                Some(_) => {}
            }
            let overlap = |cx: &App| schedule_overlap(checked.id(), &checked.members, trigger, cx);
            schedules::try_save_checked(checked.id(), trigger, overlap, cx)
        })?;
        if saved {
            return Ok(());
        }
    }
}

pub(crate) async fn duplicate_setup(
    id: SetupId,
    expected_revision: Option<u64>,
    cx: &mut AsyncApp,
) -> Result<SetupId, SetupUpdateError> {
    let (copy, saved) = cx.update(|cx| {
        check_revision(expected_revision, cx)?
            .setup(id)
            .ok_or(SetupUpdateError::Gone)?;
        let copy = AccountsStore::duplicate_setup(id, cx)
            .map_err(SetupError::from)?
            .ok_or(SetupUpdateError::Gone)?;
        Ok::<_, SetupUpdateError>((copy, AccountsStore::latest_write(cx)))
    })?;
    AccountsStore::wait(saved, cx)
        .await
        .map_err(SetupError::from)?;
    Ok(copy)
}

pub(crate) fn delete_setup(
    id: SetupId,
    expected_revision: Option<u64>,
    saved: impl FnOnce(Result<(), ScheduleError>, &mut App) + 'static,
    cx: &mut App,
) -> Result<(), SetupUpdateError> {
    check_revision(expected_revision, cx)?
        .setup(id)
        .ok_or(SetupUpdateError::Gone)?;
    AccountsStore::remove_setup(id, cx).map_err(SetupError::from)?;
    AccountsStore::after_save(cx, move |cx| saved(clear_schedule(id, cx), cx));
    Ok(())
}

#[derive(Clone, Copy)]
pub(crate) enum SavedSetup<'a> {
    Id(SetupId),
    Displayed { id: SetupId, name: &'a str },
}

impl SavedSetup<'_> {
    pub(crate) fn resolve(self, cx: &App) -> Result<&Setup, Unstarted> {
        if let Some(error) = AccountsStore::read(cx).open_error() {
            tracing::error!(%error, "couldn't read the saved setups");
            return Err(Unstarted::Unreadable);
        }
        self.find(cx).ok_or(Unstarted::Gone)
    }

    fn find(self, cx: &App) -> Option<&Setup> {
        let library = AccountsStore::read(cx);
        match self {
            SavedSetup::Id(id) => library.setup(id),
            SavedSetup::Displayed { id, name } => {
                library.setup(id).filter(|setup| setup.name == name)
            }
        }
    }
}

pub(crate) struct SetupLaunchRequest<'a> {
    pub(crate) setup: SavedSetup<'a>,
    pub(crate) conflicts: Conflicts,
    pub(crate) attention: Attention,
}

enum LaunchStep {
    Read(Vec<PathBuf>),
    Wait(Vec<Validated>),
    Started(Task<DispatchOutcome>),
}

fn validate_members(
    members: &[AccountId],
    show_setup: Option<SetupId>,
    accepted: Accepted,
    validations: &mut HashMap<AccountId, Validation>,
    cx: &mut App,
) {
    let added: Vec<_> = members
        .iter()
        .filter(|id| !validations.contains_key(*id))
        .collect();
    if added.is_empty() {
        return;
    }
    let pending = PendingRuns::edit(cx);
    for id in added {
        validations.insert(
            id.clone(),
            pending.validate_for_setup(id, accepted, show_setup),
        );
    }
}

pub(crate) async fn start_setup(
    request: SetupLaunchRequest<'_>,
    wanted: impl Fn(&App) -> bool,
    cx: &mut AsyncApp,
) -> Result<Task<DispatchOutcome>, Unstarted> {
    let mut validations = HashMap::new();
    let accepted = cx.update(|cx| {
        let accepted = PendingRuns::edit(cx).accept();
        if let Some(setup) = request.setup.find(cx) {
            let show = (request.attention == Attention::Front).then_some(setup.id());
            let members = setup.members.clone();
            validate_members(&members, show, accepted, &mut validations, cx);
        }
        accepted
    });
    let started = check_and_start(request, accepted, &mut validations, wanted, cx).await;
    drop(validations);
    cx.update(PendingRuns::settle);
    started
}

async fn check_and_start(
    request: SetupLaunchRequest<'_>,
    accepted: Accepted,
    validations: &mut HashMap<AccountId, Validation>,
    wanted: impl Fn(&App) -> bool,
    cx: &mut AsyncApp,
) -> Result<Task<DispatchOutcome>, Unstarted> {
    let SetupLaunchRequest {
        setup,
        conflicts,
        attention,
    } = request;
    let mut definitions = Definitions::default();
    loop {
        let _ = AccountsStore::sync(cx).await;
        let step = cx.update(|cx| {
            if !wanted(cx) {
                return Err(Unstarted::Withdrawn);
            }
            let setup = setup.resolve(cx)?.clone();
            let show = (attention == Attention::Front).then_some(setup.id());
            validate_members(&setup.members, show, accepted, validations, cx);
            let unread = definitions.unread(&setup);
            if !unread.is_empty() {
                return Ok(LaunchStep::Read(unread));
            }
            let steps = definitions.resolve(&setup, Check::Start, cx)?;
            if !matches!(conflicts, Conflicts::Replace) {
                let earlier = PendingRuns::earlier_validations(accepted, &setup.members, cx);
                if !earlier.is_empty() {
                    return Ok(LaunchStep::Wait(earlier));
                }
            }
            setup::dispatch(&setup, steps, conflicts.clone(), attention, accepted, cx)
                .map(LaunchStep::Started)
        })?;
        match step {
            LaunchStep::Read(scripts) => {
                definitions
                    .read(scripts, inspector::read_for_start, cx)
                    .await;
            }
            LaunchStep::Wait(earlier) => {
                futures::future::join_all(earlier).await;
            }
            LaunchStep::Started(reached) => return Ok(reached),
        }
    }
}

pub(crate) fn stop_setup(setup: &Setup, cx: &mut App) {
    let accounts = TabRegistry::presences(setup.members.iter().cloned(), cx);
    let targets: Vec<_> = setup
        .members
        .iter()
        .filter(|id| setup::can_stop(id, &accounts[*id], cx))
        .cloned()
        .collect();
    stop_accounts(&targets, cx);
}

pub(crate) async fn start_scheduled(due: &schedules::Due, cx: &mut AsyncApp) -> Option<RunResult> {
    let started = start_setup(
        SetupLaunchRequest {
            setup: SavedSetup::Id(due.setup),
            conflicts: if due.restart_interrupted {
                Conflicts::Interrupt
            } else {
                Conflicts::Replace
            },
            attention: Attention::Background,
        },
        |cx| due.wanted(cx),
        cx,
    )
    .await;
    Some(match started {
        Ok(dispatch) => match dispatch.await {
            DispatchOutcome::Reached | DispatchOutcome::Withdrawn => RunResult::Started,
            DispatchOutcome::Unreached => RunResult::Unavailable,
        },
        Err(Unstarted::Withdrawn) => return None,
        Err(Unstarted::Unreadable) => RunResult::AccountsUnreadable,
        Err(Unstarted::Gone) => RunResult::NoSetup,
        Err(Unstarted::NoScript) => RunResult::NoScript,
        Err(Unstarted::NoMembers) => RunResult::NoMembers,
        Err(Unstarted::PlayersFailed) => RunResult::Unavailable,
        Err(Unstarted::DotnetUnavailable { .. }) => RunResult::DotnetUnavailable,
        Err(Unstarted::ScriptBroken(_)) => RunResult::ScriptBroken,
        Err(Unstarted::NeedsInputs(_)) => RunResult::NeedsInputs,
        Err(Unstarted::InputsUnreadable(_)) => RunResult::InputsUnreadable,
        Err(Unstarted::Conflicts(_)) => {
            unreachable!("scheduled starts never ask about conflicts")
        }
    })
}

#[derive(Debug, PartialEq)]
pub(crate) enum TabRefusal {
    Gone,
    NotNow,
    Stale,
    Script,
    Broken,
    DotnetUnavailable,
    Inputs,
}

impl TabRefusal {
    pub(crate) fn message(&self) -> &'static str {
        match self {
            Self::Gone => "This tab closed. Open the account again.",
            Self::NotNow => "The tab can't do that now. Check the current script and queue.",
            Self::Stale => "The run changed. Check the latest status and try again.",
            Self::Script => "The script changed or moved. Choose it again from the library.",
            Self::Broken => "Mira couldn't read the script. Check it in Scripts.",
            Self::DotnetUnavailable => ".NET isn't ready yet. Try again in a moment.",
            Self::Inputs => "Check the script inputs or choose another preset.",
        }
    }
}

impl From<StartBlocker> for TabRefusal {
    fn from(blocker: StartBlocker) -> Self {
        match blocker {
            StartBlocker::DotnetUnavailable => TabRefusal::DotnetUnavailable,
            StartBlocker::Broken => TabRefusal::Broken,
            StartBlocker::Inputs => TabRefusal::Inputs,
        }
    }
}

impl From<Rejected> for TabRefusal {
    fn from(rejection: Rejected) -> Self {
        match rejection {
            Rejected::Gone => Self::Gone,
            Rejected::Stopped => Self::NotNow,
        }
    }
}

pub(crate) fn check_tab(tab: u64, revision: u64, cx: &App) -> Result<TabControls, TabRefusal> {
    let controls = TabRegistry::find(tab, cx).ok_or(TabRefusal::Gone)?.controls;
    if controls.revision != revision {
        return Err(TabRefusal::Stale);
    }
    Ok(controls)
}

pub(crate) fn stop_script(tab: u64, cx: &mut App) -> Result<(), TabRefusal> {
    dispatch(tab, TabCommand::Stop, cx)
}

pub(crate) fn login(tab: u64, cx: &mut App) -> Result<(), TabRefusal> {
    dispatch(tab, TabCommand::Login, cx)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        accounts,
        data_file::block_replacement,
        schedules::{ScheduleDriver, ScheduleTrigger},
        tabs::{
            jobs::BatchMode,
            jobs::ScriptPhase,
            presence::{Login, Presence, ScriptState, Summary, Waits},
            script_log::ScriptLog,
            setup::Dispatch,
        },
    };
    use gpui::{Entity, Global, Task, TestAppContext};
    use std::{fs, path::Path};

    struct Client {
        setup: Option<Dispatch>,
        stopped: Vec<AccountId>,
        log: Entity<ScriptLog>,
        revision: u64,
        commands: Vec<TabCommand>,
    }

    impl Global for Client {}

    fn install(cx: &mut App) {
        let log = cx.new(ScriptLog::new);
        cx.set_global(Client {
            setup: None,
            stopped: vec![],
            log,
            revision: 7,
            commands: vec![],
        });
        TabRegistry::bind_commands(
            |dispatch, cx| {
                cx.global_mut::<Client>().setup = Some(dispatch);
                Task::ready(DispatchOutcome::Reached)
            },
            |tab, cx| {
                let client = cx.global::<Client>();
                (tab == 1).then(|| {
                    TabHandle::test(
                        TabControls {
                            revision: client.revision,
                            run: true,
                            replace: true,
                            stop: true,
                            login: true,
                        },
                        client.log.clone(),
                        |command, cx| {
                            cx.global_mut::<Client>().commands.push(command);
                            true
                        },
                    )
                })
            },
            |accounts, cx| {
                cx.global_mut::<Client>()
                    .stopped
                    .extend_from_slice(accounts)
            },
            cx,
        );
    }

    fn library(dir: &Path, cx: &mut TestAppContext) -> SetupId {
        let script = dir.join("daily.ts");
        fs::write(&script, "export default function* () {}").unwrap();
        fs::write(
            dir.join("accounts.json"),
            serde_json::json!({
                "version": 2,
                "setups": [],
                "accounts": [{ "name": "Main", "username": "main", "password": "saved" }],
            })
            .to_string(),
        )
        .unwrap();
        let id = write_setup(dir, vec![Step::of(script)]);
        cx.update(|cx| {
            install(cx);
            script_inputs::init(dir.join("inputs"), cx);
            accounts::install_from(dir, cx);
            cx.set_global(ScheduleDriver::open(
                dir.join("schedules.json"),
                chrono::Utc::now,
            ));
        });
        id
    }

    fn write_setup(dir: &Path, queue: Vec<Step>) -> SetupId {
        let id = SetupId::numbered(1);
        let setup = Setup::new("Daily".into(), vec![AccountId::of("main")], queue).with_id(id);
        accounts::write_setups(dir, vec![setup]);
        id
    }

    fn request(id: SetupId, conflicts: Conflicts) -> SetupLaunchRequest<'static> {
        SetupLaunchRequest {
            setup: SavedSetup::Id(id),
            conflicts,
            attention: Attention::Front,
        }
    }

    fn setup(id: SetupId, cx: &App) -> &Setup {
        AccountsStore::read(cx).setup(id).unwrap()
    }

    fn midnight() -> ScheduleTrigger {
        ScheduleTrigger::every_day(chrono::NaiveTime::MIN)
    }

    #[gpui::test]
    async fn overrides_use_only_declared_defaults_and_never_change_saved_inputs(
        cx: &mut TestAppContext,
    ) {
        let dir = tempfile::tempdir().unwrap();
        library(dir.path(), cx);
        let path = dir.path().join("hunt.ts");
        fs::write(
            &path,
            r#"export const inputs = {
            kills: { type: "number", label: "Kills" },
            monster: { type: "string", label: "Monster", required: true },
            room: { type: "number", label: "Room", default: 9 }
        };
        export default function* () {}"#,
        )
        .unwrap();
        let values = |json: serde_json::Value| json.as_object().unwrap().clone();
        let saved = values(serde_json::json!({"kills":10,"monster":"Boss","room":77}));
        cx.update(|cx| {
            script_inputs::edit(&path, cx, |inputs| {
                inputs.create(
                    "Short",
                    values(serde_json::json!({"kills":3,"monster":"Slime"})),
                );
                inputs.current = saved.clone();
            });
        });
        cx.run_until_parked();
        let mut app = cx.to_async();
        let ScriptInputsSnapshot::Read {
            definition: Some(definition),
            presets,
            current,
            defaults,
            ..
        } = inspect_script_inputs(path.clone(), &mut app).await
        else {
            panic!()
        };
        assert_eq!(definition.fields().len(), 3);
        assert_eq!(presets[0].name, "Short");
        assert_eq!(current, saved);
        assert_eq!(defaults, values(serde_json::json!({"room":9})));
        let run = |mode, inputs| {
            let path = path.clone();
            let mut app = cx.to_async();
            async move {
                run_script(
                    ScriptTarget::Tab(1),
                    mode,
                    ScriptRef::Path(path),
                    inputs,
                    &mut app,
                )
                .await
            }
        };
        run(
            RunMode::Run,
            RunInputs::Overrides(values(serde_json::json!({"kills":2,"monster":"Frog"}))),
        )
        .await
        .unwrap();
        run(RunMode::Replace, RunInputs::Preset(presets[0].id))
            .await
            .unwrap();
        for mode in [RunMode::Run, RunMode::Replace] {
            let mut pending = std::pin::pin!(run(mode, RunInputs::Current));
            assert!(pending.as_mut().now_or_never().is_none());
            cx.update(|cx| cx.global_mut::<Client>().revision += 1);
            assert_eq!(pending.await, Err(TabRefusal::Stale));
        }
        let mut enqueue = std::pin::pin!(run(RunMode::Enqueue, RunInputs::Current));
        assert!(enqueue.as_mut().now_or_never().is_none());
        cx.update(|cx| cx.global_mut::<Client>().revision += 1);
        enqueue.await.unwrap();
        for invalid in [
            serde_json::json!({}),
            serde_json::json!({"kills":"two","monster":"Frog"}),
            serde_json::json!({"kills":1,"monster":"Frog", "unknown":true}),
        ] {
            assert_eq!(
                run(RunMode::Run, RunInputs::Overrides(values(invalid))).await,
                Err(TabRefusal::Inputs)
            );
        }
        cx.read(|cx| {
            let [
                TabCommand::Run(first),
                TabCommand::ReplaceWith(next),
                TabCommand::Enqueue(_, last),
            ] = cx.global::<Client>().commands.as_slice()
            else {
                panic!()
            };
            assert_eq!(
                first.inputs,
                Supplied::Values(values(
                    serde_json::json!({"kills":2,"monster":"Frog","room":9})
                ))
            );
            assert_eq!(
                next.inputs,
                Supplied::Values(values(
                    serde_json::json!({"kills":3,"monster":"Slime","room":9})
                ))
            );
            assert_eq!(last, &saved);
            assert_eq!(script_inputs::inputs(&path, cx).unwrap().current, saved);
        });
        fs::write(&path, "export default function* () {}").unwrap();
        assert_eq!(
            run(RunMode::Run, RunInputs::Preset(presets[0].id)).await,
            Err(TabRefusal::Inputs)
        );
        fs::write(&path, "export const =").unwrap();
        assert_eq!(
            run(RunMode::Run, RunInputs::Preset(Uuid::nil())).await,
            Err(TabRefusal::Broken)
        );
        assert!(
            matches!(inspect_script_inputs(path, &mut app).await, ScriptInputsSnapshot::Broken(message) if !message.is_empty())
        );
    }

    #[gpui::test]
    async fn enqueue_rejects_unreadable_inputs_for_tabs_and_closed_accounts(
        cx: &mut TestAppContext,
    ) {
        let dir = tempfile::tempdir().unwrap();
        library(dir.path(), cx);
        let unreadable = dir.path().join("broken.json");
        fs::write(&unreadable, "{").unwrap();
        cx.update(|cx| script_inputs::init(unreadable, cx));
        for target in [
            ScriptTarget::Tab(1),
            ScriptTarget::Account(AccountId::of("main"), Attention::Background),
        ] {
            assert_eq!(
                run_script(
                    target,
                    RunMode::Enqueue,
                    ScriptRef::Path(dir.path().join("daily.ts")),
                    RunInputs::Current,
                    &mut cx.to_async(),
                )
                .await,
                Err(TabRefusal::Inputs)
            );
        }
        assert!(cx.read(|cx| cx.global::<Client>().commands.is_empty()));
    }

    #[gpui::test]
    async fn refusing_a_run_for_a_queued_account_preserves_pending_work(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        library(dir.path(), cx);
        let id = AccountId::of("main");
        let pending = cx.update(|cx| {
            TabRegistry::supply_presences(
                |_| {
                    Presence::Waiting(Waits::to_open(ScriptState::test(
                        "queued.ts",
                        ScriptPhase::Queued,
                        None,
                    )))
                },
                cx,
            );
            let pending = PendingRuns::edit(cx);
            let accepted = pending.accept();
            pending.append_accepted(&id, accepted)
        });
        assert_eq!(
            run_script(
                ScriptTarget::Account(id, Attention::Background),
                RunMode::Run,
                ScriptRef::Path(dir.path().join("daily.ts")),
                RunInputs::Current,
                &mut cx.to_async(),
            )
            .await,
            Err(TabRefusal::NotNow)
        );
        assert!(pending.wanted());
    }

    #[gpui::test]
    async fn close_withdraws_a_login_even_if_removing_the_account_rolls_back(
        cx: &mut TestAppContext,
    ) {
        let dir = tempfile::tempdir().unwrap();
        library(dir.path(), cx);
        let id = AccountId::of("main");
        let _blocked = block_replacement(dir.path().join("accounts.json"));
        let login = cx.update(|cx| {
            let login = PendingRuns::edit(cx).log_in(&id);
            AccountsStore::remove_account(&id, cx).unwrap();
            assert!(matches!(close_account(&id, cx), Err(TabRefusal::Gone)));
            login
        });
        assert!(AccountsStore::flush(&mut cx.to_async()).await.is_err());
        assert!(cx.read(|cx| AccountsStore::read(cx).account(&id).is_some()));
        assert!(!login.wanted());
    }

    #[gpui::test]
    async fn setup_save_does_not_wait_for_a_later_edit_that_fails(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let id = library(dir.path(), cx);
        let draft = SetupDraft {
            name: "Saved".into(),
            members: vec![],
            queue: vec![],
            launch: Default::default(),
        };
        let mut app = cx.to_async();
        let mut saving = std::pin::pin!(update_setup(id, draft, None, &mut app));
        assert!(saving.as_mut().now_or_never().is_none());
        cx.run_until_parked();
        let _blocked = block_replacement(dir.path().join("accounts.json"));
        cx.update(|cx| AccountsStore::save_setup(Some(id), "Later", |_| {}, cx).unwrap());
        saving.await.unwrap();
        assert!(AccountsStore::flush(&mut cx.to_async()).await.is_err());
        cx.read(|cx| assert_eq!(setup(id, cx).name, "Saved"));
    }

    #[gpui::test]
    async fn setup_copy_does_not_wait_for_a_later_edit_that_fails(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let id = library(dir.path(), cx);
        let mut app = cx.to_async();
        let mut copying = std::pin::pin!(duplicate_setup(id, None, &mut app));
        assert!(copying.as_mut().now_or_never().is_none());
        cx.run_until_parked();
        let _blocked = block_replacement(dir.path().join("accounts.json"));
        cx.update(|cx| AccountsStore::save_setup(Some(id), "Later", |_| {}, cx).unwrap());
        let copy = copying.await.unwrap();
        assert!(AccountsStore::flush(&mut cx.to_async()).await.is_err());
        cx.read(|cx| assert!(AccountsStore::read(cx).setup(copy).is_some()));
    }

    #[gpui::test]
    async fn setup_changes_are_atomic_and_reject_stale_edits_and_unknown_catalog_ids(
        cx: &mut TestAppContext,
    ) {
        let dir = tempfile::tempdir().unwrap();
        library(dir.path(), cx);
        let path = dir.path().join("daily.ts");
        let catalog = cx.update(|cx| {
            crate::settings::init(dir.path().join("settings.json"), cx);
            crate::packages::init_against(
                String::new(),
                dir.path().join("packages"),
                dir.path().join("skua"),
                cx,
            );
            cx.set_global(ScriptCatalog::default());
            ScriptCatalog::list_only(&path, cx)
        });
        let main = AccountId::of("main");
        let draft = |name: &str, script| SetupDraft {
            name: name.to_owned(),
            members: vec![main.clone()],
            queue: vec![(script, None)],
            launch: Default::default(),
        };
        let mut app = cx.to_async();
        let before = cx.read(|cx| AccountsStore::read(cx).generation());
        assert!(matches!(
            create_setup(
                draft("Unknown", ScriptRef::CatalogId("unknown".into())),
                Some(before),
                &mut app
            )
            .await,
            Err(SetupUpdateError::Script)
        ));
        for members in [
            vec![main.clone(), main.clone()],
            vec![AccountId::of("unknown")],
        ] {
            let draft = SetupDraft {
                members,
                ..draft("Members", ScriptRef::Path(path.clone()))
            };
            assert!(matches!(
                create_setup(draft, None, &mut app).await,
                Err(SetupUpdateError::Member)
            ));
        }
        let id = create_setup(
            draft("Hunt", ScriptRef::CatalogId(catalog.clone())),
            Some(before),
            &mut app,
        )
        .await
        .unwrap();
        let current = cx.read(|cx| {
            let created = setup(id, cx);
            assert_eq!(created.queue, [Step::of(&path)]);
            assert_eq!(created.members, std::slice::from_ref(&main));
            AccountsStore::read(cx).generation()
        });
        let created = cx.read(|cx| setup(id, cx).clone());
        set_schedule(&created, midnight(), &mut app).await.unwrap();
        let unsaved = Setup::new("Unsaved".into(), vec![], vec![]);
        assert!(matches!(
            set_schedule(&unsaved, midnight(), &mut app).await,
            Err(ScheduleError::Unsaved)
        ));
        cx.update(|cx| {
            assert!(matches!(
                delete_setup(id, Some(before), |_, _| panic!(), cx),
                Err(SetupUpdateError::Stale)
            ));
            assert!(matches!(
                delete_setup(SetupId::numbered(100), Some(current), |_, _| panic!(), cx),
                Err(SetupUpdateError::Gone)
            ));
        });
        let update = || draft("New name", ScriptRef::Path(path.clone()));
        assert!(matches!(
            update_setup(id, update(), Some(before), &mut app).await,
            Err(SetupUpdateError::Stale)
        ));
        let preset = Uuid::from_u128(7);
        let steps = SetupDraft {
            queue: vec![
                (ScriptRef::CatalogId(catalog.clone()), Some(preset)),
                (ScriptRef::Path("/s/hunt.ts".into()), None),
                (ScriptRef::CatalogId(catalog.clone()), None),
            ],
            ..update()
        };
        update_setup(id, steps, Some(current), &mut app)
            .await
            .unwrap();
        cx.read(|cx| {
            let with_preset = Step {
                script: path.clone(),
                preset: Some(preset),
            };
            assert_eq!(
                setup(id, cx).queue,
                [with_preset, Step::of("/s/hunt.ts"), Step::of(&path)]
            );
        });
        {
            let mut saving = std::pin::pin!(update_setup(
                id,
                draft("Racing", ScriptRef::CatalogId(catalog.clone())),
                None,
                &mut app
            ));
            assert!(saving.as_mut().now_or_never().is_none());
            cx.update(|cx| {
                AccountsStore::save_setup(Some(id), "Another edit", |_| {}, cx).unwrap();
            });
            assert!(matches!(saving.await, Err(SetupUpdateError::Stale)));
            assert_eq!(cx.read(|cx| setup(id, cx).name.clone()), "Another edit");
        }
        AccountsStore::flush(&mut app).await.unwrap();
        let blocked = block_replacement(dir.path().join("accounts.json"));
        assert!(matches!(
            create_setup(
                draft("Blocked", ScriptRef::Path(path.clone())),
                None,
                &mut app
            )
            .await,
            Err(SetupUpdateError::Save(_))
        ));
        drop(blocked);
        assert!(cx.read(|cx| {
            AccountsStore::read(cx)
                .setups()
                .iter()
                .all(|setup| setup.name != "Blocked")
        }));
        fs::write(&path, "export default function* () { yield 1; }").unwrap();
        let changed = SetupDraft {
            queue: vec![
                (ScriptRef::Path(path.clone()), None),
                (ScriptRef::CatalogId(catalog.clone()), None),
            ],
            ..update()
        };
        assert!(matches!(
            update_setup(id, changed, None, &mut app).await,
            Err(SetupUpdateError::Script)
        ));
        assert!(matches!(
            create_setup(
                draft("Changed", ScriptRef::CatalogId(catalog.clone())),
                None,
                &mut app
            )
            .await,
            Err(SetupUpdateError::Script)
        ));
        assert_eq!(
            run_script(
                ScriptTarget::Tab(1),
                RunMode::Run,
                ScriptRef::CatalogId(catalog),
                RunInputs::Current,
                &mut app
            )
            .await,
            Err(TabRefusal::Script)
        );
    }

    #[gpui::test]
    async fn an_update_changes_the_setup_only_once_it_is_saved(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let id = library(dir.path(), cx);
        let draft = || SetupDraft {
            name: "Renamed".into(),
            members: vec![],
            queue: vec![],
            launch: setups::Launch {
                new_window: true,
                grid: false,
            },
        };
        let before = cx.read(|cx| setup(id, cx).clone());
        let mut app = cx.to_async();
        let blocked = block_replacement(dir.path().join("accounts.json"));
        assert!(matches!(
            update_setup(id, draft(), None, &mut app).await,
            Err(SetupUpdateError::Save(_))
        ));
        drop(blocked);
        cx.read(|cx| assert_eq!(setup(id, cx), &before));
        update_setup(id, draft(), None, &mut app).await.unwrap();
        cx.read(|cx| {
            let setup = setup(id, cx);
            assert_eq!(setup.name, "Renamed");
            assert!(setup.members.is_empty() && setup.queue.is_empty());
            assert!(setup.launch.new_window);
        });
    }

    #[gpui::test]
    async fn deleting_forgets_the_schedule_only_once_it_is_saved(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let id = library(dir.path(), cx);
        cx.update(|cx| schedules::save(id, midnight(), cx).unwrap());

        let (failed, error) = tokio::sync::oneshot::channel();
        let blocked = block_replacement(dir.path().join("accounts.json"));
        cx.update(|cx| {
            delete_setup(id, None, |_, _| panic!("save should fail"), cx).unwrap();
            AccountsStore::on_failure(cx, move |message, _| failed.send(message).unwrap());
        });
        let message = error.await.unwrap();
        drop(blocked);
        cx.update(|cx| {
            let store = AccountsStore::read(cx);
            assert_eq!(store.save_error(), Some(message));
            assert!(store.setup(id).is_some());
            assert!(schedules::planned(id, cx).is_some());
            delete_setup(id, None, |schedule, _| schedule.unwrap(), cx).unwrap();
        });
        cx.run_until_parked();
        cx.read(|cx| {
            assert!(AccountsStore::read(cx).setup(id).is_none());
            assert!(schedules::planned(id, cx).is_none());
        });
    }

    #[gpui::test]
    async fn asking_protects_live_work_and_replacing_or_stopping_reaches_every_member(
        cx: &mut TestAppContext,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let id = library(dir.path(), cx);
        cx.update(|cx| {
            TabRegistry::supply_presences(
                |_| {
                    Presence::Open(Summary::test(
                        Login::Online,
                        Some(ScriptState::test("other.ts", ScriptPhase::Running, None)),
                    ))
                },
                cx,
            )
        });
        let mut app = cx.to_async();
        let ask = start_setup(request(id, Conflicts::Ask), |_| true, &mut app).await;
        assert!(matches!(ask, Err(Unstarted::Conflicts(busy)) if busy.names() == ["Main"]));
        assert!(cx.read(|cx| cx.global::<Client>().setup.is_none()));
        let replacement = start_setup(request(id, Conflicts::Replace), |_| true, &mut app).await;
        assert_eq!(replacement.ok().unwrap().await, DispatchOutcome::Reached);
        cx.update(|cx| {
            let account = AccountId::of("main");
            let sent = cx.global::<Client>().setup.as_ref().unwrap();
            assert_eq!(sent.attention, Attention::Front);
            assert_eq!(sent.mode, BatchMode::Replace);
            assert_eq!(sent.targets[0].account.id(), account);
            assert_eq!(sent.steps[0].script, dir.path().join("daily.ts"));
            assert!(sent.targets[0].wanted(cx));
            let setup = setup(id, cx).clone();
            stop_setup(&setup, cx);
            let client = cx.global::<Client>();
            assert_eq!(client.stopped, std::slice::from_ref(&account));
            assert!(!client.setup.as_ref().unwrap().targets[0].wanted(cx));
        });
    }

    fn squad(dir: &Path, cx: &mut TestAppContext) -> SetupId {
        let id = library(dir, cx);
        let names = ["main", "alt"];
        accounts::write_accounts(dir, &names);
        let members = names.map(AccountId::of).to_vec();
        let queue = vec![Step::of(dir.join("daily.ts"))];
        let setup = Setup::new("Daily".into(), members, queue).with_id(id);
        accounts::write_setups(dir, vec![setup]);
        cx.update(AccountsStore::reload);
        id
    }

    #[gpui::test]
    fn stopping_a_setup_leaves_a_login_without_a_script_alone(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let key = squad(dir.path(), cx);
        cx.update(|cx| {
            TabRegistry::supply_presences(
                |id| {
                    let waiting = if *id == AccountId::of("main") {
                        Waits::to_open(ScriptState::test("daily.ts", ScriptPhase::Queued, None))
                    } else {
                        Waits::ToOpen(None)
                    };
                    Presence::Waiting(waiting)
                },
                cx,
            );
            stop_setup(&setup(key, cx).clone(), cx);
            assert_eq!(cx.global::<Client>().stopped, [AccountId::of("main")]);
        });
    }

    fn sent_to(cx: &mut TestAppContext) -> Option<Vec<String>> {
        cx.update(|cx| {
            let sent = cx.global_mut::<Client>().setup.take()?;
            let targets = sent.targets.iter().filter(|target| target.wanted(cx));
            Some(
                targets
                    .map(|target| target.account.display_name().to_owned())
                    .collect(),
            )
        })
    }

    #[gpui::test]
    async fn accounts_stopped_while_a_setup_is_checked_are_left_out(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let id = squad(dir.path(), cx);
        for (stopped, outcome, left) in [
            (
                &["main"][..],
                DispatchOutcome::Reached,
                Some(vec!["alt".to_owned()]),
            ),
            (&["main", "alt"], DispatchOutcome::Withdrawn, None),
        ] {
            for conflicts in [Conflicts::Ask, Conflicts::Replace, Conflicts::Enqueue] {
                let mut app = cx.to_async();
                let mut start =
                    std::pin::pin!(start_setup(request(id, conflicts), |_| true, &mut app));
                assert!(start.as_mut().now_or_never().is_none());
                let stopped: Vec<_> = stopped.iter().map(|name| AccountId::of(name)).collect();
                cx.update(|cx| stop_accounts(&stopped, cx));
                assert_eq!(start.await.ok().unwrap().await, outcome);
                assert_eq!(sent_to(cx), left);
            }
        }
    }

    #[gpui::test]
    async fn a_replacement_accepted_later_wins_over_a_start_still_being_checked(
        cx: &mut TestAppContext,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let id = squad(dir.path(), cx);
        let (mut slow, mut fast) = (cx.to_async(), cx.to_async());
        let mut older = std::pin::pin!(start_setup(
            request(id, Conflicts::Replace),
            |_| true,
            &mut slow
        ));
        assert!(older.as_mut().now_or_never().is_none());
        let newer = start_setup(request(id, Conflicts::Replace), |_| true, &mut fast).await;
        assert_eq!(newer.ok().unwrap().await, DispatchOutcome::Reached);
        assert_eq!(sent_to(cx).unwrap(), ["main", "alt"]);
        assert_eq!(older.await.ok().unwrap().await, DispatchOutcome::Withdrawn);
        assert_eq!(sent_to(cx), None);
    }

    fn save_queues(dir: &Path, queues: &[(SetupId, &[&str], &str)]) {
        let setups = queues.iter().map(|(id, members, script)| {
            let members = members.iter().map(|name| AccountId::of(name)).collect();
            let queue = vec![Step::of(dir.join(script))];
            Setup::new(format!("{id:?}"), members, queue).with_id(*id)
        });
        accounts::write_setups(dir, setups.collect());
    }

    async fn squad_with(dir: &Path, queues: &[(SetupId, &[&str], &str)], cx: &mut TestAppContext) {
        squad(dir, cx);
        save_queues(dir, queues);
        cx.update(AccountsStore::reload);
        cx.run_until_parked();
    }

    #[gpui::test]
    async fn a_schedule_shows_only_the_setup_still_requested_in_front(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let [daily, other] = [1, 2].map(SetupId::numbered);
        let setups = [daily, other].map(|id| (id, &["main"][..], "daily.ts"));
        squad_with(dir.path(), &setups, cx).await;
        for (manual, stop, expected) in [
            (daily, false, Attention::Front),
            (daily, true, Attention::Background),
            (other, false, Attention::Background),
        ] {
            let mut app = cx.to_async();
            let mut checking = std::pin::pin!(start_setup(
                request(manual, Conflicts::Replace),
                |_| true,
                &mut app
            ));
            assert!(checking.as_mut().now_or_never().is_none());
            if stop {
                cx.update(|cx| stop_accounts(&[AccountId::of("main")], cx));
            }
            let mut scheduled = request(daily, Conflicts::Replace);
            scheduled.attention = Attention::Background;
            let started = start_setup(scheduled, |_| true, &mut cx.to_async()).await;
            assert_eq!(started.ok().unwrap().await, DispatchOutcome::Reached);
            let sent = cx.update(|cx| cx.global_mut::<Client>().setup.take().unwrap());
            assert_eq!(sent.attention, expected);
            assert_eq!(
                checking.await.ok().unwrap().await,
                DispatchOutcome::Withdrawn
            );
            assert_eq!(sent_to(cx), None);
        }
    }

    fn never_finishes(
        mut start: std::pin::Pin<&mut impl Future<Output: Sized>>,
        cx: &TestAppContext,
    ) -> bool {
        (0..20).all(|_| {
            cx.run_until_parked();
            start.as_mut().now_or_never().is_none()
        })
    }

    fn waits(name: &str, cx: &App) -> bool {
        setup::waits(&AccountId::of(name), &Presence::Closed(None), cx)
    }

    #[gpui::test]
    async fn a_start_waits_for_older_ones_still_being_checked(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let first = squad(dir.path(), cx);
        for conflicts in [Conflicts::Enqueue, Conflicts::Ask, Conflicts::Skip] {
            let (mut slow, mut fast) = (cx.to_async(), cx.to_async());
            let mut older = std::pin::pin!(start_setup(
                request(first, Conflicts::Replace),
                |_| true,
                &mut slow
            ));
            assert!(older.as_mut().now_or_never().is_none());
            let mut newer = std::pin::pin!(start_setup(
                request(first, conflicts.clone()),
                |_| true,
                &mut fast
            ));
            assert!(newer.as_mut().now_or_never().is_none());
            assert!(never_finishes(newer.as_mut(), cx), "{conflicts:?}");
            assert!(cx.read(|cx| cx.global::<Client>().setup.is_none()));

            assert_eq!(older.await.ok().unwrap().await, DispatchOutcome::Reached);
            let landed = cx.update(|cx| cx.global_mut::<Client>().setup.take().unwrap());
            assert_eq!(landed.mode, BatchMode::Replace);
            let newer = newer.await;
            assert!(cx.read(|cx| landed.targets.iter().all(|target| target.wanted(cx))));
            match conflicts {
                Conflicts::Enqueue => {
                    newer.ok().unwrap().await;
                    assert_eq!(sent_to(cx).unwrap(), ["main", "alt"]);
                }
                Conflicts::Skip => {
                    newer.ok().unwrap().await;
                    assert!(sent_to(cx).unwrap().is_empty());
                }
                _ => assert!(
                    matches!(newer, Err(Unstarted::Conflicts(busy)) if busy.names() == ["main", "alt"])
                ),
            }
        }
    }

    #[gpui::test]
    async fn a_start_stops_waiting_once_the_older_one_is_refused_dropped_or_stopped(
        cx: &mut TestAppContext,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let [ready, broken] = [1, 2].map(SetupId::numbered);
        fs::write(dir.path().join("broken.ts"), "Army.").unwrap();
        let queues = [
            (ready, &["main", "alt"][..], "daily.ts"),
            (broken, &["main", "alt"], "broken.ts"),
        ];
        squad_with(dir.path(), &queues, cx).await;
        for ending in ["refused", "dropped", "stopped"] {
            let (mut slow, mut fast) = (cx.to_async(), cx.to_async());
            let mut older = Box::pin(start_setup(
                request(broken, Conflicts::Replace),
                |_| true,
                &mut slow,
            ));
            assert!(older.as_mut().now_or_never().is_none());
            if ending == "stopped" {
                let members = ["main", "alt"].map(AccountId::of);
                cx.update(|cx| stop_accounts(&members, cx));
            }
            let mut newer = std::pin::pin!(start_setup(
                request(ready, Conflicts::Enqueue),
                |_| true,
                &mut fast
            ));
            assert!(newer.as_mut().now_or_never().is_none());
            match ending {
                "refused" => {
                    assert!(never_finishes(newer.as_mut(), cx));
                    assert!(matches!(older.await, Err(Unstarted::ScriptBroken(_))));
                }
                "dropped" => {
                    assert!(never_finishes(newer.as_mut(), cx));
                    drop(older);
                }
                _ => {}
            }
            let reached = newer.await.ok().unwrap().await;
            assert_eq!(reached, DispatchOutcome::Reached, "{ending}");
            assert_eq!(sent_to(cx).unwrap(), ["main", "alt"], "{ending}");
        }
    }

    #[gpui::test]
    async fn a_slow_replacement_leaves_out_accounts_given_newer_scripts(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let id = squad(dir.path(), cx);
        for (given, outcome, left) in [
            (
                &["main"][..],
                DispatchOutcome::Reached,
                Some(vec!["alt".to_owned()]),
            ),
            (&["main", "alt"], DispatchOutcome::Withdrawn, None),
        ] {
            let mut app = cx.to_async();
            let mut older = std::pin::pin!(start_setup(
                request(id, Conflicts::Replace),
                |_| true,
                &mut app
            ));
            assert!(older.as_mut().now_or_never().is_none());
            let given: Vec<_> = cx.update(|cx| {
                let pending = PendingRuns::edit(cx);
                let given = given.iter().map(|name| AccountId::of(name));
                let accepted = pending.accept();
                given
                    .map(|account| pending.append_accepted(&account, accepted))
                    .collect()
            });
            assert_eq!(older.await.ok().unwrap().await, outcome);
            assert_eq!(sent_to(cx), left);
            assert!(given.iter().all(PendingRun::wanted));
        }
    }

    #[gpui::test]
    async fn a_slow_replacement_leaves_out_a_member_added_on_disk_after_a_newer_start_took_it(
        cx: &mut TestAppContext,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let [daily, alone] = [1, 2].map(SetupId::numbered);
        let solo = (alone, &["alt"][..], "daily.ts");
        squad_with(dir.path(), &[(daily, &["main"], "daily.ts"), solo], cx).await;
        let (mut slow, mut fast) = (cx.to_async(), cx.to_async());
        let mut older = std::pin::pin!(start_setup(
            request(daily, Conflicts::Replace),
            |_| true,
            &mut slow
        ));
        assert!(older.as_mut().now_or_never().is_none());
        save_queues(dir.path(), &[(daily, &["main", "alt"], "daily.ts"), solo]);

        let newer = start_setup(request(alone, Conflicts::Enqueue), |_| true, &mut fast).await;
        assert_eq!(newer.ok().unwrap().await, DispatchOutcome::Reached);
        assert_eq!(sent_to(cx).unwrap(), ["alt"]);
        assert_eq!(older.await.ok().unwrap().await, DispatchOutcome::Reached);
        assert_eq!(sent_to(cx).unwrap(), ["main"]);
    }

    #[gpui::test]
    async fn members_wait_from_the_moment_a_start_is_accepted_until_it_ends(
        cx: &mut TestAppContext,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let [ready, broken, empty, gone] = [1, 2, 3, 4].map(SetupId::numbered);
        fs::write(dir.path().join("broken.ts"), "Army.").unwrap();
        let members = ["main", "alt"];
        let queues = [
            (ready, &members[..], "daily.ts"),
            (broken, &members, "broken.ts"),
            (empty, &members, "daily.ts"),
            (gone, &members, "daily.ts"),
        ];
        squad_with(dir.path(), &queues, cx).await;
        cx.update(|cx| {
            AccountsStore::edit_setup(empty, |setup| setup.queue.clear(), cx).unwrap();
        });
        AccountsStore::flush(&mut cx.to_async()).await.unwrap();
        for (id, wanted) in [
            (ready, true),
            (ready, false),
            (broken, true),
            (empty, true),
            (gone, true),
        ] {
            let mut app = cx.to_async();
            let conflicts = Conflicts::Replace;
            let mut start =
                std::pin::pin!(start_setup(request(id, conflicts), |_| wanted, &mut app));
            assert!(start.as_mut().now_or_never().is_none());
            assert!(cx.read(|cx| members.iter().all(|name| waits(name, cx))));
            if id == gone {
                save_queues(dir.path(), &queues[..3]);
            }
            match start.await {
                Ok(reached) => {
                    assert_eq!(reached.await, DispatchOutcome::Reached);
                    assert!(cx.read(|cx| members.iter().all(|name| waits(name, cx))));
                    assert_eq!(sent_to(cx).unwrap(), members);
                }
                Err(refused) => assert!(match refused {
                    Unstarted::Withdrawn => !wanted,
                    Unstarted::ScriptBroken(_) => id == broken,
                    Unstarted::NoScript => id == empty,
                    Unstarted::Gone => id == gone,
                    _ => false,
                }),
            }
            assert!(!cx.read(|cx| members.iter().any(|name| waits(name, cx))));
        }
    }

    #[gpui::test]
    fn a_due_schedule_uses_its_saved_restart_choice(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let id = library(dir.path(), cx);
        let path = dir.path().join("schedules.json");
        for (restart, mode) in [(false, BatchMode::Replace), (true, BatchMode::Interrupt)] {
            let trigger = ScheduleTrigger {
                restart_interrupted: restart,
                ..midnight()
            };
            let data = serde_json::json!({"setups": {
                (serde_json::to_value(id).unwrap().as_str().unwrap()): {
                    "trigger": trigger,
                    "through": "2026-12-07T00:00:00Z"
                }
            }});
            crate::data_file::write_json(&path, &data).unwrap();
            cx.update(|cx| {
                ScheduleDriver::open(path.clone(), || "2026-12-09T09:00:00Z".parse().unwrap())
                    .start(start_scheduled, cx);
            });
            cx.run_until_parked();
            let dispatch = cx.update(|cx| cx.global_mut::<Client>().setup.take().unwrap());
            assert_eq!(dispatch.mode, mode);
            assert_eq!(dispatch.attention, Attention::Background);
        }
    }

    #[gpui::test]
    async fn a_schedule_is_saved_only_with_the_setup_it_was_checked_against(
        cx: &mut TestAppContext,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let id = library(dir.path(), cx);
        let mut app = cx.to_async();
        let edited = |script: &str, cx: &mut TestAppContext| {
            cx.update(|cx| {
                let queue = vec![Step::of(script)];
                AccountsStore::edit_setup(id, |setup| setup.queue = queue, cx).unwrap();
                setup(id, cx).clone()
            })
        };
        let planned = |cx: &mut TestAppContext| cx.read(|cx| schedules::planned(id, cx).is_some());

        let blocked = block_replacement(dir.path().join("accounts.json"));
        let unsaved = edited("/s/unsaved.ts", cx);
        assert!(matches!(
            set_schedule(&unsaved, midnight(), &mut app).await,
            Err(ScheduleError::SetupUnsaved(_))
        ));
        assert!(!planned(cx));
        drop(blocked);

        let checked = edited("/s/checked.ts", cx);
        AccountsStore::flush(&mut app).await.unwrap();
        write_setup(dir.path(), vec![Step::of("/s/elsewhere.ts")]);
        assert!(matches!(
            set_schedule(&checked, midnight(), &mut app).await,
            Err(ScheduleError::SetupChanged)
        ));
        assert!(!planned(cx));

        let current = cx.read(|cx| setup(id, cx).clone());
        set_schedule(&current, midnight(), &mut app).await.unwrap();
        assert!(planned(cx));
    }

    #[gpui::test]
    async fn adding_a_member_checks_the_latest_schedules_before_saving(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let [first, second] = [1, 2].map(SetupId::numbered);
        let jobs = [
            (first, &["main"][..], "daily.ts"),
            (second, &["alt"][..], "daily.ts"),
        ];
        squad_with(dir.path(), &jobs, cx).await;
        let mut app = cx.to_async();
        for id in [first, second] {
            let current = cx.read(|cx| setup(id, cx).clone());
            set_schedule(&current, midnight(), &mut app).await.unwrap();
        }
        let accounts = dir.path().join("accounts.json");
        let schedules = dir.path().join("schedules.json");
        let saved = fs::read(&accounts).unwrap();
        let both = fs::read(&schedules).unwrap();
        cx.update(|cx| clear_schedule(first, cx)).unwrap();
        let one = fs::read(&schedules).unwrap();
        fs::write(&schedules, &both).unwrap();
        let draft = || SetupDraft {
            name: "Later".into(),
            members: ["main", "alt"].map(AccountId::of).to_vec(),
            queue: vec![(ScriptRef::Path(dir.path().join("daily.ts")), None)],
            launch: Default::default(),
        };
        let before = cx.read(|cx| setup(second, cx).clone());
        let result = update_setup(second, draft(), None, &mut app).await;
        assert!(matches!(result, Err(SetupUpdateError::Overlap(overlap))
                if overlap.setup == first && overlap.account == AccountId::of("main")));
        assert_eq!(cx.read(|cx| setup(second, cx).clone()), before);
        assert_eq!(fs::read(&accounts).unwrap(), saved);
        assert_eq!(fs::read(&schedules).unwrap(), both);
        let revision = cx.read(|cx| AccountsStore::read(cx).generation());
        save_queues(dir.path(), &[(first, &[], "daily.ts"), jobs[1]]);
        assert!(matches!(
            update_setup(second, draft(), Some(revision), &mut app).await,
            Err(SetupUpdateError::Stale)
        ));
        assert!(cx.read(|cx| setup(first, cx).members.is_empty()));
        save_queues(dir.path(), &jobs);
        cx.update(AccountsStore::reload);
        fs::write(&schedules, one).unwrap();
        update_setup(second, draft(), None, &mut app).await.unwrap();
    }

    #[gpui::test]
    async fn set_schedule_refreshes_accounts_before_retrying_a_schedule_conflict(
        cx: &mut TestAppContext,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let id = library(dir.path(), cx);
        let checked = cx.read(|cx| setup(id, cx).clone());
        let other = SetupId::numbered(2);
        let other_setup = Setup::new(
            "Farm".into(),
            vec![AccountId::of("main")],
            vec![Step::of("/s/farm.ts")],
        )
        .with_id(other);
        let accounts = cx.read(|cx| AccountsStore::read(cx).accounts().to_vec());
        let encoded = serde_json::json!({
            "version": 2,
            "accounts": accounts,
            "setups": [checked.clone(), other_setup],
        });
        let other_key = serde_json::to_value(other).unwrap();
        let other_schedule = serde_json::json!({
            "setups": {
                other_key.as_str().unwrap(): {
                    "trigger": midnight(),
                    "through": "2026-12-09T09:00:00Z"
                }
            }
        });
        let armed = std::rc::Rc::new(std::cell::Cell::new(false));
        let injected = std::rc::Rc::new(std::cell::Cell::new(false));
        let folder = dir.path().to_owned();
        cx.update(|cx| {
            let (armed, injected) = (armed.clone(), injected.clone());
            let now = move || {
                if armed.get() && !injected.replace(true) {
                    crate::data_file::write_json(&folder.join("accounts.json"), &encoded).unwrap();
                    crate::data_file::write_json(&folder.join("schedules.json"), &other_schedule)
                        .unwrap();
                }
                "2026-12-09T09:00:00Z".parse().unwrap()
            };
            schedules::ScheduleDriver::open(dir.path().join("schedules.json"), now)
                .start(async |_, _| None, cx);
        });
        cx.run_until_parked();
        armed.set(true);
        let mut app = cx.to_async();
        assert!(matches!(
            set_schedule(&checked, midnight(), &mut app).await,
            Err(ScheduleError::Overlap(overlap)) if overlap.setup == other
        ));
        assert!(injected.get());
        assert!(cx.read(|cx| schedules::planned(id, cx).is_none()));
    }

    #[gpui::test]
    async fn withdrawn_or_incomplete_setups_never_dispatch(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let id = library(dir.path(), cx);
        let mut app = cx.to_async();
        let start = || request(id, Conflicts::Ask);
        assert!(matches!(
            start_setup(start(), |_| false, &mut app).await,
            Err(Unstarted::Withdrawn)
        ));
        let path = dir.path().join("hunt.ts");
        fs::write(
            &path,
            r#"export const inputs = { kills: { type: "number", label: "Kills" } };
export default function* () {}"#,
        )
        .unwrap();
        cx.update(|cx| {
            AccountsStore::edit_setup(id, |setup| setup.queue.push(Step::of(path)), cx).unwrap();
        });
        assert!(matches!(
            start_setup(start(), |_| true, &mut app).await,
            Err(Unstarted::NeedsInputs(message)) if message.starts_with("Step 2 · hunt.ts needs inputs: ")
        ));
        cx.update(|cx| AccountsStore::edit_setup(id, |setup| setup.queue.clear(), cx).unwrap());
        assert!(matches!(
            start_setup(start(), |_| true, &mut app).await,
            Err(Unstarted::NoScript)
        ));
        assert!(cx.read(|cx| cx.global::<Client>().setup.is_none()));
    }

    #[gpui::test]
    async fn tab_commands_check_the_revision_before_and_after_reading_the_script(
        cx: &mut TestAppContext,
    ) {
        let dir = tempfile::tempdir().unwrap();
        library(dir.path(), cx);
        let path = dir.path().join("daily.ts");
        assert!(matches!(
            cx.read(|cx| check_tab(1, 6, cx)),
            Err(TabRefusal::Stale)
        ));
        let mut app = cx.to_async();
        let mut pending = std::pin::pin!(run_script(
            ScriptTarget::Tab(1),
            RunMode::Run,
            ScriptRef::Path(path.clone()),
            RunInputs::Current,
            &mut app
        ));
        assert!(pending.as_mut().now_or_never().is_none());
        cx.update(|cx| cx.global_mut::<Client>().revision += 1);
        assert_eq!(pending.await, Err(TabRefusal::Stale));
        for mode in [RunMode::Run, RunMode::Replace] {
            run_script(
                ScriptTarget::Tab(1),
                mode,
                ScriptRef::Path(path.clone()),
                RunInputs::Current,
                &mut cx.to_async(),
            )
            .await
            .unwrap();
        }
        cx.update(|cx| {
            stop_script(1,cx).unwrap();
            login(1,cx).unwrap();
            let client = cx.global::<Client>();
            assert!(matches!(client.commands.as_slice(),
                [TabCommand::Run(launch), TabCommand::ReplaceWith(replacement), TabCommand::Stop, TabCommand::Login] if launch.entry == path && replacement.entry == path
            ));
        });
    }

    #[gpui::test]
    async fn a_launch_rereads_only_changed_files(cx: &mut TestAppContext) {
        use crate::accounts::READS;

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("accounts.json");
        let id = write_setup(dir.path(), vec![]);
        cx.update(|cx| accounts::install_from(dir.path(), cx));
        let start =
            async || start_setup(request(id, Conflicts::Ask), |_| true, &mut cx.to_async()).await;
        let before = READS.get();
        assert!(matches!(start().await, Err(Unstarted::NoScript)));
        assert_eq!(READS.get(), before);

        fs::write(&path, r#"{"version":2,"accounts":[],"setups":[]}"#).unwrap();
        assert!(matches!(start().await, Err(Unstarted::Gone)));
        fs::remove_file(&path).unwrap();
        std::os::unix::fs::symlink(&path, &path).unwrap();
        assert!(matches!(start().await, Err(Unstarted::Unreadable)));
        fs::remove_file(&path).unwrap();
        assert!(matches!(start().await, Err(Unstarted::Gone)));
        fs::write(&path, "{").unwrap();
        assert!(matches!(start().await, Err(Unstarted::Unreadable)));
    }
}
