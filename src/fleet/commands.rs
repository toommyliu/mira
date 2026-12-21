use gpui::{App, AppContext as _, AsyncApp};
use serde::{Deserialize, Serialize};
use std::{
    fs, io,
    os::unix::fs::MetadataExt as _,
    path::{Path, PathBuf},
    time::SystemTime,
};

use crate::{
    accounts::{
        AccountId, AccountsStore,
        setups::{Setup, SetupId},
    },
    schedules::{self, RunResult, ScheduleError},
    script_inputs,
    scripting::Launch,
    tabs::{
        access::{Rejected, TabCommand, TabControls, TabHandle},
        inspector::{self, StartBlocker, ready_to_run},
        registry::TabRegistry,
        requests::CancelTarget,
        setup::{
            Check, Definitions, DispatchFuture, DispatchOutcome, SetupCoordinator,
            begin_saved_setup, join_saved_setup, prepare_with_inputs, setup_run,
        },
    },
};

pub(crate) use crate::tabs::{
    access::stop_accounts,
    launches::Attention,
    setup::{Conflicts, StartMode, Unstarted},
};

pub(crate) fn delete_setup(
    id: SetupId,
    saved: impl FnOnce(Result<(), ScheduleError>, &mut App) + 'static,
    cx: &mut App,
) -> io::Result<()> {
    AccountsStore::remove_setup(id, cx)?;
    AccountsStore::after_save(cx, move |cx| {
        if let Some(run) = cx.global_mut::<SetupCoordinator>().forget(id) {
            for (account, entry) in run.into_queued() {
                (TabRegistry::setup_windows(cx).withdraw)(&account, entry, false, cx);
            }
        }
        saved(schedules::forget(id, cx), cx);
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
            DispatchOutcome::Reached => RunResult::Started,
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

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct ScriptIdentity {
    device: u64,
    inode: u64,
    size: u64,
    modified: Option<SystemTime>,
}

pub(crate) fn script_identity(path: &Path) -> Option<ScriptIdentity> {
    let metadata = fs::symlink_metadata(path)
        .ok()
        .filter(fs::Metadata::is_file)?;
    Some(ScriptIdentity {
        device: metadata.dev(),
        inode: metadata.ino(),
        size: metadata.len(),
        modified: metadata.modified().ok(),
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
    Find: Fn(&str, &mut App) -> Option<(PathBuf, ScriptIdentity)>,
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
            let inputs = script_inputs::saved(&entry, cx);
            let inputs = ready_to_run(&read, &inputs)?;
            let command = if action == TabAction::Replace {
                TabCommand::Replace(entry)
            } else {
                TabCommand::Run(Launch { entry, inputs })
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
            presence::{Login, Presence, ScriptState, Summary},
            queue::QueuedJobId,
            requests::MemberProgress,
            script_log::ScriptLog,
            setup::{Dispatch, SetupWindows, work_of},
        },
    };
    use futures::FutureExt as _;
    use gpui::{Entity, Global, Task, TestAppContext};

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
    async fn deleting_only_withdraws_work_and_forgets_the_schedule_after_save(
        cx: &mut TestAppContext,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let id = library(dir.path(), cx);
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
            delete_setup(id, |_, _| panic!("save should fail"), cx).unwrap();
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
            delete_setup(id, |schedule, _| schedule.unwrap(), cx).unwrap();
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
