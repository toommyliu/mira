mod schedule;
mod view;

use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    rc::Rc,
    sync::Arc,
    time::Instant,
};

use gpui::{
    App, AppContext as _, Context, Entity, FocusHandle, Focusable as _, KeyBinding, KeyDownEvent,
    ScrollHandle, SharedString, Subscription, Task, Window, WindowHandle, actions, px, size,
};

use self::{schedule::ScheduleForm, view::Filter};
use super::{
    Client, clock, file_panel,
    single_window::{self, Spec},
};
use mira_ui::primitives::{Input, InputEvent, text_field};

use crate::{
    accounts::{
        Account, AccountId, AccountsStore, Draft, Invalid, SaveError,
        account_settings::AccountSettingsStore,
        setups::{Launch, Setup, SetupError, SetupId, Step},
    },
    fleet::{
        commands::{self, SavedSetup, SetupLaunchRequest},
        servers::{ServerCheckStatus, ServerDirectory},
        view::{FleetView, FleetViewLease},
    },
    schedules,
    script_inputs::{self, Declared, Values},
    scripting::RuntimeFailure,
    tabs::{
        access::{Accepted, PendingRuns, Target, Validation},
        inspector::{self, InputError},
        jobs::{BatchMode, Queue, ResolvedStep},
        launches::Attention,
        presence::{Home, Presence},
        registry::{TabRegistry, TabWindow},
        script_catalog::{self, ScriptCatalog},
        setup::{
            BusyMembers, Conflicts, DispatchOutcome, StoppableMembers, Unstarted, Work, at_step,
            stoppable,
        },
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
const UNAVAILABLE: &str = "Couldn't open the game window.";
const INPUTS_UNREADABLE: &str =
    "Saved script inputs couldn't be read. Open Scripts to recover them, then start again.";
const NO_SCRIPT: &str = "This setup has no script. Choose one, then start again.";
const NO_MEMBERS: &str = "This setup has no accounts. Choose some, then start again.";
const SETUPS_UNREADABLE: &str = "Couldn't read the saved setups.";
const SETUP_GONE: &str = "This setup is no longer in the saved setups.";
const QUEUE_CHANGED: &str = "This setup's scripts changed. Check them and try again.";
const NAME_KEPT: &str =
    "The setup kept its old name because the new one was empty or already used by another setup.";

pub(crate) fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("cmd-shift-n", AddAccount, Some(CONTEXT)),
        KeyBinding::new("cmd-n", NewSetup, Some(CONTEXT)),
        KeyBinding::new("cmd-enter", StartSetup, Some(CONTEXT)),
        KeyBinding::new("cmd-a", text_field::SelectAll, Some(CONTEXT)),
        KeyBinding::new("escape", ClearSelection, Some(CONTEXT)),
    ]);
}

pub(crate) fn open(cx: &mut App) -> Task<Option<WindowHandle<Manager>>> {
    drop(ScriptCatalog::ensure_fresh(cx));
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
                let mut manager = Manager::new(cx);
                manager.dotnet = Some(super::dotnet::Notice::watch(window, cx, |manager| {
                    &mut manager.dotnet
                }));
                cx.observe_window_activation(window, |_, window, cx| {
                    if window.is_window_active() {
                        cx.spawn(async |_, cx| {
                            let _ = AccountsStore::sync(cx).await;
                        })
                        .detach();
                    }
                })
                .detach();
                ServerDirectory::refresh(cx);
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
    view: View,
    filter: Option<Filter>,
    editing: Option<Editing>,
    checked: HashSet<AccountId>,
    cursor: Option<AccountId>,
    columns: usize,
    recent: Vec<PathBuf>,
    form: Option<Form>,
    schedule: Option<ScheduleForm>,
    confirm: Option<Confirming>,
    notice: Option<Notice>,
    search: Entity<Input>,
    grid_scroll: ScrollHandle,
    focus: FocusHandle,
    clock: Option<Task<()>>,
    starts: HashMap<SetupId, Task<()>>,
    checking: HashMap<AccountId, Validation>,
    fleet: FleetViewLease,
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

fn server_note(status: ServerCheckStatus) -> SharedString {
    match status {
        ServerCheckStatus::Idle | ServerCheckStatus::Running => "Checking servers…".into(),
        ServerCheckStatus::Done(at) => match at.elapsed().as_secs() / 60 {
            0 => "Checked just now".into(),
            minutes => format!("Checked {minutes} min ago").into(),
        },
        ServerCheckStatus::Failed(_) => "Couldn't check servers".into(),
    }
}

struct Editing {
    setup: SetupId,
    name: Entity<Input>,
    error: Option<SharedString>,
    steps_scroll: ScrollHandle,
    queue: Rc<[Step]>,
    queue_revision: u64,
    step_focus: Vec<StepFocus>,
    _subscriptions: [Subscription; 1],
}

impl Editing {
    fn follow(&mut self, queue: &[Step], revision: u64, cx: &App) {
        if self.queue_revision != revision || *self.queue != *queue {
            self.queue = queue.into();
            self.queue_revision = revision;
            self.step_focus = (0..queue.len()).map(|_| StepFocus::new(cx)).collect();
        }
    }

    fn sync_local(&mut self, queue: &[Step], revision: u64) {
        self.queue = queue.into();
        self.queue_revision = revision;
    }
}

#[derive(Clone)]
struct StepRef {
    setup: SetupId,
    revision: u64,
    row: Option<u64>,
    queue: Rc<[Step]>,
    index: usize,
}

impl StepRef {
    fn step(&self) -> &Step {
        &self.queue[self.index]
    }
}

static NEXT_STEP_ROW: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

#[derive(Clone)]
struct StepFocus {
    id: u64,
    script: FocusHandle,
    preset: FocusHandle,
    remove: FocusHandle,
}

impl StepFocus {
    fn new(cx: &App) -> Self {
        Self {
            id: NEXT_STEP_ROW.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            script: cx.focus_handle(),
            preset: cx.focus_handle(),
            remove: cx.focus_handle(),
        }
    }

    fn is_focused(&self, window: &Window) -> bool {
        [&self.script, &self.preset, &self.remove]
            .iter()
            .any(|control| control.is_focused(window))
    }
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
enum Ask {
    ChangeScript {
        step: StepRef,
        script: PathBuf,
    },
    Start {
        setup: SetupId,
        name: String,
        busy: BusyMembers,
    },
    Run {
        targets: Vec<AccountId>,
        script: PathBuf,
        values: Arc<Values>,
        conflicts: Vec<RunConflict>,
    },
    Stop {
        targets: Vec<AccountId>,
        prompt: StopPrompt,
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
        revision: u64,
        name: String,
    },
}

#[derive(Clone)]
struct StopPrompt {
    setup: Option<(SetupId, String)>,
    one: Option<Account>,
    script: Option<SharedString>,
    named: usize,
    targets: usize,
    running: usize,
    waiting: usize,
    logged_in: bool,
}

impl StopPrompt {
    fn many(&self) -> bool {
        self.one.is_none()
    }

    fn text(&self, cx: &App) -> (String, String) {
        let one = self
            .one
            .as_ref()
            .map(|account| super::redacted::account_name(&account.id(), account.name.clone(), cx));
        let mut description = Vec::new();
        if self.setup.is_some() {
            description.push(match (self.running, self.waiting) {
                (0, waiting) => {
                    format!("This stops {} waiting to start.", plural(waiting, "script"))
                }
                (running, 0) => format!("This stops {}.", plural(running, "running script")),
                (running, waiting) => format!(
                    "This stops {} and {waiting} waiting to start.",
                    plural(running, "running script")
                ),
            });
        }
        if self.logged_in {
            description.push(match &one {
                Some(name) => format!("{name} stays logged in."),
                None => "The accounts stay logged in.".to_owned(),
            });
        }
        let title = match (&self.setup, &one, &self.script) {
            (Some((id, name)), _, _) => {
                format!("Stop {}?", super::redacted::setup(*id, name.clone(), cx))
            }
            (None, Some(name), Some(script)) => format!("Stop {script} on {name}?"),
            (None, None, Some(script)) => format!("Stop {script} on {} accounts?", self.named),
            (None, _, None) => format!("Stop {}?", plural(self.targets, "script")),
        };
        (title, description.join(" "))
    }
}

#[derive(Clone)]
struct RunConflict {
    account: AccountId,
    name: String,
    work: Work,
    running: String,
}

impl RunConflict {
    fn same(&self, other: &Self) -> bool {
        self.account == other.account && self.work.same(&other.work)
    }
}

fn logging_in(accounts: Vec<Account>, cx: &mut App) -> Vec<Target> {
    let pending = PendingRuns::edit(cx);
    accounts
        .into_iter()
        .map(|account| {
            let run = pending.log_in(&account.id());
            Target::logging_in(account, run)
        })
        .collect()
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
        && TabRegistry::uses_folder(&folder, cx)
    {
        Some(format!(
            "Wait for this account's game settings to finish saving before {action}."
        ))
    } else {
        None
    }
}

fn games(cx: &App) -> Vec<&Client> {
    Client::clients(cx)
        .into_iter()
        .map(|client| client.read(cx))
        .collect()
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

pub(super) fn plural(count: usize, word: &str) -> String {
    match count {
        1 => format!("1 {word}"),
        count => format!("{count} {word}s"),
    }
}

impl Manager {
    fn new(cx: &mut Context<Self>) -> Self {
        super::redacted::init(cx);
        cx.observe_global::<AccountsStore>(|this, cx| {
            if let Some(error) = AccountsStore::read(cx).save_error() {
                this.warn(Topic::Edits, error);
            }
            this.leave_missing_setup(cx);
            cx.notify();
        })
        .detach();
        cx.observe_global::<crate::updates::UpdateController>(|_, cx| cx.notify())
            .detach();
        cx.observe_global::<schedules::ScheduleDriver>(|_, cx| cx.notify())
            .detach();
        cx.observe_global::<ScriptCatalog>(|_, cx| cx.notify())
            .detach();
        cx.observe_global::<script_inputs::ScriptInputStore>(|_, cx| cx.notify())
            .detach();
        cx.on_release(|this, cx| {
            this.starts.drain().for_each(|(_, start)| start.detach());
            this.checking.clear();
            PendingRuns::settle(cx);
        })
        .detach();
        let fleet = FleetView::lease(cx);
        let focus = cx.focus_handle();
        let search = cx.new(|cx| {
            Input::new("Filter accounts", cx)
                .placeholder("Filter accounts")
                .search()
                .small()
        });
        let subscriptions = [
            cx.observe_global::<ServerDirectory>(|_, cx| cx.notify()),
            cx.observe(&fleet, |_, _, cx| cx.notify()),
            cx.subscribe(&search, |this, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Changed) {
                    this.checked.clear();
                    cx.notify();
                }
            }),
        ];
        Self {
            dotnet: None,
            view: View::All,
            filter: None,
            editing: None,
            checked: HashSet::new(),
            cursor: None,
            columns: 1,
            recent: Vec::new(),
            form: None,
            schedule: None,
            confirm: None,
            notice: AccountsStore::read(cx).save_error().map(|text| Notice {
                topic: Topic::Edits,
                text,
            }),
            search,
            grid_scroll: ScrollHandle::new(),
            focus,
            clock: None,
            starts: HashMap::new(),
            checking: HashMap::new(),
            fleet,
            _subscriptions: subscriptions,
        }
    }

    fn check_stale_servers(&mut self, cx: &mut Context<Self>) {
        if ServerDirectory::status(cx).stale() {
            ServerDirectory::refresh(cx);
        }
    }

    fn leave_missing_setup(&mut self, cx: &App) {
        if self.view != View::All && self.setup(cx).is_none() {
            self.editing = None;
            self.show(View::All);
        }
    }

    fn show(&mut self, view: View) {
        self.view = view;
        self.filter = None;
        self.checked.clear();
        self.cursor = None;
    }

    fn setup<'a>(&self, cx: &'a App) -> Option<&'a Setup> {
        let View::Setup(id) = self.view else {
            return None;
        };
        AccountsStore::read(cx).setup(id)
    }

    fn view_accounts(&self, cx: &App) -> Vec<Account> {
        match self.setup(cx) {
            Some(setup) => AccountsStore::read(cx).named(&setup.members),
            None => AccountsStore::read(cx).accounts().to_vec(),
        }
    }

    fn presences(&self, cx: &App) -> HashMap<AccountId, Presence> {
        TabRegistry::presences(
            AccountsStore::read(cx).accounts().iter().map(Account::id),
            cx,
        )
    }

    fn checked_accounts(&self, cx: &App) -> Vec<Account> {
        AccountsStore::read(cx)
            .accounts()
            .iter()
            .filter(|account| self.checked.contains(&account.id()))
            .cloned()
            .collect()
    }

    fn act(
        &mut self,
        targets: impl IntoIterator<Item = impl Into<Target>>,
        home: Option<Home>,
        attention: Attention,
        cx: &mut Context<Self>,
        act: impl Fn(&mut Client, &Account, &mut Window, &mut Context<Client>) + 'static,
    ) {
        let targets = targets.into_iter().map(Into::into).collect();
        let acted = Client::act_on(targets, home, attention, |_, _| true, act, cx);
        self.report(acted, cx);
    }

    fn report(
        &mut self,
        acted: impl Future<Output = DispatchOutcome> + 'static,
        cx: &mut Context<Self>,
    ) {
        self.settle(Topic::Actions);
        cx.notify();
        cx.spawn(async move |this, cx| {
            if acted.await != DispatchOutcome::Unreached {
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
            logging_in(targets, cx),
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
        let targets: Vec<_> = targets.iter().map(Account::id).collect();
        let saved = script_inputs::values(&script, cx);
        let pending = PendingRuns::edit(cx);
        let accepted = pending.accept();
        let Ok(saved) = saved else {
            self.checking.retain(|id, _| !targets.contains(id));
            return self.run_now(targets, script, None, &[], accepted, cx);
        };
        for id in &targets {
            let check = pending.validate(id, accepted);
            self.checking.insert(id.clone(), check);
        }
        let read = inspector::read_for_start(script.clone(), cx);
        cx.spawn(async move |this, cx| {
            let read = read.await;
            let _ = this.update(cx, |this, cx| {
                let targets = this.finish_checks(targets, accepted, cx);
                if targets.is_empty() {
                    return;
                }
                let values = match read {
                    Err(InputError::DotnetUnavailable(error)) => {
                        return this.runtime_failed(error, None, cx);
                    }
                    Ok(Declared {
                        inputs: Ok(Some(definition)),
                        ..
                    }) => definition.resolve(&saved).unwrap_or(saved),
                    _ => saved,
                };
                let values = Some(Arc::new(values));
                this.run_now(targets, script, values, &[], accepted, cx);
            });
        })
        .detach();
    }

    fn finish_checks(
        &mut self,
        mut targets: Vec<AccountId>,
        accepted: Accepted,
        cx: &mut App,
    ) -> Vec<AccountId> {
        targets.retain(|id| {
            let latest = self.checking.get(id);
            latest.is_some_and(|check| check.accepted == accepted)
        });
        for id in &targets {
            self.checking.remove(id);
        }
        let pending = PendingRuns::edit(cx);
        targets.retain(|id| !pending.superseded(id, accepted));
        targets
    }

    fn run_now(
        &mut self,
        targets: Vec<AccountId>,
        script: PathBuf,
        values: Option<Arc<Values>>,
        confirmed: &[RunConflict],
        accepted: Accepted,
        cx: &mut Context<Self>,
    ) {
        let presences = TabRegistry::presences(targets.iter().cloned(), cx);
        let mut runs = Vec::new();
        let mut logins = Vec::new();
        let mut conflicts = Vec::new();
        for account in AccountsStore::read(cx).named(&targets) {
            let id = account.id();
            let presence = &presences[&id];
            if presence.broken() {
                continue;
            }
            let kept = presence.busy_with().is_some_and(|kept| kept == script);
            let other_inputs = presence
                .live()
                .and_then(|live| live.script.effective_inputs.as_deref())
                .zip(values.as_deref())
                .is_some_and(|(live, requested)| live != requested);
            if kept && !other_inputs {
                if presence.signed_out() {
                    logins.push(account);
                }
                continue;
            }
            if let Some(work) = Work::of(&id, presence, accepted, cx) {
                let running = if let Some(active) = presence.busy_with() {
                    let name = script_catalog::name(active, cx);
                    if kept {
                        format!("is already running {name} with different inputs")
                    } else {
                        format!("is already running {name}")
                    }
                } else if let Some(queued) = presence.queued() {
                    let name = script_catalog::name(queued, cx);
                    format!("already has {name} waiting to start")
                } else if presence.has_work() {
                    "already has scripts waiting to start".to_owned()
                } else {
                    "already has a script starting".to_owned()
                };
                conflicts.push(RunConflict {
                    account: id,
                    name: account.name.clone(),
                    work,
                    running,
                });
            }
            runs.push(account);
        }
        if runs.is_empty() {
            self.remember(&script, cx);
            return self.launch(logins, cx);
        }
        let Some(values) = values else {
            return self.refuse(INPUTS_UNREADABLE, cx);
        };
        if !conflicts
            .iter()
            .all(|found| confirmed.iter().any(|seen| seen.same(found)))
        {
            let targets = runs.iter().chain(&logins).map(Account::id).collect();
            return self.ask(
                Ask::Run {
                    targets,
                    script,
                    values,
                    conflicts,
                },
                cx,
            );
        }
        self.remember(&script, cx);
        let pending = PendingRuns::edit(cx);
        let steps = [ResolvedStep {
            script,
            values,
            preset: None,
        }];
        let runs: Vec<_> = runs
            .into_iter()
            .map(|account| {
                let run = pending.start_accepted(&account.id(), accepted);
                Target::running(account, run, Queue::of_steps(&steps))
            })
            .collect();
        let running: HashSet<_> = runs.iter().map(|target| target.account.id()).collect();
        let logins = logging_in(logins, cx);
        self.act(
            runs.into_iter().chain(logins),
            Some(Home::Shared),
            Attention::Front,
            cx,
            move |client, account, window, cx| {
                let id = account.id();
                if !running.contains(&id) {
                    return client.launch(account, Attention::Front, window, cx);
                }
                let mode = if presences[&id].opened() {
                    BatchMode::Replace
                } else {
                    BatchMode::Enqueue
                };
                client.run_batch(account, mode, &steps, Attention::Front, window, cx);
            },
        );
    }

    fn choose_script(
        &mut self,
        window: &Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, PathBuf, &mut Context<Self>) + 'static,
    ) {
        let chosen = file_panel::open(file_panel::Pick::File, "Choose", window, cx);
        cx.spawn(async move |this, cx| {
            let Some(script) = chosen.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| then(this, script, cx));
        })
        .detach();
    }

    fn stop(&mut self, targets: Vec<Account>, cx: &mut Context<Self>) {
        let presences = self.presences(cx);
        let found = stoppable(
            targets
                .iter()
                .filter_map(|account| Some((account.id(), presences.get(&account.id())?))),
            cx,
        );
        self.ask_stop(found, None, &presences, cx);
    }

    fn stop_setup(&mut self, cx: &mut Context<Self>) {
        let Some(setup) = self.setup(cx) else {
            return;
        };
        let presences = self.presences(cx);
        let found = stoppable(
            setup
                .members
                .iter()
                .filter_map(|id| Some((id.clone(), presences.get(id)?))),
            cx,
        );
        let setup = (setup.id(), setup.name.clone());
        self.ask_stop(found, Some(setup), &presences, cx);
    }

    fn ask_stop(
        &mut self,
        found: StoppableMembers,
        setup: Option<(SetupId, String)>,
        presences: &HashMap<AccountId, Presence>,
        cx: &mut Context<Self>,
    ) {
        if found.is_empty() {
            return;
        }
        let targets = found.all();
        let mut named = AccountsStore::read(cx).named(&targets);
        let scripts: Option<HashSet<&Path>> = targets
            .iter()
            .map(|id| {
                let presence = presences.get(id)?;
                presence.running().or_else(|| presence.queued())
            })
            .collect();
        let script = scripts
            .filter(|scripts| scripts.len() == 1)
            .and_then(|scripts| scripts.into_iter().next())
            .map(|script| script_catalog::name(script, cx));
        let in_a_tab = |id: &AccountId| presences.get(id).and_then(Presence::live).is_some();
        let prompt = StopPrompt {
            setup,
            named: named.len(),
            targets: targets.len(),
            one: named.pop().filter(|_| named.is_empty()),
            script,
            running: found.running.len(),
            waiting: found.waiting.len(),
            logged_in: targets.iter().any(in_a_tab),
        };
        self.ask(Ask::Stop { targets, prompt }, cx);
    }

    fn stop_now(&mut self, targets: &[AccountId], cx: &mut Context<Self>) {
        commands::stop_accounts(targets, cx);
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
        let pending = PendingRuns::edit(cx);
        for account in &targets {
            pending.cancel(&account.id());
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
        let _ = commands::restart_script(
            commands::ScriptTarget::Account(account.id(), Attention::Background),
            cx,
        );
    }

    fn recent_scripts(&self, cx: &App) -> Vec<PathBuf> {
        let setups = AccountsStore::read(cx).setups();
        let hidden = crate::settings::hidden_recent_scripts(cx);
        let mut scripts: Vec<PathBuf> = Vec::with_capacity(RECENT_LIMIT);
        for script in self
            .recent
            .iter()
            .chain(&self.fleet.read(cx).snapshot().loaded)
            .chain(
                setups
                    .iter()
                    .flat_map(|setup| &setup.queue)
                    .map(|step| &step.script),
            )
        {
            if !scripts.contains(script) && !hidden.contains(script) {
                scripts.push(script.clone());
                if scripts.len() == RECENT_LIMIT {
                    break;
                }
            }
        }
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
        if self.view != view && self.finish_edit(window, cx) {
            self.show(view);
        }
        cx.notify();
    }

    fn shown(&self, cx: &App) -> Vec<Account> {
        let query = self.search.read(cx).text().to_owned();
        self.cards(self.fleet.read(cx).snapshot(), Instant::now(), cx)
            .into_iter()
            .filter(|(account, card)| {
                self.filter
                    .is_none_or(|filter| filter.admits(card.standing))
                    && card.matches(account, &query)
            })
            .map(|(account, _)| account)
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

    fn answer(&mut self, cx: &mut Context<Self>) -> Option<Ask> {
        let confirm = self.confirm.as_mut().filter(|confirm| confirm.open)?;
        confirm.open = false;
        cx.notify();
        Some(confirm.ask.clone())
    }

    fn confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ask) = self.answer(cx) else {
            return;
        };
        match ask {
            Ask::ChangeScript { step, script } => self.apply_script(&step, script, cx),
            Ask::Start { setup, busy, .. } => {
                self.start_setup(setup, Conflicts::Confirmed(busy), cx)
            }
            Ask::Run {
                targets,
                script,
                values,
                conflicts,
            } => {
                let accepted = PendingRuns::edit(cx).accept();
                self.run_now(targets, script, Some(values), &conflicts, accepted, cx)
            }
            Ask::Stop { targets, .. } => self.stop_now(&targets, cx),
            Ask::Close { targets, .. } => self.close_now(targets, cx),
            Ask::Delete {
                setup, revision, ..
            } => self.delete_setup(setup, revision, window, cx),
            Ask::Remove { account } => self.remove(&account.id(), cx),
        }
    }

    fn start_beside(&mut self, conflicts: Conflicts, cx: &mut Context<Self>) {
        if let Some(Ask::Start { setup, .. }) = self.answer(cx) {
            self.start_setup(setup, conflicts, cx);
        }
    }

    fn start_current(&mut self, cx: &mut Context<Self>) {
        let startable = self
            .setup(cx)
            .filter(|setup| {
                !setup.queue.is_empty() && !AccountsStore::read(cx).named(&setup.members).is_empty()
            })
            .map(Setup::id);
        if let Some(id) = startable
            && self.editing.is_none()
        {
            self.start_setup(id, Conflicts::Ask, cx);
        }
    }

    fn start_setup(&mut self, id: SetupId, conflicts: Conflicts, cx: &mut Context<Self>) {
        let start = cx.spawn(async move |this, cx| {
            let request = SetupLaunchRequest {
                setup: SavedSetup::Id(id),
                conflicts,
                attention: Attention::Front,
            };
            let started = commands::start_setup(request, |_| true, cx).await;
            let _ = this.update(cx, |this, cx| match started {
                Ok(acted) => this.report(acted, cx),
                Err(Unstarted::Conflicts(busy)) => {
                    let Some(name) = AccountsStore::read(cx)
                        .setup(id)
                        .map(|setup| setup.name.clone())
                    else {
                        return;
                    };
                    this.ask(
                        Ask::Start {
                            setup: id,
                            name,
                            busy,
                        },
                        cx,
                    );
                }
                Err(
                    Unstarted::InputsUnreadable(message)
                    | Unstarted::ScriptBroken(message)
                    | Unstarted::NeedsInputs(message),
                ) => this.refuse(message, cx),
                Err(Unstarted::Unreadable) => this.refuse(SETUPS_UNREADABLE, cx),
                Err(Unstarted::Gone) => this.refuse(SETUP_GONE, cx),
                Err(Unstarted::DotnetUnavailable { failure, step }) => {
                    this.runtime_failed(failure, step, cx)
                }
                Err(Unstarted::NoScript) => this.refuse(NO_SCRIPT, cx),
                Err(Unstarted::NoMembers) => this.refuse(NO_MEMBERS, cx),
                Err(Unstarted::PlayersFailed) => this.refuse(
                    "Every player in this setup stopped. Reopen the affected tabs and try again.",
                    cx,
                ),
                Err(Unstarted::Withdrawn) => {}
            });
        });
        self.starts.insert(id, start);
    }

    fn runtime_failed(
        &mut self,
        error: RuntimeFailure,
        step: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let alerted = super::dotnet::Setup::current(cx).is_some()
            && !matches!(error, RuntimeFailure::Runner(_));
        let failed = crate::packages::dotnet::progress().is_some_and(|progress| {
            matches!(
                *progress.borrow(),
                crate::packages::dotnet::RuntimeState::Failed(_)
            )
        });
        let message = if !alerted || (failed && step.is_some()) {
            error.into_message()
        } else if failed {
            return;
        } else {
            "The launch stopped before .NET was ready. Try starting again.".into()
        };
        self.refuse(at_step(step, &message), cx);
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
        let Some(form) = &mut self.form else {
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
        match AccountsStore::save_account(form.editing.as_ref(), draft, cx) {
            Ok(id) => {
                if let Some(old) = &form.editing
                    && self.checked.remove(old)
                {
                    self.checked.insert(id.clone());
                }
                let username = form.username.entity_id();
                let manager = cx.weak_entity();
                AccountsStore::on_failure(cx, move |error, cx| {
                    let _ = manager.update(cx, |manager, cx| {
                        if let Some(form) = &mut manager.form
                            && form.username.entity_id() == username
                        {
                            if manager.checked.remove(&id)
                                && let Some(old) = &form.editing
                            {
                                manager.checked.insert(old.clone());
                            }
                            form.open = true;
                            form.error = Some(Problem::Other(error));
                            cx.notify();
                        }
                    });
                });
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
        if let Some(blocked) = busy(id, "removing it", cx) {
            self.warn(Topic::Actions, blocked);
            cx.notify();
            return;
        }
        match AccountsStore::remove_account(id, cx) {
            Ok(()) => {
                self.settle(Topic::Edits);
                self.checked.remove(id);
                if let Some(form) = &mut self.form
                    && form.editing.as_ref() == Some(id)
                {
                    form.open = false;
                }
            }
            Err(error) => self.warn(Topic::Edits, error.to_string()),
        }
        cx.notify();
    }

    fn set_servers(
        &mut self,
        ids: HashSet<AccountId>,
        server: Option<String>,
        cx: &mut Context<Self>,
    ) {
        match AccountsStore::set_server(&ids, server, cx) {
            Ok(()) => self.settle(Topic::Edits),
            Err(error) => self.warn(Topic::Edits, format!("couldn't save the accounts: {error}")),
        }
        cx.notify();
    }

    fn new_setup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.create_setup(Vec::new(), Vec::new(), window, cx);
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
        let members = targets.iter().map(Account::id).collect();
        let queue = common_script(&scripts).map(Step::of).into_iter().collect();
        self.create_setup(members, queue, window, cx);
    }

    fn create_setup(
        &mut self,
        members: Vec<AccountId>,
        queue: Vec<Step>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.finish_edit(window, cx) {
            return;
        }
        match AccountsStore::create_setup(members, queue, cx) {
            Ok(id) => {
                self.settle(Topic::Edits);
                self.edit_setup(id, window, cx);
            }
            Err(error) => self.warn(Topic::Edits, format!("couldn't save the setups: {error}")),
        }
        cx.notify();
    }

    fn edit_setup(&mut self, id: SetupId, window: &mut Window, cx: &mut Context<Self>) {
        self.set_view(View::Setup(id), window, cx);
        if self.view != View::Setup(id) {
            return;
        }
        let Some((name, queue, queue_revision)) = self.setup(cx).map(|setup| {
            (
                setup.name.clone(),
                setup.queue.clone(),
                AccountsStore::read(cx).queue_revision(id),
            )
        }) else {
            return;
        };
        let input = input(name, |cx| Input::new("Setup name", cx).small(), cx);
        let subscriptions = [cx.subscribe_in(
            &input,
            window,
            |this, _, event: &InputEvent, window, cx| match event {
                InputEvent::Submitted => {
                    this.finish_edit(window, cx);
                }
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
        let step_focus = (0..queue.len()).map(|_| StepFocus::new(cx)).collect();
        self.editing = Some(Editing {
            setup: id,
            name: input,
            error: None,
            steps_scroll: ScrollHandle::new(),
            queue: queue.into(),
            queue_revision,
            step_focus,
            _subscriptions: subscriptions,
        });
        self.filter = None;
        self.checked.clear();
        self.cursor = None;
        cx.notify();
    }

    fn finish_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(editing) = &mut self.editing else {
            return true;
        };
        let name = editing.name.read(cx).text().trim().to_owned();
        let renamed = AccountsStore::read(cx)
            .setup(editing.setup)
            .is_some_and(|setup| setup.name != name);
        if renamed {
            match AccountsStore::rename_setup(editing.setup, &name, cx) {
                Ok(()) => {
                    let id = editing.setup;
                    AccountsStore::after_save(cx, move |cx| Client::rename_setup(id, &name, cx));
                    self.settle(Topic::Edits);
                }
                Err(SetupError::Invalid(_)) if super::redacted::on(cx) => {
                    self.warn(Topic::Edits, NAME_KEPT);
                }
                Err(SetupError::Invalid(invalid)) => {
                    editing.error = Some(invalid.to_string().into());
                    cx.notify();
                    return false;
                }
                Err(SetupError::Io(error)) => {
                    self.warn(Topic::Edits, format!("couldn't save the setups: {error}"));
                }
            }
        }
        self.editing = None;
        window.focus(&self.focus, cx);
        cx.notify();
        true
    }

    fn change_setup(
        &mut self,
        id: SetupId,
        cx: &mut Context<Self>,
        edit: impl FnOnce(&mut Setup),
    ) -> bool {
        let saved = AccountsStore::edit_setup(id, edit, cx);
        match &saved {
            Ok(()) => self.settle(Topic::Edits),
            Err(error) => self.warn(Topic::Edits, format!("couldn't save the setups: {error}")),
        }
        cx.notify();
        saved.is_ok()
    }

    fn editing_setup(&mut self, id: SetupId) -> Option<&mut Editing> {
        self.editing.as_mut().filter(|editing| editing.setup == id)
    }

    fn follow_queue(&mut self, id: SetupId, cx: &App) {
        let store = AccountsStore::read(cx);
        if let Some(editing) = self.editing_setup(id)
            && let Some(setup) = store.setup(id)
        {
            editing.follow(&setup.queue, store.queue_revision(id), cx);
        }
    }

    fn sync_local_queue(
        &mut self,
        id: SetupId,
        cx: &App,
        update_focus: impl FnOnce(&mut Editing, &App),
    ) {
        let store = AccountsStore::read(cx);
        if let Some(editing) = self.editing_setup(id)
            && let Some(setup) = store.setup(id)
        {
            update_focus(editing, cx);
            editing.sync_local(&setup.queue, store.queue_revision(id));
        }
    }

    fn add_script(&mut self, id: SetupId, script: PathBuf, cx: &mut Context<Self>) {
        if AccountsStore::read(cx).setup(id).is_none() {
            self.warn(Topic::Edits, SETUP_GONE);
            cx.notify();
            return;
        }
        self.follow_queue(id, cx);
        let added = self.change_setup(id, cx, |setup| setup.queue.push(Step::of(&script)));
        if added {
            self.remember(&script, cx);
            self.sync_local_queue(id, cx, |editing, cx| {
                editing.step_focus.push(StepFocus::new(cx));
                editing.steps_scroll.scroll_to_bottom();
            });
        }
    }

    fn check_step(&mut self, step: &StepRef, cx: &mut Context<Self>) -> bool {
        let store = AccountsStore::read(cx);
        let row_matches = step.row.is_none_or(|row| {
            self.editing
                .as_ref()
                .filter(|editing| editing.setup == step.setup)
                .is_none_or(|editing| {
                    editing
                        .step_focus
                        .get(step.index)
                        .is_some_and(|focus| focus.id == row)
                })
        });
        let stale = match store.setup(step.setup) {
            Some(setup)
                if row_matches
                    && store.queue_revision(step.setup) == step.revision
                    && *setup.queue == *step.queue =>
            {
                return true;
            }
            Some(_) => QUEUE_CHANGED,
            None => SETUP_GONE,
        };
        self.warn(Topic::Edits, stale);
        cx.notify();
        false
    }

    fn change_queue(
        &mut self,
        step: &StepRef,
        cx: &mut Context<Self>,
        edit: impl FnOnce(&mut Vec<Step>),
        update_focus: impl FnOnce(&mut Editing, &App),
    ) -> bool {
        if !self.check_step(step, cx) {
            return false;
        }
        self.follow_queue(step.setup, cx);
        let saved = self.change_setup(step.setup, cx, |setup| edit(&mut setup.queue));
        if saved {
            self.sync_local_queue(step.setup, cx, update_focus);
        }
        saved
    }

    fn change_script(&mut self, step: &StepRef, script: PathBuf, cx: &mut Context<Self>) {
        if step.step().script == script || !self.check_step(step, cx) {
            return;
        }
        if step.step().preset.is_some() {
            let step = step.clone();
            self.ask(Ask::ChangeScript { step, script }, cx);
        } else {
            self.apply_script(step, script, cx)
        }
    }

    fn apply_script(&mut self, step: &StepRef, script: PathBuf, cx: &mut Context<Self>) {
        if self.change_step(step, Step::of(&script), cx) {
            self.remember(&script, cx);
        }
    }

    fn change_step(&mut self, step: &StepRef, to: Step, cx: &mut Context<Self>) -> bool {
        self.change_queue(step, cx, |queue| queue[step.index] = to, |_, _| {})
    }

    fn remove_step(&mut self, step: &StepRef, window: Option<&mut Window>, cx: &mut Context<Self>) {
        let mut removed = None;
        let saved = self.change_queue(
            step,
            cx,
            |queue| {
                queue.remove(step.index);
            },
            |editing, _| {
                if step.index < editing.step_focus.len() {
                    removed = Some(editing.step_focus.remove(step.index));
                }
            },
        );
        if saved
            && let Some(window) = window
            && let Some(removed) = removed
            && removed.is_focused(window)
            && let Some(editing) = self.editing_setup(step.setup)
            && !editing.step_focus.is_empty()
        {
            let next = step.index.min(editing.step_focus.len() - 1);
            let focus = editing.step_focus[next].remove.clone();
            window.focus(&focus, cx);
        }
    }

    fn move_step(&mut self, step: &StepRef, to: usize, cx: &mut Context<Self>) {
        let from = step.index;
        if from == to || to >= step.queue.len() {
            return;
        }
        self.change_queue(
            step,
            cx,
            |queue| {
                let step = queue.remove(from);
                queue.insert(to, step);
            },
            |editing, _| {
                editing.steps_scroll.scroll_to_item(to);
                if from < editing.step_focus.len() && to < editing.step_focus.len() {
                    let focus = editing.step_focus.remove(from);
                    editing.step_focus.insert(to, focus);
                }
            },
        );
    }

    fn move_focused_step(&mut self, id: SetupId, row: u64, delta: isize, cx: &mut Context<Self>) {
        let store = AccountsStore::read(cx);
        let Some(setup) = store.setup(id) else {
            self.warn(Topic::Edits, SETUP_GONE);
            cx.notify();
            return;
        };
        let revision = store.queue_revision(id);
        let Some(editing) = self.editing_setup(id) else {
            return;
        };
        if editing.queue_revision != revision || *editing.queue != *setup.queue {
            self.warn(Topic::Edits, QUEUE_CHANGED);
            self.follow_queue(id, cx);
            cx.notify();
            return;
        }
        let Some(from) = editing.step_focus.iter().position(|focus| focus.id == row) else {
            return;
        };
        let Some(to) = from.checked_add_signed(delta) else {
            return;
        };
        if to >= editing.queue.len() {
            return;
        }
        let step = StepRef {
            setup: id,
            revision,
            row: Some(row),
            queue: editing.queue.clone(),
            index: from,
        };
        self.move_step(&step, to, cx);
    }

    fn set_launch(&mut self, id: SetupId, edit: impl FnOnce(&mut Launch), cx: &mut Context<Self>) {
        self.change_setup(id, cx, |setup| edit(&mut setup.launch));
    }

    fn toggle_member(&mut self, setup: SetupId, account: &Account, cx: &mut Context<Self>) {
        let id = account.id();
        let member = AccountsStore::read(cx)
            .setup(setup)
            .is_some_and(|setup| setup.has(&id));
        if !member {
            self.add_to_setup(setup, vec![account.clone()], cx);
        } else if self.change_setup(setup, cx, |setup| setup.remove(&id)) {
            self.checked.remove(&id);
        }
    }

    fn add_to_setup(&mut self, id: SetupId, targets: Vec<Account>, cx: &mut Context<Self>) {
        self.change_setup(id, cx, |setup| setup.add(targets.iter().map(Account::id)));
    }

    fn duplicate_setup(&mut self, id: SetupId, window: &mut Window, cx: &mut Context<Self>) {
        if !self.finish_edit(window, cx) {
            return;
        }
        match AccountsStore::duplicate_setup(id, cx) {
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
        let store = AccountsStore::read(cx);
        if let Some(name) = store.setup(id).map(|setup| setup.name.clone()) {
            self.ask(
                Ask::Delete {
                    setup: id,
                    name,
                    revision: store.generation(),
                },
                cx,
            );
        }
    }

    fn delete_setup(
        &mut self,
        id: SetupId,
        revision: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let manager = cx.weak_entity();
        let saved = move |schedule, cx: &mut App| {
            let _ = manager.update(cx, |manager, cx| {
                manager.report_schedule_change(schedule);
                cx.notify();
            });
        };
        match commands::delete_setup(id, Some(revision), saved, cx) {
            Ok(()) => {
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
