use gpui::{App, AsyncApp};
use hyper::StatusCode;
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::oneshot;
use uuid::Uuid;

use super::{DeviceId, RemoteService, now, setups};
use crate::{
    accounts::{
        AccountId, AccountsStore, SetupError,
        setups::{Launch, SetupId},
    },
    fleet::commands::{
        self as fleet, Attention, RunInputs, RunMode, ScriptRef, ScriptTarget, ServerSelection,
        ServerSelectionError, SetupDraft, SetupMemberDraft, SetupUpdateError, TabRefusal,
    },
    schedules::{ScheduleError, ScheduleTrigger},
    script_inputs::Values,
    scripting::DialogId,
    tabs::{
        dialogs::DialogReply, queue::QueuedJobId, registry::TabRegistry,
        script_catalog::ScriptCatalog, setup::DispatchOutcome,
    },
};

pub(super) type Reply = oneshot::Sender<Result<Value, Refusal>>;

#[derive(Deserialize)]
pub(super) struct Command {
    instance: String,
    #[serde(flatten)]
    action: Action,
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
    Run(Script),
    Replace(Script),
    Enqueue(Script),
    ReplyDialog {
        tab_id: u64,
        dialog_id: DialogId,
        reply: Answer,
    },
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
        mode: setups::Mode,
        conflicts: Option<setups::Conflicts>,
    },
    StopSetup {
        setup_id: SetupId,
        name: String,
        revision: String,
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
    script_id: Option<String>,
    preset_id: Option<Uuid>,
    members: Vec<Member>,
    #[serde(default)]
    launch: Launch,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Member {
    account_id: String,
    assignment: Option<Assignment>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Assignment {
    script_id: String,
    preset_id: Option<Uuid>,
}

impl From<Draft> for SetupDraft {
    fn from(draft: Draft) -> Self {
        Self {
            name: draft.name,
            script: draft.script_id.map(ScriptRef::CatalogId),
            preset: draft.preset_id,
            launch: draft.launch,
            members: draft
                .members
                .into_iter()
                .map(|m| SetupMemberDraft {
                    account: AccountId::of(&m.account_id),
                    assignment: m
                        .assignment
                        .map(|a| (ScriptRef::CatalogId(a.script_id), a.preset_id)),
                })
                .collect(),
        }
    }
}

#[derive(Debug, PartialEq)]
pub(super) enum Refusal {
    Busy,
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
    Conflicts(Vec<String>),
    NoScript,
    Member,
    Name,
    Taken,
    Save,
    Schedule,
    Unsaved,
    NoAccount,
    Server,
    NotReady,
    Dialog,
    AccountsChanged,
    SetupGone,
}

impl Refusal {
    pub(super) fn describe(&self) -> (StatusCode, &'static str) {
        use StatusCode as S;
        match self {
            Self::Busy => (
                S::SERVICE_UNAVAILABLE,
                "Mira didn't respond in time. Check the latest changes before trying again.",
            ),
            Self::Stream => (
                S::NOT_FOUND,
                "The live connection ended. Reconnect to follow this tab.",
            ),
            Self::Revoked => (
                S::UNAUTHORIZED,
                "This device lost access. Pair it again on the Mac.",
            ),
            Self::Gone => (S::NOT_FOUND, "This tab closed. Open the account again."),
            Self::SetupGone => (
                S::NOT_FOUND,
                "This setup was renamed or deleted. Choose a setup again.",
            ),
            Self::NotNow => (
                S::CONFLICT,
                "The tab can't do that now. Check the current script and queue.",
            ),
            Self::Stale => (
                S::PRECONDITION_FAILED,
                "The run changed. Check the latest status and try again.",
            ),
            Self::AccountsChanged => (
                S::PRECONDITION_FAILED,
                "Accounts or setups changed. Reload the page before trying again.",
            ),
            Self::Script => (
                S::UNPROCESSABLE_ENTITY,
                "The script changed or moved. Choose it again from the library.",
            ),
            Self::Broken => (
                S::UNPROCESSABLE_ENTITY,
                "Mira couldn't read the script. Check it in Scripts on the Mac.",
            ),
            Self::DotnetUnavailable => (
                S::UNPROCESSABLE_ENTITY,
                "Skua needs .NET. Check the installation on the Mac.",
            ),
            Self::Inputs => (
                S::UNPROCESSABLE_ENTITY,
                "Check the script inputs or choose another preset.",
            ),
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
            Self::Conflicts(_) => (
                S::CONFLICT,
                "Some accounts already have scripts. Skip those accounts or replace their scripts.",
            ),
            Self::NoScript => (S::CONFLICT, "Choose a script for this setup."),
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
            Self::Unsaved => (S::CONFLICT, "Save the setup before scheduling it."),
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
            SetupUpdateError::NoScript => Self::NoScript,
            SetupUpdateError::Save(SetupError::Invalid(Invalid::NoName)) => Self::Name,
            SetupUpdateError::Save(SetupError::Invalid(Invalid::Taken(_))) => Self::Taken,
            SetupUpdateError::Save(SetupError::Io(_)) => Self::Save,
        }
    }
}

impl From<ScheduleError> for Refusal {
    fn from(error: ScheduleError) -> Self {
        match error {
            ScheduleError::Unsaved => Self::Unsaved,
            _ => Self::Schedule,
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

impl Script {
    async fn run(self, mode: RunMode, cx: &mut AsyncApp) -> Result<(), Refusal> {
        let target = cx.update(|cx| self.target.resolve(cx))?;
        let inputs = match self.inputs {
            Inputs::Current => RunInputs::Current,
            Inputs::Preset { id } => RunInputs::Preset(id),
            Inputs::Overrides { values } => RunInputs::Overrides(values),
        };
        fleet::run_script(
            target,
            mode,
            ScriptRef::CatalogId(self.script_id),
            inputs,
            cx,
        )
        .await?;
        Ok(())
    }
}

pub(super) fn handle(device: DeviceId, command: Command, reply: Reply, cx: &mut App) {
    let Some(devices) = super::devices(cx) else {
        return;
    };
    if command.instance != cx.global::<RemoteService>().instance.as_ref() {
        let _ = reply.send(Err(Refusal::Stale));
        return;
    }
    cx.spawn(async move |cx| {
        // Recheck ownership on every resume, including after input and catalog reads.
        let result = {
            let mut work = std::pin::pin!(command.action.execute(cx));
            std::future::poll_fn(|task| {
                if reply.is_closed() || !devices.holds(&device, now()) {
                    return std::task::Poll::Ready(Err(Refusal::Revoked));
                }
                work.as_mut().poll(task)
            })
            .await
        };
        if result == Err(Refusal::Script) {
            cx.update(|cx| ScriptCatalog::invalidate(cx));
        }
        let _ = reply.send(result);
    })
    .detach();
}

fn reached(outcome: DispatchOutcome) -> Result<(), Refusal> {
    match outcome {
        DispatchOutcome::Reached => Ok(()),
        DispatchOutcome::Withdrawn => Err(Refusal::Stale),
        DispatchOutcome::Unreached => Err(Refusal::Window),
    }
}

impl Action {
    async fn execute(self, cx: &mut AsyncApp) -> Result<Value, Refusal> {
        use Action::*;
        match self {
            Launch {
                account_id,
                accounts_revision,
            } => {
                let id = AccountId::of(&account_id);
                reached(
                    cx.update(|cx| {
                        accounts(accounts_revision, cx)?
                            .account(&id)
                            .ok_or(Refusal::AccountsChanged)?;
                        Ok::<_, Refusal>(fleet::launch_account(&id, Attention::Background, cx)?)
                    })?
                    .await,
                )?;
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
                    reached(task.await)?;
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
                            fleet::stop_accounts(&[id], cx);
                        }
                    }
                }
                Ok::<_, Refusal>(())
            })?,
            Run(script) => script.run(RunMode::Run, cx).await?,
            Replace(script) => script.run(RunMode::Replace, cx).await?,
            Enqueue(script) => script.run(RunMode::Enqueue, cx).await?,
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
                mode,
                conflicts,
            } => setups::start(setup_id, &name, mode, conflicts, cx).await?,
            StopSetup {
                setup_id,
                name,
                revision,
            } => cx.update(|cx| setups::stop(setup_id, &name, &revision, cx))?,
            CreateSetup {
                accounts_revision,
                setup,
            } => {
                let id = fleet::create_setup(setup.into(), Some(accounts_revision), cx).await?;
                return Ok(json!({"setupId":id}));
            }
            UpdateSetup {
                accounts_revision,
                setup_id,
                setup,
            } => fleet::update_setup(setup_id, setup.into(), Some(accounts_revision), cx).await?,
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
            } => cx.update(|cx| {
                accounts(accounts_revision, cx)?;
                fleet::set_schedule(setup_id, trigger, cx)?;
                Ok::<_, Refusal>(())
            })?,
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
        Ok(json!({}))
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
    pub(crate) fn reply(&mut self) -> Option<Result<(), String>> {
        Some(
            self.0
                .try_recv()
                .ok()?
                .map(|_| ())
                .map_err(|reason| match reason {
                    Refusal::SetupGone => "Gone".to_owned(),
                    _ => format!("{reason:?}"),
                }),
        )
    }
}

#[cfg(test)]
fn post(action: Action, cx: &mut App) -> Sent {
    let device = super::devices(cx).unwrap().list(now())[0].id.clone();
    let command = Command {
        instance: cx.global::<RemoteService>().instance.to_string(),
        action,
    };
    let (reply, received) = oneshot::channel();
    handle(device, command, reply, cx);
    Sent(received)
}

#[cfg(test)]
pub(crate) fn start_fresh(id: SetupId, name: &str, cx: &mut App) -> Sent {
    post(
        Action::StartSetup {
            setup_id: id,
            name: name.into(),
            mode: setups::Mode::Fresh,
            conflicts: None,
        },
        cx,
    )
}
#[cfg(test)]
pub(crate) fn stop_setup(id: SetupId, name: &str, cx: &mut App) -> Sent {
    post(
        Action::StopSetup {
            setup_id: id,
            name: name.into(),
            revision: setups::revision(id, cx).unwrap_or_default(),
        },
        cx,
    )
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
    post(action, cx)
}

#[cfg(test)]
pub(super) fn start_replacing(
    id: SetupId,
    name: &str,
    cx: &mut App,
) -> oneshot::Receiver<Result<Value, Refusal>> {
    post(
        Action::StartSetup {
            setup_id: id,
            name: name.into(),
            mode: setups::Mode::Fresh,
            conflicts: Some(setups::Conflicts::Replace),
        },
        cx,
    )
    .0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        schedules::{self, ScheduleDriver},
        tabs::setup::SetupCoordinator,
    };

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
                    let body = json!({"instance":"a","type":kind,"target":target,"scriptId":"script","inputs":inputs});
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
                    json!({"instance":"a","type":"run","scriptId":"s","target":target})
                )
                .is_err()
            );
        }
        assert!(
            serde_json::from_value::<Command>(
                json!({"instance":"a","type":"run","target":tab,"path":"/Users/example/private.ts"})
            )
            .is_err()
        );
    }

    #[gpui::test]
    async fn setup_edits_and_schedules_check_revisions_before_mutating(
        cx: &mut gpui::TestAppContext,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("accounts.json");
        std::fs::write(
            &path,
            r#"{"accounts":[{"name":"Main","username":"main","password":"secret"}],"setups":[]}"#,
        )
        .unwrap();
        cx.update(|cx| {
            cx.set_global(AccountsStore::open(path));
            cx.set_global(SetupCoordinator::default());
            cx.set_global(ScheduleDriver::open(
                dir.path().join("schedules.json"),
                chrono::Utc::now,
            ));
        });
        let revision = || cx.read(|cx| AccountsStore::read(cx).generation());
        let initial = revision();
        let edit = |mut body: Value| {
            body["instance"] = json!("abc");
            let cmd: Command = serde_json::from_value(body).unwrap();
            let mut app = cx.to_async();
            async move { cmd.action.execute(&mut app).await }
        };
        let setup = json!({"name":"Daily","members":[{"accountId":"main"}],"launch":{"grid":true}});
        let create = json!({"type":"create_setup","accountsRevision":initial,"setup":setup});
        let id = edit(create.clone()).await.unwrap()["setupId"].clone();
        assert_eq!(edit(create).await, Err(Refusal::AccountsChanged));
        let trigger = json!({"kind":"daily","at":"12:30:00","days":["Mon","Fri"]});
        for mut body in [
            json!({"type":"update_setup","setup":setup}),
            json!({"type":"delete_setup"}),
            json!({"type":"set_schedule","trigger":trigger}),
            json!({"type":"clear_schedule"}),
        ] {
            body["accountsRevision"] = json!(initial);
            body["setupId"] = id.clone();
            assert_eq!(edit(body).await, Err(Refusal::AccountsChanged));
        }
        edit(json!({"type":"update_setup","setupId":id,"accountsRevision":revision(),"setup":{"name":"Farm","members":[{"accountId":"main"}]}})).await.unwrap();
        edit(json!({"type":"set_schedule","setupId":id,"accountsRevision":revision(),"trigger":trigger})).await.unwrap();
        let setup_id = serde_json::from_value(id.clone()).unwrap();
        assert_eq!(
            cx.read(|cx| json!(schedules::planned(setup_id, cx).unwrap().trigger)),
            trigger
        );
        edit(json!({"type":"clear_schedule","setupId":id,"accountsRevision":revision()}))
            .await
            .unwrap();
        assert!(cx.read(|cx| schedules::planned(setup_id, cx).is_none()));
        assert_eq!(
            edit(json!({"type":"stop_setup","name":"Farm","setupId":id,"revision":"abc-3"})).await,
            Err(Refusal::Stale)
        );
        edit(json!({"type":"delete_setup","setupId":id,"accountsRevision":revision()}))
            .await
            .unwrap();
        assert!(cx.read(|cx| AccountsStore::read(cx).setups().is_empty()));
    }

    #[gpui::test]
    async fn tab_mutations_check_the_live_revision_and_forward_typed_replies(
        cx: &mut gpui::TestAppContext,
    ) {
        use crate::tabs::{
            access::{TabCommand, TabControls, TabHandle},
            script_log::ScriptLog,
            setup::SetupWindows,
        };
        use gpui::{AppContext as _, Entity, Global, Task};
        struct Received(Entity<ScriptLog>, Vec<TabCommand>);
        impl Global for Received {}
        cx.update(|cx| {
            let log = cx.new(ScriptLog::new);
            cx.set_global(Received(log, vec![]));
            TabRegistry::bind_commands(
                &SetupWindows {
                    withdraw: |_, _, _, _| unreachable!(),
                    reveal: |_, _| unreachable!(),
                    dispatch: |_, _| Task::ready(DispatchOutcome::Reached),
                },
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
                let result = action.execute(&mut cx.to_async()).await;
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
        let reply:Action=serde_json::from_value(json!({"type":"reply_dialog","tabId":0,"dialogId":5,"reply":{"kind":"accept","text":"Go"}})).unwrap();
        reply.execute(&mut cx.to_async()).await.unwrap();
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
        let (code, message) = Refusal::from(problem).describe();
        assert_eq!(code, StatusCode::INTERNAL_SERVER_ERROR);
        assert!(message.contains("setup") && message.contains("permissions"));
        assert!(!message.contains("private.json"));
    }
}
