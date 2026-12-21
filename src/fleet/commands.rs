use gpui::{App, AppContext as _, AsyncApp, Task};
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    io,
    path::PathBuf,
};
use uuid::Uuid;

use super::servers::ServerDirectory;
use crate::{
    accounts::{
        AccountId, AccountsStore,
        setups::{self, Setup, SetupId},
    },
    schedules::{self, RunResult, ScheduleError},
    script_inputs::{self, Definition, Supplied, Values},
    scripting::{DialogId, Launch},
    tabs::{
        access::{AccountCommand, PendingRuns, Rejected, TabCommand, TabControls, TabHandle},
        dialogs::DialogReply,
        inspector::{self, StartBlocker, ready_to_run},
        jobs::JobRequest,
        queue::QueuedJobId,
        registry::TabRegistry,
        requests::CancelTarget,
        script_catalog::{ScriptCatalog, ScriptIdentity, script_identity},
        setup::{
            Check, Definitions, DispatchFuture, DispatchOutcome, SetupCoordinator,
            begin_saved_setup, join_saved_setup, prepare_with_inputs, setup_run,
        },
    },
};

pub(crate) use crate::schedules::forget as clear_schedule;
pub(crate) use crate::tabs::{
    access::stop_accounts,
    launches::Attention,
    setup::{Conflicts, StartMode, Unstarted},
};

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

pub(crate) struct SetupMemberDraft {
    pub(crate) account: AccountId,
    pub(crate) assignment: Option<(ScriptRef, Option<Uuid>)>,
}

pub(crate) struct SetupDraft {
    pub(crate) name: String,
    pub(crate) script: Option<ScriptRef>,
    pub(crate) preset: Option<Uuid>,
    pub(crate) members: Vec<SetupMemberDraft>,
    pub(crate) launch: setups::Launch,
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum SetupUpdateError {
    #[error("The account library changed. Reload the setup before saving.")]
    Stale,
    #[error("The setup no longer exists.")]
    Gone,
    #[error("The script is no longer in the catalog.")]
    Script,
    #[error("Each member must be a distinct saved account.")]
    Member,
    #[error("Select a script before assigning a preset.")]
    NoScript,
    #[error(transparent)]
    Save(#[from] crate::accounts::SetupError),
}

fn check_revision(expected: Option<u64>, cx: &App) -> Result<&AccountsStore, SetupUpdateError> {
    let store = AccountsStore::read(cx);
    if let Some(error) = store.open_error() {
        return Err(crate::accounts::SetupError::from(io::Error::other(error.to_string())).into());
    }
    if expected.is_some_and(|expected| expected != store.generation()) {
        return Err(SetupUpdateError::Stale);
    }
    Ok(store)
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
    let mut checks = CatalogChecks::default();
    let name = draft.name.trim().to_owned();
    let (generation, renamed, removed, script, members) = cx.update(|cx| {
        let library = check_revision(expected_revision, cx)?;
        let generation = library.generation();
        let previous = id
            .map(|id| library.setup(id).ok_or(SetupUpdateError::Gone))
            .transpose()?;
        let renamed = previous.is_some_and(|setup| setup.name != name);
        let mut resolve = |script| checks.resolve(script, cx).ok_or(SetupUpdateError::Script);
        let script = draft.script.map(&mut resolve).transpose()?;
        if script.is_none() && draft.preset.is_some() {
            return Err(SetupUpdateError::NoScript);
        }
        let mut seen = HashSet::new();
        let mut members = Vec::with_capacity(draft.members.len());
        for member in draft.members {
            let assignment = match member.assignment {
                Some((script, preset)) => Some(setups::Assignment {
                    script: resolve(script)?,
                    preset,
                }),
                None => None,
            };
            let account = library
                .account(&member.account)
                .filter(|_| seen.insert(member.account))
                .ok_or(SetupUpdateError::Member)?;
            members.push(setups::Member {
                username: account.username.clone(),
                assignment,
            });
        }
        let removed: Vec<_> = previous
            .into_iter()
            .flat_map(|setup| &setup.members)
            .map(setups::Member::id)
            .filter(|id| !seen.contains(id))
            .collect();
        Ok((generation, renamed, removed, script, members))
    })?;
    if !checks.verify(cx).await {
        return Err(SetupUpdateError::Script);
    }
    let (id, saved) = cx.update(|cx| {
        if !checks.current(cx) {
            return Err(SetupUpdateError::Script);
        }
        check_revision(Some(generation), cx)?;
        let (id, saved) = AccountsStore::save_setup(
            id,
            &name,
            move |setup| {
                setup.script = script;
                setup.preset = draft.preset;
                setup.members = members;
                setup.launch = draft.launch;
            },
            cx,
        )?;
        if renamed || !removed.is_empty() {
            AccountsStore::after_save(cx, move |cx| {
                if renamed {
                    TabRegistry::rename_setup(id, &name, cx);
                }
                for account in removed {
                    if let Some(entry) = cx
                        .global_mut::<SetupCoordinator>()
                        .remove_member(id, &account)
                    {
                        (TabRegistry::setup_windows(cx).withdraw)(&account, entry, false, cx);
                    }
                }
            });
        }
        Ok((id, saved))
    })?;
    saved
        .wait(cx)
        .await
        .map_err(crate::accounts::SetupError::from)?;
    Ok(id)
}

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
                let definition = inspector::input_definition(read)?.ok_or(TabRefusal::Inputs)?;
                let preset = script_inputs::for_launch(&entry, cx)
                    .and_then(|inputs| inputs.preset(id))
                    .ok_or(TabRefusal::Inputs)?;
                Supplied::Values(
                    definition
                        .resolve(&preset.values)
                        .map_err(|_| TabRefusal::Inputs)?,
                )
            }
            Self::Overrides(values) => {
                let fields = inspector::input_definition(read)?.map_or(&[][..], Definition::fields);
                if values
                    .keys()
                    .any(|key| !fields.iter().any(|field| field.key == *key))
                {
                    return Err(TabRefusal::Inputs);
                }
                ready_to_run(read, &Supplied::Values(values))?
            }
        };
        Ok(Launch { entry, inputs })
    }
}

pub(crate) struct PresetSummary {
    pub(crate) id: Uuid,
    pub(crate) name: String,
}

pub(crate) enum ScriptInputsSnapshot {
    TypeScript {
        definition: Option<Definition>,
        presets: Vec<PresetSummary>,
        current: Values,
        defaults: Values,
    },
    Skua {
        presets: Vec<PresetSummary>,
    },
    Broken(String),
    Unreadable,
}

pub(crate) async fn inspect_script_inputs(
    path: PathBuf,
    cx: &mut AsyncApp,
) -> ScriptInputsSnapshot {
    let read = cx
        .update(|cx| inspector::read_static(path.clone(), cx))
        .await;
    let definition = match read {
        Ok(declared) => match declared.inputs {
            Ok(definition) => definition,
            Err(message) => return ScriptInputsSnapshot::Broken(message),
        },
        Err(inspector::InputError::Script(_, message)) => {
            return ScriptInputsSnapshot::Broken(message);
        }
        Err(inspector::InputError::DotnetUnavailable(_)) => {
            return ScriptInputsSnapshot::Unreadable;
        }
    };
    cx.update(|cx| {
        let Some(inputs) = script_inputs::for_launch(&path, cx) else {
            return ScriptInputsSnapshot::Unreadable;
        };
        let presets = inputs
            .presets
            .iter()
            .map(|preset| PresetSummary {
                id: preset.id,
                name: preset.name.clone(),
            })
            .collect();
        if crate::packages::is_skua_script(&path) {
            return ScriptInputsSnapshot::Skua { presets };
        }
        let defaults = definition
            .iter()
            .flat_map(Definition::fields)
            .filter_map(|field| {
                let value = field.initial().filter(|value| field.check(value).is_ok())?;
                Some((field.key.clone(), value))
            })
            .collect();
        ScriptInputsSnapshot::TypeScript {
            definition,
            presets,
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
            _ => Ok(tab),
        }
    }
}

pub(crate) async fn run_script(
    target: ScriptTarget,
    mode: RunMode,
    script: ScriptRef,
    inputs: RunInputs,
    cx: &mut AsyncApp,
) -> Result<(), TabRefusal> {
    let mut checks = CatalogChecks::default();
    let (entry, number, revision, wanted) = cx.update(|cx| {
        let entry = checks.resolve(script, cx).ok_or(TabRefusal::Script)?;
        if matches!(inputs, RunInputs::Overrides(_)) && crate::packages::is_skua_script(&entry) {
            return Err(TabRefusal::Inputs);
        }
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
        let wanted = match (account, mode) {
            (None, _) => None,
            (Some(_), RunMode::Enqueue) if view.is_some() => None,
            (Some(id), RunMode::Enqueue) => Some(PendingRuns::edit(cx).append(id)),
            (Some(id), _) => Some(PendingRuns::edit(cx).start(id)),
        };
        let revision = view.map(|view| view.controls.revision);
        Ok::<_, TabRefusal>((entry, number, revision, wanted))
    })?;
    let current = |cx: &mut App| {
        if wanted.as_ref().is_some_and(|run| !run.wanted()) || target.tab(cx)? != number {
            return Err(TabRefusal::Stale);
        }
        if !checks.current(cx) {
            return Err(TabRefusal::Script);
        }
        let view = number.map(|n| mode.check(n, cx)).transpose()?;
        if mode != RunMode::Enqueue && view.as_ref().map(|tab| tab.controls.revision) != revision {
            return Err(TabRefusal::Stale);
        }
        Ok(view)
    };
    if !checks.verify(cx).await {
        return Err(TabRefusal::Script);
    }
    let read = cx
        .update(|cx| {
            use futures::FutureExt as _;
            Ok::<_, TabRefusal>(match current(cx)? {
                Some(view) => view.check_inputs(entry.clone(), cx).left_future(),
                None => inspector::read_for_start(entry.clone(), cx)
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
        let view = current(cx)?;
        let launch = inputs.resolve(entry, &read, cx)?;
        if let Some(view) = view {
            let command = match mode {
                RunMode::Run => TabCommand::Run(launch),
                RunMode::Replace => TabCommand::ReplaceWith(launch),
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
        let (ScriptTarget::Account(id, attention), Some(pending)) = (&target, &wanted) else {
            return Err(TabRefusal::Gone);
        };
        mode.check_closed(id, cx)?;
        let Supplied::Values(values) = launch.inputs else {
            return Err(TabRefusal::Inputs);
        };
        let request = JobRequest {
            script: launch.entry,
            values: values.into(),
            claim: None,
            replace: mode == RunMode::Replace,
        };
        account_command(
            id,
            AccountCommand::Run {
                job: request,
                wanted: pending.clone(),
                require_idle: mode == RunMode::Run,
            },
            *attention,
            cx,
        )
        .map(Some)
    })?;
    if let Some(task) = dispatched
        && task.await != DispatchOutcome::Reached
    {
        if let ScriptTarget::Account(id, _) = &target {
            cx.update(|cx| mode.check_closed(id, cx))?;
        }
        return Err(TabRefusal::Gone);
    }
    Ok(())
}

fn account_command(
    id: &AccountId,
    command: AccountCommand,
    attention: Attention,
    cx: &mut App,
) -> Result<Task<DispatchOutcome>, TabRefusal> {
    let account = AccountsStore::read(cx)
        .account(id)
        .ok_or(TabRefusal::Gone)?
        .clone();
    Ok(TabRegistry::account_command(
        account, command, attention, cx,
    ))
}

pub(crate) fn launch_account(
    id: &AccountId,
    attention: Attention,
    cx: &mut App,
) -> Result<Task<DispatchOutcome>, TabRefusal> {
    account_command(id, AccountCommand::Launch, attention, cx)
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
    account_command(id, AccountCommand::Close, Attention::Background, cx)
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
                AccountsStore::change_accounts(
                    &HashSet::from([account]),
                    crate::accounts::Change {
                        server: Some(server),
                    },
                    cx,
                )?;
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

pub(crate) fn set_schedule(
    id: SetupId,
    trigger: schedules::ScheduleTrigger,
    cx: &mut App,
) -> Result<(), ScheduleError> {
    let library = AccountsStore::read(cx);
    if library.setup(id).is_none() || !library.saved_setups().iter().any(|setup| setup.id() == id) {
        return Err(ScheduleError::Unsaved);
    }
    schedules::save(id, trigger, cx)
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
    AccountsStore::remove_setup(id, cx).map_err(crate::accounts::SetupError::from)?;
    AccountsStore::after_save(cx, move |cx| {
        if let Some(run) = cx.global_mut::<SetupCoordinator>().forget(id) {
            for (account, entry) in run.into_queued() {
                (TabRegistry::setup_windows(cx).withdraw)(&account, entry, false, cx);
            }
        }
        saved(clear_schedule(id, cx), cx);
    });
    Ok(())
}

#[derive(Clone, Copy)]
pub(crate) enum SavedSetup<'a> {
    Id(SetupId),
    Displayed { id: SetupId, name: &'a str },
}

impl SavedSetup<'_> {
    pub(crate) fn resolve(self, cx: &App) -> Result<&Setup, Unstarted> {
        let library = AccountsStore::read(cx);
        if let Some(error) = library.open_error() {
            tracing::error!(%error, "couldn't read the saved setups");
            return Err(Unstarted::Unreadable);
        }
        match self {
            SavedSetup::Id(id) => library.setup(id),
            SavedSetup::Displayed { id, name } => library
                .saved_setups()
                .iter()
                .find(|setup| setup.id() == id && setup.name == name),
        }
        .ok_or(Unstarted::Gone)
    }
}

pub(crate) struct SetupLaunchRequest<'a> {
    pub(crate) setup: SavedSetup<'a>,
    pub(crate) start: StartMode,
    pub(crate) conflicts: Conflicts,
    pub(crate) attention: Attention,
    pub(crate) script: Option<PathBuf>,
}

enum LaunchStep {
    Saving,
    Read(PathBuf),
    Started(DispatchFuture),
}

pub(crate) async fn start_setup(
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
            let setup = setup.resolve(cx)?;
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

pub(crate) fn stop_setup(setup: &Setup, cx: &mut App) {
    if let Some(run) = setup_run(setup.id(), cx) {
        stop_setup_requests(setup.id(), run.targets(run.work(setup).all()), cx);
    }
}

pub(crate) fn stop_setup_requests(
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

pub(crate) async fn start_scheduled(due: &schedules::Due, cx: &mut AsyncApp) -> Option<RunResult> {
    let started = start_setup(
        SetupLaunchRequest {
            setup: SavedSetup::Id(due.setup),
            start: StartMode::Fresh,
            conflicts: Conflicts::Replace,
            attention: Attention::Background,
            script: None,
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
        Err(Unstarted::Unreadable | Unstarted::SaveScript(_)) => RunResult::AccountsUnreadable,
        Err(Unstarted::Gone) => RunResult::NoSetup,
        Err(Unstarted::NoScript) => RunResult::NoScript,
        Err(Unstarted::PlayersFailed) => RunResult::Unavailable,
        Err(Unstarted::DotnetUnavailable(_)) => RunResult::DotnetUnavailable,
        Err(Unstarted::ScriptBroken(_)) => RunResult::ScriptBroken,
        Err(Unstarted::NeedsInputs(_)) => RunResult::NeedsInputs,
        Err(Unstarted::InputsUnreadable(_)) => RunResult::InputsUnreadable,
        Err(Unstarted::Conflicts(_)) => {
            unreachable!("a start that replaces conflicts never refuses over them")
        }
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum TabAction {
    Run,
    Replace,
    Stop,
    Login,
}

impl TabAction {
    pub(crate) fn allowed(self, controls: &TabControls) -> bool {
        match self {
            TabAction::Run => controls.run,
            TabAction::Replace => controls.replace,
            TabAction::Stop => controls.stop,
            TabAction::Login => controls.login,
        }
    }
}

pub(crate) enum TabOrder {
    Run(String),
    Replace(String),
    Stop,
    Login,
}

impl TabOrder {
    fn action(&self) -> TabAction {
        match self {
            TabOrder::Run(_) => TabAction::Run,
            TabOrder::Replace(_) => TabAction::Replace,
            TabOrder::Stop => TabAction::Stop,
            TabOrder::Login => TabAction::Login,
        }
    }
}

#[derive(Debug, PartialEq)]
pub(crate) enum TabRefusal {
    Revoked,
    Gone,
    NotNow,
    Stale,
    Script,
    Broken,
    DotnetUnavailable,
    Inputs,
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

pub(crate) fn tab_command<Authorize, Find>(
    tab: u64,
    revision: u64,
    order: TabOrder,
    authorized: Authorize,
    find: Find,
    cx: &mut App,
) -> Result<Option<impl Future<Output = Result<(), TabRefusal>> + use<Authorize, Find>>, TabRefusal>
where
    Authorize: Fn(&App) -> bool,
    Find: Fn(&str, &App) -> Option<(PathBuf, ScriptIdentity)>,
{
    let action = order.action();
    let check = move |cx: &App| -> Result<TabHandle, TabRefusal> {
        if !authorized(cx) {
            return Err(TabRefusal::Revoked);
        }
        let view = TabRegistry::find(tab, cx).ok_or(TabRefusal::Gone)?;
        if revision != view.controls.revision {
            return Err(TabRefusal::Stale);
        }
        if !action.allowed(&view.controls) {
            return Err(TabRefusal::NotNow);
        }
        Ok(view)
    };
    let view = check(cx)?;
    let script = match order {
        TabOrder::Stop => {
            view.dispatch(TabCommand::Stop, cx)?;
            return Ok(None);
        }
        TabOrder::Login => {
            view.dispatch(TabCommand::Login, cx)?;
            return Ok(None);
        }
        TabOrder::Run(script) | TabOrder::Replace(script) => script,
    };
    let (entry, identity) = find(&script, cx).ok_or(TabRefusal::Script)?;
    let cx = cx.to_async();
    Ok(Some(async move {
        let unchanged = |cx: &AsyncApp| {
            let entry = entry.clone();
            cx.background_spawn(async move { script_identity(&entry) == Some(identity) })
        };
        let current = |cx: &mut App| {
            let view = check(cx)?;
            let (path, file) = find(&script, cx).ok_or(TabRefusal::Script)?;
            if path != entry || file != identity {
                return Err(TabRefusal::Script);
            }
            Ok((view, path))
        };

        // Reading Skua options can run the script's constructor.
        if crate::packages::is_skua_script(&entry) && !unchanged(&cx).await {
            return Err(TabRefusal::Script);
        }
        let read = cx.update(|cx| -> Result<_, TabRefusal> {
            let (view, entry) = current(cx)?;
            Ok(view.check_inputs(entry, cx))
        })?;
        let read = read.await.ok_or(TabRefusal::NotNow)?;
        if !unchanged(&cx).await {
            return Err(TabRefusal::Script);
        }
        cx.update(|cx| {
            let (view, entry) = current(cx)?;
            let launch = RunInputs::Current.resolve(entry, &read, cx)?;
            let command = if action == TabAction::Replace {
                TabCommand::Replace(launch.entry)
            } else {
                TabCommand::Run(launch)
            };
            Ok(view.dispatch(command, cx)?)
        })
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        data_file::block_replacement,
        schedules::{ScheduleDriver, ScheduleTrigger},
        tabs::{
            jobs::ScriptPhase,
            presence::{Login, Presence, ScriptState, Summary, Waits},
            queue::QueuedJobId,
            requests::MemberProgress,
            script_log::ScriptLog,
            setup::{Dispatch, SetupWindows, work_of},
        },
    };
    use futures::FutureExt as _;
    use gpui::{Entity, Global, Task, TestAppContext};
    use std::{fs, path::Path};

    struct Client {
        setup: Option<Dispatch>,
        withdrawn: Vec<(AccountId, QueuedJobId)>,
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
            withdrawn: vec![],
            stopped: vec![],
            log,
            revision: 7,
            commands: vec![],
        });
        TabRegistry::bind_commands(
            &SetupWindows {
                reveal: |_, _| unreachable!(),
                withdraw: |account, id, restarting, cx| {
                    assert!(!restarting);
                    cx.global_mut::<Client>()
                        .withdrawn
                        .push((account.clone(), id));
                },
                dispatch: |dispatch, cx| {
                    cx.global_mut::<Client>().setup = Some(dispatch);
                    Task::ready(DispatchOutcome::Reached)
                },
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
        let path = dir.join("accounts.json");
        fs::write(dir.join("daily.ts"), "export default function* () {}").unwrap();
        fs::write(&path, serde_json::json!({
            "accounts": [{"name":"Main","username":"main","password":"saved"}],
            "setups":[{"id":1,"name":"Daily","script":dir.join("daily.ts"),"members":[{"username":"main"}]}]
        }).to_string()).unwrap();
        cx.update(|cx| {
            install(cx);
            script_inputs::init(dir.join("inputs.json"), cx);
            cx.set_global(AccountsStore::open(path));
            cx.set_global(ScheduleDriver::open(
                dir.join("schedules.json"),
                chrono::Utc::now,
            ));
        });
        SetupId::numbered(1)
    }

    fn request(id: SetupId, conflicts: Conflicts) -> SetupLaunchRequest<'static> {
        SetupLaunchRequest {
            setup: SavedSetup::Id(id),
            start: StartMode::Fresh,
            conflicts,
            attention: Attention::Front,
            script: None,
        }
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
        let ScriptInputsSnapshot::TypeScript {
            definition: Some(definition),
            presets,
            current,
            defaults,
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
        let skua = dir.path().join("quest.cs");
        fs::write(&skua, "").unwrap();
        assert!(
            matches!(inspect_script_inputs(skua, &mut app).await, ScriptInputsSnapshot::Skua { presets } if presets.is_empty())
        );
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
                    Presence::Waiting(Waits::ToOpen(Some(ScriptState::test(
                        "queued.ts",
                        ScriptPhase::Queued,
                        None,
                    ))))
                },
                cx,
            );
            PendingRuns::edit(cx).append(&id)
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
    async fn setup_save_does_not_wait_for_a_later_edit_that_fails(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let id = library(dir.path(), cx);
        let draft = SetupDraft {
            name: "Saved".into(),
            script: None,
            preset: None,
            members: vec![],
            launch: Default::default(),
        };
        cx.update(|cx| cx.set_global(SetupCoordinator::default()));
        let mut app = cx.to_async();
        let mut saving = std::pin::pin!(update_setup(id, draft, None, &mut app));
        assert!(saving.as_mut().now_or_never().is_none());
        cx.run_until_parked();
        let _blocked = block_replacement(dir.path().join("accounts.json"));
        cx.update(|cx| AccountsStore::rename_setup(id, "Later", cx).unwrap());
        saving.await.unwrap();
        assert!(AccountsStore::flush(&mut cx.to_async()).await.is_err());
        cx.read(|cx| assert_eq!(AccountsStore::read(cx).setup(id).unwrap().name, "Saved"));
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
            cx.set_global(SetupCoordinator::default());
            ScriptCatalog::list_only(&path, cx)
        });
        let draft = |name: &str, script| SetupDraft {
            name: name.to_owned(),
            script: Some(script),
            preset: None,
            members: vec![SetupMemberDraft {
                account: AccountId::of("main"),
                assignment: None,
            }],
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
        let id = create_setup(
            draft("Hunt", ScriptRef::CatalogId(catalog.clone())),
            Some(before),
            &mut app,
        )
        .await
        .unwrap();
        let current = cx.read(|cx| {
            let store = AccountsStore::read(cx);
            let created = store.setup(id).unwrap();
            assert_eq!(created.script.as_ref(), Some(&path));
            assert_eq!(created.members[0].username, "main");
            store.generation()
        });
        cx.update(|cx| {
            let trigger = ScheduleTrigger::Reset {
                days: Default::default(),
            };
            set_schedule(id, trigger, cx).unwrap();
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
        let mut custom = update();
        custom.script = None;
        custom.members[0].assignment = Some((ScriptRef::CatalogId(catalog.clone()), None));
        update_setup(id, custom, Some(current), &mut app)
            .await
            .unwrap();
        cx.read(|cx| {
            let saved = AccountsStore::read(cx)
                .saved_setups()
                .iter()
                .find(|setup| setup.id() == id)
                .unwrap();
            assert!(saved.script.is_none());
            assert_eq!(saved.members[0].assignment.as_ref().unwrap().script, path);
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
                AccountsStore::rename_setup(id, "Another edit", cx).unwrap();
                set_schedule(
                    id,
                    ScheduleTrigger::Reset {
                        days: Default::default(),
                    },
                    cx,
                )
                .unwrap();
            });
            assert!(matches!(saving.await, Err(SetupUpdateError::Stale)));
            assert_eq!(
                cx.read(|cx| AccountsStore::read(cx).setup(id).unwrap().name.clone()),
                "Another edit"
            );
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
        let mut custom = update();
        custom.members[0].assignment = Some((ScriptRef::CatalogId(catalog.clone()), None));
        assert!(matches!(
            update_setup(id, custom, None, &mut app).await,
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

    async fn queue_main(id: SetupId, cx: &mut TestAppContext) -> (AccountId, QueuedJobId) {
        let account = AccountId::of("main");
        let queued = QueuedJobId::next();
        let started = start_setup(request(id, Conflicts::Ask), |_| true, &mut cx.to_async()).await;
        assert_eq!(started.ok().unwrap().await, DispatchOutcome::Reached);
        cx.update(|cx| {
            let job = &cx.global::<Client>().setup.as_ref().unwrap().requests[&account];
            job.claim
                .as_ref()
                .unwrap()
                .update(MemberProgress::Waiting(queued));
        });
        (account, queued)
    }

    #[gpui::test]
    async fn updating_a_setup_withdraws_removed_members_only_after_save(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let id = library(dir.path(), cx);
        let (account, queued) = queue_main(id, cx).await;
        let draft = || SetupDraft {
            name: "Renamed".into(),
            script: Some(ScriptRef::Path(dir.path().join("daily.ts"))),
            preset: None,
            members: vec![],
            launch: Default::default(),
        };
        let mut app = cx.to_async();
        let blocked = block_replacement(dir.path().join("accounts.json"));
        assert!(matches!(
            update_setup(id, draft(), None, &mut app).await,
            Err(SetupUpdateError::Save(_))
        ));
        drop(blocked);
        cx.read(|cx| {
            assert!(cx.global::<Client>().withdrawn.is_empty());
            assert_eq!(
                work_of(AccountsStore::read(cx).setup(id).unwrap(), cx).waiting,
                [account.clone()]
            );
        });
        update_setup(id, draft(), None, &mut app).await.unwrap();
        cx.read(|cx| {
            let setup = AccountsStore::read(cx).setup(id).unwrap();
            assert_eq!(setup.name, "Renamed");
            assert!(setup.members.is_empty());
            assert_eq!(cx.global::<Client>().withdrawn, [(account, queued)]);
        });
    }

    #[gpui::test]
    async fn deleting_only_withdraws_work_and_forgets_the_schedule_after_save(
        cx: &mut TestAppContext,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let id = library(dir.path(), cx);
        let (account, queued) = queue_main(id, cx).await;
        cx.update(|cx| {
            schedules::save(
                id,
                ScheduleTrigger::Reset {
                    days: Default::default(),
                },
                cx,
            )
            .unwrap();
        });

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
            assert_eq!(
                work_of(store.setup(id).unwrap(), cx).waiting,
                [account.clone()]
            );
            assert!(schedules::planned(id, cx).is_some());
            assert!(cx.global::<Client>().withdrawn.is_empty());
            delete_setup(id, None, |schedule, _| schedule.unwrap(), cx).unwrap();
            assert!(setup_run(id, cx).is_some());
        });
        cx.run_until_parked();
        cx.read(|cx| {
            assert!(AccountsStore::read(cx).setup(id).is_none());
            assert!(setup_run(id, cx).is_none());
            assert!(schedules::planned(id, cx).is_none());
            assert_eq!(cx.global::<Client>().withdrawn, [(account, queued)]);
        });
    }

    #[gpui::test]
    async fn asking_protects_live_work_and_stopping_only_cancels_the_replacement(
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
        assert!(matches!(ask, Err(Unstarted::Conflicts(jobs)) if jobs.names == ["Main"]));
        assert!(cx.read(|cx| cx.global::<Client>().setup.is_none()));
        let replacement = start_setup(request(id, Conflicts::Replace), |_| true, &mut app).await;
        assert_eq!(replacement.ok().unwrap().await, DispatchOutcome::Reached);
        cx.update(|cx| {
            let account = AccountId::of("main");
            let sent = cx.global::<Client>().setup.as_ref().unwrap();
            assert_eq!(sent.attention, Attention::Front);
            let job = &sent.requests[&account];
            assert!(job.replace);
            let running = QueuedJobId::next();
            job.claim
                .as_ref()
                .unwrap()
                .update(MemberProgress::Running(running));
            let setup = AccountsStore::read(cx).setup(id).unwrap().clone();
            stop_setup(&setup, cx);
            stop_setup(&setup, cx);
            assert!(work_of(&setup, cx).is_empty());
            assert_eq!(cx.global::<Client>().withdrawn, [(account, running)]);
        });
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
        let mut chosen = start();
        let path = dir.path().join("hunt.ts");
        fs::write(
            &path,
            r#"export const inputs = { kills: { type: "number", label: "Kills" } };
export default function* () {}"#,
        )
        .unwrap();
        chosen.script = Some(path);
        assert!(matches!(
            start_setup(chosen, |_| true, &mut app).await,
            Err(Unstarted::NeedsInputs(_))
        ));
        cx.update(|cx| {
            assert_eq!(
                AccountsStore::read(cx).setup(id).unwrap().script,
                Some(dir.path().join("daily.ts"))
            );
            AccountsStore::edit_setup(id, |setup| setup.set_script(None), cx).unwrap();
        });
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
        let identity = script_identity(&path).unwrap();
        let send = |revision, order| {
            let path = path.clone();
            cx.update(|cx| {
                tab_command(
                    1,
                    revision,
                    order,
                    |_| true,
                    move |_, _| Some((path.clone(), identity)),
                    cx,
                )
            })
        };
        assert!(matches!(send(6, TabOrder::Stop), Err(TabRefusal::Stale)));
        let mut pending = std::pin::pin!(send(7, TabOrder::Run("daily".into())).unwrap().unwrap());
        assert!(pending.as_mut().now_or_never().is_none());
        cx.update(|cx| cx.global_mut::<Client>().revision += 1);
        assert_eq!(pending.await, Err(TabRefusal::Stale));
        for order in [
            TabOrder::Run("daily".into()),
            TabOrder::Replace("daily".into()),
        ] {
            send(8, order).unwrap().unwrap().await.unwrap();
        }
        assert!(send(8, TabOrder::Stop).unwrap().is_none());
        assert!(send(8, TabOrder::Login).unwrap().is_none());
        cx.update(|cx| {
            let client = cx.global::<Client>();
            assert!(matches!(client.commands.as_slice(),
                [TabCommand::Run(launch), TabCommand::Replace(entry), TabCommand::Stop, TabCommand::Login] if launch.entry == path && entry == &path
            ));
        });
    }

    #[gpui::test]
    async fn a_launch_rereads_only_changed_accounts(cx: &mut TestAppContext) {
        use crate::accounts::READS;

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
            start_setup(request, |_| true, &mut cx.to_async()).await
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
}
