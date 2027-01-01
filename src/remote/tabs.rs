use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

use gpui::{App, Entity, SharedString, Subscription, Task, WeakEntity};
use hyper::body::Bytes;
use serde::Serialize;
#[cfg(test)]
use serde_json::{Value, json};

use tokio::sync::watch;

use super::{API, RemoteService, Request, catalog, commands, snapshot::Snapshot};
use crate::{
    accounts::{AccountId, AccountsStore, setups::SetupId},
    fleet::{
        run::RunEffect,
        servers::{ServerCheckStatus, ServerDirectory},
        view::{FleetSnapshot, FleetView, FleetViewLease, SetupView},
    },
    schedules,
    script_inputs::{self, ScriptInputStore},
    scripting::{DialogId, DialogRequest},
    tabs::{
        access::TabSummary,
        jobs::{ScriptPhase, ScriptTime},
        presence::{Character, Login, Place, Presence, Problem, Standing, Waits},
        queue::QueuedJobId,
        registry::TabRegistry,
        script_catalog::{self, LibrarySnapshot, ScriptCatalog},
        script_log::ScriptLog,
    },
};

const FLUSH: Duration = Duration::from_millis(100);

const BURST: Duration = Duration::from_millis(300);

pub(super) struct Watching {
    snapshots: watch::Sender<Arc<Snapshot>>,
    servers: watch::Sender<Bytes>,
    scripts_revision: Option<u64>,
    viewers: usize,
    projector: Option<Projector>,
    feeds: HashMap<u64, Feed>,
}

impl Watching {
    pub(super) fn new(
        snapshots: watch::Sender<Arc<Snapshot>>,
        servers: watch::Sender<Bytes>,
    ) -> Self {
        Self {
            snapshots,
            servers,
            scripts_revision: None,
            viewers: 0,
            projector: None,
            feeds: HashMap::new(),
        }
    }
}

struct Projector {
    last: Option<Arc<FleetSnapshot>>,
    catalog: Option<Arc<LibrarySnapshot>>,
    fleet: FleetViewLease,
    flush: Option<(Instant, Task<()>)>,
    relist: Option<Task<()>>,
    _refresh: Option<Task<()>>,
    _servers: Subscription,
    _catalog: Subscription,
    _inputs: Subscription,
    _changes: Subscription,
}

struct Feed {
    followers: usize,
    log: WeakEntity<ScriptLog>,
    tick: watch::Sender<()>,
    flush: Option<Task<()>>,
    _changes: Subscription,
    _released: Subscription,
}

pub(super) fn handle(request: Request, cx: &mut App) {
    match request {
        Request::Paired => super::changed(cx),
        Request::Attach(reply) => {
            if with_watching(cx, |watching, cx| {
                watching.viewers += 1;
                watching
                    .projector
                    .get_or_insert_with(|| Projector::new(watching.servers.clone(), cx));
            })
            .is_some()
            {
                let scan = scan(cx);
                cx.spawn(async move |cx| {
                    let _ = AccountsStore::sync(cx).await;
                    cx.update(|cx| {
                        FleetView::refresh_clock(cx);
                        flush(cx);
                    });
                    let _ = reply.send(());
                    if let Some(scan) = scan {
                        scan.await;
                        cx.update(|cx| mark(FLUSH, cx));
                    }
                })
                .detach();
            }
        }
        Request::Detach => {
            with_watching(cx, |watching, _| {
                watching.viewers = watching.viewers.saturating_sub(1);
                if watching.viewers == 0 {
                    watching.projector = None;
                    watching.feeds.clear();
                }
            });
        }
        Request::Follow { tab, reply } => {
            let view = TabRegistry::find(tab, cx);
            let tick = with_watching(cx, |watching, cx| {
                let view = view?;
                let feed = watching
                    .feeds
                    .entry(tab)
                    .or_insert_with(|| Feed::new(tab, &view.log, cx));
                feed.followers += 1;
                Some(feed.tick.subscribe())
            });
            let _ = reply.send(tick.flatten());
        }
        Request::Unfollow { tab } => {
            with_watching(cx, |watching, _| {
                if let Some(feed) = watching.feeds.get_mut(&tab) {
                    feed.followers = feed.followers.saturating_sub(1);
                    if feed.followers == 0 {
                        watching.feeds.remove(&tab);
                    }
                }
            });
        }
        Request::Read { tab, after, reply } => {
            let log = with_watching(cx, |watching, _| {
                watching.feeds.get(&tab).and_then(|feed| feed.log.upgrade())
            });
            let page = log.flatten().map(|log| log.read(cx).page(after));
            let _ = reply.send(page);
        }
        Request::Command {
            device,
            command,
            accepted,
            reply,
        } => {
            if accepted.is_some_and(|ack| ack.send(()).is_err()) {
                return;
            }
            commands::handle(device, *command, reply, cx);
        }
        Request::Scripts(reply) => super::catalog::list(reply, cx),
        Request::Inputs { id, reply } => catalog::inputs(id, reply, cx),
    }
}

#[cfg(test)]
pub(super) fn published(cx: &App) -> Arc<Snapshot> {
    watching(cx).unwrap().read(cx).snapshots.borrow().clone()
}

fn watching(cx: &App) -> Option<&Entity<Watching>> {
    Some(&cx.try_global::<RemoteService>()?.running.as_ref()?.watching)
}

fn with_watching<R>(cx: &mut App, f: impl FnOnce(&mut Watching, &mut App) -> R) -> Option<R> {
    Some(
        watching(cx)?
            .clone()
            .update(cx, |watching, cx| f(watching, cx)),
    )
}

#[derive(Serialize)]
#[serde(rename_all = "lowercase")]
enum ServerState {
    Idle,
    Running,
    Done,
    Failed,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Server<'a> {
    name: &'a str,
    players: u32,
    capacity: u32,
    online: bool,
    members: bool,
    ping_ms: Option<u128>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Servers<'a> {
    servers: Vec<Server<'a>>,
    status: ServerState,
    can_check: bool,
}

fn servers(cx: &App) -> Bytes {
    let status = ServerDirectory::status(cx);
    let state = match status {
        ServerCheckStatus::Idle => ServerState::Idle,
        ServerCheckStatus::Running => ServerState::Running,
        ServerCheckStatus::Done(_) => ServerState::Done,
        ServerCheckStatus::Failed(_) => ServerState::Failed,
    };
    let servers = ServerDirectory::servers(cx)
        .iter()
        .map(|server| Server {
            name: &server.name,
            players: server.players,
            capacity: server.capacity,
            online: server.online,
            members: server.members,
            ping_ms: server.ping.map(|ping| ping.as_millis()),
        })
        .collect();
    serde_json::to_vec(&Servers {
        servers,
        status: state,
        can_check: ServerDirectory::needs_check(cx),
    })
    .expect("servers serialize")
    .into()
}

fn watch_servers(updates: watch::Sender<Bytes>, cx: &mut App) -> Subscription {
    let mut _expiry = None;
    let mut publish = move |cx: &mut App| {
        let remaining = ServerDirectory::fresh_for(cx);
        let next = servers(cx);
        if *updates.borrow() != next {
            updates.send_replace(next);
        }
        _expiry = (!remaining.is_zero()).then(|| {
            let updates = updates.clone();
            cx.spawn(async move |cx| {
                cx.background_executor().timer(remaining).await;
                cx.update(|cx| updates.send_replace(servers(cx)));
            })
        });
    };
    publish(cx);
    cx.observe_global::<ServerDirectory>(publish)
}

fn mark(delay: Duration, cx: &mut App) {
    with_watching(cx, |watching, cx| {
        let projector = watching.projector.as_mut()?;
        let deadline = cx.background_executor().now() + delay;
        if projector
            .flush
            .as_ref()
            .is_none_or(|(at, _)| deadline < *at)
        {
            projector.flush = Some((
                deadline,
                cx.spawn(async move |cx| {
                    cx.background_executor().timer(delay).await;
                    cx.update(flush);
                }),
            ));
        }
        Some(())
    });
}

fn latest(cx: &App) -> Option<Arc<LibrarySnapshot>> {
    cx.try_global::<ScriptCatalog>()?;
    ScriptCatalog::latest(cx).filter(|snapshot| ScriptCatalog::is_current(snapshot, cx))
}

fn scan(cx: &mut App) -> Option<script_catalog::Scan> {
    (cx.has_global::<ScriptCatalog>()
        && cx.has_global::<crate::packages::PackageManager>()
        && cx.has_global::<crate::settings::PreferencesStore>())
    .then(|| ScriptCatalog::ensure_fresh(cx))
}

pub(super) fn flush(cx: &mut App) {
    with_watching(cx, |watching, cx| {
        let Some(projector) = watching.projector.as_mut() else {
            return;
        };
        projector.flush = None;
        let library = latest(cx);
        let mut scripts_revision =
            ScriptCatalog::listing_generation(cx) + ScriptInputStore::presets_generation(cx);
        projector.relist = None;
        if library.is_none()
            && let Some(previous) = watching.scripts_revision
            && previous != scripts_revision
            && let Some(scan) = scan(cx)
        {
            scripts_revision = previous;
            projector.relist = Some(cx.spawn(async move |cx| {
                scan.await;
                cx.update(|cx| mark(FLUSH, cx));
            }));
        }
        let snapshot = projector.fleet.read(cx).snapshot();
        if projector
            .last
            .as_ref()
            .is_some_and(|last| Arc::ptr_eq(snapshot, last))
            && projector.catalog.as_ref().map(Arc::as_ptr) == library.as_ref().map(Arc::as_ptr)
            && watching.scripts_revision == Some(scripts_revision)
        {
            return;
        }
        let remote = cx.global::<RemoteService>();
        let revision = remote.fleet_revision.get() + 1;
        remote.fleet_revision.set(revision);
        let projection = Projection {
            library: library.as_deref(),
        };
        let fleet = projection.fleet(snapshot, &remote.instance, revision, scripts_revision, cx);
        let next = Snapshot::of(revision, &fleet.head)
            .list("accounts", &fleet.accounts)
            .list("tabs", &fleet.tabs)
            .list("setups", &fleet.setups)
            .after(&watching.snapshots.borrow());
        projector.last = Some(snapshot.clone());
        projector.catalog = library;
        watching.scripts_revision = Some(scripts_revision);
        watching.snapshots.send_replace(Arc::new(next));
    });
}

impl Projector {
    fn new(servers: watch::Sender<Bytes>, cx: &mut App) -> Self {
        let fleet = FleetView::lease(cx);
        let refresh = cx.has_global::<schedules::ScheduleDriver>().then(|| {
            cx.spawn(async move |cx| {
                loop {
                    let Some(wait) = cx.update(|cx| {
                        cx.has_global::<schedules::ScheduleDriver>()
                            .then(|| schedules::until_next_refresh(cx))
                            .flatten()
                    }) else {
                        return;
                    };
                    cx.background_executor().timer(wait).await;
                    cx.update(FleetView::refresh_clock);
                }
            })
        });
        Self {
            last: None,
            catalog: None,
            _changes: cx.observe(&fleet, |fleet, cx| {
                mark(
                    if fleet.read(cx).activity_only() {
                        BURST
                    } else {
                        FLUSH
                    },
                    cx,
                )
            }),
            _servers: watch_servers(servers, cx),
            _inputs: cx.observe_global::<ScriptInputStore>(|cx| mark(FLUSH, cx)),
            _catalog: cx.observe_global::<ScriptCatalog>(|cx| mark(FLUSH, cx)),
            fleet,
            flush: None,
            relist: None,
            _refresh: refresh,
        }
    }
}

impl Feed {
    fn new(tab: u64, log: &Entity<ScriptLog>, cx: &mut App) -> Self {
        Self {
            followers: 0,
            log: log.downgrade(),
            tick: watch::Sender::new(()),
            flush: None,
            _changes: cx.observe(log, move |_, cx| {
                with_watching(cx, |watching, cx| {
                    let feed = watching.feeds.get_mut(&tab)?;
                    if feed.flush.is_none() {
                        feed.flush = Some(cx.spawn(async move |cx| {
                            cx.background_executor().timer(BURST).await;
                            cx.update(|cx| {
                                with_watching(cx, |watching, _| {
                                    if let Some(feed) = watching.feeds.get_mut(&tab) {
                                        feed.flush = None;
                                        feed.tick.send_replace(());
                                    }
                                });
                            });
                        }));
                    }
                    Some(())
                });
            }),
            _released: cx.observe_release(log, move |_, cx| {
                with_watching(cx, |watching, _| watching.feeds.remove(&tab));
            }),
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Head<'a> {
    api: u32,
    instance: &'a str,
    revision: u64,
    accounts_revision: u64,
    scripts_revision: u64,
    recent_script: Option<&'a str>,
    clock: FleetClock,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Fleet<'a> {
    #[serde(flatten)]
    head: Head<'a>,
    accounts: Vec<AccountRow<'a>>,
    tabs: Vec<Row<'a>>,
    setups: Vec<SetupRow<'a>>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct FleetClock {
    zone: Option<&'static str>,
    refresh: String,
    default_start: chrono::NaiveTime,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct AccountRow<'a> {
    #[serde(flatten)]
    row: Row<'a>,
    id: AccountId,
    name: &'a str,
    username: &'a str,
    preferred_server: Option<&'a str>,
    run_effect: RunEffect,
    launch_job: Option<QueuedJobId>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Row<'a> {
    presence: PresenceName,
    status: Standing,
    status_label: &'static str,
    login: LoginState,
    percent: Option<u8>,
    attempt: Option<[u32; 2]>,
    tab_id: Option<u64>,
    revision: Option<u64>,
    title: Option<&'a str>,
    setup: Option<&'a str>,
    place: Option<Place>,
    character: Option<Character>,
    script: Option<TabScript<'a>>,
    blocker: Option<Blocker<'a>>,
    queue: Queue<'a>,
    actions: Vec<TabAction>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
enum PresenceName {
    Open,
    WaitingToLogIn,
    WaitingToOpen,
    Unopened,
    Closed,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
enum LoginState {
    Offline,
    Loading,
    LoggingIn,
    ChooseServer,
    Online,
    Reconnecting,
    Disconnected,
    LoggedOut,
    Failed,
    Broken,
}

#[derive(Serialize)]
struct TabScript<'a> {
    id: Option<&'a str>,
    name: Option<SharedString>,
    path: String,
    phase: Phase,
    activity: Option<SharedString>,
    time: Option<Time>,
}

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
enum Time {
    Running { at: u64 },
    Ended { at: u64 },
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
enum Phase {
    Loaded,
    Queued,
    Held,
    Running,
    NeedsInput,
    Stopping,
    Finished,
    Stopped,
    Failed,
}

#[derive(Serialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
enum Blocker<'a> {
    Dialog {
        label: &'static str,
        dialog_id: DialogId,
        request: &'a DialogRequest,
    },
    MissingInput {
        label: &'static str,
        #[serde(skip_serializing_if = "Option::is_none")]
        job_id: Option<QueuedJobId>,
    },
    ChooseServer {
        label: &'static str,
    },
    LoginFailed {
        label: &'static str,
    },
    Disconnected {
        label: &'static str,
    },
    GameFailed {
        label: &'static str,
    },
    ScriptError {
        label: &'static str,
    },
    OpenFailed {
        label: &'static str,
    },
}

#[derive(Serialize)]
struct Queue<'a> {
    paused: bool,
    waiting: Vec<QueuedJob<'a>>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct QueuedJob<'a> {
    id: QueuedJobId,
    index: usize,
    script_id: Option<&'a str>,
    name: &'a str,
}

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
enum TabAction {
    Launch,
    Close,
    Login,
    Stop,
    Restart,
    Run,
    Replace,
    Enqueue,
    ReplyDialog,
    SelectServer,
    PauseQueue,
    ResumeQueue,
    SkipCurrent,
    MoveQueued,
    RemoveQueued,
    ClearQueue,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SetupRow<'a> {
    id: SetupId,
    name: &'a str,
    steps: Vec<SetupStep<'a>>,
    summary: Option<&'a str>,
    members: &'a [AccountId],
    launch: LaunchOptions,
    running: usize,
    waiting: usize,
    needs_you: usize,
    stoppable: bool,
    planned: Option<Plan>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SetupStep<'a> {
    script_id: Option<&'a str>,
    name: SharedString,
    preset_id: Option<uuid::Uuid>,
    preset_name: Option<&'a str>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct LaunchOptions {
    grid: bool,
    new_window: bool,
}

#[derive(Serialize)]
struct LastRun {
    at: chrono::DateTime<chrono::Utc>,
    label: &'static str,
    started: bool,
}

#[derive(Serialize)]
struct Plan {
    trigger: schedules::ScheduleTrigger,
    last: Option<LastRun>,
    next: Option<Next>,
}

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
enum Next {
    At { at: chrono::DateTime<chrono::Utc> },
    Paused,
    Overdue,
}

struct Projection<'a> {
    library: Option<&'a LibrarySnapshot>,
}

impl Projection<'_> {
    fn id(&self, path: &Path) -> Option<&str> {
        self.library?.id_for(path)
    }

    fn recent_script(&self, snapshot: &FleetSnapshot) -> Option<&str> {
        let steps = snapshot.setups.iter().flat_map(|view| &view.setup.queue);
        snapshot
            .loaded
            .iter()
            .chain(steps.map(|step| &step.script))
            .find_map(|path| self.id(path))
    }

    fn fleet<'a>(
        &'a self,
        snapshot: &'a FleetSnapshot,
        instance: &'a str,
        revision: u64,
        scripts_revision: u64,
        cx: &'a App,
    ) -> Fleet<'a> {
        let linked = snapshot.linked_tabs();
        let accounts = AccountsStore::read(cx)
            .accounts()
            .iter()
            .filter_map(|account| {
                let id = account.id();
                let presence = snapshot.accounts.get(&id)?;
                Some(AccountRow {
                    row: self.row(presence, linked.get(&id).copied()),
                    id,
                    name: account.display_name(),
                    username: &account.username,
                    preferred_server: account.server.as_deref(),
                    run_effect: RunEffect::for_account(presence),
                    launch_job: presence.launch_job(),
                })
            })
            .collect();
        let tabs = snapshot
            .tabs
            .iter()
            .filter(|tab| tab.account.is_none())
            .map(|tab| self.manual(tab))
            .collect();
        let setups = snapshot
            .setups
            .iter()
            .map(|view| self.setup(view, cx))
            .collect();
        Fleet {
            head: Head {
                api: API,
                instance,
                revision,
                accounts_revision: snapshot.accounts_revision,
                scripts_revision,
                recent_script: self.recent_script(snapshot),
                clock: FleetClock {
                    zone: snapshot.zone,
                    refresh: snapshot.refresh.format("%H:%M").to_string(),
                    default_start: schedules::start_after_refresh(snapshot.refresh),
                },
            },
            accounts,
            tabs,
            setups,
        }
    }

    fn manual<'a>(&'a self, tab: &'a TabSummary) -> Row<'a> {
        self.row(&Presence::Open(tab.status.clone()), Some(tab))
    }

    fn row<'a>(&'a self, presence: &Presence, tab: Option<&'a TabSummary>) -> Row<'a> {
        let standing = presence.standing();
        let live = presence.live();
        let presence_name = match presence {
            Presence::Open(_) => PresenceName::Open,
            Presence::Waiting(Waits::ToLogIn(_)) => PresenceName::WaitingToLogIn,
            Presence::Waiting(Waits::ToOpen(_)) => PresenceName::WaitingToOpen,
            Presence::Unopened(_) => PresenceName::Unopened,
            Presence::Closed(_) => PresenceName::Closed,
        };
        let script = presence.script_fact().map(|fact| TabScript {
            id: self.id(&fact.shown.entry),
            name: Some(fact.name.clone()),
            path: short_path(&fact.shown.entry),
            phase: phase(&fact.shown.phase),
            activity: fact.activity.cloned(),
            time: fact.time.map(|time| match time {
                ScriptTime::Running(at) => Time::Running { at: at.unix_ms() },
                ScriptTime::Ended(at) => Time::Ended { at: at.unix_ms() },
            }),
        });
        let (login, percent, attempt) = match live.map(|s| &s.login) {
            Some(Login::Switching) => (LoginState::Loading, None, None),
            Some(Login::Loading(p)) => (LoginState::Loading, *p, None),
            Some(Login::LoggingIn { attempt, of }) => {
                (LoginState::LoggingIn, None, Some([*attempt, *of]))
            }
            Some(Login::ChooseServer) => (LoginState::ChooseServer, None, None),
            Some(Login::Joining) => (LoginState::LoggingIn, None, None),
            Some(Login::Online) => (LoginState::Online, None, None),
            Some(Login::Reconnecting) => (LoginState::Reconnecting, None, None),
            Some(Login::Disconnected(_)) => (LoginState::Disconnected, None, None),
            Some(Login::LoggedOut) => (LoginState::LoggedOut, None, None),
            Some(Login::Failed(_)) => (LoginState::Failed, None, None),
            Some(Login::Broken(_)) => (LoginState::Broken, None, None),
            None => (LoginState::Offline, None, None),
        };
        let waiting = tab
            .into_iter()
            .flat_map(|tab| tab.waiting_jobs.iter())
            .map(|job| QueuedJob {
                id: job.id,
                index: job.index,
                script_id: self.id(&job.script),
                name: &job.script_name,
            })
            .collect();
        Row {
            presence: presence_name,
            status: standing,
            status_label: standing.label(),
            login,
            percent,
            attempt,
            tab_id: tab.map(|t| t.id.number()),
            revision: tab.map(|t| t.controls.revision),
            title: tab.map(|t| t.title.as_ref()),
            setup: tab.and_then(|t| t.setup.as_deref()),
            place: live.and_then(|s| s.place.clone()),
            character: live.and_then(|s| s.character.clone()),
            script,
            blocker: blocker(presence, tab),
            queue: Queue {
                paused: tab.is_some_and(|t| t.queue_paused),
                waiting,
            },
            actions: actions(presence, tab),
        }
    }

    fn setup<'a>(&'a self, view: &'a SetupView, cx: &'a App) -> SetupRow<'a> {
        use schedules::NextRun;
        let setup = &view.setup;
        let steps = setup
            .queue
            .iter()
            .map(|step| {
                let preset_name = step
                    .preset
                    .and_then(|id| {
                        cx.try_global::<ScriptInputStore>()?;
                        script_inputs::inputs(&step.script, cx)?.preset(id)
                    })
                    .map(|preset| preset.name.as_str());
                SetupStep {
                    script_id: self.id(&step.script),
                    name: script_catalog::name(&step.script, cx),
                    preset_id: step.preset,
                    preset_name,
                }
            })
            .collect();
        let planned = view.planned.map(|plan| Plan {
            trigger: plan.trigger,
            last: plan.last.map(|last| LastRun {
                at: last.at,
                label: last.result.label(),
                started: last.result == schedules::RunResult::Started,
            }),
            next: plan.next.map(|next| match next {
                NextRun::Paused => Next::Paused,
                NextRun::Overdue => Next::Overdue,
                NextRun::At(at) => Next::At { at },
            }),
        });
        SetupRow {
            id: setup.id(),
            name: &setup.name,
            steps,
            summary: view.summary.as_deref(),
            members: &view.members,
            launch: LaunchOptions {
                grid: setup.launch.grid,
                new_window: setup.launch.new_window,
            },
            running: view.running,
            waiting: view.waiting,
            needs_you: view.needs_you,
            stoppable: view.running > 0 || view.waiting > 0,
            planned,
        }
    }
}

fn short_path(script: &Path) -> String {
    let folder = script.parent().and_then(Path::file_name);
    let short: PathBuf = folder.into_iter().chain(script.file_name()).collect();
    short.display().to_string()
}

fn phase(phase: &ScriptPhase) -> Phase {
    match phase {
        ScriptPhase::Loaded => Phase::Loaded,
        ScriptPhase::Queued => Phase::Queued,
        ScriptPhase::Held => Phase::Held,
        ScriptPhase::Running => Phase::Running,
        ScriptPhase::NeedsInput => Phase::NeedsInput,
        ScriptPhase::Stopping => Phase::Stopping,
        ScriptPhase::Finished => Phase::Finished,
        ScriptPhase::Stopped => Phase::Stopped,
        ScriptPhase::Failed(_) => Phase::Failed,
    }
}

fn blocker<'a>(presence: &Presence, tab: Option<&'a TabSummary>) -> Option<Blocker<'a>> {
    if let Some(dialog) = tab.and_then(|t| t.active_dialog.as_ref()) {
        return Some(Blocker::Dialog {
            label: "Script prompt",
            dialog_id: dialog.reply_id,
            request: &dialog.request,
        });
    }
    let problem = presence.problem()?;
    let label = problem.label();
    Some(match problem {
        Problem::OpenFailed(_) => Blocker::OpenFailed { label },
        Problem::ChooseServer => Blocker::ChooseServer { label },
        Problem::LoginFailed(_) => Blocker::LoginFailed { label },
        Problem::Disconnected(_) | Problem::LoggedOut => Blocker::Disconnected { label },
        Problem::GameFailed(_) => Blocker::GameFailed { label },
        Problem::MissingInput => Blocker::MissingInput {
            label,
            job_id: tab.and_then(|tab| tab.input_job),
        },
        Problem::ScriptError { .. } => Blocker::ScriptError { label },
    })
}

fn actions(presence: &Presence, tab: Option<&TabSummary>) -> Vec<TabAction> {
    let Some(tab) = tab else {
        return if presence.opened() {
            let mut actions = vec![TabAction::Close];
            if presence.running_or_queued().is_some() {
                actions.push(TabAction::Stop);
            }
            actions.extend([TabAction::Enqueue, TabAction::Replace]);
            actions
        } else {
            vec![TabAction::Launch, TabAction::Run, TabAction::Enqueue]
        };
    };
    let mut actions = vec![TabAction::Close];
    if matches!(tab.status.login, Login::Broken(_)) {
        return actions;
    }
    let c = &tab.controls;
    let script = &tab.status.script;
    for (allowed, name) in [
        (c.run, TabAction::Run),
        (c.replace, TabAction::Replace),
        (c.stop, TabAction::Stop),
        (c.login, TabAction::Login),
        (script.can_retry, TabAction::Restart),
        (true, TabAction::Enqueue),
        (tab.active_dialog.is_some(), TabAction::ReplyDialog),
        (
            tab.account.is_some()
                && matches!(tab.status.login, Login::ChooseServer | Login::Online),
            TabAction::SelectServer,
        ),
        (script.can_skip, TabAction::SkipCurrent),
        (tab.queue_paused, TabAction::ResumeQueue),
        (tab.can_pause_queue(), TabAction::PauseQueue),
        (script.waiting > 1, TabAction::MoveQueued),
        (script.waiting > 0, TabAction::RemoveQueued),
        (script.waiting > 0, TabAction::ClearQueue),
    ] {
        if allowed {
            actions.push(name);
        }
    }
    actions
}

#[cfg(test)]
pub(crate) fn sent(view: &impl crate::tabs::registry::TabPlayer, cx: &App) -> Value {
    let tab = TabSummary::read(view, None, cx);
    json!(Projection { library: None }.manual(&tab))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        accounts::{
            self, AccountId,
            setups::{Setup, SetupId, Step},
        },
        tabs::presence::{ScriptState, Summary, fixtures::online},
    };
    use tokio::sync::oneshot;
    #[gpui::test]
    fn a_viewer_hears_back_once_the_saved_setups_are_in_the_snapshot(
        cx: &mut gpui::TestAppContext,
    ) {
        let folder = crate::test_support::scratch("remote-first-snapshot");
        cx.update(|cx| {
            super::super::fake(&folder, &[], Some(super::super::Reach::Checking), None, cx)
        });
        std::fs::write(
            folder.join("accounts.json"),
            json!({ "version": 2, "setups": [], "accounts": [
                { "name": "Main", "username": "main", "password": "saved" },
                { "name": "Alt", "username": "Alt", "password": "saved" }
            ] })
            .to_string(),
        )
        .unwrap();
        let id = SetupId::numbered(1);
        let daily = Setup::new("Daily".into(), vec![AccountId::of("main")], vec![]).with_id(id);
        accounts::write_setups(&folder, vec![daily]);
        let (reply, mut replied) = oneshot::channel();
        let mut heard = |cx: &mut gpui::TestAppContext| {
            replied.try_recv().ok()?;
            let snapshot: serde_json::Value =
                cx.update(|cx| serde_json::from_slice(published(cx).body()).unwrap());
            Some(snapshot["setups"].clone())
        };
        cx.update(|cx| handle(Request::Attach(reply), cx));
        let first = heard(cx).or_else(|| {
            cx.run_until_parked();
            heard(cx)
        });

        let first = first.unwrap();
        assert_eq!(first[0]["id"], "00000000-0000-4000-8000-000000000001");
        assert_eq!(first[0]["members"], json!(["main"]));

        cx.update(|cx| AccountsStore::save_setup(Some(id), "Farm", |_| {}, cx))
            .unwrap();
        cx.run_until_parked();
        cx.executor().advance_clock(FLUSH);
        let snapshot = cx.read(crate::remote::published);
        assert_eq!(snapshot["setups"][0]["name"], "Farm");
        assert_eq!(snapshot["accounts"][0]["name"], "Main");
        assert_eq!(snapshot["accounts"][0]["username"], "main");
        assert_eq!(snapshot["accounts"][1]["name"], "Alt");
        assert!(!snapshot.to_string().contains("saved"));
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[gpui::test]
    fn a_viewer_hears_back_before_a_rescan_and_gets_script_ids_after_it(
        cx: &mut gpui::TestAppContext,
    ) {
        let folder = crate::test_support::scratch("remote-attach-scan");
        let scripts = folder.join("scripts");
        std::fs::create_dir_all(&scripts).unwrap();
        let hunt = scripts.join("hunt.ts");
        std::fs::write(&hunt, "export default function* () {}").unwrap();
        let daily = Setup::new("Daily".into(), vec![], vec![Step::of(&hunt)]);
        accounts::write_setups(&folder, vec![daily]);
        cx.update(|cx| {
            cx.set_global(ScriptCatalog::new(scripts.clone()));
            crate::settings::init(folder.join("settings.json"), cx);
            crate::packages::init_against(
                String::new(),
                folder.join("packages"),
                folder.join("skua"),
                cx,
            );
            super::super::fake(&folder, &[], Some(super::super::Reach::Checking), None, cx);
            drop(ScriptCatalog::ensure_fresh(cx));
        });
        cx.run_until_parked();
        cx.update(|cx| ScriptCatalog::invalidate(cx));

        let (reply, mut replied) = oneshot::channel();
        cx.update(|cx| handle(Request::Attach(reply), cx));
        let mut ticks = 0;
        while replied.try_recv().is_err() {
            ticks += 1;
            assert!(
                ticks < 1_000 && cx.executor().tick(),
                "the viewer never heard back"
            );
            cx.update(|cx| ScriptCatalog::invalidate(cx));
        }
        let script = |cx: &mut gpui::TestAppContext| {
            cx.read(crate::remote::published)["setups"][0]["steps"][0]["scriptId"].clone()
        };
        assert_eq!(script(cx), Value::Null);

        cx.run_until_parked();
        cx.executor().advance_clock(FLUSH);
        cx.run_until_parked();
        let id = script(cx);
        let known =
            cx.read(|cx| ScriptCatalog::resolve_id(id.as_str().unwrap(), cx).map(|(path, _)| path));
        assert_eq!(known, Some(hunt));
        assert_eq!(cx.read(crate::remote::published)["recentScript"], id);
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[gpui::test]
    fn the_recent_script_is_published_before_a_new_script_list_is_answered(
        cx: &mut gpui::TestAppContext,
    ) {
        let folder = watch_library("remote-recent-script", cx);
        let farm = Step::of(folder.join("scripts/farm.ts"));
        std::fs::write(&farm.script, "export default function* () {}").unwrap();
        cx.update(|cx| {
            AccountsStore::save_setup(Some(DAILY), "Daily", |setup| setup.queue = vec![farm], cx)
        })
        .unwrap();
        publish(cx);
        let recent =
            |cx: &gpui::TestAppContext| cx.read(crate::remote::published)["recentScript"].clone();
        assert_eq!(recent(cx), Value::Null);

        let (reply, mut replied) = oneshot::channel();
        cx.update(|cx| {
            ScriptCatalog::invalidate(cx);
            handle(Request::Scripts(reply), cx);
        });
        while replied.try_recv().is_err() {
            assert!(cx.executor().tick(), "the list was never answered");
        }
        assert!(recent(cx).is_string());
        std::fs::remove_dir_all(folder).unwrap();
    }

    const DAILY: SetupId = SetupId::numbered(1);

    fn watch_library(name: &str, cx: &mut gpui::TestAppContext) -> PathBuf {
        let folder = crate::test_support::scratch(name);
        cx.update(|cx| {
            crate::packages::init_against(
                String::new(),
                folder.join("packages"),
                folder.join("skua"),
                cx,
            );
        });
        watch_folder(&folder, cx);
        folder
    }

    fn watch_folder(folder: &Path, cx: &mut gpui::TestAppContext) {
        let scripts = folder.join("scripts");
        std::fs::create_dir_all(&scripts).unwrap();
        std::fs::write(scripts.join("hunt.ts"), "export default function* () {}").unwrap();
        accounts::write_setups(
            folder,
            vec![Setup::new("Daily".into(), vec![], vec![]).with_id(DAILY)],
        );
        cx.update(|cx| {
            cx.set_global(ScriptCatalog::new(scripts));
            crate::settings::init(folder.join("settings.json"), cx);
            script_inputs::init(folder.join("inputs"), cx);
            crate::remote::watch(folder, cx);
        });
        publish(cx);
    }

    fn publish(cx: &mut gpui::TestAppContext) {
        cx.run_until_parked();
        cx.executor().advance_clock(FLUSH);
        cx.run_until_parked();
    }

    fn revisions(cx: &gpui::TestAppContext) -> (u64, u64) {
        let fleet = cx.read(crate::remote::published);
        let read = |name: &str| {
            fleet[name]
                .as_u64()
                .unwrap_or_else(|| panic!("the fleet has no {name}"))
        };
        (read("revision"), read("scriptsRevision"))
    }

    fn install_skua(folder: &Path) {
        let scripts = folder.join("skua/Scripts");
        std::fs::create_dir_all(&scripts).unwrap();
        std::fs::write(
            scripts.join(crate::packages::RECEIPT),
            json!({
                "repository": 1,
                "owner": "auqw",
                "repo": "Scripts",
                "path": "",
                "branch": "main",
                "commit": "1".repeat(40),
                "tree": "2".repeat(40),
                "files": {},
            })
            .to_string(),
        )
        .unwrap();
        std::fs::write(
            scripts.join("scripts.json"),
            json!([{ "name": "Boost", "path": "Boost.cs" }]).to_string(),
        )
        .unwrap();
        std::fs::write(scripts.join("Boost.cs"), "class Boost {}").unwrap();
    }

    fn rescan(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            ScriptCatalog::invalidate(cx);
            drop(ScriptCatalog::ensure_fresh(cx));
        });
    }

    #[gpui::test]
    fn installing_skua_scripts_bumps_the_scripts_revision_once_they_are_listed(
        cx: &mut gpui::TestAppContext,
    ) {
        let folder = watch_library("remote-scripts-revision-install", cx);
        let (fleet, scripts) = revisions(cx);

        install_skua(&folder);
        cx.update(|cx| {
            ScriptCatalog::invalidate(cx);
            flush(cx);
        });
        let (unlisted, unchanged) = revisions(cx);
        assert!(unlisted > fleet);
        assert_eq!(unchanged, scripts);

        rescan(cx);
        publish(cx);
        let listed = cx.read(|cx| ScriptCatalog::latest(cx).unwrap().entries.len());
        assert_eq!(listed, 2);
        assert!(revisions(cx).1 > scripts);
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[gpui::test]
    fn the_scripts_revision_ignores_fleet_changes_and_rescans_that_find_the_same_scripts(
        cx: &mut gpui::TestAppContext,
    ) {
        let folder = watch_library("remote-scripts-revision-same", cx);
        let (mut fleet, scripts) = revisions(cx);
        for name in ["Farm", "Bosses"] {
            cx.executor().advance_clock(Duration::from_secs(2));
            cx.update(|cx| drop(ScriptCatalog::ensure_fresh(cx)));
            cx.run_until_parked();
            cx.update(|cx| AccountsStore::save_setup(Some(DAILY), name, |_| {}, cx))
                .unwrap();
            publish(cx);
            let (renamed, unchanged) = revisions(cx);
            assert!(renamed > fleet);
            assert_eq!(unchanged, scripts);
            fleet = renamed;
        }
        rescan(cx);
        publish(cx);
        assert_eq!(revisions(cx).1, scripts);
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[gpui::test]
    fn a_new_preset_bumps_the_scripts_revision(cx: &mut gpui::TestAppContext) {
        let folder = watch_library("remote-scripts-revision-preset", cx);
        let (_, scripts) = revisions(cx);
        cx.update(|cx| {
            script_inputs::edit(&folder.join("scripts/hunt.ts"), cx, |inputs| {
                inputs.create("Bones", Default::default());
            });
        });
        publish(cx);
        let (_, preset) = revisions(cx);
        assert!(preset > scripts);
        cx.update(|cx| AccountsStore::save_setup(Some(DAILY), "Farm", |_| {}, cx))
            .unwrap();
        publish(cx);
        assert_eq!(revisions(cx).1, preset);
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[gpui::test]
    fn saving_new_current_values_or_presets_refreshes_the_script_listing(
        cx: &mut gpui::TestAppContext,
    ) {
        let folder = watch_library("remote-scripts-revision-save", cx);
        let hunt = folder.join("scripts/hunt.ts");
        let values = |kills: u32| [("kills".to_owned(), json!(kills))].into_iter().collect();
        let before = revisions(cx);
        cx.update(|cx| script_inputs::save(&hunt, values(5), cx));
        publish(cx);
        let saved = revisions(cx);
        assert_eq!(saved.1, before.1 + 1);
        cx.update(|cx| script_inputs::save(&hunt, values(5), cx));
        publish(cx);
        assert_eq!(revisions(cx), saved);

        let mut edit = |change: fn(&mut script_inputs::ScriptInputs)| {
            cx.update(|cx| script_inputs::edit(&hunt, cx, change));
            publish(cx);
            revisions(cx).1
        };
        let created = edit(|inputs| inputs.create("Bones", Default::default()));
        let renamed = edit(|inputs| inputs.rename(inputs.presets[0].id, "Aura"));
        let deleted = edit(|inputs| inputs.delete(inputs.presets[0].id));
        assert_eq!(
            [created, renamed, deleted],
            [saved.1 + 1, saved.1 + 2, saved.1 + 3]
        );
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[gpui::test]
    async fn a_skua_install_bumps_the_scripts_revision_only_when_its_scripts_are_listed(
        cx: &mut gpui::TestAppContext,
    ) {
        let fixture = crate::packages::SkuaFixture::new();
        fixture.scripts();
        fixture.init(script_inputs::PACKAGE_HOOKS, cx);
        watch_folder(&fixture.root, cx);
        let (_, scripts) = revisions(cx);

        let packages = cx.read(crate::packages::packages);
        let locator = crate::packages::Locator::parse("auqw/Scripts").unwrap();
        let install = packages.update(cx, |packages, cx| packages.install(locator, cx).1);
        install.await.unwrap();
        publish(cx);
        assert_eq!(revisions(cx).1, scripts);

        rescan(cx);
        publish(cx);
        assert!(cx.read(|cx| ScriptCatalog::latest(cx).unwrap().entries.len()) > 1);
        assert_eq!(revisions(cx).1, scripts + 1);
    }

    #[gpui::test]
    async fn presets_adopted_by_an_install_bump_the_scripts_revision_with_its_scripts(
        cx: &mut gpui::TestAppContext,
    ) {
        let fixture = crate::packages::SkuaFixture::new();
        fixture.scripts();
        fixture.init(script_inputs::PACKAGE_HOOKS, cx);
        watch_folder(&fixture.root, cx);
        let packages = cx.read(crate::packages::packages);
        let example = packages
            .read_with(cx, |packages, _| packages.skua_scripts())
            .join("Example.cs");
        cx.update(|cx| {
            script_inputs::edit(&example, cx, |inputs| {
                inputs.create("Bones", Default::default());
            });
        });
        publish(cx);
        let (_, scripts) = revisions(cx);
        cx.update(|cx| {
            cx.subscribe(&packages, |_, _: &crate::packages::PackagesChanged, cx| {
                ScriptCatalog::invalidate(cx);
                flush(cx);
                drop(ScriptCatalog::ensure_fresh(cx));
            })
            .detach();
        });

        let locator = crate::packages::Locator::parse("auqw/Scripts").unwrap();
        let install = packages.update(cx, |packages, cx| packages.install(locator, cx).1);
        install.await.unwrap();
        assert_eq!(revisions(cx).1, scripts);
        publish(cx);
        assert!(cx.read(|cx| ScriptCatalog::latest(cx).unwrap().entries.len()) > 1);
        assert!(revisions(cx).1 > scripts);
    }

    #[gpui::test]
    fn a_preset_changed_while_the_listing_is_stale_waits_for_a_rescan_that_finds_the_same_scripts(
        cx: &mut gpui::TestAppContext,
    ) {
        let folder = watch_library("remote-scripts-revision-stale", cx);
        let (fleet, scripts) = revisions(cx);
        cx.update(|cx| {
            ScriptCatalog::invalidate(cx);
            script_inputs::edit(&folder.join("scripts/hunt.ts"), cx, |inputs| {
                inputs.create("Bones", Default::default());
            });
            flush(cx);
        });
        let (held, unchanged) = revisions(cx);
        assert!(held > fleet);
        assert_eq!(unchanged, scripts);

        publish(cx);
        assert_eq!(revisions(cx).1, scripts + 1);
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[gpui::test]
    fn reattaching_or_starting_while_a_scan_is_pending_holds_the_scripts_revision(
        cx: &mut gpui::TestAppContext,
    ) {
        let folder = crate::test_support::scratch("remote-scripts-revision-hold-zero");
        let scripts = folder.join("scripts");
        std::fs::create_dir_all(&scripts).unwrap();
        let hunt = scripts.join("hunt.ts");
        std::fs::write(&hunt, "export default function* () {}").unwrap();
        accounts::write_setups(
            &folder,
            vec![Setup::new("Daily".into(), vec![], vec![]).with_id(DAILY)],
        );
        cx.update(|cx| {
            cx.set_global(ScriptCatalog::new(scripts));
            crate::settings::init(folder.join("settings.json"), cx);
            crate::packages::init_against(
                String::new(),
                folder.join("packages"),
                folder.join("skua"),
                cx,
            );
            script_inputs::init(folder.join("inputs"), cx);
            crate::remote::fake(&folder, &[], Some(crate::remote::Reach::Checking), None, cx);
            let (reply, _) = oneshot::channel();
            handle(Request::Attach(reply), cx);
            flush(cx);
        });
        assert_eq!(revisions(cx).1, 0);

        cx.update(|cx| {
            script_inputs::edit(&hunt, cx, |inputs| {
                inputs.create("Bones", Default::default());
            });
            flush(cx);
        });
        assert_eq!(revisions(cx).1, 0);

        publish(cx);
        let settled = revisions(cx).1;
        assert_eq!(settled, 2);

        cx.update(|cx| {
            handle(Request::Detach, cx);
            ScriptCatalog::invalidate(cx);
            script_inputs::edit(&hunt, cx, |inputs| {
                inputs.create("Aura", Default::default());
            });
            let (reply, _) = oneshot::channel();
            handle(Request::Attach(reply), cx);
            flush(cx);
        });
        assert_eq!(revisions(cx).1, settled);

        publish(cx);
        assert_eq!(revisions(cx).1, settled + 1);
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[gpui::test]
    fn fleet_and_scripts_revisions_survive_remote_access_restarts(cx: &mut gpui::TestAppContext) {
        let folder = watch_library("remote-scripts-revision-toggle", cx);
        let devices = cx.read(crate::remote::devices).unwrap();
        let hunt = folder.join("scripts/hunt.ts");
        let turn_off = |cx: &mut gpui::TestAppContext| {
            cx.update(|cx| {
                crate::remote::sync(cx);
                assert!(watching(cx).is_none());
            });
            publish(cx);
        };
        let turn_on = |cx: &mut gpui::TestAppContext| {
            cx.update(|cx| {
                cx.global_mut::<RemoteService>().owner =
                    crate::remote::Owner::Ready(devices.clone());
                crate::remote::start_fake(crate::remote::Reach::Checking, cx);
                crate::remote::attach(cx);
            });
            publish(cx);
        };
        let create = |name: &'static str, cx: &mut gpui::TestAppContext| {
            cx.update(|cx| {
                script_inputs::edit(&hunt, cx, |inputs| {
                    inputs.create(name, Default::default());
                });
            });
            publish(cx);
        };
        create("Bones", cx);
        let (before, first) = revisions(cx);

        turn_off(cx);
        create("Aura", cx);
        turn_on(cx);
        let (after, preset) = revisions(cx);
        assert!(after > before);
        assert!(preset > first);

        turn_off(cx);
        install_skua(&folder);
        rescan(cx);
        publish(cx);
        turn_on(cx);
        let (_, installed) = revisions(cx);
        assert!(installed > preset);

        turn_off(cx);
        turn_on(cx);
        assert_eq!(revisions(cx).1, installed);
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[gpui::test]
    fn scripts_and_presets_changed_with_no_viewer_bump_the_scripts_revision_for_the_next_one(
        cx: &mut gpui::TestAppContext,
    ) {
        let folder = watch_library("remote-scripts-revision-reattach", cx);
        let (_, first) = revisions(cx);

        cx.update(|cx| handle(Request::Detach, cx));
        install_skua(&folder);
        rescan(cx);
        publish(cx);
        cx.update(crate::remote::attach);
        publish(cx);
        let (_, installed) = revisions(cx);
        assert!(installed > first);

        cx.update(|cx| {
            handle(Request::Detach, cx);
            script_inputs::edit(&folder.join("scripts/hunt.ts"), cx, |inputs| {
                inputs.create("Bones", Default::default());
            });
        });
        publish(cx);
        cx.update(crate::remote::attach);
        publish(cx);
        assert!(revisions(cx).1 > installed);
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn only_a_launch_with_a_script_offers_stop() {
        let login = Presence::Waiting(Waits::ToOpen(None));
        let script = ScriptState::test("/s/hunt.ts", ScriptPhase::Queued, None);
        let run = Presence::Waiting(Waits::to_open(script));
        assert_eq!(
            json!(actions(&login, None)),
            json!(["close", "enqueue", "replace"])
        );
        assert_eq!(
            json!(actions(&run, None)),
            json!(["close", "stop", "enqueue", "replace"])
        );
    }

    #[test]
    fn a_row_shows_the_blocker_and_only_the_scripts_folder_and_file_name() {
        let presence = online("/opt/mira/Bosses/hunt.ts", ScriptPhase::NeedsInput);
        let projection = Projection { library: None };
        let row: Value =
            serde_json::from_str(include_str!("../../packages/web/test/fixtures/row.json"))
                .unwrap();
        assert_eq!(json!(projection.row(&presence, None)), row);
    }

    #[test]
    fn a_login_failure_takes_priority_over_missing_inputs_and_keeps_the_error_local() {
        let script = ScriptState::test("/s/daily.ts", ScriptPhase::NeedsInput, None);
        let login = Login::Failed("private account details".into());
        let presence = Presence::Open(Summary::test(login, Some(script)));
        let row = json!(Projection { library: None }.row(&presence, None));
        assert_eq!(
            row["blocker"],
            json!({"kind":"loginFailed","label":"Login failed"})
        );
        assert!(!row.to_string().contains("private account details"));
    }

    fn timed_script(phase: ScriptPhase, instant: Instant, ms: u64) -> ScriptState {
        use crate::{moment::Moment, tabs::jobs::ScriptSummary};
        let at = Moment::of(instant, ms);
        ScriptState {
            name: "hunt.ts".into(),
            shown: ScriptSummary::new("/s/hunt.ts", phase, Some(at)),
        }
    }

    #[test]
    fn rows_keep_their_own_wall_times_across_sleep() {
        let projection = Projection { library: None };
        let before = Instant::now();
        let after = before + Duration::from_secs(5);
        let time = |script| {
            let presence = Presence::Open(Summary::test(Login::Online, Some(script)));
            json!(projection.row(&presence, None))["script"]["time"]["at"].clone()
        };
        let running = timed_script(ScriptPhase::Running, before, 1_700_000_000_000);
        let finished = timed_script(ScriptPhase::Finished, before, 1_700_000_000_000);
        let new = timed_script(ScriptPhase::Running, after, 1_700_003_605_000);
        assert_eq!(time(new), 1_700_003_605_000_u64);
        assert_eq!(time(running), 1_700_000_000_000_u64);
        assert_eq!(time(finished), 1_700_000_000_000_u64);
    }

    #[test]
    fn a_row_keeps_a_closed_run_but_drops_it_while_waiting_for_a_new_login() {
        let projection = Projection { library: None };
        let row = |presence| json!(projection.row(&presence, None));
        let last = timed_script(ScriptPhase::Finished, Instant::now(), 1_700_000_000_000);
        let closed = row(Presence::Closed(Some(last.clone())));
        assert_eq!(closed["status"], "offline");
        assert_eq!(closed["script"]["phase"], "finished");
        assert_eq!(closed["script"]["time"]["at"], 1_700_000_000_000_u64);

        let waiting = row(Presence::Waiting(Waits::ToLogIn(Summary::test(
            Login::LoggedOut,
            Some(last),
        ))));
        assert_eq!(waiting["script"], Value::Null);
    }

    #[test]
    fn a_row_drops_an_interrupted_scripts_clock_while_logging_in() {
        let projection = Projection { library: None };
        let run = ScriptState::test("/s/hunt.ts", ScriptPhase::Running, Some(Instant::now()));
        let presence = Presence::Open(Summary {
            activity: Some("Hunting".into()),
            ..Summary::test(Login::LoggingIn { attempt: 2, of: 3 }, Some(run))
        });
        let row = json!(projection.row(&presence, None));
        assert_eq!(row["script"]["name"], "hunt.ts");
        assert_eq!(row["script"]["time"], Value::Null);
        assert_eq!(row["script"]["activity"], Value::Null);
        assert_eq!(row["statusLabel"], "Starting");
        assert_eq!(row["attempt"], json!([2, 3]));
    }

    #[test]
    fn a_row_says_whether_its_scripts_time_is_its_start_or_its_end() {
        let projection = Projection { library: None };
        let at = Instant::now() - Duration::from_secs(90);
        let running = json!({ "kind": "running", "at": 1_700_000_000_000_u64 });
        let ended = json!({ "kind": "ended", "at": 1_700_000_000_000_u64 });
        for (phase, time) in [
            (ScriptPhase::Running, &running),
            (ScriptPhase::Stopping, &running),
            (ScriptPhase::Finished, &ended),
            (ScriptPhase::Stopped, &ended),
            (ScriptPhase::Held, &Value::Null),
        ] {
            let script = timed_script(phase.clone(), at, 1_700_000_000_000);
            let presence = Presence::Open(Summary::test(Login::Online, Some(script)));
            let row = json!(projection.row(&presence, None));
            assert_eq!(&row["script"]["time"], time, "{phase:?}");
        }
    }

    #[gpui::test]
    fn a_setup_lists_its_steps_and_members_and_counts_their_status(cx: &mut gpui::TestAppContext) {
        let folder = crate::test_support::scratch("remote-setup-row");
        let hunt = folder.join("hunt.ts");
        std::fs::write(&hunt, "export default function* () {}").unwrap();
        let id = SetupId::numbered(1);
        let at = crate::schedules::local("2026-12-10T05:02:00Z".parse().unwrap()).time();
        std::fs::write(
            folder.join("schedules.json"),
            json!({ "setups": { "00000000-0000-4000-8000-000000000001": {
                "trigger": crate::schedules::ScheduleTrigger::every_day(at),
                "through": "2026-12-09T09:00:00Z",
                "last": { "at": "2026-12-09T05:01:00Z", "result": "noMembers" },
            } } })
            .to_string(),
        )
        .unwrap();
        let members = [
            ("running", online("hunt.ts", ScriptPhase::Running)),
            ("queued", online("hunt.ts", ScriptPhase::Queued)),
            ("done", online("hunt.ts", ScriptPhase::Finished)),
            ("asking", online("hunt.ts", ScriptPhase::NeedsInput)),
            (
                "failed",
                online("hunt.ts", ScriptPhase::Failed("Stopped".into())),
            ),
            ("closed", Presence::Closed(None)),
        ];
        let names = members.each_ref().map(|(name, _)| *name);
        let accounts: HashMap<_, _> = members
            .into_iter()
            .map(|(name, presence)| (AccountId::of(name), presence))
            .collect();
        let (script, preset, rows) = cx.update(|cx| {
            accounts::install_from(&folder, cx);
            script_inputs::init(folder.join("inputs"), cx);
            script_inputs::edit(&hunt, cx, |inputs| {
                inputs.create("Bones", Default::default());
            });
            let preset = script_inputs::inputs(&hunt, cx).unwrap().presets[0].id;
            cx.set_global(crate::schedules::ScheduleDriver::open(
                folder.join("schedules.json"),
                || "2026-12-09T09:00:00Z".parse().unwrap(),
            ));
            crate::settings::init(folder.join("settings.json"), cx);
            crate::packages::init_against(
                String::new(),
                folder.join("packages"),
                folder.join("skua"),
                cx,
            );
            cx.set_global(ScriptCatalog::default());
            let script = ScriptCatalog::list_only(&hunt, cx);
            let queue = vec![
                Step {
                    script: hunt.clone(),
                    preset: Some(preset),
                },
                Step::of(folder.join("gone.ts")),
            ];
            let mut daily =
                Setup::new("Daily".into(), names.map(AccountId::of).to_vec(), queue).with_id(id);
            daily.launch.new_window = true;
            let idle = Setup::new("Idle".into(), vec![AccountId::of("closed")], vec![]);
            let setups = [daily, idle].map(|setup| SetupView::read(&setup, &accounts, cx));
            let snapshot = FleetSnapshot {
                accounts_revision: 1,
                accounts,
                tabs: vec![],
                loaded: vec![],
                timed: false,
                setups: setups.into(),
                zone: Some("America/Los_Angeles"),
                refresh: chrono::NaiveTime::from_hms_opt(21, 0, 0).unwrap(),
            };
            let library = ScriptCatalog::latest(cx);
            let projection = Projection {
                library: library.as_deref(),
            };
            let mut fleet = json!(projection.fleet(&snapshot, "abc", 1, 1, cx));
            assert_eq!(
                fleet["clock"],
                json!({ "zone": "America/Los_Angeles", "refresh": "21:00", "defaultStart": "21:05:00" })
            );
            let rows = fleet["setups"].take();
            (script, preset, rows)
        });
        assert_eq!(
            rows[0],
            json!({
                "id": "00000000-0000-4000-8000-000000000001",
                "name": "Daily",
                "steps": [
                    { "scriptId": script, "name": "hunt.ts", "presetId": preset, "presetName": "Bones" },
                    { "scriptId": null, "name": "gone.ts", "presetId": null, "presetName": null },
                ],
                "summary": "hunt.ts + 1 more",
                "members": names,
                "launch": { "grid": false, "newWindow": true },
                "running": 2,
                "waiting": 1,
                "needsYou": 2,
                "stoppable": true,
                "planned": {
                    "trigger": {
                        "at": at,
                        "days": ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"],
                    },
                    "last": { "at": "2026-12-09T05:01:00Z", "label": "No accounts", "started": false },
                    "next": { "kind": "at", "at": "2026-12-10T05:02:00Z" },
                },
            })
        );
        assert_eq!(rows[1]["stoppable"], false);
        assert_eq!(rows[1]["summary"], Value::Null);
        assert_eq!(rows[1]["planned"], Value::Null);
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[gpui::test]
    fn state_preempts_activity_and_the_last_viewer_releases_the_fleet(
        cx: &mut gpui::TestAppContext,
    ) {
        let folder = tempfile::tempdir().unwrap();
        cx.update(|cx| {
            crate::remote::watch(folder.path(), cx);
            crate::remote::attach(cx);
        });
        cx.run_until_parked();
        let fleet = cx.read(|cx| {
            watching(cx)
                .unwrap()
                .read(cx)
                .projector
                .as_ref()
                .unwrap()
                .fleet
                .downgrade()
        });
        let schedule = |delay, cx: &mut gpui::TestAppContext| {
            cx.update(|cx| {
                with_watching(cx, |watching, _| {
                    watching.projector.as_mut().unwrap().last = None
                })
            });
            cx.update(|cx| mark(delay, cx));
            cx.run_until_parked();
        };
        let revision = |cx: &gpui::TestAppContext| {
            cx.read(crate::remote::published)["revision"]
                .as_u64()
                .unwrap()
        };
        let first = revision(cx);
        schedule(BURST, cx);
        cx.executor().advance_clock(Duration::from_millis(299));
        assert_eq!(revision(cx), first);
        cx.executor().advance_clock(Duration::from_millis(1));
        assert_eq!(revision(cx), first + 1);
        schedule(BURST, cx);
        cx.executor().advance_clock(Duration::from_millis(50));
        schedule(FLUSH, cx);
        cx.executor().advance_clock(Duration::from_millis(99));
        assert_eq!(revision(cx), first + 1);
        cx.executor().advance_clock(Duration::from_millis(1));
        assert_eq!(revision(cx), first + 2);
        cx.update(|cx| handle(Request::Detach, cx));
        assert!(fleet.upgrade().is_some());
        cx.update(|cx| handle(Request::Detach, cx));
        cx.run_until_parked();
        assert!(fleet.upgrade().is_none());
        assert_eq!(cx.read(|cx| watching(cx).unwrap().read(cx).viewers), 0);
    }

    #[gpui::test]
    fn log_bursts_share_a_wakeup_and_keep_lifecycle_and_output_in_order(
        cx: &mut gpui::TestAppContext,
    ) {
        use crate::{scripting::Level, tabs::jobs::RunEvent};
        use gpui::AppContext as _;
        let dir = tempfile::tempdir().unwrap();
        let (log, mut tick) = cx.update(|cx| {
            crate::remote::watch(dir.path(), cx);
            let log = cx.new(ScriptLog::new);
            let tick = with_watching(cx, |watching, cx| {
                let feed = Feed::new(0, &log, cx);
                let tick = feed.tick.subscribe();
                watching.feeds.insert(0, feed);
                tick
            })
            .unwrap();
            (log, tick)
        });
        log.update(cx, |log, cx| {
            log.run("Hunt".into(), RunEvent::Started { place: None }, cx)
        });
        cx.run_until_parked();
        cx.executor().advance_clock(FLUSH);
        log.update(cx, |log, cx| {
            log.record(chrono::Local::now(), Level::Info, "Hunting", cx)
        });
        cx.run_until_parked();
        cx.executor().advance_clock(Duration::from_millis(199));
        assert!(!tick.has_changed().unwrap());
        cx.executor().advance_clock(Duration::from_millis(1));
        assert!(tick.has_changed().unwrap());
        tick.borrow_and_update();
        let page = log.read_with(cx, |log, _| log.page(None));
        assert_eq!(page.lines.len(), 2);
        assert!(page.lines[0].run);
        assert_eq!(page.lines[1].text, "Hunting");
        cx.executor().advance_clock(BURST);
        assert!(!tick.has_changed().unwrap());
    }

    #[gpui::test]
    fn viewers_share_desktop_server_checks_and_learn_when_counts_expire(
        cx: &mut gpui::TestAppContext,
    ) {
        use crate::remote;

        let folder = tempfile::tempdir().unwrap();
        let mut updates = cx.update(|cx| {
            let twig = crate::net::Server::sample("Twig", 23, 100, 42);
            cx.set_global(ServerDirectory::sample_after_failure(vec![twig]));
            remote::fake(
                folder.path(),
                &[("Phone", remote::LOOPBACK, 0)],
                Some(remote::Reach::Checking),
                None,
                cx,
            );
            remote::attach(cx);
            watching(cx).unwrap().read(cx).servers.subscribe()
        });
        cx.run_until_parked();
        let read = |updates: &mut watch::Receiver<Bytes>| {
            serde_json::from_slice::<Value>(&updates.borrow_and_update()).unwrap()
        };
        assert_eq!(read(&mut updates)["status"], "failed");
        let (reply, mut received) = oneshot::channel();
        cx.update(|cx| {
            let device = remote::devices(cx).unwrap().list(remote::now()).remove(0);
            let command = serde_json::from_value(
                json!({"type":"check_servers", "instance":"test", "sentAt":0}),
            )
            .unwrap();
            commands::handle(device.id, command, reply, cx);
        });
        cx.run_until_parked();
        received.try_recv().unwrap().unwrap();
        assert_eq!(read(&mut updates)["status"], "running");
        cx.executor().advance_clock(Duration::from_secs(1));
        cx.run_until_parked();
        let fresh = read(&mut updates);
        assert_eq!(fresh["servers"][0]["name"], "Twig");
        assert_eq!(fresh["canCheck"], false);
        cx.executor().advance_clock(Duration::from_secs(59));
        cx.update(ServerDirectory::refresh_if_stale);
        cx.run_until_parked();
        assert!(!updates.has_changed().unwrap());
        cx.executor().advance_clock(Duration::from_secs(1));
        cx.run_until_parked();
        let stale = read(&mut updates);
        assert_eq!(stale["canCheck"], true);
        assert_eq!(stale["servers"], fresh["servers"]);
        cx.update(|cx| handle(Request::Detach, cx));
        cx.update(ServerDirectory::refresh_if_stale);
        cx.run_until_parked();
        assert!(!updates.has_changed().unwrap());
    }

    #[gpui::test]
    fn the_server_directory_returns_cached_counts_without_network_addresses(
        cx: &mut gpui::TestAppContext,
    ) {
        cx.update(|cx| {
            let twig = crate::net::Server::sample("Twig", 23, 100, 42);
            cx.set_global(ServerDirectory::sample(vec![twig]));
            let result: Value = serde_json::from_slice(&servers(cx)).unwrap();
            assert_eq!(result["status"], "done");
            assert_eq!(result["canCheck"], false);
            assert_eq!(
                result["servers"][0],
                json!({
                    "name": "Twig",
                    "players": 23,
                    "capacity": 100,
                    "online": true,
                    "members": false,
                    "pingMs": 42,
                })
            );
        });
    }

    #[gpui::test]
    fn an_idle_viewer_refreshes_the_published_clock_on_attach_and_at_new_york_midnight(
        cx: &mut gpui::TestAppContext,
    ) {
        use std::{cell::Cell, rc::Rc};

        let dir = tempfile::tempdir().unwrap();
        let clock = Rc::new(Cell::new(
            "2026-11-01T03:59:55Z"
                .parse::<chrono::DateTime<chrono::Utc>>()
                .unwrap(),
        ));
        let reads = Rc::new(Cell::new(0usize));
        let lease = cx.update(|cx| {
            crate::accounts::install_from(dir.path(), cx);
            crate::settings::init(dir.path().join("settings.json"), cx);
            let now = clock.clone();
            let reads = reads.clone();
            cx.set_global(schedules::ScheduleDriver::open(
                dir.path().join("schedules.json"),
                move || {
                    reads.set(reads.get() + 1);
                    now.get()
                },
            ));
            let lease = FleetView::lease(cx);
            FleetView::skew_refresh_for_test(chrono::TimeDelta::hours(3), cx);
            crate::remote::watch(dir.path(), cx);
            lease
        });
        cx.run_until_parked();
        let expected = cx.read(schedules::refresh_time).format("%H:%M").to_string();
        assert_eq!(
            cx.read(crate::remote::published)["clock"]["refresh"],
            expected
        );

        cx.update(|cx| {
            FleetView::skew_refresh_for_test(chrono::TimeDelta::hours(3), cx);
            flush(cx);
        });
        let stale = lease
            .read_with(cx, |v, _| v.snapshot().refresh)
            .format("%H:%M")
            .to_string();
        assert_ne!(stale, expected);
        assert_eq!(cx.read(crate::remote::published)["clock"]["refresh"], stale);
        let stale_revision = cx.read(crate::remote::published)["revision"]
            .as_u64()
            .unwrap();
        let before_midnight = reads.get();

        clock.set("2026-11-01T03:59:59Z".parse().unwrap());
        cx.executor().advance_clock(Duration::from_secs(4));
        assert_eq!(reads.get(), before_midnight);
        assert_eq!(cx.read(crate::remote::published)["clock"]["refresh"], stale);

        clock.set("2026-11-01T04:00:00Z".parse().unwrap());
        cx.executor().advance_clock(Duration::from_secs(1));
        cx.executor().advance_clock(FLUSH);
        let after_midnight = reads.get();
        assert!(after_midnight > before_midnight);
        let expected_after = cx.read(schedules::refresh_time).format("%H:%M").to_string();
        let updated = cx.read(crate::remote::published);
        assert_eq!(updated["clock"]["refresh"], expected_after);
        assert!(updated["revision"].as_u64().unwrap() > stale_revision);

        let after_assert = reads.get();
        drop(lease);
        cx.update(|cx| handle(Request::Detach, cx));
        cx.run_until_parked();
        clock.set("2026-11-02T05:00:00Z".parse().unwrap());
        cx.executor().advance_clock(Duration::from_secs(25 * 3600));
        assert_eq!(reads.get(), after_assert);
    }
}
