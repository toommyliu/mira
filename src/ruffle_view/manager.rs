mod run;
mod schedule;
mod view;

use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};

use futures::FutureExt as _;
use gpui::{
    App, AppContext as _, Context, Entity, EntityId, FocusHandle, Focusable as _, KeyBinding,
    KeyDownEvent, ScrollHandle, SharedString, Subscription, Task, Window, WindowHandle, actions,
    px, size,
};
use reqwest::header::HeaderValue;

pub(super) use self::run::Reach;
#[cfg(test)]
pub(super) use self::run::reach;
pub(crate) use self::run::{Conflicts, Reached, Runs, Start};
use self::run::{Filter, Run, Starting, Stoppable, plan, reach_with_inputs, stoppable};
use self::schedule::ScheduleForm;
use super::{
    Client, Updated,
    account_card::Presence,
    client::{self, Home, Layout},
    clock,
};
use mira_ui::primitives::{Input, InputEvent, text_field};

use crate::{
    accounts::{
        Account, AccountId, Accounts, Change, Draft, Invalid, SaveError, SetupError,
        account_settings::{self, AccountSettingsStore},
        setups::{Assignment, Launch, Member, Setup, SetupId},
    },
    file_panel, net,
    schedules::{self, Chosen, Request, SavedSetup, Unstarted},
    script_inputs::{self, Declared, Values},
    scripting::RuntimeFailure,
    single_window::{self, Spec},
    tabs::{
        jobs::{JobRequest, ScriptStatus, input_hash},
        launches::Attention,
        queue::EntryId,
        requests::CancelTarget,
        script_catalog::{self, ScriptCatalog},
    },
};

actions!(
    mira,
    [
        OpenManager,
        AddAccount,
        NewSetup,
        StartSetup,
        ClearSelection
    ]
);

type Pick = Rc<dyn Fn(&mut Manager, Option<PathBuf>, &mut Window, &mut Context<Manager>)>;
type PickServer = Rc<dyn Fn(Option<String>, &mut Window, &mut App)>;

const CONTEXT: &str = "Manager";
const MAX_FIELD: usize = 64;
const RECENT_LIMIT: usize = 8;
const SERVERS_FRESH_FOR: Duration = Duration::from_secs(60);
const SERVERS_RECHECK_AFTER: Duration = Duration::from_secs(5);
const UNAVAILABLE: &str = "Couldn't open the game window.";
const INPUTS_UNREADABLE: &str =
    "Saved script inputs couldn't be read. Open Scripts to recover them, then start again.";
const NO_SCRIPT: &str = "This setup has no script. Choose one, then start again.";
const SCRIPT_BROKEN: &str =
    "This setup's script has an error, so it can't start. Open it in Scripts to see it.";
const INPUTS_UNREADY: &str =
    "This setup's script inputs aren't ready. Set or recover them in Scripts, then start again.";
const SETUPS_UNREADABLE: &str = "Couldn't read the saved setups.";
const SETUP_GONE: &str = "This setup is no longer in the saved setups.";

pub(crate) fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("cmd-shift-n", AddAccount, Some(CONTEXT)),
        KeyBinding::new("cmd-n", NewSetup, Some(CONTEXT)),
        KeyBinding::new("cmd-enter", StartSetup, Some(CONTEXT)),
        KeyBinding::new("cmd-a", text_field::SelectAll, Some(CONTEXT)),
        KeyBinding::new("escape", ClearSelection, Some(CONTEXT)),
    ]);
}

pub(crate) fn open(
    path: PathBuf,
    device: HeaderValue,
    cx: &mut App,
) -> Task<Option<WindowHandle<Manager>>> {
    single_window::open(
        Spec {
            name: "the manager",
            title: "Manager",
            size: size(px(1000.0), px(600.0)),
            min_size: size(px(720.0), px(420.0)),
            root: |manager: &Manager| &manager.focus,
        },
        |_, _, _| {},
        move |window, cx| {
            crate::settings::follow_system(window);
            cx.new(|cx| {
                let mut manager = Manager::new(path, device, cx);
                manager.dotnet =
                    super::dotnet::Notice::watch(window, cx, |manager| &mut manager.dotnet);
                Runs::refresh_finished(cx);
                cx.observe_window_activation(window, |_, window, cx| {
                    if window.is_window_active() {
                        Runs::refresh_finished(cx);
                    }
                })
                .detach();
                manager.check_servers(cx);
                manager
            })
        },
        cx,
    )
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum View {
    All,
    Setup(SetupId),
}

pub(crate) struct Manager {
    dotnet: Option<super::dotnet::Notice>,
    accounts: Result<Accounts, Unloaded>,
    device: HeaderValue,
    servers: Servers,
    view: View,
    filter: Option<Filter>,
    editing: Option<Editing>,
    checked: HashSet<AccountId>,
    cursor: Option<AccountId>,
    columns: usize,
    recent: Vec<PathBuf>,
    checking: HashMap<AccountId, Rc<()>>,
    form: Option<Form>,
    schedule: Option<ScheduleForm>,
    confirm: Option<Confirming>,
    notice: Option<Notice>,
    search: Entity<Input>,
    grid_scroll: ScrollHandle,
    focus: FocusHandle,
    clock: Option<Task<()>>,
    watching: HashMap<EntityId, [Subscription; 2]>,
    _subscriptions: [Subscription; 3],
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Topic {
    Actions,
    Edits,
}

struct Notice {
    topic: Topic,
    text: SharedString,
}

struct Unloaded {
    path: PathBuf,
    error: SharedString,
}

fn load(path: PathBuf) -> Result<Accounts, Unloaded> {
    let mut accounts = Accounts::open(path.clone()).map_err(|error| Unloaded {
        path,
        error: error.into(),
    })?;
    if let Err(error) = accounts.save_setup_ids() {
        tracing::warn!(%error, "couldn't save the setups' ids yet");
    }
    Ok(accounts)
}

#[cfg(test)]
struct Fake {
    presences: HashMap<AccountId, Presence>,
    finished: HashMap<(AccountId, PathBuf), Instant>,
}

#[cfg(test)]
impl gpui::Global for Fake {}

struct Servers {
    list: Vec<net::Server>,
    check: Check,
}

enum Check {
    Idle,
    Running,
    Done(Instant),
    Failed(Instant),
}

impl Servers {
    fn stale(&self) -> bool {
        match self.check {
            Check::Idle | Check::Failed(_) => true,
            Check::Running => false,
            Check::Done(at) => at.elapsed() >= SERVERS_FRESH_FOR,
        }
    }

    fn ready(&self) -> bool {
        match self.check {
            Check::Idle => true,
            Check::Running => false,
            Check::Done(at) | Check::Failed(at) => at.elapsed() >= SERVERS_RECHECK_AFTER,
        }
    }

    fn note(&self) -> SharedString {
        match self.check {
            Check::Idle | Check::Running => "Checking servers…".into(),
            Check::Done(at) => match at.elapsed().as_secs() / 60 {
                0 => "Checked just now".into(),
                minutes => format!("Checked {minutes} min ago").into(),
            },
            Check::Failed(_) => "Couldn't check servers".into(),
        }
    }
}

struct Editing {
    setup: SetupId,
    name: Entity<Input>,
    error: Option<SharedString>,
    _subscriptions: [Subscription; 1],
}

struct Form {
    open: bool,
    editing: Option<AccountId>,
    name: Entity<Input>,
    username: Entity<Input>,
    password: Entity<Input>,
    server: Option<String>,
    error: Option<Problem>,
    _inputs: [Subscription; 3],
}

#[derive(Clone)]
enum Problem {
    Username(SharedString),
    Password(SharedString),
    Other(SharedString),
}

impl Form {
    fn draft(&self, cx: &App) -> Draft {
        let text = |input: &Entity<Input>| input.read(cx).text().to_owned();
        Draft {
            name: text(&self.name),
            username: text(&self.username),
            password: text(&self.password),
            server: self.server.clone(),
        }
    }
}

struct Confirming {
    open: bool,
    ask: Ask,
}

#[derive(Clone)]
enum Stop {
    Accounts(Vec<AccountId>),
    Setup(SetupId, Vec<(AccountId, CancelTarget)>),
}

#[derive(Clone)]
enum Ask {
    ChangeScript {
        setup: SetupId,
        member: Option<AccountId>,
        script: Option<PathBuf>,
    },
    Start {
        setup: SetupId,
        name: String,
        start: Start,
        with: Option<PathBuf>,
        conflicts: ConflictingJobs,
    },
    Run {
        targets: Vec<AccountId>,
        script: PathBuf,
        values: Values,
        replacing: Jobs,
        conflicts: Vec<(String, String)>,
    },
    Stop {
        targets: Stop,
        title: String,
        description: String,
        many: bool,
    },
    Close {
        targets: Vec<Account>,
        running: usize,
    },
    Remove {
        account: Account,
    },
    Delete {
        setup: SetupId,
        name: String,
    },
}

fn busy(account: &AccountId, action: &str, cx: &App) -> Option<String> {
    let clients = games(cx);
    if clients
        .iter()
        .any(|client| client.uses_settings_of(account, cx))
    {
        Some(format!("Close this account's tab before {action}."))
    } else if clients
        .iter()
        .any(|client| client.waiting(account).is_some())
    {
        Some(format!("Stop this account's launch before {action}."))
    } else if let Some(store) = cx.try_global::<AccountSettingsStore>()
        && let Ok(folder) = store.folder(account)
        && crate::worker::uses_folder(&folder, cx)
    {
        Some(format!(
            "Wait for this account's game settings to finish saving before {action}."
        ))
    } else {
        None
    }
}

fn games(cx: &App) -> Vec<&Client> {
    client::clients(cx)
        .into_iter()
        .map(|client| client.read(cx))
        .collect()
}

fn watch(client: &Entity<Client>, cx: &mut Context<Manager>) -> [Subscription; 2] {
    [
        cx.observe(client, |_, _, cx| cx.notify()),
        cx.subscribe(client, |_, _, _: &Updated, cx| cx.notify()),
    ]
}

type Jobs = HashMap<AccountId, Arc<ScriptStatus>>;

fn confirmed_all(confirmed: &Jobs, replacing: &Jobs) -> bool {
    replacing
        .iter()
        .all(|(id, job)| confirmed.get(id).is_some_and(|old| Arc::ptr_eq(old, job)))
}

#[derive(Clone)]
pub(crate) struct ConflictingJobs {
    pub(crate) names: Vec<String>,
    jobs: Jobs,
}

pub(crate) enum Unstartable {
    DuplicateMember,
    NoScript,
    PlayersFailed,
    Conflicts(ConflictingJobs),
    InputsUnreadable,
}

pub(crate) struct Work {
    setup: SetupId,
    fresh: bool,
    script: PathBuf,
    current: HashMap<Assignment, run::Inputs>,
    home: Home,
    grid: bool,
    runs: Vec<MemberStart>,
}

struct MemberStart {
    account: Account,
    replace: bool,
    assignment: Assignment,
    hash: u64,
    values: Values,
}

#[cfg(test)]
pub(crate) fn start_saved_setup(
    setup: &Setup,
    accounts: &Accounts,
    start: Start,
    conflicts: Conflicts,
    attention: Attention,
    cx: &mut App,
) -> Result<Reached, Unstartable> {
    let work = prepare_saved_setup(setup, accounts, start, conflicts, cx)?;
    Ok(begin_saved_setup(work, attention, cx))
}

pub(crate) fn stop_saved_setup(setup: &Setup, cx: &mut App) {
    if let Some(run) = setup_run(setup.id(), cx) {
        stop_requests(setup.id(), run.targets(run.work(setup).all()), cx);
    }
}

fn stop_requests(setup: SetupId, requests: Vec<(AccountId, CancelTarget)>, cx: &mut App) {
    for (account, request) in requests {
        if let Some(id) = request.cancel() {
            withdraw(&account, id, false, cx);
        }
    }
    cx.global_mut::<Runs>().cancel_if_stopped(setup);
}

fn withdraw(account: &AccountId, id: EntryId, restarting: bool, cx: &mut App) {
    if let Some(game) = client::holding(account, cx) {
        let _ = game.update(cx, |client, _, cx| {
            client.withdraw_script(account, id, restarting, cx)
        });
    }
}

pub(crate) fn setup_activity<'a>(
    setups: &'a [Setup],
    cx: &App,
) -> impl Iterator<Item = (&'a Setup, usize, usize)> {
    setups.iter().map(move |setup| {
        let work = work_of(setup, cx);
        (setup, work.running.len(), work.waiting.len())
    })
}

pub(crate) fn setup_script_label(
    setup: &Setup,
    label: impl FnOnce(&Path) -> SharedString,
) -> Option<SharedString> {
    let default = setup.script.as_deref()?;
    let mut scripts = setup.members.iter().map(|member| {
        member
            .assignment
            .as_ref()
            .map_or(default, |a| a.script.as_path())
    });
    let first = scripts.next().unwrap_or(default);
    Some(if scripts.all(|script| script == first) {
        label(first)
    } else {
        "Multiple scripts".into()
    })
}

#[cfg(test)]
pub(super) fn setup_at_work(setup: &Setup, cx: &App) -> (usize, usize) {
    let (_, running, waiting) = setup_activity(std::slice::from_ref(setup), cx)
        .next()
        .unwrap();
    (running, waiting)
}

fn work_of(setup: &Setup, cx: &App) -> Stoppable {
    setup_run(setup.id(), cx)
        .map(|run| run.work(setup))
        .unwrap_or_default()
}

pub(crate) fn setup_done(setup: &Setup, cx: &App) -> HashSet<AccountId> {
    setup_run(setup.id(), cx)
        .map(|run| run.done(setup, &run.inputs))
        .unwrap_or_default()
}

pub(crate) fn saved_setups(cx: &App) -> Option<&[Setup]> {
    let manager = single_window::shown::<Manager>(cx)?.read(cx).ok()?;
    let accounts = manager.accounts.as_ref().ok()?;
    accounts.setup_ids_saved().then(|| accounts.setups())
}

pub(crate) fn open_manager_entity(cx: &mut App) -> Option<Entity<Manager>> {
    let handle = single_window::shown::<Manager>(cx)?;
    handle.update(cx, |_, _, cx| cx.entity()).ok()
}

fn setup_started(setup: SetupId, cx: &App) -> Option<Instant> {
    cx.try_global::<Runs>()?.started(setup)
}

fn setup_run(setup: SetupId, cx: &App) -> Option<&Run> {
    cx.try_global::<Runs>()?.run(setup)
}

pub(crate) fn join_saved_setup(setup: SetupId, cx: &App) -> Option<Starting> {
    cx.try_global::<Runs>()?.opening(setup)
}

fn home_of(setup: &Setup) -> Home {
    if setup.launch.new_window {
        Home::Setup {
            id: setup.id(),
            name: setup.name.clone().into(),
        }
    } else {
        Home::Shared
    }
}

impl Starting {
    pub(crate) fn matches(&self, work: &Work, cx: &App) -> bool {
        // Input reads can outlive the window opening and a subsequent launch.
        setup_run(work.setup, cx)
            .is_some_and(|run| run.latest_opening.ptr_eq(&Rc::downgrade(&self.attempt)))
            && self.attempt.len() == work.runs.len()
            && work.runs.iter().all(|member| {
                self.attempt
                    .get(&member.account.id())
                    .is_some_and(|(assignment, hash)| {
                        assignment == &member.assignment && *hash == member.hash
                    })
            })
    }

    pub(crate) fn join(self, attention: Attention, cx: &mut App) -> Reached {
        let Self { home, reached, .. } = self;
        if attention == Attention::Background {
            return reached;
        }
        cx.spawn(async move |cx| {
            let reached = reached.await;
            cx.update(|cx| {
                if let Some(game) = client::home_window(&home, cx) {
                    client::reveal(game, cx);
                }
            });
            reached
        })
        .shared()
    }
}

#[cfg(test)]
fn prepare_saved_setup(
    setup: &Setup,
    accounts: &Accounts,
    start: Start,
    conflicts: Conflicts,
    cx: &App,
) -> Result<Work, Unstartable> {
    let mut inputs = schedules::Resolved::new();
    for (_, assignment) in setup.assignments() {
        let values = script_inputs::values(&assignment.script, cx)
            .map_err(|_| Unstartable::InputsUnreadable)?;
        inputs.insert(
            assignment,
            schedules::ResolvedInputs {
                values,
                definition: None,
            },
        );
    }
    prepare_with_inputs(setup, accounts, start, &conflicts, inputs, cx)
}

pub(crate) fn prepare_with_inputs(
    setup: &Setup,
    accounts: &Accounts,
    start: Start,
    conflicts: &Conflicts,
    inputs: schedules::Resolved,
    cx: &App,
) -> Result<Work, Unstartable> {
    let script = setup.script.clone().ok_or(Unstartable::NoScript)?;
    let presences = presences_of(setup.members.iter().map(Member::id), cx);
    if !presences.is_empty() && presences.values().all(Presence::broken) {
        return Err(Unstartable::PlayersFailed);
    }
    let mut targets = HashMap::new();
    for member in &setup.members {
        let assignment = setup.assignment(member).ok_or(Unstartable::NoScript)?;
        if targets.insert(member.id(), assignment).is_some() {
            return Err(Unstartable::DuplicateMember);
        }
    }
    let current = inputs
        .iter()
        .map(|(assignment, values)| (assignment.clone(), run::Inputs::new(values)))
        .collect();
    let done = setup_run(setup.id(), cx)
        .map(|run| run.done(setup, &current))
        .unwrap_or_default();
    let plan = plan(setup, &presences, &done, start, |id| {
        current[&targets[id]].hash
    });
    let replaced = match conflicts {
        Conflicts::Leave => Vec::new(),
        Conflicts::Replace => accounts.named(&plan.conflicts),
        Conflicts::Ask | Conflicts::Confirmed(_) => {
            let replaced = accounts.named(&plan.conflicts);
            let jobs: Jobs = plan
                .conflicts
                .iter()
                .map(|id| (id.clone(), presences[id].live().unwrap().script.clone()))
                .collect();
            if !jobs.is_empty()
                && !matches!(conflicts, Conflicts::Confirmed(old) if confirmed_all(old, &jobs))
            {
                let names = replaced.into_iter().map(|account| account.name).collect();
                return Err(Unstartable::Conflicts(ConflictingJobs { names, jobs }));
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
            let assignment = targets
                .remove(&account.id())
                .ok_or(Unstartable::DuplicateMember)?;
            let hash = current[&assignment]
                .hash
                .ok_or(Unstartable::InputsUnreadable)?;
            let values = inputs[&assignment].values.clone();
            Ok(MemberStart {
                account,
                replace,
                assignment,
                hash,
                values,
            })
        })
        .collect::<Result<_, _>>()?;

    Ok(Work {
        setup: setup.id(),
        fresh: start == Start::Fresh,
        script,
        current,
        home: home_of(setup),
        grid: setup.launch.grid,
        runs,
    })
}

pub(crate) fn begin_saved_setup(work: Work, attention: Attention, cx: &mut App) -> Reached {
    let (run, previous) = Runs::watching(cx, &work.current).begin(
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
    let mut requests = HashMap::new();
    let mut queued = Vec::new();
    let mut reused = HashSet::new();
    let mut attempt = HashMap::with_capacity(runs.len());
    let mut targets = Vec::with_capacity(runs.len());
    for member in runs {
        let id = member.account.id();
        let script = member.assignment.script.clone();
        let prior = previous.as_ref().unwrap_or(run);
        if let Some(entry) = prior.reusable(&id, &script, member.hash) {
            reused.insert(entry);
        }
        attempt.insert(id.clone(), (member.assignment.clone(), member.hash));
        let (claim, old) = run.request(id.clone(), member.assignment, member.hash);
        if let Some(entry) = old {
            queued.push((id.clone(), entry));
        }
        requests.insert(id, (claim, member.replace, script, member.values));
        targets.push(member.account);
    }
    run.inputs.extend(current);
    run.retain_inputs();
    if let Some(previous) = previous {
        queued.extend(previous.into_queued());
    }
    queued.retain(|(account, id)| {
        if reused.contains(id) {
            return true;
        }
        withdraw(account, *id, requests.contains_key(account), cx);
        false
    });
    let acted = act_on(
        targets,
        Some(home.clone()),
        attention,
        move |cx| setup_started(setup, cx).is_some(),
        move |client, account, window, cx| {
            let id = account.id();
            let Some((claim, replace, script, values)) = requests.remove(&id) else {
                return;
            };
            if !claim.wanted() {
                return;
            }
            let request = JobRequest {
                claim: Some(claim),
                script,
                values,
                replace,
            };
            client.run_script(account, request, attention, window, cx);
            if grid
                && (attention == Attention::Front
                    || !client::was_shown(window.window_handle().window_id(), cx))
            {
                client.set_layout(Layout::Grid, window, cx);
            }
        },
        cx,
    );
    for (account, id) in queued {
        if setup_run(setup, cx).and_then(|run| run.queued(&account)) != Some(id) {
            withdraw(&account, id, false, cx);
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
            cx.update(|cx| cx.global_mut::<Runs>().land(setup, &opening));
            reached
        })
        .shared();
    let starting = Starting {
        home,
        attempt,
        reached: reached.clone(),
    };
    cx.global_mut::<Runs>().open(setup, starting);
    reached
}

fn act_on(
    targets: Vec<Account>,
    home: Option<Home>,
    attention: Attention,
    wanted: impl Fn(&App) -> bool + 'static,
    mut act: impl FnMut(&mut Client, &Account, &mut Window, &mut Context<Client>) + 'static,
    cx: &mut App,
) -> Task<bool> {
    if attention == Attention::Front
        && let Some(game) = home.as_ref().and_then(|home| client::home_window(home, cx))
    {
        client::reveal(game, cx);
    }
    let mut reached = true;
    let mut waiting = Vec::new();
    for account in targets {
        let game =
            client::holding(&account.id(), cx).or_else(|| client::home_window(home.as_ref()?, cx));
        match game {
            Some(game) => reached &= act_in(game, &account, attention, &mut act, cx),
            None => waiting.push(account),
        }
    }
    let Some(home) = home.filter(|_| !waiting.is_empty()) else {
        return Task::ready(reached);
    };
    let own = home.setup().is_some();
    let opening = client::open(home, false, attention, cx);
    cx.spawn(async move |cx| {
        let Some(opened) = opening.await else {
            return false;
        };
        cx.update(|cx| {
            if !wanted(cx) {
                if own {
                    client::close(opened, cx);
                }
                return reached;
            }
            waiting.iter().fold(reached, |reached, account| {
                let game = client::holding(&account.id(), cx).unwrap_or(opened);
                act_in(game, account, attention, &mut act, cx) && reached
            })
        })
    })
}

fn act_in(
    game: WindowHandle<Client>,
    account: &Account,
    attention: Attention,
    act: &mut impl FnMut(&mut Client, &Account, &mut Window, &mut Context<Client>),
    cx: &mut App,
) -> bool {
    if attention == Attention::Front {
        client::reveal(game, cx);
    }
    game.update(cx, |client, window, cx| act(client, account, window, cx))
        .inspect_err(|error| tracing::error!(%error, "couldn't open the client"))
        .is_ok()
}

pub(crate) fn stop_accounts(accounts: &[AccountId], cx: &mut App) {
    for account in accounts {
        if let Some(game) = client::holding(account, cx) {
            let _ = game.update(cx, |client, _, cx| client.stop_script(account, cx));
        }
    }
}

fn presences_of(
    accounts: impl IntoIterator<Item = AccountId>,
    cx: &App,
) -> HashMap<AccountId, Presence> {
    #[cfg(test)]
    if let Some(fake) = cx.try_global::<Fake>() {
        return accounts
            .into_iter()
            .map(|account| {
                let presence = fake
                    .presences
                    .get(&account)
                    .cloned()
                    .unwrap_or(Presence::Closed(None));
                (account, presence)
            })
            .collect();
    }
    client::presences_across(&games(cx), accounts, cx)
}

fn last_entry(presence: &Presence) -> Option<&Path> {
    match presence {
        Presence::Open(summary) => {
            let shown = summary.script.shown.as_ref()?;
            Some(&shown.entry)
        }
        Presence::Closed(Some(script)) => Some(&script.shown.entry),
        _ => None,
    }
}

fn shared<T: Clone + PartialEq>(
    accounts: &[Account],
    field: impl Fn(&Account) -> &Option<T>,
) -> Option<Option<T>> {
    let first = field(accounts.first()?);
    accounts
        .iter()
        .all(|account| field(account) == first)
        .then(|| first.clone())
}

fn input(
    text: String,
    build: impl FnOnce(&mut Context<Input>) -> Input,
    cx: &mut Context<Manager>,
) -> Entity<Input> {
    cx.new(|cx| {
        let mut input = build(cx).max_length(MAX_FIELD);
        input.set_text(text, cx);
        input
    })
}

fn common_script(scripts: &[PathBuf]) -> Option<PathBuf> {
    let mut counts: HashMap<&PathBuf, usize> = HashMap::new();
    for script in scripts {
        *counts.entry(script).or_default() += 1;
    }
    scripts
        .iter()
        .fold(None, |best: Option<&PathBuf>, script| match best {
            Some(best) if counts[best] >= counts[script] => Some(best),
            _ => Some(script),
        })
        .cloned()
}

fn join_names(names: &[String]) -> String {
    match names {
        [] => String::new(),
        [one] => one.clone(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

fn plural(count: usize, word: &str) -> String {
    match count {
        1 => format!("1 {word}"),
        count => format!("{count} {word}s"),
    }
}

impl Manager {
    fn new(path: PathBuf, device: HeaderValue, cx: &mut Context<Self>) -> Self {
        cx.observe_global::<crate::updates::Updates>(|_, cx| cx.notify())
            .detach();
        cx.observe_global::<ScriptCatalog>(|_, cx| cx.notify())
            .detach();
        cx.observe_global::<script_inputs::ScriptInputStore>(|_, cx| cx.notify())
            .detach();
        cx.observe_global::<Runs>(|_, cx| cx.notify()).detach();
        cx.observe_global::<schedules::Scheduler>(|_, cx| cx.notify())
            .detach();
        let focus = cx.focus_handle();
        let search = cx.new(|cx| {
            Input::new("Filter accounts", cx)
                .placeholder("Filter accounts")
                .search()
                .small()
        });
        let manager = cx.weak_entity();
        let closed = manager.clone();
        let subscriptions = [
            cx.on_window_closed(move |cx, _| {
                closed.update(cx, |_, cx| cx.notify()).ok();
            }),
            cx.observe_new(move |_: &mut Client, _, cx| {
                let client = cx.entity();
                manager
                    .update(cx, |manager, cx| manager.watch(&client, cx))
                    .ok();
            }),
            cx.subscribe(&search, |this, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Changed) {
                    this.checked.clear();
                    cx.notify();
                }
            }),
        ];
        cx.default_global::<Runs>();
        let watching = client::clients(cx)
            .iter()
            .map(|client| (client.entity_id(), watch(client, cx)))
            .collect();
        Self {
            dotnet: None,
            accounts: load(path),
            device,
            servers: Servers {
                list: Vec::new(),
                check: Check::Idle,
            },
            view: View::All,
            filter: None,
            editing: None,
            checked: HashSet::new(),
            cursor: None,
            columns: 1,
            recent: Vec::new(),
            checking: HashMap::new(),
            form: None,
            schedule: None,
            confirm: None,
            notice: None,
            search,
            grid_scroll: ScrollHandle::new(),
            focus,
            clock: None,
            watching,
            _subscriptions: subscriptions,
        }
    }

    fn watch(&mut self, client: &Entity<Client>, cx: &mut Context<Self>) {
        let live: HashSet<EntityId> = client::clients(cx).iter().map(Entity::entity_id).collect();
        self.watching.retain(|id, _| live.contains(id));
        self.watching.insert(client.entity_id(), watch(client, cx));
        cx.notify();
    }

    fn check_servers(&mut self, cx: &mut Context<Self>) {
        if !self.servers.ready() {
            return;
        }
        self.servers.check = Check::Running;
        let device = self.device.clone();
        let checked = cx.background_spawn(async move { net::servers(device) });
        cx.spawn(async move |this, cx| {
            let checked = checked.await;
            let updated = this.update(cx, |this, cx| {
                match checked {
                    Ok(list) => {
                        this.servers.list = list;
                        this.servers.check = Check::Done(Instant::now());
                    }
                    Err(error) => {
                        tracing::warn!(error = format!("{error:#}"), "couldn't check the servers");
                        this.servers.check = Check::Failed(Instant::now());
                    }
                }
                cx.notify();
            });
            if updated.is_ok() {
                cx.background_executor().timer(SERVERS_RECHECK_AFTER).await;
                let _ = this.update(cx, |_, cx| cx.notify());
            }
        })
        .detach();
        cx.notify();
    }

    fn check_stale_servers(&mut self, cx: &mut Context<Self>) {
        if self.servers.stale() {
            self.check_servers(cx);
        }
    }

    fn reload_accounts(&mut self, cx: &mut Context<Self>) {
        if let Err(unloaded) = &self.accounts {
            self.accounts = load(unloaded.path.clone());
            cx.notify();
        }
    }

    fn account_list(&self) -> &[Account] {
        self.accounts
            .as_ref()
            .map(Accounts::list)
            .unwrap_or_default()
    }

    fn setups(&self) -> Vec<Setup> {
        self.accounts
            .as_ref()
            .map(|accounts| accounts.setups().to_vec())
            .unwrap_or_default()
    }

    fn setup_by(&self, id: SetupId) -> Option<&Setup> {
        self.accounts.as_ref().ok()?.setup(id)
    }

    fn setup(&self) -> Option<&Setup> {
        let View::Setup(id) = self.view else {
            return None;
        };
        self.setup_by(id)
    }

    fn members(&self, setup: &Setup) -> Vec<Account> {
        let Ok(accounts) = &self.accounts else {
            return Vec::new();
        };
        setup
            .members
            .iter()
            .filter_map(|member| accounts.get(&member.id()).cloned())
            .collect()
    }

    fn view_accounts(&self) -> Vec<Account> {
        match self.setup() {
            Some(setup) => self.members(setup),
            None => self.account_list().to_vec(),
        }
    }

    fn presences(&self, cx: &App) -> HashMap<AccountId, Presence> {
        presences_of(self.account_list().iter().map(Account::id), cx)
    }

    fn checked_accounts(&self) -> Vec<Account> {
        self.account_list()
            .iter()
            .filter(|account| self.checked.contains(&account.id()))
            .cloned()
            .collect()
    }

    fn named(&self, ids: &[AccountId]) -> Vec<Account> {
        self.accounts
            .as_ref()
            .map(|accounts| accounts.named(ids))
            .unwrap_or_default()
    }

    fn act(
        &mut self,
        targets: Vec<Account>,
        home: Option<Home>,
        attention: Attention,
        cx: &mut Context<Self>,
        act: impl Fn(&mut Client, &Account, &mut Window, &mut Context<Client>) + 'static,
    ) {
        let acted = act_on(targets, home, attention, |_| true, act, cx);
        self.report(acted, cx);
    }

    fn report(&mut self, acted: impl Future<Output = bool> + 'static, cx: &mut Context<Self>) {
        self.settle(Topic::Actions);
        cx.notify();
        cx.spawn(async move |this, cx| {
            if acted.await {
                return Ok(());
            }
            this.update(cx, |this, cx| {
                this.warn(Topic::Actions, UNAVAILABLE);
                cx.notify();
            })
        })
        .detach();
    }

    fn warn(&mut self, topic: Topic, text: impl Into<SharedString>) {
        self.notice = Some(Notice {
            topic,
            text: text.into(),
        });
    }

    fn settle(&mut self, topic: Topic) {
        if self
            .notice
            .as_ref()
            .is_some_and(|notice| notice.topic == topic)
        {
            self.notice = None;
        }
    }

    fn launch(&mut self, targets: Vec<Account>, cx: &mut Context<Self>) {
        self.act(
            targets,
            Some(Home::Shared),
            Attention::Front,
            cx,
            |client, account, window, cx| client.launch(account, Attention::Front, window, cx),
        );
    }

    fn remember(&mut self, script: &Path, cx: &mut Context<Self>) {
        self.recent.retain(|recent| recent != script);
        self.recent.insert(0, script.to_path_buf());
        crate::settings::show_recent_script(script, cx);
    }

    fn run(&mut self, targets: Vec<Account>, script: PathBuf, cx: &mut Context<Self>) {
        let mut targets: Vec<_> = targets.iter().map(Account::id).collect();
        let Ok(saved) = script_inputs::values(&script, cx) else {
            for id in &targets {
                self.checking.remove(id);
            }
            return self.run_now(targets, script, None, HashMap::new(), cx);
        };
        let check = Rc::new(());
        for id in &targets {
            self.checking.insert(id.clone(), check.clone());
        }
        let read = super::read_inputs_for_start(script.clone(), cx);
        cx.spawn(async move |this, cx| {
            let read = read.await;
            let _ = this.update(cx, |this, cx| {
                targets.retain(|id| {
                    this.checking
                        .get(id)
                        .is_some_and(|pending| Rc::ptr_eq(pending, &check))
                });
                for id in &targets {
                    this.checking.remove(id);
                }
                if targets.is_empty() {
                    return;
                }
                let values = match read {
                    Err(super::InputError::DotnetUnavailable(error)) => {
                        return this.runtime_failed(error, cx);
                    }
                    Ok(Declared {
                        inputs: Ok(Some(definition)),
                        ..
                    }) => definition.resolve(&saved).unwrap_or(saved),
                    _ => saved,
                };
                this.run_now(targets, script, Some(values), HashMap::new(), cx);
            });
        })
        .detach();
    }

    fn run_now(
        &mut self,
        targets: Vec<AccountId>,
        script: PathBuf,
        values: Option<Values>,
        confirmed: Jobs,
        cx: &mut Context<Self>,
    ) {
        let hash = values.as_ref().map(input_hash);
        let presences = presences_of(targets.iter().cloned(), cx);
        let mut runs = Vec::new();
        let mut logins = Vec::new();
        let mut replacing = HashMap::new();
        let mut conflicts = Vec::new();
        for account in self.named(&targets) {
            let id = account.id();
            let presence = &presences[&id];
            if presence.broken() {
                continue;
            }
            match reach_with_inputs(presence, &script, hash) {
                Reach::Start => runs.push(account),
                Reach::Replace(kept, job) => {
                    let running = script_catalog::name(kept, cx);
                    let label = if kept == script {
                        format!("{running} with different inputs")
                    } else {
                        running.into()
                    };
                    conflicts.push((account.name.clone(), label));
                    replacing.insert(id, job.clone());
                    runs.push(account);
                }
                Reach::LogIn => logins.push(account),
                Reach::Leave => {}
            }
        }
        if runs.is_empty() {
            self.remember(&script, cx);
            return self.launch(logins, cx);
        }
        let Some(values) = values else {
            return self.refuse(INPUTS_UNREADABLE, cx);
        };
        if !confirmed_all(&confirmed, &replacing) {
            let targets = runs.iter().chain(&logins).map(Account::id).collect();
            return self.ask(
                Ask::Run {
                    targets,
                    script,
                    values,
                    replacing,
                    conflicts,
                },
                cx,
            );
        }
        self.remember(&script, cx);
        let logins_only: HashSet<_> = logins.iter().map(Account::id).collect();
        self.act(
            runs.into_iter().chain(logins).collect(),
            Some(Home::Shared),
            Attention::Front,
            cx,
            move |client, account, window, cx| {
                let id = account.id();
                if logins_only.contains(&id) {
                    client.launch(account, Attention::Front, window, cx);
                } else {
                    let request = JobRequest {
                        claim: None,
                        script: script.clone(),
                        values: values.clone(),
                        // Run ahead of an idle tab's queue. A tab that only opened
                        // since the conflict check may already be doing newer work.
                        replace: presences[&id].opened(),
                    };
                    client.run_script(account, request, Attention::Front, window, cx);
                }
            },
        );
    }

    fn run_chosen(&mut self, targets: Vec<Account>, window: &Window, cx: &mut Context<Self>) {
        let chosen = file_panel::open(file_panel::Pick::File, "Choose", window, cx);
        cx.spawn(async move |this, cx| {
            let Some(script) = chosen.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| this.run(targets, script, cx));
        })
        .detach();
    }

    fn stop(&mut self, targets: Vec<Account>, cx: &mut Context<Self>) {
        let presences = self.presences(cx);
        let found = stoppable(
            targets
                .iter()
                .filter_map(|account| Some((account.id(), presences.get(&account.id())?))),
        );
        self.ask_stop(found, None, &presences, cx);
    }

    fn stop_setup(&mut self, cx: &mut Context<Self>) {
        let Some(setup) = self.setup().cloned() else {
            return;
        };
        let presences = self.presences(cx);
        let found = work_of(&setup, cx);
        self.ask_stop(found, Some(&setup), &presences, cx);
    }

    fn ask_stop(
        &mut self,
        found: Stoppable,
        setup: Option<&Setup>,
        presences: &HashMap<AccountId, Presence>,
        cx: &mut Context<Self>,
    ) {
        if found.is_empty() {
            return;
        }
        let targets = found.all();
        let names: Vec<String> = self
            .named(&targets)
            .into_iter()
            .map(|account| account.name)
            .collect();
        let scripts: HashSet<&Path> = targets
            .iter()
            .filter_map(|id| {
                let presence = presences.get(id)?;
                presence.running().or_else(|| presence.queued())
            })
            .collect();
        let script = (scripts.len() == 1)
            .then(|| {
                scripts
                    .iter()
                    .next()
                    .map(|script| script_catalog::name(script, cx))
            })
            .flatten();
        let one = (names.len() == 1).then(|| names[0].clone());
        let title = match (setup, &one, &script) {
            (Some(setup), _, _) => format!("Stop {}?", setup.name),
            (None, Some(name), Some(script)) => format!("Stop {script} on {name}?"),
            (None, None, Some(script)) => format!("Stop {script} on {} accounts?", names.len()),
            (None, _, None) => format!("Stop {}?", plural(targets.len(), "script")),
        };
        let mut description = String::new();
        if setup.is_some() {
            let (running, waiting) = (found.running.len(), found.waiting.len());
            description.push_str(&match (running, waiting) {
                (0, waiting) => {
                    format!(
                        "This setup has {} waiting to start. ",
                        plural(waiting, "script")
                    )
                }
                (running, 0) => format!("This setup has {}. ", plural(running, "running script")),
                (running, waiting) => format!(
                    "This setup has {} and {waiting} waiting to start. ",
                    plural(running, "running script")
                ),
            });
            description.push_str("Shared scripts continue for other setups. ");
        }
        description.push_str(&match &one {
            Some(name) => format!("{name} stays logged in."),
            None => "The accounts stay logged in.".to_owned(),
        });
        let targets = match setup {
            Some(setup) => {
                let Some(run) = setup_run(setup.id(), cx) else {
                    return;
                };
                Stop::Setup(setup.id(), run.targets(targets))
            }
            None => Stop::Accounts(targets),
        };
        self.ask(
            Ask::Stop {
                targets,
                title,
                description,
                many: one.is_none(),
            },
            cx,
        );
    }

    fn stop_now(&mut self, targets: Stop, cx: &mut Context<Self>) {
        match targets {
            Stop::Accounts(accounts) => stop_accounts(&accounts, cx),
            Stop::Setup(setup, requests) => stop_requests(setup, requests, cx),
        }
        self.settle(Topic::Actions);
        cx.notify();
    }

    fn close(&mut self, targets: Vec<Account>, cx: &mut Context<Self>) {
        let presences = self.presences(cx);
        let running = targets
            .iter()
            .filter(|account| presences.get(&account.id()).is_some_and(Presence::mid_run))
            .count();
        if running == 0 || !crate::settings::confirm_close(cx) {
            self.close_now(targets, cx);
        } else {
            self.ask(Ask::Close { targets, running }, cx);
        }
    }

    fn close_now(&mut self, targets: Vec<Account>, cx: &mut Context<Self>) {
        for account in &targets {
            self.checking.remove(&account.id());
        }
        self.act(
            targets,
            None,
            Attention::Background,
            cx,
            |client, account, window, cx| client.close_account(&account.id(), window, cx),
        );
    }

    fn show_account(&mut self, account: Account, cx: &mut Context<Self>) {
        self.act(
            vec![account],
            None,
            Attention::Front,
            cx,
            |client, account, window, cx| client.show_account(&account.id(), window, cx),
        );
    }

    fn open_account(&mut self, account: Account, cx: &mut Context<Self>) {
        let open = self
            .presences(cx)
            .get(&account.id())
            .is_some_and(Presence::opened);
        if open {
            self.show_account(account, cx);
        } else {
            self.launch(vec![account], cx);
        }
    }

    fn restart(&mut self, account: &Account, cx: &mut Context<Self>) {
        let id = account.id();
        if let Some(game) = client::holding(&id, cx) {
            game.update(cx, |client, _, cx| client.retry_script(&id, cx))
                .ok();
        }
    }

    fn recent_scripts(&self, cx: &App) -> Vec<PathBuf> {
        let from_setups = self.setups().into_iter().flat_map(|setup| {
            setup.script.into_iter().chain(
                setup
                    .members
                    .into_iter()
                    .filter_map(|m| Some(m.assignment?.script)),
            )
        });
        let hidden = crate::settings::hidden_recent_scripts(cx);
        let mut scripts: Vec<PathBuf> = Vec::new();
        for script in self
            .recent
            .iter()
            .cloned()
            .chain(
                games(cx)
                    .iter()
                    .flat_map(|client| client.loaded_scripts(cx)),
            )
            .chain(from_setups)
        {
            if !scripts.contains(&script) && !hidden.contains(&script) {
                scripts.push(script);
            }
        }
        scripts.truncate(RECENT_LIMIT);
        scripts
    }

    fn toggle(&mut self, id: AccountId, cx: &mut Context<Self>) {
        if !self.checked.remove(&id) {
            self.checked.insert(id.clone());
            self.check_stale_servers(cx);
        }
        self.cursor = Some(id);
        cx.notify();
    }

    fn set_filter(&mut self, filter: Option<Filter>, cx: &mut Context<Self>) {
        if self.filter == filter {
            return;
        }
        self.filter = filter;
        self.checked.clear();
        cx.notify();
    }

    fn set_view(&mut self, view: View, window: &mut Window, cx: &mut Context<Self>) {
        if self.view != view {
            self.finish_edit(window, cx);
            self.view = view;
            self.filter = None;
            self.checked.clear();
            self.cursor = None;
        }
        cx.notify();
    }

    fn shown(&self, cx: &App) -> Vec<Account> {
        let accounts = self.view_accounts();
        let presences = self.presences(cx);
        let done = self
            .setup()
            .map(|setup| setup_done(setup, cx))
            .unwrap_or_default();
        let query = self.search.read(cx).text().to_owned();
        let now = Instant::now();
        accounts
            .into_iter()
            .filter(|account| {
                let id = account.id();
                let card =
                    super::account_card::card(account, &presences[&id], done.contains(&id), now);
                self.filter.is_none_or(|filter| filter.admits(card.status))
                    && card.matches(account, &query)
            })
            .collect()
    }

    fn select_shown(&mut self, cx: &mut Context<Self>) {
        self.checked = self.shown(cx).iter().map(Account::id).collect();
        self.check_stale_servers(cx);
        cx.notify();
    }

    fn clear_selection(&mut self, cx: &mut Context<Self>) {
        self.checked.clear();
        cx.notify();
    }

    fn key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if !self.focus.is_focused(window) || self.dialog_open() {
            return;
        }
        let modifiers = event.keystroke.modifiers;
        if let Some(editing) = &self.editing {
            let setup = editing.setup;
            if !modifiers.platform && !modifiers.control {
                self.reorder_key(setup, event, modifiers.alt, cx);
            }
            return;
        }
        if modifiers.platform || modifiers.control || modifiers.alt {
            return;
        }
        let shown = self.shown(cx);
        if shown.is_empty() {
            return;
        }
        let at = self
            .cursor
            .as_ref()
            .and_then(|cursor| shown.iter().position(|account| &account.id() == cursor));
        let columns = self.columns.max(1);
        let last = shown.len() - 1;
        let moved = match (event.keystroke.key.as_str(), at) {
            ("left" | "right" | "up" | "down", None) => Some(0),
            ("left", Some(at)) => Some(at.saturating_sub(1)),
            ("right", Some(at)) => Some((at + 1).min(last)),
            ("up", Some(at)) => Some(at.saturating_sub(columns)),
            ("down", Some(at)) => Some((at + columns).min(last)),
            ("space", Some(at)) => {
                self.toggle(shown[at].id(), cx);
                cx.stop_propagation();
                return;
            }
            ("enter", Some(at)) => {
                self.open_account(shown[at].clone(), cx);
                cx.stop_propagation();
                return;
            }
            _ => None,
        };
        if let Some(index) = moved {
            self.grid_scroll.scroll_to_item(index);
            let id = shown[index].id();
            if modifiers.shift {
                self.checked.insert(id.clone());
            }
            self.cursor = Some(id);
            cx.stop_propagation();
            cx.notify();
        }
    }

    fn reorder_key(
        &mut self,
        id: SetupId,
        event: &KeyDownEvent,
        alt: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(setup) = self.setup_by(id) else {
            return;
        };
        let ids: Vec<AccountId> = self.members(setup).iter().map(Account::id).collect();
        if ids.is_empty() {
            return;
        }
        let at = self
            .cursor
            .as_ref()
            .and_then(|cursor| ids.iter().position(|id| id == cursor));
        let columns = self.columns.max(1);
        let last = ids.len() - 1;
        let to = match (event.keystroke.key.as_str(), at) {
            ("left" | "right" | "up" | "down", None) => {
                self.cursor = Some(ids[0].clone());
                self.grid_scroll.scroll_to_item(0);
                cx.stop_propagation();
                cx.notify();
                return;
            }
            ("left", Some(at)) => at.saturating_sub(1),
            ("right", Some(at)) => (at + 1).min(last),
            ("up", Some(at)) => at.saturating_sub(columns),
            ("down", Some(at)) => (at + columns).min(last),
            _ => return,
        };
        let Some(at) = at else {
            return;
        };
        if alt {
            self.move_member(id, at, to, cx);
        } else {
            self.cursor = Some(ids[to].clone());
        }
        self.grid_scroll.scroll_to_item(to);
        cx.stop_propagation();
        cx.notify();
    }

    fn dialog_open(&self) -> bool {
        self.form.as_ref().is_some_and(|form| form.open)
            || self.schedule.as_ref().is_some_and(|form| form.open)
            || self.confirm.as_ref().is_some_and(|confirm| confirm.open)
    }

    fn ask(&mut self, ask: Ask, cx: &mut Context<Self>) {
        self.confirm = Some(Confirming { open: true, ask });
        cx.notify();
    }

    fn dismiss(&mut self, cx: &mut Context<Self>) {
        if let Some(confirm) = &mut self.confirm {
            confirm.open = false;
            cx.notify();
        }
    }

    fn confirm(&mut self, choice: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(confirm) = self.confirm.as_mut().filter(|confirm| confirm.open) else {
            return;
        };
        confirm.open = false;
        match confirm.ask.clone() {
            Ask::ChangeScript {
                setup,
                member,
                script,
            } => self.apply_script(setup, member, script, cx),
            Ask::Start {
                setup,
                start,
                with,
                conflicts,
                ..
            } => {
                let conflicts = if choice {
                    Conflicts::Confirmed(conflicts.jobs)
                } else {
                    Conflicts::Leave
                };
                self.start_setup(setup, start, conflicts, with, cx)
            }
            Ask::Run {
                targets,
                script,
                values,
                replacing,
                ..
            } => self.run_now(targets, script, Some(values), replacing, cx),
            Ask::Stop { targets, .. } => self.stop_now(targets, cx),
            Ask::Close { targets, .. } => self.close_now(targets, cx),
            Ask::Delete { setup, .. } => self.delete_setup(setup, window, cx),
            Ask::Remove { account } => self.remove(&account.id(), cx),
        }
        cx.notify();
    }

    fn primary_start(setup: &Setup, done: usize) -> Option<Start> {
        setup.script.as_ref()?;
        let complete = done > 0 && done == setup.members.len();
        Some(if complete {
            Start::Fresh
        } else {
            Start::Continue
        })
    }

    fn start_current(&mut self, cx: &mut Context<Self>) {
        let Some(setup) = self.setup().cloned() else {
            return;
        };
        if self.editing.is_some() {
            return;
        }
        if let Some(start) = Self::primary_start(&setup, setup_done(&setup, cx).len()) {
            self.start_setup(setup.id(), start, Conflicts::Ask, None, cx);
        }
    }

    fn start_with(&mut self, id: SetupId, script: PathBuf, cx: &mut Context<Self>) {
        self.start_setup(id, Start::Fresh, Conflicts::Ask, Some(script), cx);
    }

    fn start_setup(
        &mut self,
        id: SetupId,
        start: Start,
        conflicts: Conflicts,
        with: Option<PathBuf>,
        cx: &mut Context<Self>,
    ) {
        let Ok(accounts) = &self.accounts else {
            return;
        };
        let accounts = accounts.path().to_path_buf();
        let manager = cx.weak_entity();
        let script = with.clone().map(|script| Chosen {
            script: script.clone(),
            keep: Box::new(move |saved, cx| {
                manager
                    .update(cx, |manager, cx| {
                        manager.remember(&script, cx);
                        let Ok(accounts) = &mut manager.accounts else {
                            return false;
                        };
                        let result = accounts.save_chosen_script(saved, id, script);
                        manager.report_setup_edit(result, cx)
                    })
                    .unwrap_or(false)
            }),
        });
        cx.spawn(async move |this, cx| {
            let request = Request {
                setup: SavedSetup::Id(id),
                start,
                conflicts,
                attention: Attention::Front,
                script,
            };
            let started = schedules::start_as_saved(&accounts, request, |_| true, cx).await;
            this.update(cx, |this, cx| match started {
                Ok(acted) => this.report(acted, cx),
                Err(Unstarted::Conflicts(conflicts)) => {
                    let Some(name) = this.setup_by(id).map(|setup| setup.name.clone()) else {
                        return;
                    };
                    this.ask(
                        Ask::Start {
                            setup: id,
                            name,
                            start,
                            with,
                            conflicts,
                        },
                        cx,
                    );
                }
                Err(Unstarted::InputsUnreadable(message)) => {
                    this.refuse(message.unwrap_or_else(|| INPUTS_UNREADABLE.into()), cx)
                }
                Err(Unstarted::Unreadable) => this.refuse(SETUPS_UNREADABLE, cx),
                Err(Unstarted::Gone) => this.refuse(SETUP_GONE, cx),
                Err(Unstarted::DotnetUnavailable(error)) => this.runtime_failed(error, cx),
                Err(Unstarted::ScriptBroken(message)) => {
                    this.refuse(message.unwrap_or_else(|| SCRIPT_BROKEN.into()), cx)
                }
                Err(Unstarted::NeedsInputs(message)) => {
                    this.refuse(message.unwrap_or_else(|| INPUTS_UNREADY.into()), cx)
                }
                Err(Unstarted::NoScript) => this.refuse(NO_SCRIPT, cx),
                Err(Unstarted::PlayersFailed) => this.refuse(
                    "Every player in this setup stopped. Reopen the affected tabs and try again.",
                    cx,
                ),
                Err(Unstarted::Withdrawn) => {}
            })
        })
        .detach();
    }

    fn runtime_failed(&mut self, error: RuntimeFailure, cx: &mut Context<Self>) {
        if self.dotnet.is_none() || matches!(error, RuntimeFailure::Runner(_)) {
            self.refuse(error.into_message(), cx);
        } else if crate::packages::dotnet::progress().is_some_and(|progress| {
            !matches!(
                *progress.borrow(),
                crate::packages::dotnet::RuntimeState::Failed(_)
            )
        }) {
            self.refuse(
                "The launch stopped before .NET was ready. Try starting again.",
                cx,
            );
        }
    }

    fn refuse(&mut self, text: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.warn(Topic::Actions, text);
        cx.notify();
    }

    fn edit(&mut self, account: Option<&Account>, cx: &mut Context<Self>) {
        let draft = account.map(Draft::of).unwrap_or_default();
        let placeholder = draft.username.trim().to_owned();
        let name = input(
            draft.name,
            |cx| Input::new("Display name", cx).placeholder(placeholder),
            cx,
        );
        let username = input(draft.username, |cx| Input::new("Username", cx), cx);
        let password = input(
            draft.password,
            |cx| Input::new("Password", cx).password(),
            cx,
        );
        let inputs =
            [&name, &username, &password].map(|input| cx.subscribe(input, Self::input_event));
        self.form = Some(Form {
            open: true,
            editing: account.map(Account::id),
            name,
            username,
            password,
            server: draft.server,
            error: None,
            _inputs: inputs,
        });
        self.check_stale_servers(cx);
        cx.notify();
    }

    fn input_event(&mut self, input: Entity<Input>, event: &InputEvent, cx: &mut Context<Self>) {
        match event {
            InputEvent::Submitted => self.save(cx),
            InputEvent::Changed => {
                let Some(form) = &mut self.form else {
                    return;
                };
                if input == form.username {
                    let username = form.username.read(cx).text().trim().to_owned();
                    form.name
                        .update(cx, |name, cx| name.set_placeholder(username, cx));
                }
                if form.error.take().is_some() {
                    cx.notify();
                }
            }
        }
    }

    fn close_form(&mut self, cx: &mut Context<Self>) {
        if let Some(form) = &mut self.form {
            form.open = false;
            cx.notify();
        }
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        let (Some(form), Ok(accounts)) = (&mut self.form, &mut self.accounts) else {
            return;
        };
        let draft = form.draft(cx);
        let renamed = form
            .editing
            .as_ref()
            .filter(|editing| **editing != AccountId::of(draft.username.trim()));
        if let Some(blocked) = renamed.and_then(|old| busy(old, "changing its username", cx)) {
            form.error = Some(Problem::Username(blocked.into()));
            cx.notify();
            return;
        }
        match accounts.save(form.editing.as_ref(), draft) {
            Ok(id) => {
                if let Some(old) = renamed {
                    account_settings::rename(old, &id, cx);
                }
                if let Some(old) = &form.editing
                    && self.checked.remove(old)
                {
                    self.checked.insert(id);
                }
                form.open = false;
                self.settle(Topic::Edits);
            }
            Err(error) => {
                let message = SharedString::from(error.to_string());
                form.error = Some(match error {
                    SaveError::Invalid(Invalid::NoUsername | Invalid::Taken(_)) => {
                        Problem::Username(message)
                    }
                    SaveError::Invalid(Invalid::NoPassword) => Problem::Password(message),
                    SaveError::Io(_) => Problem::Other(message),
                });
            }
        }
        cx.notify();
    }

    fn remove(&mut self, id: &AccountId, cx: &mut Context<Self>) {
        self.settle(Topic::Actions);
        let Ok(accounts) = &mut self.accounts else {
            return;
        };
        if let Some(blocked) = busy(id, "removing it", cx) {
            self.warn(Topic::Actions, blocked);
            cx.notify();
            return;
        }
        match accounts.remove(id) {
            Ok(()) => {
                self.settle(Topic::Edits);
                account_settings::forget(id, cx);
                self.checked.remove(id);
                if let Some(form) = &mut self.form
                    && form.editing.as_ref() == Some(id)
                {
                    form.open = false;
                }
            }
            Err(error) => self.warn(Topic::Edits, format!("couldn't save the accounts: {error}")),
        }
        cx.notify();
    }

    fn set_servers(
        &mut self,
        ids: HashSet<AccountId>,
        server: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let Ok(accounts) = &mut self.accounts else {
            return;
        };
        match accounts.change(
            &ids,
            Change {
                server: Some(server),
            },
        ) {
            Ok(()) => self.settle(Topic::Edits),
            Err(error) => self.warn(Topic::Edits, format!("couldn't save the accounts: {error}")),
        }
        cx.notify();
    }

    fn new_setup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.create_setup(None, Vec::new(), window, cx);
    }

    fn new_setup_from(
        &mut self,
        targets: Vec<Account>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let presences = self.presences(cx);
        let scripts: Vec<PathBuf> = targets
            .iter()
            .filter_map(|account| last_entry(presences.get(&account.id())?))
            .map(Path::to_path_buf)
            .collect();
        let members = targets
            .into_iter()
            .map(|account| Member {
                assignment: None,
                username: account.username,
            })
            .collect();
        self.create_setup(common_script(&scripts), members, window, cx);
    }

    fn create_setup(
        &mut self,
        script: Option<PathBuf>,
        members: Vec<Member>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Ok(accounts) = &mut self.accounts else {
            return;
        };
        match accounts.create_setup(script, members) {
            Ok(id) => {
                self.settle(Topic::Edits);
                self.edit_setup(id, window, cx);
            }
            Err(error) => self.warn(Topic::Edits, format!("couldn't save the setups: {error}")),
        }
        cx.notify();
    }

    fn edit_setup(&mut self, id: SetupId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(name) = self.setup_by(id).map(|setup| setup.name.clone()) else {
            return;
        };
        self.set_view(View::Setup(id), window, cx);
        let input = input(name, |cx| Input::new("Setup name", cx).small(), cx);
        let subscriptions = [cx.subscribe_in(
            &input,
            window,
            |this, _, event: &InputEvent, window, cx| match event {
                InputEvent::Submitted => this.finish_edit(window, cx),
                InputEvent::Changed => {
                    if let Some(editing) = &mut this.editing
                        && editing.error.take().is_some()
                    {
                        cx.notify();
                    }
                }
            },
        )];
        let focus = input.focus_handle(cx);
        window.focus(&focus, cx);
        self.editing = Some(Editing {
            setup: id,
            name: input,
            error: None,
            _subscriptions: subscriptions,
        });
        self.checked.clear();
        self.cursor = None;
        cx.notify();
    }

    fn finish_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(editing), Ok(accounts)) = (&mut self.editing, &mut self.accounts) else {
            return;
        };
        let name = editing.name.read(cx).text().trim().to_owned();
        let renamed = accounts
            .setup(editing.setup)
            .is_some_and(|setup| setup.name != name);
        if renamed {
            match accounts.rename_setup(editing.setup, &name) {
                Ok(()) => {
                    client::rename_setup(editing.setup, &name, cx);
                    self.settle(Topic::Edits);
                }
                Err(SetupError::Invalid(invalid)) => {
                    editing.error = Some(invalid.to_string().into());
                    cx.notify();
                    return;
                }
                Err(SetupError::Io(error)) => {
                    self.warn(Topic::Edits, format!("couldn't save the setups: {error}"));
                }
            }
        }
        self.editing = None;
        window.focus(&self.focus, cx);
        cx.notify();
    }

    fn change_setup(
        &mut self,
        id: SetupId,
        cx: &mut Context<Self>,
        edit: impl FnOnce(&mut Setup),
    ) -> bool {
        let Ok(accounts) = &mut self.accounts else {
            return false;
        };
        let saved = accounts.edit_setup(id, edit);
        self.report_setup_edit(saved, cx)
    }

    fn report_setup_edit(&mut self, saved: std::io::Result<()>, cx: &mut Context<Self>) -> bool {
        match &saved {
            Ok(()) => self.settle(Topic::Edits),
            Err(error) => self.warn(Topic::Edits, format!("couldn't save the setups: {error}")),
        }
        cx.notify();
        saved.is_ok()
    }

    fn set_setup_script(&mut self, id: SetupId, script: Option<PathBuf>, cx: &mut Context<Self>) {
        self.change_script(id, None, script, cx)
    }

    fn change_script(
        &mut self,
        id: SetupId,
        member: Option<AccountId>,
        script: Option<PathBuf>,
        cx: &mut Context<Self>,
    ) {
        let Some(setup) = self.setup_by(id) else {
            return;
        };
        let (previous, preset) = match member.as_ref() {
            Some(account) => match setup.member(account).and_then(|m| m.assignment.as_ref()) {
                Some(a) => (Some(&a.script), a.preset),
                None => (None, setup.preset),
            },
            None => (setup.script.as_ref(), setup.preset),
        };
        if previous == script.as_ref() {
            return;
        }
        if preset.is_some() {
            self.ask(
                Ask::ChangeScript {
                    setup: id,
                    member,
                    script,
                },
                cx,
            );
        } else {
            self.apply_script(id, member, script, cx)
        }
    }

    fn apply_script(
        &mut self,
        id: SetupId,
        member: Option<AccountId>,
        script: Option<PathBuf>,
        cx: &mut Context<Self>,
    ) {
        if let Some(script) = &script {
            self.remember(script, cx)
        }
        self.change_setup(id, cx, |setup| match member {
            None => setup.set_script(script),
            Some(account) => {
                if let Some(m) = setup.members.iter_mut().find(|m| m.id() == account) {
                    m.assignment = script.map(|script| Assignment {
                        script,
                        preset: None,
                    });
                }
            }
        });
    }

    fn choose_setup_script(
        &mut self,
        id: SetupId,
        member: Option<AccountId>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let chosen = file_panel::open(file_panel::Pick::File, "Choose", window, cx);
        cx.spawn(async move |this, cx| {
            let Some(script) = chosen.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                this.change_script(id, member, Some(script), cx)
            });
        })
        .detach();
    }

    fn choose_start(&mut self, id: SetupId, window: &Window, cx: &mut Context<Self>) {
        let chosen = file_panel::open(file_panel::Pick::File, "Choose", window, cx);
        cx.spawn(async move |this, cx| {
            let Some(script) = chosen.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| this.start_with(id, script, cx));
        })
        .detach();
    }

    fn set_launch(&mut self, id: SetupId, edit: impl FnOnce(&mut Launch), cx: &mut Context<Self>) {
        self.change_setup(id, cx, |setup| edit(&mut setup.launch));
    }

    fn toggle_member(&mut self, setup: SetupId, account: &Account, cx: &mut Context<Self>) {
        let id = account.id();
        let member = self
            .setup_by(setup)
            .is_some_and(|setup| setup.member(&id).is_some());
        if !member {
            self.add_to_setup(setup, vec![account.clone()], cx);
        } else if self.change_setup(setup, cx, |setup| setup.remove(std::slice::from_ref(&id))) {
            self.checked.remove(&id);
            if let Some(entry) = cx.global_mut::<Runs>().remove_member(setup, &id) {
                withdraw(&id, entry, false, cx);
            }
        }
    }

    fn add_to_setup(&mut self, id: SetupId, targets: Vec<Account>, cx: &mut Context<Self>) {
        self.change_setup(id, cx, |setup| {
            setup.add(targets.into_iter().map(|account| account.username));
        });
    }

    fn move_member(&mut self, id: SetupId, from: usize, to: usize, cx: &mut Context<Self>) {
        self.change_setup(id, cx, |setup| setup.move_member(from, to));
    }

    fn duplicate_setup(&mut self, id: SetupId, window: &mut Window, cx: &mut Context<Self>) {
        let Ok(accounts) = &mut self.accounts else {
            return;
        };
        match accounts.duplicate_setup(id) {
            Ok(Some(copy)) => {
                self.settle(Topic::Edits);
                self.set_view(View::Setup(copy), window, cx);
            }
            Ok(None) => {}
            Err(error) => self.warn(Topic::Edits, format!("couldn't save the setups: {error}")),
        }
        cx.notify();
    }

    fn ask_delete(&mut self, id: SetupId, cx: &mut Context<Self>) {
        if let Some(name) = self.setup_by(id).map(|setup| setup.name.clone()) {
            self.ask(Ask::Delete { setup: id, name }, cx);
        }
    }

    fn delete_setup(&mut self, id: SetupId, window: &mut Window, cx: &mut Context<Self>) {
        let Ok(accounts) = &mut self.accounts else {
            return;
        };
        match accounts.remove_setup(id) {
            Ok(()) => {
                if let Some(run) = cx.global_mut::<Runs>().forget(id) {
                    for (account, entry) in run.into_queued() {
                        withdraw(&account, entry, false, cx);
                    }
                }
                self.report_schedule_change(schedules::forget(id, cx));
                if self
                    .editing
                    .as_ref()
                    .is_some_and(|editing| editing.setup == id)
                {
                    self.editing = None;
                }
                if self.view == View::Setup(id) {
                    self.set_view(View::All, window, cx);
                }
            }
            Err(error) => self.warn(Topic::Edits, format!("couldn't save the setups: {error}")),
        }
        cx.notify();
    }

    fn keep_clock(&mut self, ticking: bool, cx: &mut Context<Self>) {
        clock::keep(&mut self.clock, ticking, cx);
    }
}

#[cfg(test)]
mod tests;
