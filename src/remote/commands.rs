use gpui::{App, AsyncApp, Task};
use hyper::StatusCode;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{collections::HashMap, sync::Arc};
use tokio::sync::oneshot;
use uuid::Uuid;

use super::{DeviceId, RemoteService, now, setups};
use crate::{
    accounts::{
        AccountId, AccountsStore,
        setups::{Launch, SetupError, SetupId},
    },
    fleet::commands::{
        self as fleet, Attention, RunInputs, RunMode, ScriptRef, ScriptTarget, ServerSelection,
        ServerSelectionError, SetupDraft, SetupUpdateError, TabRefusal,
    },
    fleet::run::{RunEffect, RunPlan, RunTarget, Same},
    schedules::{ScheduleError, ScheduleTrigger},
    script_inputs::Values,
    scripting::DialogId,
    tabs::{
        access::PendingRuns, dialogs::DialogReply, queue::QueuedJobId, registry::TabRegistry,
        script_catalog::ScriptCatalog, setup::DispatchOutcome,
    },
};

pub(super) type Reply = oneshot::Sender<Result<Value, Refusal>>;

#[derive(Deserialize)]
pub(super) struct Command {
    instance: String,
    #[serde(rename = "sentAt")]
    pub(super) sent_at: u64,
    #[serde(flatten)]
    action: Action,
}

impl Command {
    #[cfg(test)]
    pub(super) fn tab(&self) -> u64 {
        match self.action {
            Action::Stop {
                target: Target::Tab { tab_id, .. },
            } => tab_id,
            _ => unreachable!(),
        }
    }

    pub(super) fn reads_script_inputs(&self) -> bool {
        matches!(
            self.action,
            Action::RunAccount { .. }
                | Action::Run(_)
                | Action::Replace(_)
                | Action::Enqueue(_)
                | Action::AnswerInputs { .. }
                | Action::StartSetup { .. }
        )
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Bulk {
    instance: String,
    #[serde(rename = "sentAt")]
    pub(super) sent_at: u64,
    commands: Vec<Action>,
}

impl Bulk {
    pub(super) fn into_commands(self) -> impl Iterator<Item = Command> {
        let Self {
            instance,
            sent_at,
            commands,
        } = self;
        let multiple = commands.len() > 1;
        let mut scripts = HashMap::new();
        commands.into_iter().map(move |mut action| {
            if multiple
                && let Action::RunAccount {
                    script_id, batch, ..
                } = &mut action
            {
                *batch = Some(Arc::clone(scripts.entry(script_id.clone()).or_default()));
            }
            Command {
                instance: instance.clone(),
                sent_at,
                action,
            }
        })
    }
}

#[derive(Deserialize)]
#[serde(
    tag = "type",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
enum Action {
    Launch {
        account_id: String,
        accounts_revision: u64,
    },
    Close {
        target: Target,
    },
    Stop {
        target: Target,
    },
    Login {
        tab_id: u64,
        revision: u64,
    },
    Restart {
        tab_id: u64,
        revision: u64,
    },
    PlanRun {
        accounts: Vec<AccountId>,
        script_id: String,
        values: Values,
        same: Same,
    },
    RunAccount {
        target: RunTarget,
        script_id: String,
        inputs: Inputs,
        #[serde(skip)]
        batch: Option<Arc<fleet::BulkRead>>,
    },
    Run(Script),
    Replace(Script),
    Enqueue(Script),
    AnswerInputs {
        tab_id: u64,
        revision: u64,
        job_id: QueuedJobId,
        script_id: String,
        values: Values,
    },
    ReplyDialog {
        tab_id: u64,
        dialog_id: DialogId,
        reply: Answer,
    },
    CheckServers,
    SelectServer {
        tab_id: u64,
        revision: u64,
        server: String,
    },
    PauseQueue {
        tab_id: u64,
        revision: u64,
    },
    ResumeQueue {
        tab_id: u64,
        revision: u64,
    },
    SkipCurrent {
        tab_id: u64,
        revision: u64,
    },
    MoveQueued {
        tab_id: u64,
        revision: u64,
        job_id: QueuedJobId,
        to_index: usize,
    },
    RemoveQueued {
        tab_id: u64,
        revision: u64,
        job_id: QueuedJobId,
    },
    ClearQueue {
        tab_id: u64,
        revision: u64,
    },
    StartSetup {
        setup_id: SetupId,
        name: String,
        conflicts: Option<setups::Conflicts>,
        confirm: Option<String>,
    },
    StopSetup {
        setup_id: SetupId,
        name: String,
    },
    CreateSetup {
        accounts_revision: u64,
        setup: Draft,
    },
    UpdateSetup {
        accounts_revision: u64,
        setup_id: SetupId,
        setup: Draft,
    },
    DuplicateSetup {
        accounts_revision: u64,
        setup_id: SetupId,
    },
    DeleteSetup {
        accounts_revision: u64,
        setup_id: SetupId,
    },
    SetSchedule {
        accounts_revision: u64,
        setup_id: SetupId,
        trigger: ScheduleTrigger,
    },
    ClearSchedule {
        accounts_revision: u64,
        setup_id: SetupId,
    },
}

#[derive(Deserialize)]
#[serde(untagged, rename_all_fields = "camelCase", deny_unknown_fields)]
enum Target {
    Tab {
        tab_id: u64,
        revision: u64,
    },
    Account {
        account_id: String,
        accounts_revision: u64,
    },
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Script {
    target: Target,
    script_id: String,
    #[serde(default)]
    inputs: Inputs,
}

#[derive(Default, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
enum Inputs {
    #[default]
    Current,
    Preset {
        id: Uuid,
    },
    Overrides {
        values: Values,
    },
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
enum Answer {
    Accept { text: Option<String> },
    Cancel,
    Pick { index: usize },
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Draft {
    name: String,
    steps: Vec<StepDraft>,
    members: Vec<String>,
    #[serde(default)]
    launch: Launch,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct StepDraft {
    script_id: String,
    preset_id: Option<Uuid>,
}

impl From<Draft> for SetupDraft {
    fn from(draft: Draft) -> Self {
        Self {
            name: draft.name,
            members: draft.members.into_iter().map(AccountId::from).collect(),
            queue: draft
                .steps
                .into_iter()
                .map(|step| (ScriptRef::CatalogId(step.script_id), step.preset_id))
                .collect(),
            launch: draft.launch,
        }
    }
}

#[derive(Debug, PartialEq)]
pub(super) enum Refusal {
    Busy,
    Late,
    Stream,
    Revoked,
    Gone,
    NotNow,
    Stale,
    Script,
    Broken,
    DotnetUnavailable,
    Inputs,
    InputsUnreadable,
    Window,
    Unreadable,
    PlayersFailed,
    Conflicts { names: Vec<String>, confirm: String },
    NoScript,
    NoMembers,
    Member,
    Name,
    Taken,
    Save,
    Schedule,
    ScheduleConflict { message: String, overlap: bool },
    NoAccount,
    Server,
    NotReady,
    Dialog,
    AccountsChanged,
    SetupGone,
}

impl Refusal {
    pub(super) fn describe(&self) -> (StatusCode, &str) {
        use StatusCode as S;
        match self {
            Self::Busy => (
                S::SERVICE_UNAVAILABLE,
                "Mira didn't respond in time. Check the latest changes before trying again.",
            ),
            Self::Late => (
                S::GONE,
                "This took too long to reach Mira. Check the latest status and try again.",
            ),
            Self::Stream => (
                S::NOT_FOUND,
                "The live connection ended. Reconnect to follow this tab.",
            ),
            Self::Revoked => (
                S::UNAUTHORIZED,
                "This device lost access. Pair it again on the Mac.",
            ),
            Self::Gone => (S::NOT_FOUND, TabRefusal::Gone.message()),
            Self::SetupGone => (
                S::NOT_FOUND,
                "This setup was renamed or deleted. Choose a setup again.",
            ),
            Self::NotNow => (S::CONFLICT, TabRefusal::NotNow.message()),
            Self::Stale => (S::PRECONDITION_FAILED, TabRefusal::Stale.message()),
            Self::AccountsChanged => (
                S::PRECONDITION_FAILED,
                "Accounts or setups changed. Reload the page before trying again.",
            ),
            Self::Script => (S::UNPROCESSABLE_ENTITY, TabRefusal::Script.message()),
            Self::Broken => (
                S::UNPROCESSABLE_ENTITY,
                "Mira couldn't read the script. Check it in Scripts on the Mac.",
            ),
            Self::DotnetUnavailable => (
                S::UNPROCESSABLE_ENTITY,
                "Skua needs .NET. Check the installation on the Mac.",
            ),
            Self::Inputs => (S::UNPROCESSABLE_ENTITY, TabRefusal::Inputs.message()),
            Self::InputsUnreadable => (
                S::UNPROCESSABLE_ENTITY,
                "Mira couldn't read saved inputs. Open Scripts on the Mac to recover them.",
            ),
            Self::Window => (
                S::CONFLICT,
                "Mira couldn't reach the client. Check the client on the Mac and try again.",
            ),
            Self::Unreadable => (
                S::INTERNAL_SERVER_ERROR,
                "Mira couldn't read the accounts. Check them in Manager on the Mac.",
            ),
            Self::PlayersFailed => (
                S::CONFLICT,
                "The game couldn't start. Reopen the affected tabs and try again.",
            ),
            Self::Conflicts { .. } => (
                S::CONFLICT,
                "Some accounts already have scripts. Skip those accounts, add to their queues, or replace their scripts.",
            ),
            Self::NoScript => (S::CONFLICT, "Choose a script for this setup."),
            Self::NoMembers => (S::CONFLICT, "Add at least one account to this setup."),
            Self::Member => (
                S::UNPROCESSABLE_ENTITY,
                "Choose each saved account only once.",
            ),
            Self::Name => (S::UNPROCESSABLE_ENTITY, "Enter a setup name."),
            Self::Taken => (
                S::CONFLICT,
                "Another setup has this name. Choose a different name.",
            ),
            Self::Save => (
                S::INTERNAL_SERVER_ERROR,
                "Mira couldn't save the setup. Check disk space and permissions on the Mac.",
            ),
            Self::Schedule => (
                S::INTERNAL_SERVER_ERROR,
                "Mira couldn't save the schedule. Check disk space and permissions on the Mac.",
            ),
            Self::ScheduleConflict { message, .. } => (S::CONFLICT, message),
            Self::NoAccount => (
                S::CONFLICT,
                "Choose a saved account to connect to a server.",
            ),
            Self::Server => (
                S::UNPROCESSABLE_ENTITY,
                "Choose a server from the latest list.",
            ),
            Self::NotReady => (
                S::CONFLICT,
                "Choose a server while online or at the server list.",
            ),
            Self::Dialog => (
                S::CONFLICT,
                "Mira couldn't use that reply. Check the current script prompt.",
            ),
        }
    }
}

impl From<TabRefusal> for Refusal {
    fn from(error: TabRefusal) -> Self {
        match error {
            TabRefusal::Gone => Self::Gone,
            TabRefusal::NotNow => Self::NotNow,
            TabRefusal::Stale => Self::Stale,
            TabRefusal::Script => Self::Script,
            TabRefusal::Broken => Self::Broken,
            TabRefusal::DotnetUnavailable => Self::DotnetUnavailable,
            TabRefusal::Inputs => Self::Inputs,
        }
    }
}

impl From<SetupUpdateError> for Refusal {
    fn from(error: SetupUpdateError) -> Self {
        use crate::accounts::setups::Invalid;
        match error {
            SetupUpdateError::Stale => Self::AccountsChanged,
            SetupUpdateError::Gone => Self::SetupGone,
            SetupUpdateError::Script => Self::Script,
            SetupUpdateError::Member => Self::Member,
            SetupUpdateError::Overlap(overlap) => ScheduleError::Overlap(overlap).into(),
            SetupUpdateError::CheckSchedules(_) => Self::ScheduleConflict {
                message: error.to_string(),
                overlap: false,
            },
            SetupUpdateError::Save(SetupError::Invalid(Invalid::NoName)) => Self::Name,
            SetupUpdateError::Save(SetupError::Invalid(Invalid::Taken)) => Self::Taken,
            SetupUpdateError::Save(SetupError::Io(_)) => Self::Save,
        }
    }
}

impl From<ScheduleError> for Refusal {
    fn from(error: ScheduleError) -> Self {
        match error {
            ScheduleError::Unsaved => Self::SetupGone,
            ScheduleError::SetupUnsaved(_) => Self::Save,
            ScheduleError::SetupChanged => Self::AccountsChanged,
            ScheduleError::Overlap(overlap) => Self::ScheduleConflict {
                message: overlap.to_string(),
                overlap: true,
            },
            ScheduleError::Unsupported => Self::ScheduleConflict {
                message: error.to_string(),
                overlap: false,
            },
            ScheduleError::Unread | ScheduleError::Backup(_) | ScheduleError::Write(_) => {
                Self::Schedule
            }
        }
    }
}

impl From<ServerSelectionError> for Refusal {
    fn from(error: ServerSelectionError) -> Self {
        match error {
            ServerSelectionError::Gone => Self::Gone,
            ServerSelectionError::NoAccount => Self::NoAccount,
            ServerSelectionError::UnknownServer => Self::Server,
            ServerSelectionError::NotReady => Self::NotReady,
            ServerSelectionError::Save(_) => Self::Save,
        }
    }
}

fn accounts(revision: u64, cx: &App) -> Result<&AccountsStore, Refusal> {
    let store = AccountsStore::read(cx);
    if store.generation() != revision {
        return Err(Refusal::AccountsChanged);
    }
    Ok(store)
}

impl Target {
    fn resolve(self, cx: &App) -> Result<ScriptTarget, Refusal> {
        Ok(match self {
            Self::Tab { tab_id, revision } => {
                fleet::check_tab(tab_id, revision, cx)?;
                ScriptTarget::Tab(tab_id)
            }
            Self::Account {
                account_id,
                accounts_revision,
            } => {
                let id = AccountId::of(&account_id);
                accounts(accounts_revision, cx)?
                    .account(&id)
                    .ok_or(Refusal::AccountsChanged)?;
                if TabRegistry::account_tab(&id, cx).is_some() {
                    return Err(Refusal::Stale);
                }
                ScriptTarget::Account(id, Attention::Background)
            }
        })
    }
}

impl From<Inputs> for RunInputs {
    fn from(inputs: Inputs) -> Self {
        match inputs {
            Inputs::Current => Self::Current,
            Inputs::Preset { id } => Self::Preset(id),
            Inputs::Overrides { values } => Self::Overrides(values),
        }
    }
}

impl Script {
    async fn run(self, mode: RunMode, cx: &mut AsyncApp) -> Result<(), Refusal> {
        let target = cx.update(|cx| self.target.resolve(cx))?;
        fleet::run_script(
            target,
            mode,
            ScriptRef::CatalogId(self.script_id),
            self.inputs.into(),
            cx,
        )
        .await?;
        Ok(())
    }
}

pub(super) fn handle(device: DeviceId, command: Command, mut reply: Reply, cx: &mut App) {
    let Some(devices) = super::devices(cx) else {
        return;
    };
    if command.instance != cx.global::<RemoteService>().instance.as_ref() {
        let _ = reply.send(Err(Refusal::Stale));
        return;
    }
    cx.spawn(async move |cx| {
        let executed = {
            let mut work = std::pin::pin!(command.action.execute(&device, cx));
            std::future::poll_fn(|task| {
                if reply.poll_closed(task).is_ready() || !devices.holds(&device, now()) {
                    return std::task::Poll::Ready(None);
                }
                work.as_mut().poll(task).map(Some)
            })
            .await
        };
        let result = match executed {
            Some(Ok(executed)) => executed.finish().await,
            Some(Err(refusal)) => Err(refusal),
            None => {
                cx.update(PendingRuns::settle);
                Err(Refusal::Revoked)
            }
        };
        if result == Err(Refusal::Script) {
            cx.update(|cx| ScriptCatalog::invalidate(cx));
        }
        let _ = reply.send(result);
    })
    .detach();
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Created {
    #[serde(skip_serializing_if = "Option::is_none")]
    effects: Option<Vec<RunEffect>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    setup_id: Option<SetupId>,
}

enum Executed {
    Plan(Vec<RunEffect>),
    Done(Option<SetupId>),
    Account(Task<DispatchOutcome>),
    Setup(Task<DispatchOutcome>),
}

impl Executed {
    async fn finish(self) -> Result<Value, Refusal> {
        let done = |setup_id| {
            Ok(json!(Created {
                setup_id,
                effects: None
            }))
        };
        let (outcome, withdrawn) = match self {
            Self::Plan(effects) => {
                return Ok(json!(Created {
                    effects: Some(effects),
                    setup_id: None
                }));
            }
            Self::Done(setup_id) => return done(setup_id),
            Self::Account(task) => (task.await, Err(Refusal::Stale)),
            Self::Setup(task) => (task.await, Ok(())),
        };
        match outcome {
            DispatchOutcome::Reached => (),
            DispatchOutcome::Withdrawn => withdrawn?,
            DispatchOutcome::Unreached => return Err(Refusal::Window),
        }
        done(None)
    }
}

impl Action {
    async fn execute(self, device: &DeviceId, cx: &mut AsyncApp) -> Result<Executed, Refusal> {
        use Action::*;
        match self {
            Launch {
                account_id,
                accounts_revision,
            } => {
                let id = AccountId::of(&account_id);
                return cx.update(|cx| {
                    accounts(accounts_revision, cx)?
                        .account(&id)
                        .ok_or(Refusal::AccountsChanged)?;
                    let launch = fleet::launch_account(&id, Attention::Background, cx)?;
                    Ok(Executed::Account(launch))
                });
            }
            Close { target } => {
                let task = cx.update(|cx| match target.resolve(cx)? {
                    ScriptTarget::Tab(tab) => {
                        fleet::close_tab(tab, cx)?;
                        Ok::<_, Refusal>(None)
                    }
                    ScriptTarget::Account(id, _) => Ok(Some(fleet::close_account(&id, cx)?)),
                })?;
                if let Some(task) = task {
                    return Ok(Executed::Account(task));
                }
            }
            Stop { target } => cx.update(|cx| {
                match target {
                    Target::Tab { tab_id, revision } => {
                        if !fleet::check_tab(tab_id, revision, cx)?.stop {
                            return Err(Refusal::NotNow);
                        }
                        fleet::stop_script(tab_id, cx)?;
                    }
                    account => {
                        if let ScriptTarget::Account(id, _) = account.resolve(cx)? {
                            let current = TabRegistry::presences([id.clone()], cx);
                            if !crate::tabs::setup::can_stop(&id, &current[&id], cx) {
                                return Err(Refusal::NotNow);
                            }
                            fleet::stop_accounts(&[id], cx);
                        }
                    }
                }
                Ok::<_, Refusal>(())
            })?,
            PlanRun {
                accounts,
                script_id,
                values,
                same,
            } => {
                return cx.update(|cx| {
                    let (entry, _) =
                        ScriptCatalog::resolve_id(&script_id, cx).ok_or(Refusal::Script)?;
                    let values = ScriptCatalog::preview_values(&script_id, values, cx)
                        .ok_or(Refusal::Inputs)?;
                    let presences = TabRegistry::presences(accounts.iter().cloned(), cx);
                    let store = AccountsStore::read(cx);
                    let effects = accounts
                        .iter()
                        .map(|id| {
                            let account = store.account(id).ok_or(Refusal::AccountsChanged)?;
                            let presence = &presences[id];
                            let plan = RunPlan::of(
                                account,
                                presence,
                                &entry,
                                Some(&values),
                                same,
                                Default::default(),
                                cx,
                            );
                            Ok(plan.effect(presence))
                        })
                        .collect::<Result<_, Refusal>>()?;
                    Ok(Executed::Plan(effects))
                });
            }
            RunAccount {
                target,
                script_id,
                inputs,
                batch,
            } => {
                let script = ScriptRef::CatalogId(script_id);
                let result =
                    fleet::run_account(target, script, inputs.into(), batch.as_deref(), cx).await;
                cx.update(PendingRuns::settle);
                return Ok(Executed::Account(result?));
            }
            Run(script) => script.run(RunMode::Run, cx).await?,
            Replace(script) => script.run(RunMode::Replace, cx).await?,
            Enqueue(script) => script.run(RunMode::Enqueue, cx).await?,
            AnswerInputs {
                tab_id,
                revision,
                job_id,
                script_id,
                values,
            } => {
                cx.update(|cx| fleet::check_tab(tab_id, revision, cx))?;
                fleet::run_script(
                    ScriptTarget::Tab(tab_id),
                    RunMode::AnswerInputs(job_id),
                    ScriptRef::CatalogId(script_id),
                    RunInputs::Overrides(values),
                    cx,
                )
                .await?;
            }
            ReplyDialog {
                tab_id,
                dialog_id,
                reply,
            } => cx.update(|cx| {
                let reply = match reply {
                    Answer::Accept { text } => DialogReply::Accept { text },
                    Answer::Cancel => DialogReply::Cancel,
                    Answer::Pick { index } => DialogReply::Pick(index),
                };
                fleet::reply_dialog(tab_id, dialog_id, reply, cx).map_err(|_| Refusal::Dialog)
            })?,
            CheckServers => cx.update(crate::fleet::servers::ServerDirectory::refresh_if_stale),
            SelectServer {
                tab_id,
                revision,
                server,
            } => cx.update(|cx| {
                fleet::check_tab(tab_id, revision, cx)?;
                fleet::select_server(
                    ServerSelection::Connect {
                        tab: tab_id,
                        server,
                    },
                    cx,
                )?;
                Ok::<_, Refusal>(())
            })?,
            Login { tab_id, revision } => cx.update(|cx| {
                if !fleet::check_tab(tab_id, revision, cx)?.login {
                    return Err(TabRefusal::NotNow);
                }
                fleet::login(tab_id, cx)
            })?,
            Restart { tab_id, revision } => checked(tab_id, revision, cx, |tab, cx| {
                fleet::restart_script(ScriptTarget::Tab(tab), cx)
            })?,
            PauseQueue { tab_id, revision } => checked(tab_id, revision, cx, fleet::pause_queue)?,
            ResumeQueue { tab_id, revision } => checked(tab_id, revision, cx, fleet::resume_queue)?,
            SkipCurrent { tab_id, revision } => checked(tab_id, revision, cx, fleet::skip_current)?,
            ClearQueue { tab_id, revision } => checked(tab_id, revision, cx, fleet::clear_queue)?,
            MoveQueued {
                tab_id,
                revision,
                job_id,
                to_index,
            } => checked(tab_id, revision, cx, |tab, cx| {
                fleet::move_queued(tab, job_id, to_index, cx)
            })?,
            RemoveQueued {
                tab_id,
                revision,
                job_id,
            } => checked(tab_id, revision, cx, |tab, cx| {
                fleet::remove_queued(tab, job_id, cx)
            })?,
            StartSetup {
                setup_id,
                name,
                conflicts,
                confirm,
            } => {
                let start = setups::start(device, setup_id, &name, conflicts, confirm, cx).await?;
                return Ok(Executed::Setup(start));
            }
            StopSetup { setup_id, name } => setups::stop(device, setup_id, &name, cx).await?,
            CreateSetup {
                accounts_revision,
                setup,
            } => {
                let id = fleet::create_setup(setup.into(), Some(accounts_revision), cx).await?;
                return Ok(Executed::Done(Some(id)));
            }
            UpdateSetup {
                accounts_revision,
                setup_id,
                setup,
            } => fleet::update_setup(setup_id, setup.into(), Some(accounts_revision), cx).await?,
            DuplicateSetup {
                accounts_revision,
                setup_id,
            } => {
                let id = fleet::duplicate_setup(setup_id, Some(accounts_revision), cx).await?;
                return Ok(Executed::Done(Some(id)));
            }
            DeleteSetup {
                accounts_revision,
                setup_id,
            } => {
                let (saved, done) = oneshot::channel();
                cx.update(|cx| {
                    fleet::delete_setup(
                        setup_id,
                        Some(accounts_revision),
                        move |result, _| {
                            let _ = saved.send(result);
                        },
                        cx,
                    )
                })?;
                done.await.map_err(|_| Refusal::Save)??;
            }
            SetSchedule {
                accounts_revision,
                setup_id,
                trigger,
            } => {
                let setup = cx.update(|cx| {
                    accounts(accounts_revision, cx)?
                        .setup(setup_id)
                        .cloned()
                        .ok_or(Refusal::SetupGone)
                })?;
                let checked = fleet::check_schedule(&setup, cx).await;
                cx.update(|cx| {
                    accounts(accounts_revision, cx)?;
                    checked.map_err(|unstarted| setups::refuse(unstarted, device, setup_id, cx))
                })?;
                fleet::set_schedule(&setup, trigger, cx).await?;
            }
            ClearSchedule {
                accounts_revision,
                setup_id,
            } => cx.update(|cx| {
                accounts(accounts_revision, cx)?
                    .setup(setup_id)
                    .ok_or(Refusal::SetupGone)?;
                fleet::clear_schedule(setup_id, cx)?;
                Ok::<_, Refusal>(())
            })?,
        }
        Ok(Executed::Done(None))
    }
}

fn checked(
    tab: u64,
    revision: u64,
    cx: &AsyncApp,
    dispatch: impl FnOnce(u64, &mut App) -> Result<(), TabRefusal>,
) -> Result<(), TabRefusal> {
    cx.update(|cx| {
        fleet::check_tab(tab, revision, cx)?;
        dispatch(tab, cx)
    })
}

#[cfg(test)]
pub(crate) struct Sent(oneshot::Receiver<Result<Value, Refusal>>);

#[cfg(test)]
impl Sent {
    pub(super) fn refusal(&mut self) -> Option<Result<(), Refusal>> {
        Some(self.0.try_recv().ok()?.map(|_| ()))
    }

    pub(crate) fn reply(&mut self) -> Option<Result<(), String>> {
        Some(self.refusal()?.map_err(|reason| match reason {
            Refusal::SetupGone => "Gone".to_owned(),
            _ => format!("{reason:?}"),
        }))
    }
}

#[cfg(test)]
fn post(paired: usize, action: Action, cx: &mut App) -> Sent {
    let device = super::devices(cx).unwrap().list(now())[paired].id.clone();
    let command = Command {
        instance: cx.global::<RemoteService>().instance.to_string(),
        sent_at: now(),
        action,
    };
    let (reply, received) = oneshot::channel();
    handle(device, command, reply, cx);
    Sent(received)
}

#[cfg(test)]
pub(super) fn start_setup_as(
    paired: usize,
    id: SetupId,
    name: &str,
    conflicts: Option<setups::Conflicts>,
    confirm: Option<&str>,
    cx: &mut App,
) -> Sent {
    let start = Action::StartSetup {
        setup_id: id,
        name: name.into(),
        conflicts,
        confirm: confirm.map(str::to_owned),
    };
    post(paired, start, cx)
}

#[cfg(test)]
pub(crate) fn start_setup(id: SetupId, name: &str, cx: &mut App) -> Sent {
    start_setup_as(0, id, name, None, None, cx)
}

#[cfg(test)]
pub(crate) fn stop_setup(id: SetupId, name: &str, cx: &mut App) -> Sent {
    let stop = Action::StopSetup {
        setup_id: id,
        name: name.into(),
    };
    post(0, stop, cx)
}

#[cfg(test)]
pub(crate) fn send(
    view: &gpui::Entity<impl crate::tabs::registry::TabPlayer>,
    action: &str,
    script: Option<&std::path::Path>,
    cx: &mut App,
) -> Sent {
    let target = Target::Tab {
        tab_id: view.read(cx).tab_id().number(),
        revision: view.read(cx).control_revision(),
    };
    let action = if let Some(path) = script {
        let script = Script {
            target,
            script_id: ScriptCatalog::list_only(path, cx),
            inputs: Inputs::Current,
        };
        match action {
            "run" => Action::Run(script),
            "replace" => Action::Replace(script),
            _ => unreachable!(),
        }
    } else {
        assert_eq!(action, "stop");
        Action::Stop { target }
    };
    post(0, action, cx)
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;
    use crate::{
        accounts::setups::{Setup, Step},
        schedules::{self, ScheduleDriver},
    };

    async fn run(action: Action, cx: &mut AsyncApp) -> Result<Value, Refusal> {
        let device = serde_json::from_value(json!("phone")).unwrap();
        action.execute(&device, cx).await?.finish().await
    }

    #[test]
    fn only_explicit_targets_and_catalog_ids_reach_run_commands() {
        let tab = json!({"tabId":0,"revision":8});
        let account = json!({"accountId":"main","accountsRevision":2});
        for kind in ["run", "replace", "enqueue"] {
            for target in [&tab, &account] {
                for inputs in [
                    json!({"kind":"current"}),
                    json!({"kind":"preset","id":Uuid::new_v4()}),
                    json!({"kind":"overrides","values":{"kills":4}}),
                ] {
                    let body = json!({"instance":"a","sentAt":0,"type":kind,"target":target,"scriptId":"script","inputs":inputs});
                    serde_json::from_value::<Command>(body).unwrap();
                }
            }
        }
        for target in [
            json!({"tabId":1}),
            json!({"accountId":"main"}),
            json!({"tabId":1,"revision":8,"accountId":"main","accountsRevision":2}),
        ] {
            assert!(
                serde_json::from_value::<Command>(
                    json!({"instance":"a","sentAt":0,"type":"run","scriptId":"s","target":target})
                )
                .is_err()
            );
        }
        assert!(
            serde_json::from_value::<Command>(
                json!({"instance":"a","sentAt":0,"type":"run","target":tab,"path":"/Users/example/private.ts"})
            )
            .is_err()
        );
    }

    #[test]
    fn setup_commands_take_only_the_fields_they_use() {
        let id = SetupId::numbered(1);
        let accepts = |kind: &str, fields: Value| {
            let mut body =
                json!({"instance":"a","sentAt":0,"type":kind,"setupId":id,"name":"Daily"});
            body.as_object_mut()
                .unwrap()
                .extend(fields.as_object().unwrap().clone());
            serde_json::from_value::<Command>(body).is_ok()
        };
        for fields in [
            json!({}),
            json!({"conflicts":"enqueue"}),
            json!({"conflicts":"skip"}),
            json!({"conflicts":"replace","confirm":"seen"}),
        ] {
            assert!(accepts("start_setup", fields.clone()), "{fields}");
        }
        for fields in [
            json!({"mode":"fresh"}),
            json!({"conflicts":"ask"}),
            json!({"setupId":1}),
        ] {
            assert!(!accepts("start_setup", fields.clone()), "{fields}");
        }
        assert!(accepts("stop_setup", json!({})));
        assert!(!accepts("stop_setup", json!({"revision":"a-3"})));
    }

    #[test]
    fn set_schedule_validates_time_and_days() {
        let accepts = |trigger: Value| {
            serde_json::from_value::<Command>(json!({
                "instance": "a", "sentAt": 0, "type": "set_schedule", "setupId": SetupId::numbered(1),
                "accountsRevision": 1, "trigger": trigger,
            }))
            .is_ok()
        };
        assert!(accepts(json!({"at":"21:00:00","days":["Fri"]})));
        assert!(!accepts(json!(["21:00:00", ["Fri"]])));
        assert!(!accepts(json!({"at":"21:00","days":["Fri"]})));
        assert!(!accepts(json!({"at":" 9:00:00","days":["Fri"]})));
        assert!(!accepts(json!({"at":"09: 1:00","days":["Fri"]})));
        assert!(!accepts(json!({"at":"21:00:00.5","days":["Fri"]})));
        assert!(!accepts(json!({"kind":"reset","days":["Fri"]})));
        assert!(!accepts(
            json!({"kind":"daily","at":"21:00:00","days":["Fri"]})
        ));
        assert!(!accepts(
            json!({"at":"21:00:00","days":["Fri"],"extra":true})
        ));
    }

    const PLAIN: &str = "export default function* () {}";
    const NEEDS_KILLS: &str = r#"export const inputs = { kills: { type: "number", label: "Kills" } };
export default function* () {}"#;

    fn install_library(folder: &Path, cx: &mut App) {
        let accounts = ["Main", "Alt"]
            .map(|name| json!({"name":name,"username":name.to_lowercase(),"password":"secret"}));
        std::fs::write(
            folder.join("accounts.json"),
            json!({ "version": 2, "accounts": accounts, "setups": [] }).to_string(),
        )
        .unwrap();
        crate::accounts::install_from(folder, cx);
        cx.set_global(ScheduleDriver::open(
            folder.join("schedules.json"),
            chrono::Utc::now,
        ));
        crate::script_inputs::init(folder.join("inputs"), cx);
        crate::settings::init(folder.join("settings.json"), cx);
        crate::packages::init_against(
            String::new(),
            folder.join("packages"),
            folder.join("skua"),
            cx,
        );
        cx.set_global(ScriptCatalog::default());
    }

    #[gpui::test]
    async fn bulk_runs_share_inspection_but_validate_each_accounts_inputs_and_file(
        cx: &mut gpui::TestAppContext,
    ) {
        use crate::tabs::inspector::START_READS;

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("hunt.ts");
        std::fs::write(&path, NEEDS_KILLS).unwrap();
        let (script, revision) = cx.update(|cx| {
            install_library(dir.path(), cx);
            (
                ScriptCatalog::list_only(&path, cx),
                AccountsStore::read(cx).generation(),
            )
        });
        let order = |account: &str, kills: Value| {
            json!({
                "type":"run_account", "scriptId":script,
                "target":{"accountId":account, "accountsRevision":revision, "inputsRevision":0,
                          "same":"leave", "effect":"opens"},
                "inputs":{"kind":"overrides","values":{"kills":kills}}
            })
        };
        let bulk: Bulk = serde_json::from_value(json!({"instance":"a","sentAt":0,
            "commands":[order("main",json!(4)), order("alt",json!(7)),
                        order("alt",json!("bad")), order("alt",json!(7))]
        }))
        .unwrap();
        let mut actions = bulk.into_commands().map(|command| command.action);
        let mut app = cx.to_async();
        let device = serde_json::from_value(json!("phone")).unwrap();
        START_READS.set(0);
        for action in actions.by_ref().take(2) {
            assert!(matches!(
                action.execute(&device, &mut app).await,
                Ok(Executed::Account(_))
            ));
        }
        assert_eq!(START_READS.get(), 1);
        assert_eq!(
            run(actions.next().unwrap(), &mut app).await,
            Err(Refusal::Inputs)
        );
        std::fs::write(&path, PLAIN).unwrap();
        assert_eq!(
            run(actions.next().unwrap(), &mut app).await,
            Err(Refusal::Script)
        );
    }

    #[gpui::test]
    async fn saved_account_run_plans_compare_inputs_and_keep_live_values_private(
        cx: &mut gpui::TestAppContext,
    ) {
        use crate::tabs::{
            jobs::ScriptPhase,
            presence::{Login, Presence, ScriptState, Summary},
        };
        let dir = tempfile::tempdir().unwrap();
        let hunt = dir.path().join("hunt.ts");
        std::fs::write(&hunt, r#"export const inputs = {
            kills: { type: "number", label: "Kills", default: 7 },
            drops: { type: "select", label: "Drops", multiple: true, options: ["Gold", "Gems", "Bones"] }
        };"#).unwrap();
        let script = cx.update(|cx| {
            install_library(dir.path(), cx);
            TabRegistry::bind_commands(
                |_, _| unreachable!(),
                |_, _| unreachable!(),
                |_, _| unreachable!(),
                cx,
            );
            let live = ScriptState::test(hunt.to_str().unwrap(), ScriptPhase::Running, None);
            TabRegistry::supply_presences(
                move |id| {
                    let login = if *id == AccountId::of("main") {
                        Login::Online
                    } else {
                        Login::LoggedOut
                    };
                    let mut summary = Summary::test(login, Some(live.clone()));
                    let values = json!({"kills":7,"drops":["Gold","Gems"]})
                        .as_object()
                        .unwrap()
                        .clone();
                    std::sync::Arc::make_mut(&mut summary.script).effective_inputs =
                        Some(values.into());
                    Presence::Open(summary)
                },
                cx,
            );
            ScriptCatalog::list_only(&hunt, cx)
        });
        let mut app = cx.to_async();
        crate::remote::catalog::inspect(&script, &mut app)
            .await
            .unwrap();
        let plan = |same, values| {
            let order = json!({"type":"plan_run","accounts":["main","alt"],"scriptId":script,"values":values,"same":same});
            serde_json::from_value(order).unwrap()
        };
        for (same, values, expected) in [
            (
                "leave",
                json!({"kills":7,"drops":["Gems","Gold"]}),
                ["stays", "logsIn"],
            ),
            (
                "leave",
                json!({"drops":["Gold","Bones"]}),
                ["stops", "stops"],
            ),
            (
                "leave",
                json!({"kills":8,"drops":["Gold","Gems"]}),
                ["stops", "stops"],
            ),
            (
                "restart",
                json!({"kills":7,"drops":["Gold","Gems"]}),
                ["stops", "stops"],
            ),
        ] {
            assert_eq!(
                run(plan(same, values), &mut app).await,
                Ok(json!({"effects":expected}))
            );
        }
        let duplicate = plan("leave", json!({"drops":["Gold","Gold"]}));
        assert_eq!(run(duplicate, &mut app).await, Err(Refusal::Inputs));
    }

    #[gpui::test]
    async fn setup_edits_and_schedules_check_revisions_before_mutating(
        cx: &mut gpui::TestAppContext,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let hunt = dir.path().join("hunt.ts");
        std::fs::write(&hunt, PLAIN).unwrap();
        let script = cx.update(|cx| {
            install_library(dir.path(), cx);
            ScriptCatalog::list_only(&hunt, cx)
        });
        let revision = || cx.read(|cx| AccountsStore::read(cx).generation());
        let initial = revision();
        let edit = |mut body: Value| {
            body["instance"] = json!("abc");
            body["sentAt"] = json!(0);
            let command: Command = serde_json::from_value(body).unwrap();
            let mut app = cx.to_async();
            async move { run(command.action, &mut app).await }
        };
        let preset = Uuid::new_v4();
        let daily = json!({
            "name": "Daily",
            "steps": [{"scriptId":script}, {"scriptId":script,"presetId":preset}],
            "members": ["alt", "main"],
            "launch": {"grid":true},
        });
        let create = json!({"type":"create_setup","accountsRevision":initial,"setup":daily});
        let id = edit(create.clone()).await.unwrap()["setupId"].clone();
        let setup_id: SetupId = serde_json::from_value(id.clone()).unwrap();
        assert!(Uuid::parse_str(id.as_str().unwrap()).is_ok());
        let saved = || cx.read(|cx| AccountsStore::read(cx).setup(setup_id).unwrap().clone());
        let with_preset = Step {
            script: hunt.clone(),
            preset: Some(preset),
        };
        assert_eq!(saved().queue, [Step::of(&hunt), with_preset]);
        assert_eq!(saved().members, ["main", "alt"].map(AccountId::of));
        assert!(saved().launch.grid && !saved().launch.new_window);

        assert_eq!(edit(create).await, Err(Refusal::AccountsChanged));
        let trigger = json!({"at":"12:30:00","days":["Mon","Fri"],"restartInterrupted":true});
        for mut body in [
            json!({"type":"update_setup","setup":daily}),
            json!({"type":"duplicate_setup"}),
            json!({"type":"delete_setup"}),
            json!({"type":"set_schedule","trigger":trigger}),
            json!({"type":"clear_schedule"}),
        ] {
            body["accountsRevision"] = json!(initial);
            body["setupId"] = id.clone();
            assert_eq!(edit(body).await, Err(Refusal::AccountsChanged));
        }
        let update = |steps: Value, members: Value| {
            edit(
                json!({"type":"update_setup","setupId":id,"accountsRevision":revision(),
                "setup":{"name":"Farm","steps":steps,"members":members}}),
            )
        };
        assert_eq!(
            update(json!([{"scriptId":"gone"}]), json!(["main"])).await,
            Err(Refusal::Script)
        );
        for members in [json!(["main", "main"]), json!(["stranger"])] {
            assert_eq!(update(json!([]), members).await, Err(Refusal::Member));
        }
        update(json!([{"scriptId":script}]), json!(["main"]))
            .await
            .unwrap();
        assert_eq!(saved().name, "Farm");
        assert_eq!(saved().queue, [Step::of(&hunt)]);
        assert_eq!(saved().members, [AccountId::of("main")]);

        let schedule = |id: &Value| {
            edit(
                json!({"type":"set_schedule","setupId":id,"accountsRevision":revision(),"trigger":trigger}),
            )
        };
        schedule(&id).await.unwrap();
        assert_eq!(
            cx.read(|cx| json!(schedules::planned(setup_id, cx).unwrap().trigger)),
            trigger
        );

        let duplicate = |id: Value| {
            edit(json!({"type":"duplicate_setup","setupId":id,"accountsRevision":revision()}))
        };
        let copy = duplicate(id.clone()).await.unwrap()["setupId"].clone();
        let copy_id: SetupId = serde_json::from_value(copy.clone()).unwrap();
        let copied = cx.read(|cx| AccountsStore::read(cx).setup(copy_id).unwrap().clone());
        assert_eq!(copied.name, "Farm copy");
        assert_eq!(copied.queue, saved().queue);
        assert_eq!(copied.members, saved().members);
        assert!(cx.read(|cx| schedules::planned(copy_id, cx).is_none()));
        let before = revision();
        assert_eq!(
            duplicate(json!(SetupId::numbered(9))).await,
            Err(Refusal::SetupGone)
        );
        assert_eq!(revision(), before);

        let boss = json!({"name":"Boss","steps":[{"scriptId":script}],"members":["main"]});
        let boss = edit(json!({"type":"create_setup","accountsRevision":revision(),"setup":boss}))
            .await
            .unwrap()["setupId"]
            .clone();
        let overlap = schedule(&boss).await.unwrap_err();
        assert!(matches!(
            overlap,
            Refusal::ScheduleConflict { overlap: true, .. }
        ));
        let (code, message) = overlap.describe();
        assert_eq!(code, StatusCode::CONFLICT);
        assert_eq!(
            message,
            "Main is also in Farm, which is scheduled to start at the same time."
        );
        assert_eq!(
            schedule(&json!(SetupId::numbered(9))).await,
            Err(Refusal::SetupGone)
        );

        let steps = json!([{"scriptId":script}]);
        update(steps.clone(), json!(["alt"])).await.unwrap();
        schedule(&boss).await.unwrap();
        let before = revision();
        let refused = update(steps, json!(["alt", "main"])).await;
        assert!(
            matches!(
                refused,
                Err(Refusal::ScheduleConflict { overlap: true, .. })
            ),
            "{refused:?}"
        );
        assert_eq!(revision(), before);
        assert_eq!(saved().members, [AccountId::of("alt")]);

        edit(json!({"type":"clear_schedule","setupId":id,"accountsRevision":revision()}))
            .await
            .unwrap();
        assert!(cx.read(|cx| schedules::planned(setup_id, cx).is_none()));
        let stop = |name: &str| edit(json!({"type":"stop_setup","name":name,"setupId":id}));
        assert_eq!(stop("Daily").await, Err(Refusal::SetupGone));
        assert_eq!(stop("Farm").await, Ok(json!({})));
        for id in [&id, &copy, &boss] {
            edit(json!({"type":"delete_setup","setupId":id,"accountsRevision":revision()}))
                .await
                .unwrap();
        }
        assert!(cx.read(|cx| AccountsStore::read(cx).setups().is_empty()));
    }

    async fn schedule(setup: SetupId, cx: &mut AsyncApp) -> Result<Value, Refusal> {
        let revision = cx.update(|cx| AccountsStore::read(cx).generation());
        let action = json!({
            "type": "set_schedule",
            "setupId": setup,
            "accountsRevision": revision,
            "trigger": {"at":"21:05:00","days":["Fri"]},
        });
        run(serde_json::from_value(action).unwrap(), cx).await
    }

    #[gpui::test]
    async fn a_schedule_is_saved_only_when_every_step_can_start(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let [hunt, farm, broken] = [
            ("hunt.ts", PLAIN),
            ("farm.ts", NEEDS_KILLS),
            ("broken.ts", "export default function* ( {"),
        ]
        .map(|(name, source)| {
            let path = dir.path().join(name);
            std::fs::write(&path, source).unwrap();
            path
        });
        let bones = cx.update(|cx| {
            install_library(dir.path(), cx);
            crate::script_inputs::edit(&farm, cx, |inputs| {
                inputs.create("Bones", [("kills".into(), json!(4))].into_iter().collect());
                inputs.current.clear();
            });
            crate::script_inputs::inputs(&farm, cx).unwrap().presets[0].id
        });
        let farm_with = |preset| Step {
            script: farm.clone(),
            preset: Some(preset),
        };
        let mut app = cx.to_async();
        let daily = cx.update(|cx| {
            let main = [AccountId::of("main")];
            AccountsStore::save_setup(None, "Daily", |setup| setup.add(main), cx)
                .unwrap()
                .0
        });
        let queue = |steps: Vec<Step>| {
            cx.update(|cx| {
                AccountsStore::edit_setup(daily, |setup| setup.queue = steps, cx).unwrap()
            })
        };
        let planned = || cx.read(|cx| schedules::planned(daily, cx).is_some());
        for (case, steps, refusal) in [
            ("an empty queue", vec![], Refusal::NoScript),
            (
                "a broken later step",
                vec![Step::of(&hunt), Step::of(&broken)],
                Refusal::Broken,
            ),
            (
                "a deleted later step",
                vec![Step::of(&hunt), Step::of(dir.path().join("gone.ts"))],
                Refusal::Broken,
            ),
            (
                "a missing preset",
                vec![Step::of(&hunt), farm_with(Uuid::new_v4())],
                Refusal::Inputs,
            ),
            (
                "a required input left blank",
                vec![Step::of(&hunt), Step::of(&farm)],
                Refusal::Inputs,
            ),
        ] {
            queue(steps);
            assert_eq!(schedule(daily, &mut app).await, Err(refusal), "{case}");
            assert!(!planned(), "{case}");
        }

        queue(vec![Step::of(&hunt), farm_with(bones)]);
        schedule(daily, &mut app).await.unwrap();
        assert!(planned());

        cx.update(|cx| schedules::forget(daily, cx)).unwrap();
        let unreadable = dir.path().join("unreadable.json");
        std::fs::write(&unreadable, "{").unwrap();
        cx.update(|cx| crate::script_inputs::init(unreadable, cx));
        assert_eq!(
            schedule(daily, &mut app).await,
            Err(Refusal::InputsUnreadable)
        );
        assert!(!planned());
    }

    #[gpui::test]
    async fn accounts_or_setups_changed_during_the_script_check_refuse_the_schedule(
        cx: &mut gpui::TestAppContext,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let hunt = dir.path().join("hunt.ts");
        std::fs::write(&hunt, PLAIN).unwrap();
        let [daily, other] = cx.update(|cx| {
            install_library(dir.path(), cx);
            ["main", "alt"].map(|member| {
                let fill = |setup: &mut Setup| {
                    setup.add([AccountId::of(member)]);
                    setup.queue = vec![Step::of(&hunt)];
                };
                AccountsStore::save_setup(None, member, fill, cx).unwrap().0
            })
        });
        for edited in [daily, other] {
            let mut app = cx.to_async();
            let mut saving = std::pin::pin!(schedule(daily, &mut app));
            assert!(futures::poll!(saving.as_mut()).is_pending());
            cx.update(|cx| {
                AccountsStore::edit_setup(edited, |setup| setup.launch.grid = true, cx).unwrap()
            });
            assert_eq!(saving.await, Err(Refusal::AccountsChanged));
            assert!(cx.read(|cx| schedules::planned(daily, cx).is_none()));
        }
        schedule(daily, &mut cx.to_async()).await.unwrap();
        assert!(cx.read(|cx| schedules::planned(daily, cx).is_some()));
    }

    #[gpui::test]
    async fn tab_mutations_check_the_live_revision_and_forward_typed_replies(
        cx: &mut gpui::TestAppContext,
    ) {
        use crate::tabs::{
            access::{TabCommand, TabControls, TabHandle},
            script_log::ScriptLog,
        };
        use gpui::{AppContext as _, Entity, Global};
        struct Received(Entity<ScriptLog>, Vec<TabCommand>);
        impl Global for Received {}
        let dir = tempfile::tempdir().unwrap();
        let hunt = dir.path().join("hunt.ts");
        std::fs::write(&hunt, NEEDS_KILLS).unwrap();
        let script = cx.update(|cx| {
            install_library(dir.path(), cx);
            let log = cx.new(ScriptLog::new);
            cx.set_global(Received(log, vec![]));
            TabRegistry::bind_commands(
                |_, _| Task::ready(DispatchOutcome::Reached),
                |id, cx| {
                    assert_eq!(id, 0);
                    Some(TabHandle::test(
                        TabControls {
                            run: true,
                            replace: false,
                            login: true,
                            stop: true,
                            revision: 4,
                        },
                        cx.global::<Received>().0.clone(),
                        |cmd, cx| {
                            cx.global_mut::<Received>().1.push(cmd);
                            true
                        },
                    ))
                },
                |_, _| unreachable!(),
                cx,
            );
            ScriptCatalog::list_only(&hunt, cx)
        });
        for mut body in [
            json!({"type":"pause_queue"}),
            json!({"type":"resume_queue"}),
            json!({"type":"skip_current"}),
            json!({"type":"move_queued","jobId":0,"toIndex":1}),
            json!({"type":"remove_queued","jobId":0}),
            json!({"type":"clear_queue"}),
            json!({"type":"restart"}),
            json!({"type":"login"}),
            json!({"type":"close"}),
            json!({"type":"stop"}),
            json!({"type":"answer_inputs","jobId":42,"scriptId":script,"values":{"kills":5}}),
        ] {
            for revision in [3, 4] {
                let target = json!({"tabId":0,"revision":revision});
                if body["type"] == "close" || body["type"] == "stop" {
                    body["target"] = target;
                } else {
                    body.as_object_mut()
                        .unwrap()
                        .extend(target.as_object().unwrap().clone());
                }
                let action: Action = serde_json::from_value(body.clone()).unwrap();
                let result = run(action, &mut cx.to_async()).await;
                assert_eq!(
                    result,
                    if revision == 4 {
                        Ok(json!({}))
                    } else {
                        Err(Refusal::Stale)
                    }
                );
            }
        }
        cx.update(|cx| {
            let Some(TabCommand::AnswerInputs { job, launch }) =
                cx.global_mut::<Received>().1.pop()
            else {
                panic!("the queued script did not receive its inputs")
            };
            assert_eq!(json!(job), 42);
            assert_eq!(launch.entry, hunt);
            assert_eq!(
                launch.inputs,
                crate::script_inputs::Supplied::Values(
                    json!({"kills":5}).as_object().unwrap().clone()
                )
            );
        });
        let reply:Action=serde_json::from_value(json!({"type":"reply_dialog","tabId":0,"dialogId":5,"reply":{"kind":"accept","text":"Go"}})).unwrap();
        run(reply, &mut cx.to_async()).await.unwrap();
        cx.read(|cx|{
            use TabCommand::*;
            assert!(matches!(cx.global::<Received>().1.as_slice(),[PauseQueue, ResumeQueue,SkipCurrent,MoveQueued{to_index:1,..},RemoveQueued(_), ClearQueue,RestartScript, Login,Close,Stop,ReplyDialog{reply_id:DialogId(5),reply:DialogReply::Accept{text:Some(text)}}] if text=="Go"));
        });
    }

    #[test]
    fn storage_failures_never_put_system_details_in_the_message() {
        let problem = SetupUpdateError::Save(SetupError::Io(std::io::Error::other(
            "/Users/example/private.json",
        )));
        let refusal = Refusal::from(problem);
        let (code, message) = refusal.describe();
        assert_eq!(code, StatusCode::INTERNAL_SERVER_ERROR);
        assert!(message.contains("setup") && message.contains("permissions"));
        assert!(!message.contains("private.json"));
    }
}
