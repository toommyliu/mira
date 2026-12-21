mod account;
mod blocker;
mod picker;
mod run;
mod schedule;
mod setup_form;
mod view;

#[cfg(test)]
use crate::{accounts::setups::Member, tabs::setup};

use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    rc::Rc,
    sync::Arc,
    time::Duration,
};

use gpui::{
    App, AppContext as _, Context, Entity, EntityId, FocusHandle, KeyBinding, KeyDownEvent,
    Modifiers, ScrollHandle, SharedString, Subscription, Task, Window, WindowHandle, actions, px,
    size,
};

use self::{
    account::{Answer, InputsFix},
    run::RunDialog,
    schedule::ScheduleForm,
    setup_form::SetupForm,
};
use super::{
    Client, Tool, ToolTarget, clock, file_panel,
    log_page::LogPage,
    single_window::{self, Spec},
};
use mira_ui::primitives::{Input, InputEvent, text_field};

use crate::{
    accounts::{
        Account, AccountId, AccountsStore, Change, Draft, Invalid, SaveError,
        account_settings::AccountSettingsStore,
        setups::{Setup, SetupId},
    },
    fleet::{
        commands::{self, RunInputs, SavedSetup, SetupLaunchRequest, TabRefusal},
        servers::{ServerCheckStatus, ServerDirectory},
        view::{FleetSnapshot, FleetView, FleetViewLease},
    },
    schedules,
    script_inputs::{self, Declared, Values},
    scripting::RuntimeFailure,
    tabs::{
        access::{PendingRun, PendingRuns, TabSummary},
        inspector::{self, InputError},
        jobs::JobRequest,
        launches::Attention,
        presence::{Home, Presence},
        registry::{TabRegistry, TabWindow as _},
        requests::CancelTarget,
        script_catalog::{self, ScriptCatalog},
        setup::{
            ConflictingJobs, Conflicts, DispatchOutcome, MemberAction, ReplacedJobs,
            SetupCoordinator, StartMode, StoppableMembers, Unstarted, confirmed_all,
            reach_with_inputs, setup_run, stoppable, work_of,
        },
    },
};

actions!(
    mira,
    [OpenManager, AddAccount, NewSetup, StartSetup, Dismiss]
);

type PickServer = Rc<dyn Fn(Option<String>, &mut Window, &mut App)>;

const CONTEXT: &str = "Manager";
const RELEASE_AFTER: Duration = Duration::from_millis(50);
const MAX_FIELD: usize = 64;
const RECENT_LIMIT: usize = 8;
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
        KeyBinding::new("escape", Dismiss, Some(CONTEXT)),
    ]);
    account::bind_keys(cx);
    picker::bind_keys(cx);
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
                manager.dotnet =
                    super::dotnet::Notice::watch(window, cx, |manager| &mut manager.dotnet);
                cx.observe_window_activation(window, |manager, window, cx| {
                    if window.is_window_active() {
                        manager.check_stale_servers(cx);
                        SetupCoordinator::refresh_finished(cx);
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

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Scope {
    All,
    Setup(SetupId),
}

#[derive(Clone, PartialEq, Eq, Debug)]
enum Page {
    Overview(Scope),
    Account { id: AccountId, back: Scope },
}

impl Page {
    fn scope(&self) -> Scope {
        match self {
            Page::Overview(scope) | Page::Account { back: scope, .. } => *scope,
        }
    }

    fn account(&self) -> Option<&AccountId> {
        match self {
            Page::Account { id, .. } => Some(id),
            Page::Overview(_) => None,
        }
    }
}

#[derive(Default)]
struct Marked {
    ids: HashSet<AccountId>,
    anchor: Option<AccountId>,
}

pub(crate) struct Manager {
    dotnet: Option<super::dotnet::Notice>,
    page: Page,
    marked: Marked,
    recent: Vec<PathBuf>,
    form: Option<Form>,
    schedule: Option<ScheduleForm>,
    confirm: Option<Confirming>,
    run: Option<RunDialog>,
    setup_form: Option<SetupForm>,
    answer: Option<Answer>,
    prompt_armed: bool,
    fix: Option<InputsFix>,
    queue_cursor: Option<crate::tabs::queue::QueuedJobId>,
    queue_focus: FocusHandle,
    overview_focus: FocusHandle,
    cursor: Option<AccountId>,
    releases: HashMap<Closing, Task<()>>,
    log: Entity<LogPage>,
    log_tab: Option<u64>,
    notice: Option<Notice>,
    columns: usize,
    grid_scroll: ScrollHandle,
    focus: FocusHandle,
    clock: Option<Task<()>>,
    fleet: FleetViewLease,
    _subscriptions: [Subscription; 2],
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Closing {
    Form,
    Schedule,
    Confirm,
    Run,
    Setup,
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

fn refusal(refused: &TabRefusal) -> &'static str {
    match refused {
        TabRefusal::Gone => "That tab closed. Open the account again, then retry.",
        TabRefusal::NotNow => "That tab can't do that right now. Try again in a moment.",
        TabRefusal::Stale => "That tab changed while Mira was checking. Try again.",
        TabRefusal::Script => "That script is no longer in your library.",
        TabRefusal::Broken => "That script has an error. Open it in Scripts to see it.",
        TabRefusal::DotnetUnavailable => ".NET isn't ready yet. Try again in a moment.",
        TabRefusal::Inputs => "Those inputs don't fit this script. Check them, then try again.",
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
enum Stop {
    Accounts(Vec<Held>),
    Setup(SetupId, Vec<(AccountId, CancelTarget)>),
}

#[derive(Clone, PartialEq, Debug)]
struct Held {
    account: AccountId,
    tab: Option<(u64, u64)>,
    script: Option<PathBuf>,
    pending: Option<PendingRun>,
}

impl Held {
    fn of(account: AccountId, presences: &HashMap<AccountId, Presence>, cx: &App) -> Self {
        let script = presences
            .get(&account)
            .and_then(|presence| presence.running().or_else(|| presence.queued()))
            .map(Path::to_path_buf);
        let tab = TabRegistry::account_tab(&account, cx).and_then(|number| {
            let revision = TabRegistry::find(number, cx)?.controls.revision;
            Some((number, revision))
        });
        Self {
            tab,
            script,
            pending: PendingRuns::current(&account, cx),
            account,
        }
    }

    fn unchanged(held: Vec<Held>, cx: &App) -> (Vec<AccountId>, Vec<AccountId>) {
        let presences = TabRegistry::presences(held.iter().map(|held| held.account.clone()), cx);
        let (same, changed): (Vec<Held>, Vec<Held>) = held
            .into_iter()
            .partition(|held| Held::of(held.account.clone(), &presences, cx) == *held);
        let ids = |held: Vec<Held>| held.into_iter().map(|held| held.account).collect();
        (ids(same), ids(changed))
    }
}

#[derive(Clone)]
enum Ask {
    Start {
        setup: SetupId,
        name: String,
        start: StartMode,
        with: Option<PathBuf>,
        conflicts: ConflictingJobs,
    },
    Run {
        targets: Vec<AccountId>,
        script: PathBuf,
        values: Arc<Values>,
        replacing: ReplacedJobs,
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
        held: Vec<Held>,
        running: usize,
    },
    Skip {
        name: String,
        script: String,
        tab: u64,
        revision: u64,
    },
    Remove {
        account: Account,
    },
    Delete {
        original: Setup,
        revision: u64,
    },
    Clear {
        name: String,
        tab: u64,
        revision: u64,
        waiting: usize,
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

fn tab_of<'a>(fleet: &'a FleetSnapshot, account: &AccountId) -> Option<&'a TabSummary> {
    fleet
        .tabs
        .iter()
        .find(|tab| tab.account.as_ref() == Some(account))
}

#[cfg(test)]
pub(super) fn start_saved_setup(
    setup: &Setup,
    start: StartMode,
    conflicts: Conflicts,
    attention: Attention,
    cx: &mut App,
) -> Result<setup::DispatchFuture, Unstarted> {
    let work = prepare_saved_setup(setup, start, conflicts, cx)?;
    Ok(setup::begin_saved_setup(work, attention, cx))
}

#[cfg(test)]
pub(super) fn setup_at_work(setup: &Setup, cx: &App) -> (usize, usize) {
    let (_, running, waiting) = setup::setup_activity(std::slice::from_ref(setup), cx)
        .next()
        .unwrap();
    (running, waiting)
}

#[cfg(test)]
fn prepare_saved_setup(
    setup: &Setup,
    start: StartMode,
    conflicts: Conflicts,
    cx: &App,
) -> Result<setup::Work, Unstarted> {
    let mut inputs = setup::Resolved::new();
    for (_, assignment) in setup.assignments() {
        let values = script_inputs::values(&assignment.script, cx)
            .map_err(|_| Unstarted::InputsUnreadable(None))?;
        inputs.insert(
            assignment,
            setup::ResolvedInputs {
                values: Arc::new(values),
                definition: None,
            },
        );
    }
    let presences = TabRegistry::presences(setup.members.iter().map(Member::id), cx);
    setup::prepare_with_inputs(setup, start, &conflicts, inputs, &presences, cx)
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

fn with<T: 'static>(
    cx: &Context<Manager>,
    f: impl Fn(&mut Manager, T, &mut Context<Manager>) + 'static,
) -> impl Fn(T, &mut Window, &mut App) + 'static {
    let this = cx.weak_entity();
    move |value, _, cx| {
        this.update(cx, |manager, cx| f(manager, value, cx)).ok();
    }
}

fn plural(count: usize, word: &str) -> String {
    match count {
        1 => format!("1 {word}"),
        count => format!("{count} {word}s"),
    }
}

impl Manager {
    fn new(cx: &mut Context<Self>) -> Self {
        cx.observe_global::<AccountsStore>(|this, cx| {
            if let Some(error) = AccountsStore::read(cx).save_error() {
                this.warn(Topic::Edits, error);
            }
            if let Scope::Setup(id) = this.page.scope()
                && AccountsStore::read(cx).setup(id).is_none()
            {
                this.set_page(Page::Overview(Scope::All), cx);
            }
            if let Some(id) = this.page.account()
                && AccountsStore::read(cx).account(id).is_none()
            {
                this.set_page(Page::Overview(this.page.scope()), cx);
            }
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
        if !cx.has_global::<SetupCoordinator>() {
            cx.set_global(SetupCoordinator::default());
        }
        let fleet = FleetView::lease(cx);
        let subscriptions = [
            cx.observe_global::<ServerDirectory>(|_, cx| cx.notify()),
            cx.observe(&fleet, |this, _, cx| {
                this.sync_page(cx);
                cx.notify();
            }),
        ];
        Self {
            dotnet: None,
            page: Page::Overview(Scope::All),
            marked: Marked::default(),
            recent: Vec::new(),
            form: None,
            schedule: None,
            confirm: None,
            run: None,
            setup_form: None,
            answer: None,
            prompt_armed: true,
            fix: None,
            queue_cursor: None,
            queue_focus: cx.focus_handle().tab_stop(true),
            overview_focus: cx.focus_handle().tab_stop(true),
            cursor: None,
            releases: HashMap::new(),
            log: cx.new(|cx| LogPage::new(cx).embedded()),
            log_tab: None,
            notice: AccountsStore::read(cx).save_error().map(|text| Notice {
                topic: Topic::Edits,
                text,
            }),
            columns: 1,
            grid_scroll: ScrollHandle::new(),
            focus: cx.focus_handle(),
            clock: None,
            fleet,
            _subscriptions: subscriptions,
        }
    }

    fn check_stale_servers(&mut self, cx: &mut Context<Self>) {
        if ServerDirectory::status(cx).stale() {
            ServerDirectory::refresh(cx);
        }
    }

    fn setup<'a>(&self, cx: &'a App) -> Option<&'a Setup> {
        let Scope::Setup(id) = self.page.scope() else {
            return None;
        };
        AccountsStore::read(cx).setup(id)
    }

    fn members(&self, setup: &Setup, cx: &App) -> Vec<Account> {
        let library = AccountsStore::read(cx);
        setup
            .members
            .iter()
            .filter_map(|member| library.account(&member.id()).cloned())
            .collect()
    }

    fn scope_accounts(&self, cx: &App) -> Vec<Account> {
        match self.setup(cx) {
            Some(setup) => self.members(setup, cx),
            None => AccountsStore::read(cx).accounts().to_vec(),
        }
    }

    fn presences(&self, cx: &App) -> HashMap<AccountId, Presence> {
        TabRegistry::presences(
            AccountsStore::read(cx).accounts().iter().map(Account::id),
            cx,
        )
    }

    fn marked_accounts(&self, cx: &App) -> Vec<Account> {
        if self.marked.ids.is_empty() {
            return Vec::new();
        }
        self.scope_accounts(cx)
            .into_iter()
            .filter(|account| self.marked.ids.contains(&account.id()))
            .collect()
    }

    fn set_page(&mut self, page: Page, cx: &mut Context<Self>) {
        if self.page == page {
            return;
        }
        if self.page.scope() != page.scope() {
            self.marked = Marked::default();
        }
        if self.page.account() != page.account() {
            self.answer = None;
            self.fix = None;
            self.queue_cursor = None;
        }
        self.page = page;
        self.sync_page(cx);
        cx.notify();
    }

    fn open_page(&mut self, id: AccountId, cx: &mut Context<Self>) {
        let back = match self.setup(cx) {
            Some(setup) if setup.members.iter().any(|member| member.id() == id) => {
                Scope::Setup(setup.id())
            }
            _ => Scope::All,
        };
        self.marked = Marked::default();
        self.set_page(Page::Account { id, back }, cx);
        self.check_stale_servers(cx);
    }

    fn back(&mut self, cx: &mut Context<Self>) {
        let scope = self.page.scope();
        self.set_page(Page::Overview(scope), cx);
    }

    fn dismiss_key(&mut self, cx: &mut Context<Self>) {
        if !self.marked.ids.is_empty() {
            self.clear_marks(cx);
        } else if matches!(self.page, Page::Account { .. }) {
            self.back(cx);
        }
    }

    fn mark(
        &mut self,
        id: AccountId,
        modifiers: Modifiers,
        shown: &[AccountId],
        cx: &mut Context<Self>,
    ) {
        let anchor = self
            .marked
            .anchor
            .as_ref()
            .and_then(|anchor| shown.iter().position(|shown| shown == anchor));
        let at = shown.iter().position(|shown| *shown == id);
        match (modifiers.shift, anchor, at) {
            (true, Some(from), Some(to)) => {
                let (low, high) = (from.min(to), from.max(to));
                self.marked.ids.extend(shown[low..=high].iter().cloned());
            }
            _ => {
                if !self.marked.ids.remove(&id) {
                    self.marked.ids.insert(id.clone());
                }
                self.marked.anchor = Some(id);
            }
        }
        self.check_stale_servers(cx);
        cx.notify();
    }

    fn mark_all(&mut self, cx: &mut Context<Self>) {
        if !matches!(self.page, Page::Overview(_)) {
            return;
        }
        self.marked.ids = self.scope_accounts(cx).iter().map(Account::id).collect();
        self.check_stale_servers(cx);
        cx.notify();
    }

    fn clear_marks(&mut self, cx: &mut Context<Self>) {
        self.marked = Marked::default();
        cx.notify();
    }

    fn sync_page(&mut self, cx: &mut Context<Self>) {
        let fleet = self.fleet.read(cx).snapshot().clone();
        let tab = self
            .page
            .account()
            .and_then(|id| tab_of(&fleet, id))
            .map(|tab| tab.id.number());
        if tab != self.log_tab {
            self.log_tab = tab;
            let log = tab
                .and_then(|number| TabRegistry::find(number, cx))
                .map(|handle| handle.log);
            self.log.update(cx, |page, cx| page.show(log, cx));
        }
        self.sync_blocker(&fleet, cx);
    }

    fn act(
        &mut self,
        targets: Vec<Account>,
        home: Option<Home>,
        attention: Attention,
        cx: &mut Context<Self>,
        act: impl Fn(&mut Client, &Account, &mut Window, &mut Context<Client>) + 'static,
    ) {
        let acted = Client::act_on(targets, home, attention, |_| true, act, cx);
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

    fn command(&mut self, done: Result<(), TabRefusal>, cx: &mut Context<Self>) {
        match done {
            Ok(()) => self.settle(Topic::Actions),
            Err(refused) => self.warn(Topic::Actions, refusal(&refused)),
        }
        cx.notify();
    }

    fn launch(&mut self, targets: Vec<Account>, cx: &mut Context<Self>) {
        let launched = targets
            .iter()
            .map(|account| commands::launch_account(&account.id(), Attention::Front, cx))
            .collect();
        self.report_each(launched, cx);
    }

    fn report_each(
        &mut self,
        dispatched: Vec<Result<Task<DispatchOutcome>, TabRefusal>>,
        cx: &mut Context<Self>,
    ) -> bool {
        let mut refused = None;
        let tasks: Vec<_> = dispatched
            .into_iter()
            .filter_map(|dispatch| dispatch.map_err(|error| refused = Some(error)).ok())
            .collect();
        self.report(
            async move {
                let mut outcome = DispatchOutcome::Reached;
                for task in tasks {
                    if task.await == DispatchOutcome::Unreached {
                        outcome = DispatchOutcome::Unreached;
                    }
                }
                outcome
            },
            cx,
        );
        let Some(refused) = refused else {
            return false;
        };
        self.warn(Topic::Actions, refusal(&refused));
        true
    }

    fn remember(&mut self, script: &Path, cx: &mut Context<Self>) {
        self.recent.retain(|recent| recent != script);
        self.recent.insert(0, script.to_path_buf());
        crate::settings::show_recent_script(script, cx);
    }

    fn run(&mut self, targets: Vec<Account>, script: PathBuf, cx: &mut Context<Self>) {
        let targets: Vec<_> = targets.iter().map(Account::id).collect();
        let Ok(saved) = script_inputs::values(&script, cx) else {
            let pending = PendingRuns::edit(cx);
            for id in &targets {
                pending.cancel(id);
            }
            return self.run_now(targets, script, None, HashMap::new(), cx);
        };
        let pending = PendingRuns::edit(cx);
        let checks: Vec<_> = targets
            .into_iter()
            .map(|id| (pending.start(&id), id))
            .collect();
        let read = inspector::read_for_start(script.clone(), cx);
        cx.spawn(async move |this, cx| {
            let read = read.await;
            let _ = this.update(cx, |this, cx| {
                let targets: Vec<_> = checks
                    .into_iter()
                    .filter_map(|(check, id)| check.wanted().then_some(id))
                    .collect();
                if targets.is_empty() {
                    return;
                }
                let values = match read {
                    Err(InputError::DotnetUnavailable(error)) => {
                        return this.runtime_failed(error, cx);
                    }
                    Ok(Declared {
                        inputs: Ok(Some(definition)),
                        ..
                    }) => definition.resolve(&saved).unwrap_or(saved),
                    _ => saved,
                };
                this.run_now(targets, script, Some(Arc::new(values)), HashMap::new(), cx);
            });
        })
        .detach();
    }

    fn run_checked(
        &mut self,
        targets: Vec<AccountId>,
        script: PathBuf,
        inputs: RunInputs,
        cx: &mut Context<Self>,
    ) {
        let pending = PendingRuns::edit(cx);
        let checks: Vec<_> = targets
            .into_iter()
            .map(|id| (pending.start(&id), id))
            .collect();
        let read = inspector::read_for_start(script.clone(), cx);
        cx.spawn(async move |this, cx| {
            let read = read.await;
            let _ = this.update(cx, |this, cx| {
                let targets: Vec<_> = checks
                    .into_iter()
                    .filter_map(|(check, id)| check.wanted().then_some(id))
                    .collect();
                if targets.is_empty() {
                    return;
                }
                let checked = match read {
                    Err(InputError::DotnetUnavailable(error)) => {
                        return this.runtime_failed(error, cx);
                    }
                    read => inputs.values(script.clone(), &read, cx),
                };
                match checked {
                    Ok(values) => {
                        this.run_now(targets, script, Some(Arc::new(values)), HashMap::new(), cx)
                    }
                    Err(refused) => this.refuse(refusal(&refused), cx),
                }
            });
        })
        .detach();
    }

    fn run_now(
        &mut self,
        targets: Vec<AccountId>,
        script: PathBuf,
        values: Option<Arc<Values>>,
        confirmed: ReplacedJobs,
        cx: &mut Context<Self>,
    ) {
        let presences = TabRegistry::presences(targets.iter().cloned(), cx);
        let mut runs = Vec::new();
        let mut logins = Vec::new();
        let mut replacing = HashMap::new();
        let mut conflicts = Vec::new();
        for account in AccountsStore::read(cx).named(&targets) {
            let id = account.id();
            let presence = &presences[&id];
            if presence.broken() {
                continue;
            }
            match reach_with_inputs(presence, &script, values.as_deref()) {
                MemberAction::Start => runs.push(account),
                MemberAction::Replace(kept, job) => {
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
                MemberAction::LogIn => logins.push(account),
                MemberAction::Leave => {}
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
        let pending = PendingRuns::edit(cx);
        let requests: HashMap<_, _> = runs
            .iter()
            .map(Account::id)
            .map(|id| {
                let request = pending.start(&id);
                (id, request)
            })
            .collect();
        self.act(
            runs.into_iter().chain(logins).collect(),
            Some(Home::Shared),
            Attention::Front,
            cx,
            move |client, account, window, cx| {
                let id = account.id();
                let Some(pending) = requests.get(&id) else {
                    return client.launch(account, Attention::Front, window, cx);
                };
                if !pending.wanted() {
                    return;
                }
                let request = JobRequest {
                    claim: None,
                    script: script.clone(),
                    values: values.clone(),
                    // Run ahead of an idle tab's queue. A tab that only opened
                    // since the conflict check may already be doing newer work.
                    replace: presences[&id].opened(),
                };
                client.run_script(account, request, Attention::Front, window, cx);
            },
        );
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
        let Some(setup) = self.setup(cx).cloned() else {
            return;
        };
        let presences = self.presences(cx);
        let found = work_of(&setup, cx);
        self.ask_stop(found, Some(&setup), &presences, cx);
    }

    fn ask_stop(
        &mut self,
        found: StoppableMembers,
        setup: Option<&Setup>,
        presences: &HashMap<AccountId, Presence>,
        cx: &mut Context<Self>,
    ) {
        if found.is_empty() {
            return;
        }
        let targets = found.all();
        let names: Vec<String> = AccountsStore::read(cx)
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
            None => Stop::Accounts(
                targets
                    .into_iter()
                    .map(|id| Held::of(id, presences, cx))
                    .collect(),
            ),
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
        self.settle(Topic::Actions);
        match targets {
            Stop::Accounts(held) => {
                let (same, changed) = Held::unchanged(held, cx);
                commands::stop_accounts(&same, cx);
                self.left_alone(&changed, cx);
            }
            Stop::Setup(setup, requests) => commands::stop_setup_requests(setup, requests, cx),
        }
        cx.notify();
    }

    fn left_alone(&mut self, changed: &[AccountId], cx: &App) {
        let names: Vec<String> = AccountsStore::read(cx)
            .named(changed)
            .into_iter()
            .map(|account| account.name)
            .collect();
        let (pronoun, scripts) = if names.len() == 1 {
            ("it", "its tab or script")
        } else {
            ("them", "their tabs or scripts")
        };
        if !names.is_empty() {
            self.warn(
                Topic::Actions,
                format!(
                    "Left {} alone because {scripts} changed after you asked. Check {pronoun}, \
                     then try again.",
                    join_names(&names)
                ),
            );
        }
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
            let held = targets
                .iter()
                .map(|account| Held::of(account.id(), &presences, cx))
                .collect();
            self.ask(
                Ask::Close {
                    targets,
                    held,
                    running,
                },
                cx,
            );
        }
    }

    fn close_now(&mut self, targets: Vec<Account>, cx: &mut Context<Self>) -> bool {
        let closed = targets
            .iter()
            .map(|account| commands::close_account(&account.id(), cx))
            .collect();
        self.report_each(closed, cx)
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

    fn open_in_scripts(&mut self, account: &AccountId, cx: &mut Context<Self>) {
        let found = Client::clients(cx).into_iter().find_map(|client| {
            let game = client.read(cx);
            let index = game.session_of(account, cx)?;
            let view: EntityId = game.sessions()[index].view.entity_id();
            Some((client, view))
        });
        match found {
            Some((client, view)) => Tool::Scripts.open(client, ToolTarget::Pinned(view), cx),
            None => self.refuse("Log in to open this account in Scripts.", cx),
        }
    }

    fn restart(&mut self, account: &Account, cx: &mut Context<Self>) {
        let restarted = commands::restart_script(
            commands::ScriptTarget::Account(account.id(), Attention::Background),
            cx,
        );
        self.command(restarted, cx);
    }

    fn recent_scripts(&self, cx: &App) -> Vec<PathBuf> {
        let from_setups = AccountsStore::read(cx).setups().iter().flat_map(|setup| {
            setup.script.iter().cloned().chain(
                setup
                    .members
                    .iter()
                    .filter_map(|m| Some(m.assignment.as_ref()?.script.clone())),
            )
        });
        let hidden = crate::settings::hidden_recent_scripts(cx);
        let mut scripts: Vec<PathBuf> = Vec::new();
        for script in self
            .recent
            .iter()
            .cloned()
            .chain(self.fleet.read(cx).snapshot().loaded.iter().cloned())
            .chain(from_setups)
        {
            if !scripts.contains(&script) && !hidden.contains(&script) {
                scripts.push(script);
            }
        }
        scripts.truncate(RECENT_LIMIT);
        scripts
    }

    fn key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.dialog_open() {
            if self.setup_key(event, window, cx) {
                cx.stop_propagation();
            }
            return;
        }
        if self.overview_key(event, window, cx) {
            cx.stop_propagation();
        }
    }

    fn setup_key(&mut self, event: &KeyDownEvent, window: &Window, cx: &mut Context<Self>) -> bool {
        let modifiers = event.keystroke.modifiers;
        if !modifiers.alt || modifiers.platform || modifiers.control || modifiers.shift {
            return false;
        }
        let by = match event.keystroke.key.as_str() {
            "up" => -1,
            "down" => 1,
            _ => return false,
        };
        let editing = self
            .setup_form
            .as_ref()
            .is_some_and(|form| form.open && form.members_focus.contains_focused(window, cx));
        let confirming = self.confirm.as_ref().is_some_and(|confirm| confirm.open);
        editing && !confirming && self.step_member(by, cx)
    }

    fn dialog_open(&self) -> bool {
        self.form.as_ref().is_some_and(|form| form.open)
            || self.schedule.as_ref().is_some_and(|form| form.open)
            || self.confirm.as_ref().is_some_and(|confirm| confirm.open)
            || self.run.as_ref().is_some_and(|run| run.open)
            || self.setup_form.as_ref().is_some_and(|form| form.open)
    }

    fn ask(&mut self, ask: Ask, cx: &mut Context<Self>) {
        self.confirm = Some(Confirming { open: true, ask });
        cx.notify();
    }

    fn dismiss(&mut self, cx: &mut Context<Self>) {
        if let Some(confirm) = &mut self.confirm {
            confirm.open = false;
            cx.notify();
            self.release_confirm(cx);
        }
    }

    fn release_confirm(&mut self, cx: &mut Context<Self>) {
        self.release_closed(Closing::Confirm, cx, |this| {
            this.confirm.take_if(|confirm| !confirm.open);
        });
    }

    fn confirm(&mut self, choice: bool, cx: &mut Context<Self>) {
        let Some(confirm) = self.confirm.as_mut().filter(|confirm| confirm.open) else {
            return;
        };
        confirm.open = false;
        let ask = confirm.ask.clone();
        self.release_confirm(cx);
        match ask {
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
            Ask::Close { targets, held, .. } => {
                let (same, changed) = Held::unchanged(held, cx);
                let targets = targets
                    .into_iter()
                    .filter(|account| same.contains(&account.id()))
                    .collect();
                if !self.close_now(targets, cx) {
                    self.left_alone(&changed, cx);
                }
            }
            Ask::Skip { tab, revision, .. } => self.skip_now(tab, revision, cx),
            Ask::Delete { original, revision } => self.delete_setup(original, revision, cx),
            Ask::Clear { tab, revision, .. } => self.clear_now(tab, revision, cx),
            Ask::Remove { account } => self.remove(&account.id(), cx),
        }
        cx.notify();
    }

    fn start_current(&mut self, cx: &mut Context<Self>) {
        let Page::Overview(Scope::Setup(id)) = self.page else {
            return;
        };
        if let Some(start) = self
            .fleet
            .read(cx)
            .snapshot()
            .setup(id)
            .filter(|view| !view.members.is_empty())
            .and_then(|view| view.primary)
        {
            self.start_setup(id, start, Conflicts::Ask, None, cx);
        }
    }

    fn start_with(&mut self, id: SetupId, script: PathBuf, cx: &mut Context<Self>) {
        self.start_setup(id, StartMode::Fresh, Conflicts::Ask, Some(script), cx);
    }

    fn start_setup(
        &mut self,
        id: SetupId,
        start: StartMode,
        conflicts: Conflicts,
        with: Option<PathBuf>,
        cx: &mut Context<Self>,
    ) {
        cx.spawn(async move |this, cx| {
            let request = SetupLaunchRequest {
                setup: SavedSetup::Id(id),
                start,
                conflicts,
                attention: Attention::Front,
                script: with.clone(),
            };
            let has_chosen = with.is_some();
            let manager = this.clone();
            let started = commands::start_setup(
                request,
                move |_| !has_chosen || manager.upgrade().is_some(),
                cx,
            )
            .await;
            this.update(cx, |this, cx| match started {
                Ok(acted) => {
                    if let Some(script) = with {
                        this.remember(&script, cx);
                        this.settle(Topic::Edits);
                    }
                    this.report(acted, cx)
                }
                Err(Unstarted::SaveScript(error)) => {
                    this.report_setup_edit(Err(error), cx);
                }
                Err(Unstarted::Conflicts(conflicts)) => {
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
            self.release_form(cx);
        }
    }

    fn release_form(&mut self, cx: &mut Context<Self>) {
        self.release_closed(Closing::Form, cx, |this| {
            this.form.take_if(|form| !form.open);
        });
    }

    fn follow_rename(&mut self, from: &AccountId, to: &AccountId) {
        if self.marked.ids.remove(from) {
            self.marked.ids.insert(to.clone());
        }
        if let Page::Account { id, .. } = &mut self.page
            && id == from
        {
            *id = to.clone();
        }
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        let Some(form) = self.form.as_mut().filter(|form| form.open) else {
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
                let old = form.editing.clone();
                form.open = false;
                let username = form.username.entity_id();
                if let Some(old) = &old {
                    self.follow_rename(old, &id);
                }
                let manager = cx.weak_entity();
                AccountsStore::on_failure(cx, move |error, cx| {
                    let _ = manager.update(cx, |manager, cx| {
                        let Some(form) = &mut manager.form else {
                            return;
                        };
                        if form.username.entity_id() != username {
                            return;
                        }
                        form.open = true;
                        form.error = Some(Problem::Other(error));
                        if let Some(old) = form.editing.clone() {
                            manager.follow_rename(&id, &old);
                        }
                        cx.notify();
                    });
                });
                let manager = cx.weak_entity();
                AccountsStore::after_save(cx, move |cx| {
                    let _ = manager.update(cx, |manager, cx| {
                        if manager
                            .form
                            .as_ref()
                            .is_some_and(|form| form.username.entity_id() == username)
                        {
                            manager.release_form(cx);
                        }
                    });
                });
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
                self.marked.ids.remove(id);
                if self
                    .form
                    .as_ref()
                    .is_some_and(|form| form.editing.as_ref() == Some(id))
                {
                    self.close_form(cx);
                }
                if self.page.account() == Some(id) {
                    self.back(cx);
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
        match AccountsStore::change_accounts(
            &ids,
            Change {
                server: Some(server),
            },
            cx,
        ) {
            Ok(()) => self.settle(Topic::Edits),
            Err(error) => self.warn(Topic::Edits, format!("couldn't save the accounts: {error}")),
        }
        cx.notify();
    }

    fn report_setup_edit(&mut self, saved: std::io::Result<()>, cx: &mut Context<Self>) -> bool {
        match &saved {
            Ok(()) => self.settle(Topic::Edits),
            Err(error) => self.warn(Topic::Edits, format!("couldn't save the setups: {error}")),
        }
        cx.notify();
        saved.is_ok()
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

    fn duplicate_setup(&mut self, id: SetupId, cx: &mut Context<Self>) {
        match AccountsStore::duplicate_setup(id, cx) {
            Ok(Some(copy)) => {
                self.settle(Topic::Edits);
                self.set_page(Page::Overview(Scope::Setup(copy)), cx);
            }
            Ok(None) => {}
            Err(error) => self.warn(Topic::Edits, format!("couldn't save the setups: {error}")),
        }
        cx.notify();
    }

    fn ask_delete(&mut self, id: SetupId, cx: &mut Context<Self>) {
        let library = AccountsStore::read(cx);
        if let Some(original) = library.setup(id).cloned() {
            let revision = library.generation();
            self.ask(Ask::Delete { original, revision }, cx);
        }
    }

    fn ask_delete_editing(&mut self, cx: &mut Context<Self>) {
        if let Some(form) = &self.setup_form
            && let Some(original) = form.original.clone()
        {
            let revision = form.revision;
            self.ask(Ask::Delete { original, revision }, cx);
        }
    }

    fn delete_setup(&mut self, original: Setup, revision: u64, cx: &mut Context<Self>) {
        let id = original.id();
        let library = AccountsStore::read(cx);
        let revision = if library.setup(id) == Some(&original) {
            library.generation()
        } else {
            revision
        };
        let manager = cx.weak_entity();
        let saved = move |schedule, cx: &mut App| {
            let _ = manager.update(cx, |manager, cx| {
                manager.report_schedule_change(schedule);
                cx.notify();
            });
        };
        let editing = self
            .setup_form
            .as_ref()
            .is_some_and(|form| form.open && form.setup() == Some(id));
        match commands::delete_setup(id, Some(revision), saved, cx) {
            Ok(()) => {
                if editing {
                    self.close_setup_form(cx);
                }
                if self.page.scope() == Scope::Setup(id) {
                    self.set_page(Page::Overview(Scope::All), cx);
                }
            }
            Err(commands::SetupUpdateError::Stale) if editing => {}
            Err(commands::SetupUpdateError::Stale) => self.warn(
                Topic::Edits,
                format!(
                    "{} changed while you were deciding. Check it, then delete it again.",
                    original.name
                ),
            ),
            Err(error) => self.warn(Topic::Edits, format!("couldn't save the setups: {error}")),
        }
        cx.notify();
    }

    fn release_closed(
        &mut self,
        dialog: Closing,
        cx: &mut Context<Self>,
        release: fn(&mut Manager),
    ) {
        let released = cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(mira_ui::motion::LEAVE + RELEASE_AFTER)
                .await;
            this.update(cx, |this, cx| {
                release(this);
                cx.notify();
            })
            .ok();
        });
        self.releases.insert(dialog, released);
    }

    fn keep_clock(&mut self, ticking: bool, cx: &mut Context<Self>) {
        clock::keep(&mut self.clock, ticking, cx);
    }
}

#[cfg(test)]
mod tests;
