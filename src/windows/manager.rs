mod account;
mod blocker;
mod bulk;
mod drag;
mod library;
mod overview;
mod picker;
mod presets;
mod run;
mod schedule;
mod script_menu;
mod search;
mod setup_form;
mod targets;
mod view;

use std::{
    cell::Cell,
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    rc::Rc,
    sync::Arc,
    time::Instant,
};

use gpui::{
    App, AppContext as _, Context, Entity, FocusHandle, KeyBinding, KeyDownEvent, Pixels,
    ScrollHandle, SharedString, Subscription, Task, Window, WindowHandle, actions, px, size,
};

use self::{
    account::Detail,
    bulk::{Moving, Refused, Seen},
    drag::Drag,
    run::RunDialog,
    schedule::ScheduleForm,
    search::Search,
    setup_form::SetupForm,
};
use super::{
    Client, clock, file_panel,
    glance::ago,
    redacted,
    single_window::{self, Spec},
};
use mira_ui::primitives::{Input, InputEvent, text_field};

use crate::{
    accounts::{
        Account, AccountId, AccountsStore, Draft, Invalid, SaveError,
        account_settings::{self, AccountSettingsStore, ClientMode},
        setups::{Setup, SetupError, SetupId, Step},
    },
    fleet::{
        commands::{self, SavedSetup, SetupLaunchRequest, SetupUpdateError, TabRefusal},
        servers::{ServerCheckStatus, ServerDirectory},
        view::{FleetSnapshot, FleetView, FleetViewLease},
    },
    schedules,
    script_inputs::{self, Values},
    scripting::RuntimeFailure,
    settings::PreferencesStore,
    tabs::{
        access::{Accepted, PendingRuns, TabSummary, Validation},
        inspector::{self, InputError},
        jobs::ResolvedStep,
        launches::Attention,
        presence::{Login, Presence, Standing, Waits},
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
    [OpenManager, AddAccount, NewSetup, OpenSearch, FocusSearch]
);

type PickServer = Rc<dyn Fn(Option<String>, &mut Window, &mut App)>;

const CONTEXT: &str = "Manager";
const MAX_FIELD: usize = 64;
const NAMED: usize = 3;
const UNAVAILABLE: &str = "Mira couldn't open a window. Try again.";
const INPUTS_UNREADABLE: &str =
    "Mira can't open your saved script inputs. Open Scripts to fix this.";
const NO_SCRIPT: &str = "Add a script to this setup first.";
const NO_MEMBERS: &str = "Add at least one account to this setup first.";
const SETUP_GONE: &str = "This setup was deleted.";
const STOPS_SETUP: &str =
    "Running scripts stop and queues pause. Pending logins for those scripts are canceled.";

pub(crate) fn bind_keys(cx: &mut App) {
    blocker::bind_keys(cx);
    script_menu::bind_keys(cx);
    search::bind_keys(cx);
    cx.bind_keys([
        KeyBinding::new("cmd-shift-n", AddAccount, Some(CONTEXT)),
        KeyBinding::new("cmd-n", NewSetup, Some(CONTEXT)),
        KeyBinding::new("cmd-a", text_field::SelectAll, Some(CONTEXT)),
        KeyBinding::new("cmd-k", OpenSearch, Some(CONTEXT)),
        KeyBinding::new("/", FocusSearch, Some(&format!("{CONTEXT} && !Input"))),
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
                cx.observe_window_activation(window, |manager, window, cx| {
                    if window.is_window_active() {
                        if manager.run.as_ref().is_some_and(|run| run.open) {
                            drop(ScriptCatalog::refresh(cx));
                        }
                        manager.refresh_setup_scripts(cx);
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

pub(crate) struct Manager {
    dotnet: Option<super::dotnet::Notice>,
    page: Page,
    detail: Option<Detail>,
    filter: Option<Standing>,
    checked: HashSet<AccountId>,
    cursor: Option<AccountId>,
    columns: usize,
    drag: Option<Drag>,
    form: Option<Form>,
    schedule: Option<ScheduleForm>,
    setup_form: Option<SetupForm>,
    run: Option<RunDialog>,
    search: Option<Search>,
    confirm: Option<Confirming>,
    moving: Option<Moving>,
    actions_room: Rc<Cell<Pixels>>,
    notice: Option<Notice>,
    grid_scroll: ScrollHandle,
    focus: FocusHandle,
    clock: Option<Task<()>>,
    starts: HashMap<SetupId, Task<()>>,
    checking: HashMap<AccountId, Validation>,
    fleet: FleetViewLease,
    _subscriptions: [Subscription; 2],
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Topic {
    Actions,
    Edits,
}

struct Notice {
    topic: Topic,
    says: Says,
}

enum Says {
    Text(SharedString),
    Refused {
        doing: &'static str,
        accounts: Refused,
    },
}

impl Notice {
    fn says(&self, cx: &App) -> SharedString {
        let (doing, accounts) = match &self.says {
            Says::Text(text) => return text.clone(),
            Says::Refused { doing, accounts } => (doing, accounts),
        };
        let mut reasons: Vec<(&str, Vec<String>)> = Vec::new();
        for (account, why) in accounts {
            let name = redacted::account(account, cx).to_string();
            match reasons.iter_mut().find(|(reason, _)| reason == why) {
                Some((_, names)) => names.push(name),
                None => reasons.push((why, vec![name])),
            }
        }
        let sentences: Vec<String> = reasons
            .into_iter()
            .map(|(why, names)| {
                let who = if names.len() > NAMED {
                    plural(names.len(), "account")
                } else {
                    join_names(&names)
                };
                format!("Couldn't {doing} {who}. {why}")
            })
            .collect();
        sentences.join(" ").into()
    }
}

fn server_note(status: ServerCheckStatus) -> SharedString {
    match status {
        ServerCheckStatus::Idle | ServerCheckStatus::Running => "Checking servers…".into(),
        ServerCheckStatus::Done(at) => format!("Checked {}", ago(at.elapsed())).into(),
        ServerCheckStatus::Failed(_) => "Couldn't check servers".into(),
    }
}

fn refusal(refused: &TabRefusal) -> &'static str {
    match refused {
        TabRefusal::Gone => "This tab closed. Open the account again.",
        TabRefusal::NotNow => "The tab can't do that now. Check the current script and queue.",
        TabRefusal::Stale => "The run changed. Check the latest status and try again.",
        TabRefusal::Script => "The script changed or moved. Choose it again from the library.",
        TabRefusal::Broken => "Mira couldn't read the script. Check it in Scripts.",
        TabRefusal::DotnetUnavailable => ".NET isn't ready yet. Try again in a moment.",
        TabRefusal::Inputs => "Check the script inputs or choose another preset.",
    }
}

fn dotnet_refusal(failure: RuntimeFailure) -> SharedString {
    match failure {
        RuntimeFailure::Setup(_) => refusal(&TabRefusal::DotnetUnavailable).into(),
        RuntimeFailure::Runner(message) => message.into(),
    }
}

struct Form {
    open: bool,
    editing: Option<AccountId>,
    username: Entity<Input>,
    password: Entity<Input>,
    server: Option<String>,
    saved_mode: ClientMode,
    mode: Option<ClientMode>,
    error: Option<Problem>,
    _inputs: [Subscription; 2],
}

#[derive(Clone)]
enum Problem {
    Username(SharedString),
    Password(SharedString),
    Other(SharedString),
}

impl Form {
    fn reason(&self, cx: &App) -> Option<&'static str> {
        if self.username.read(cx).text().trim().is_empty() {
            Some("Enter a username")
        } else if self.password.read(cx).text().is_empty() {
            Some("Enter a password")
        } else {
            None
        }
    }

    fn client_mode(&self) -> ClientMode {
        self.mode.unwrap_or(self.saved_mode)
    }

    fn draft(&self, cx: &App) -> Draft {
        let text = |input: &Entity<Input>| input.read(cx).text().to_owned();
        Draft {
            username: text(&self.username),
            password: text(&self.password),
            server: self.server.clone(),
            client_mode: self.mode.filter(|_| crate::settings::lite_tabs(cx)),
        }
    }
}

struct Confirming {
    open: bool,
    ask: Ask,
}

#[derive(Clone)]
enum Ask {
    Start {
        setup: SetupId,
        name: String,
        busy: BusyMembers,
    },
    Run {
        targets: Vec<AccountId>,
        script: PathBuf,
        values: Arc<Values>,
        agreed: Agreed,
    },
    Stop {
        targets: Vec<Seen>,
        picks: HashSet<AccountId>,
        prompt: StopPrompt,
    },
    Close {
        targets: Vec<Seen>,
        picks: HashSet<AccountId>,
        running: usize,
        launches: usize,
    },
    Remove {
        account: Account,
    },
    Delete {
        setup: SetupId,
        revision: u64,
        name: String,
    },
    Skip {
        tab: u64,
        revision: u64,
        account: Account,
        script: String,
        next: Option<String>,
    },
    Clear {
        tab: u64,
        revision: u64,
        account: Account,
        waiting: usize,
    },
}

#[derive(Clone)]
struct StopPrompt {
    setup: Option<(SetupId, String)>,
    one: Option<Account>,
    script: Option<SharedString>,
    count: usize,
    stays: Vec<Account>,
    queues: usize,
    online: bool,
    cancels_login: bool,
}

impl StopPrompt {
    fn title(&self, cx: &App) -> String {
        match (&self.setup, &self.one, &self.script) {
            (Some((id, name)), _, _) => {
                format!("Stop {}?", redacted::setup(*id, name.clone(), cx))
            }
            (None, Some(account), Some(script)) => {
                format!("Stop {script} on {}?", redacted::account(account, cx))
            }
            (None, _, _) => format!("Stop {}?", plural(self.count, "script")),
        }
    }

    fn description(&self, cx: &App) -> String {
        if self.setup.is_some() {
            return STOPS_SETUP.to_owned();
        }
        let names: Vec<String> = self
            .stays
            .iter()
            .map(|account| redacted::account(account, cx).to_string())
            .collect();
        let named = names.len() <= NAMED;
        let who = if named {
            join_names(&names)
        } else {
            "The accounts".to_owned()
        };
        let stays = (!names.is_empty()).then(|| {
            let state = if self.online { "logged in" } else { "open" };
            let verb = if named && names.len() == 1 {
                "stays"
            } else {
                "stay"
            };
            match self.queues {
                0 => format!("{who} {verb} {state}."),
                1 if named && names.len() == 1 => {
                    format!("{who} stays {state} and its queue pauses.")
                }
                1 => format!("{who} {verb} {state}. 1 queue pauses."),
                n => format!("{who} {verb} {state}. {n} queues pause."),
            }
        });
        let login = self
            .cancels_login
            .then(|| "Pending logins are canceled.".to_owned());
        let unopened = self.count - self.stays.len();
        let cancels =
            (unopened > 0).then(|| format!("{} won't open.", plural(unopened, "account")));
        let sentences: Vec<String> = [stays, login, cancels].into_iter().flatten().collect();
        sentences.join(" ")
    }

    fn button(&self) -> &'static str {
        match (&self.setup, &self.one) {
            (Some(_), _) => "Stop setup",
            (None, Some(_)) => "Stop script",
            (None, None) => "Stop scripts",
        }
    }
}

#[derive(Clone)]
struct RunConflict {
    account: AccountId,
    name: String,
    work: Work,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Same {
    #[default]
    Leave,
    Restart,
}

#[derive(Clone, Default)]
struct Agreed {
    same: Same,
    typed: bool,
    conflicts: Vec<RunConflict>,
}

struct Noted {
    same: Same,
    values: Option<Values>,
    typed: bool,
}

impl Agreed {
    fn stops(
        &self,
        account: &AccountId,
        presence: &Presence,
        accepted: Accepted,
        cx: &App,
    ) -> Option<&RunConflict> {
        let seen = self
            .conflicts
            .iter()
            .find(|seen| seen.account == *account)?;
        let work = Work::of(account, presence, accepted, cx)?;
        (!presence.broken() && seen.work.same(&work)).then_some(seen)
    }
}

impl RunConflict {
    fn same(&self, other: &Self) -> bool {
        self.account == other.account && self.work.same(&other.work)
    }
}

enum RunPlan {
    Leave,
    LogIn,
    Start(Option<Box<RunConflict>>),
}

impl RunPlan {
    fn of(
        account: &Account,
        presence: &Presence,
        script: &Path,
        values: Option<&Values>,
        same: Same,
        accepted: Accepted,
        cx: &App,
    ) -> Self {
        if presence.broken() {
            return Self::Leave;
        }
        let id = account.id();
        let live = presence.live();
        let unstarted = live.is_some_and(|live| live.asking() && !live.script.live);
        let kept = !unstarted && presence.busy_with() == Some(script);
        let other_inputs = live
            .and_then(|live| live.script.effective_inputs.as_deref())
            .zip(values)
            .is_some_and(|(live, requested)| live != requested);
        if kept && !other_inputs {
            let starts_over = same == Same::Restart && presence.mid_run();
            if presence.signed_out() && !starts_over {
                return Self::LogIn;
            }
            if same == Same::Leave {
                return Self::Leave;
            }
        }
        let Some(work) = Work::of(&id, presence, accepted, cx) else {
            return Self::Start(None);
        };
        Self::Start(Some(Box::new(RunConflict {
            account: id,
            name: account.display_name().to_owned(),
            work,
        })))
    }
}

fn busy(account: &AccountId, cx: &App) -> Option<&'static str> {
    let clients = games(cx);
    if clients
        .iter()
        .any(|client| client.uses_settings_of(account, cx))
    {
        Some("Close the tab first")
    } else if clients
        .iter()
        .any(|client| client.waiting(account).is_some())
    {
        Some("Stop the launch first")
    } else if let Some(store) = cx.try_global::<AccountSettingsStore>()
        && let Ok(folder) = store.folder(account)
        && TabRegistry::uses_folder(&folder, cx)
    {
        Some("Wait for settings to save")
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

fn with<T: 'static>(
    cx: &Context<Manager>,
    f: impl Fn(&mut Manager, T, &mut Context<Manager>) + 'static,
) -> impl Fn(T, &mut Window, &mut App) + 'static {
    let this = cx.weak_entity();
    move |value, _, cx| {
        this.update(cx, |manager, cx| f(manager, value, cx)).ok();
    }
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
        redacted::init(cx);
        cx.observe_global::<PreferencesStore>(|this, cx| {
            this.sync_detail(cx);
            if let Some(form) = &this.schedule {
                form.describe(cx);
            }
            cx.notify();
        })
        .detach();
        cx.observe_global::<AccountsStore>(|this, cx| {
            if let Some(error) = AccountsStore::read(cx).save_error() {
                this.warn(Topic::Edits, error);
            }
            this.leave_missing_page(cx);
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
        let subscriptions = [
            cx.observe_global::<ServerDirectory>(|_, cx| cx.notify()),
            cx.observe(&fleet, |this, _, cx| {
                this.sync_detail(cx);
                cx.notify();
            }),
        ];
        Self {
            dotnet: None,
            page: Page::Overview(Scope::All),
            detail: None,
            filter: None,
            checked: HashSet::new(),
            cursor: None,
            columns: 1,
            drag: None,
            form: None,
            schedule: None,
            setup_form: None,
            run: None,
            search: None,
            confirm: None,
            moving: None,
            actions_room: Rc::default(),
            notice: AccountsStore::read(cx).save_error().map(|text| Notice {
                topic: Topic::Edits,
                says: Says::Text(text),
            }),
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

    fn leave_missing_page(&mut self, cx: &mut Context<Self>) {
        let store = AccountsStore::read(cx);
        let scope = match self.page.scope() {
            Scope::Setup(id) if store.setup(id).is_none() => Scope::All,
            scope => scope,
        };
        let page = match self.page.account() {
            Some(id) if store.account(id).is_some() => Page::Account {
                id: id.clone(),
                back: scope,
            },
            _ => Page::Overview(scope),
        };
        self.set_page(page, cx);
        let listed: HashSet<AccountId> = self.scope_accounts(cx).iter().map(Account::id).collect();
        self.checked.retain(|id| listed.contains(id));
    }

    fn set_page(&mut self, page: Page, cx: &mut Context<Self>) {
        if self.page == page {
            return;
        }
        if self.page.account() != page.account() {
            self.finish_rename(cx);
        }
        if self.page.scope() != page.scope() {
            self.filter = None;
            self.checked.clear();
            self.cursor = None;
            self.grid_scroll.set_offset(Default::default());
        }
        self.page = page;
        self.drag = None;
        self.sync_detail(cx);
        cx.notify();
    }

    fn open_page(&mut self, id: AccountId, cx: &mut Context<Self>) {
        self.cursor = Some(id.clone());
        let back = self.page.scope();
        self.set_page(Page::Account { id, back }, cx);
    }

    fn open_scope(&mut self, scope: Scope, cx: &mut Context<Self>) {
        self.set_filter(None, cx);
        self.set_page(Page::Overview(scope), cx);
    }

    fn back(&mut self, cx: &mut Context<Self>) {
        self.set_page(Page::Overview(self.page.scope()), cx);
    }

    fn dismiss_key(&mut self, cx: &mut Context<Self>) {
        if self.page.account().is_some() {
            self.back(cx);
        } else if !self.picked(cx).is_empty() {
            self.clear_selection(cx);
        } else if self.filter.is_some() {
            self.set_filter(None, cx);
        } else {
            self.open_scope(Scope::All, cx);
        }
    }

    fn setup<'a>(&self, cx: &'a App) -> Option<&'a Setup> {
        let Scope::Setup(id) = self.page.scope() else {
            return None;
        };
        AccountsStore::read(cx).setup(id)
    }

    fn scope_accounts(&self, cx: &App) -> Vec<Account> {
        let accounts = AccountsStore::read(cx).accounts();
        match self.setup(cx) {
            Some(setup) => {
                let members: HashSet<_> = setup.members.iter().collect();
                let included = |account: &&Account| members.contains(&account.id());
                accounts.iter().filter(included).cloned().collect()
            }
            None => accounts.to_vec(),
        }
    }

    fn presences(&self, cx: &App) -> HashMap<AccountId, Presence> {
        TabRegistry::presences(
            AccountsStore::read(cx).accounts().iter().map(Account::id),
            cx,
        )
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

    fn command(&mut self, done: Result<(), TabRefusal>, cx: &mut Context<Self>) {
        match done {
            Ok(()) => self.settle(Topic::Actions),
            Err(refused) => self.warn(Topic::Actions, refusal(&refused)),
        }
        cx.notify();
    }

    fn warn(&mut self, topic: Topic, text: impl Into<SharedString>) {
        self.notice = Some(Notice {
            topic,
            says: Says::Text(text.into()),
        });
    }

    fn answered(
        &mut self,
        doing: &'static str,
        picks: HashSet<AccountId>,
        refused: Refused,
        cx: &mut Context<Self>,
    ) {
        self.settle(Topic::Actions);
        self.untick(picks, &refused, cx);
        if !refused.is_empty() {
            self.notice = Some(Notice {
                topic: Topic::Actions,
                says: Says::Refused {
                    doing,
                    accounts: refused,
                },
            });
        }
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
        self.report(commands::launch_accounts(targets, Attention::Front, cx), cx);
    }

    fn run(&mut self, targets: Vec<Account>, script: PathBuf, cx: &mut Context<Self>) {
        self.run_with(targets, script, None, None, cx);
    }

    fn run_with(
        &mut self,
        targets: Vec<Account>,
        script: PathBuf,
        chosen: Option<Values>,
        noted: Option<Noted>,
        cx: &mut Context<Self>,
    ) {
        let values = match chosen {
            Some(chosen) => Ok(chosen),
            None => script_inputs::values(&script, cx),
        };
        let agreed = noted
            .map(|noted| self.agree(noted, &targets, &script, cx))
            .unwrap_or_default();
        let targets: Vec<_> = targets.iter().map(Account::id).collect();
        let Ok(values) = values else {
            self.checking.retain(|id, _| !targets.contains(id));
            let accepted = PendingRuns::edit(cx).accept();
            return self.run_now(targets, script, None, &agreed, accepted, cx);
        };
        self.check_run(targets, script, values, agreed, cx);
    }

    fn check_run(
        &mut self,
        targets: Vec<AccountId>,
        script: PathBuf,
        values: Values,
        agreed: Agreed,
        cx: &mut Context<Self>,
    ) {
        let pending = PendingRuns::edit(cx);
        let accepted = pending.accept();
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
                let read = match read {
                    Err(InputError::DotnetUnavailable(error)) => {
                        return this.runtime_failed(error, None, cx);
                    }
                    read => read,
                };
                match commands::launch_values(&read, values, agreed.typed) {
                    Ok(values) => {
                        let values = Some(Arc::new(values));
                        this.run_now(targets, script, values, &agreed, accepted, cx);
                    }
                    Err(refused) => this.refuse(refusal(&refused), cx),
                }
            });
        })
        .detach();
    }

    fn agree(
        &self,
        Noted {
            same,
            values,
            typed,
        }: Noted,
        targets: &[Account],
        script: &Path,
        cx: &App,
    ) -> Agreed {
        let (values, shown) = (values.as_ref(), Accepted::default());
        let presences = TabRegistry::presences(targets.iter().map(Account::id), cx);
        let conflicts = targets
            .iter()
            .filter_map(|account| {
                let presence = &presences[&account.id()];
                match RunPlan::of(account, presence, script, values, same, shown, cx) {
                    RunPlan::Start(conflict) => conflict.map(|conflict| *conflict),
                    RunPlan::Leave | RunPlan::LogIn => None,
                }
            })
            .collect();
        Agreed {
            same,
            typed,
            conflicts,
        }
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
        agreed: &Agreed,
        accepted: Accepted,
        cx: &mut Context<Self>,
    ) {
        let presences = TabRegistry::presences(targets.iter().cloned(), cx);
        let mut runs = Vec::new();
        let mut logins = Vec::new();
        let mut conflicts = Vec::new();
        for account in AccountsStore::read(cx).named(&targets) {
            let presence = &presences[&account.id()];
            let (same, wanted) = (agreed.same, values.as_deref());
            let plan = match agreed.stops(&account.id(), presence, accepted, cx) {
                Some(conflict) => RunPlan::Start(Some(Box::new(conflict.clone()))),
                None => RunPlan::of(&account, presence, &script, wanted, same, accepted, cx),
            };
            match plan {
                RunPlan::Leave => {}
                RunPlan::LogIn => logins.push(account),
                RunPlan::Start(conflict) => {
                    conflicts.extend(conflict.map(|conflict| *conflict));
                    runs.push(account);
                }
            }
        }
        if runs.is_empty() {
            return self.launch(logins, cx);
        }
        let Some(values) = values else {
            return self.refuse(INPUTS_UNREADABLE, cx);
        };
        if !conflicts
            .iter()
            .all(|found| agreed.conflicts.iter().any(|seen| seen.same(found)))
        {
            let targets = runs.iter().chain(&logins).map(Account::id).collect();
            return self.ask(
                Ask::Run {
                    targets,
                    script,
                    values,
                    agreed: Agreed {
                        conflicts,
                        ..*agreed
                    },
                },
                cx,
            );
        }
        let step = ResolvedStep {
            script,
            values,
            preset: None,
        };
        self.report(
            commands::run_accounts(runs, logins, &presences, accepted, step, cx),
            cx,
        );
    }

    fn choose_file(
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

    fn drawn_fleet(&self, cx: &App) -> Arc<FleetSnapshot> {
        redacted::fleet(self.fleet.read(cx).snapshot(), cx)
    }

    fn stop(&mut self, targets: Vec<Account>, picks: HashSet<AccountId>, cx: &mut Context<Self>) {
        let presences = self.presences(cx);
        let found = stoppable(
            targets
                .iter()
                .filter_map(|account| Some((account.id(), presences.get(&account.id())?))),
            cx,
        );
        self.ask_stop(found, None, picks, &presences, cx);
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
        self.ask_stop(found, Some(setup), HashSet::new(), &presences, cx);
    }

    fn ask_stop(
        &mut self,
        found: StoppableMembers,
        setup: Option<(SetupId, String)>,
        picks: HashSet<AccountId>,
        presences: &HashMap<AccountId, Presence>,
        cx: &mut Context<Self>,
    ) {
        if found.is_empty() {
            return;
        }
        let targets = found.all();
        let named = AccountsStore::read(cx).named(&targets);
        let scripts: Option<HashSet<&Path>> = targets
            .iter()
            .map(|id| presences.get(id)?.running_or_queued())
            .collect();
        let script = scripts
            .filter(|scripts| scripts.len() == 1)
            .and_then(|scripts| scripts.into_iter().next())
            .map(|script| script_catalog::name(script, cx));
        let live = |account: &Account| presences.get(&account.id()).and_then(Presence::live);
        let prompt = StopPrompt {
            setup,
            one: match named.as_slice() {
                [one] => Some(one.clone()),
                _ => None,
            },
            script,
            count: named.len(),
            stays: named
                .iter()
                .filter(|account| live(account).is_some())
                .cloned()
                .collect(),
            queues: named
                .iter()
                .filter_map(live)
                .filter(|summary| summary.script.waiting > 0 && summary.script.playing)
                .count(),
            online: named
                .iter()
                .filter_map(live)
                .all(|summary| summary.login == Login::Online),
            cancels_login: targets.iter().any(|id| {
                matches!(
                    presences.get(id),
                    Some(Presence::Waiting(Waits::ToLogIn(_)))
                )
            }),
        };
        let targets = named
            .into_iter()
            .map(|account| Seen::now(account, presences, cx))
            .collect();
        self.ask(
            Ask::Stop {
                targets,
                picks,
                prompt,
            },
            cx,
        );
    }

    fn stop_now(
        &mut self,
        targets: Vec<Seen>,
        picks: HashSet<AccountId>,
        whole_setup: bool,
        cx: &mut Context<Self>,
    ) {
        let current = self.presences(cx);
        let (targets, refused) = if whole_setup {
            let everyone = targets.into_iter().map(|seen| seen.account);
            (everyone.collect(), Vec::new())
        } else {
            Seen::split_changed(targets, &current)
        };
        let ids: Vec<_> = targets
            .iter()
            .map(Account::id)
            .filter(|id| {
                current
                    .get(id)
                    .is_some_and(|presence| crate::tabs::setup::can_stop(id, presence, cx))
            })
            .collect();
        commands::stop_accounts(&ids, cx);
        self.answered("stop the script on", picks, refused, cx);
    }

    fn close(&mut self, targets: Vec<Account>, picks: HashSet<AccountId>, cx: &mut Context<Self>) {
        let presences = self.presences(cx);
        let running = targets
            .iter()
            .filter(|account| presences.get(&account.id()).is_some_and(Presence::mid_run))
            .count();
        let targets: Vec<_> = targets
            .into_iter()
            .map(|account| {
                let mut seen = Seen::now(account, &presences, cx);
                seen.cancel_launch = presences
                    .get(&seen.account.id())
                    .is_some_and(Presence::waiting_to_open);
                seen
            })
            .collect();
        let launches = targets.iter().filter(|seen| seen.cancel_launch).count();
        if launches == 0 && (running == 0 || !crate::settings::confirm_close(cx)) {
            self.close_seen(targets, picks, cx);
        } else {
            self.ask(
                Ask::Close {
                    targets,
                    picks,
                    running,
                    launches,
                },
                cx,
            );
        }
    }

    fn close_seen(
        &mut self,
        targets: Vec<Seen>,
        picks: HashSet<AccountId>,
        cx: &mut Context<Self>,
    ) {
        let (targets, refused) = Seen::split_changed(targets, &self.presences(cx));
        self.close_now(targets, cx);
        self.answered("close", picks, refused, cx);
    }

    fn close_now(&mut self, targets: Vec<Account>, cx: &mut Context<Self>) {
        self.report(commands::close_accounts(targets, cx), cx);
    }

    fn show_account(&mut self, account: Account, cx: &mut Context<Self>) {
        self.report(commands::show_account(account, cx), cx);
    }

    fn restart(
        &mut self,
        targets: Vec<Account>,
        picks: HashSet<AccountId>,
        cx: &mut Context<Self>,
    ) {
        let refused = targets
            .into_iter()
            .filter_map(|account| {
                let target = commands::ScriptTarget::Account(account.id(), Attention::Background);
                let refused = commands::restart_script(target, cx).err()?;
                Some((account, refusal(&refused)))
            })
            .collect();
        self.answered("restart the script on", picks, refused, cx);
    }

    fn set_filter(&mut self, filter: Option<Standing>, cx: &mut Context<Self>) {
        if self.filter == filter {
            return;
        }
        self.filter = filter;
        self.grid_scroll.set_offset(Default::default());
        cx.notify();
    }

    fn shown(&self, cx: &App) -> Vec<Account> {
        self.rows(self.fleet.read(cx).snapshot(), Instant::now(), cx)
            .into_iter()
            .filter(|row| self.shows(row))
            .map(|row| row.account)
            .collect()
    }

    fn picked(&self, cx: &App) -> Vec<Account> {
        let mut shown = self.shown(cx);
        shown.retain(|account| self.checked.contains(&account.id()));
        shown
    }

    fn select_shown(&mut self, cx: &mut Context<Self>) {
        if self.page.account().is_some() {
            return;
        }
        self.checked = self.shown(cx).iter().map(Account::id).collect();
        self.check_stale_servers(cx);
        cx.notify();
    }

    fn pick(&mut self, id: AccountId, reach: bool, cx: &mut Context<Self>) {
        let shown: Vec<AccountId> = self.shown(cx).iter().map(Account::id).collect();
        let at = |wanted: &AccountId| shown.iter().position(|id| id == wanted);
        let Some(to) = at(&id) else {
            return;
        };
        let last = self.cursor.as_ref().filter(|_| reach);
        let from = last.and_then(at).unwrap_or(to);
        let reached = &shown[from.min(to)..=from.max(to)];
        if self.checked.contains(&id) {
            self.checked.retain(|id| !reached.contains(id));
        } else {
            self.checked.extend(reached.iter().cloned());
            self.check_stale_servers(cx);
        }
        self.cursor = Some(id);
        cx.notify();
    }

    fn clear_selection(&mut self, cx: &mut Context<Self>) {
        self.checked.clear();
        cx.notify();
    }

    fn focus_search(&mut self, _: &FocusSearch, window: &mut Window, cx: &mut Context<Self>) {
        let search = match self.run.as_ref().filter(|run| run.open) {
            Some(run) => Some(run.picker.search.clone()),
            None if self.dialog_open() => None,
            None => self.log_search(cx),
        };
        match search {
            Some(search) => search.update(cx, |search, cx| search.focus_query(window, cx)),
            None => cx.propagate(),
        }
    }

    fn start_key(&mut self, cx: &mut Context<Self>) {
        if self.run.as_ref().is_some_and(|run| run.open) {
            self.start_run(cx);
        } else if !self.dialog_open() {
            self.start_current(cx);
        }
    }

    fn key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let modifiers = event.keystroke.modifiers;
        if event.keystroke.key == "enter" && modifiers == gpui::Modifiers::command() {
            if !event.is_held {
                self.start_key(cx);
            }
            return cx.stop_propagation();
        }
        if self.dialog_open() {
            return;
        }
        if event.keystroke.key == "escape" && !event.is_held && !modifiers.modified() {
            if !self.cancel_rename(window, cx) {
                self.dismiss_key(cx);
            }
            return cx.stop_propagation();
        }
        if !self.focus.is_focused(window) || self.page.account().is_some() {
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
                self.pick(shown[at].id(), false, cx);
                cx.stop_propagation();
                return;
            }
            ("enter", Some(at)) => {
                self.open_page(shown[at].id(), cx);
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
            || self.schedule.is_some()
            || self.setup_form.as_ref().is_some_and(|form| form.open)
            || self.run.as_ref().is_some_and(|run| run.open)
            || self.search.as_ref().is_some_and(|search| search.open)
            || self.confirm.as_ref().is_some_and(|confirm| confirm.open)
            || self.moving.as_ref().is_some_and(|moving| moving.open)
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

    fn confirm(&mut self, cx: &mut Context<Self>) {
        let Some(ask) = self.answer(cx) else {
            return;
        };
        match ask {
            Ask::Start { setup, busy, .. } => {
                self.start_setup(setup, Conflicts::Confirmed(busy), cx)
            }
            Ask::Run {
                targets,
                script,
                values,
                agreed,
            } => {
                let values = Arc::unwrap_or_clone(values);
                self.check_run(targets, script, values, agreed, cx)
            }
            Ask::Stop {
                targets,
                picks,
                prompt,
            } => self.stop_now(targets, picks, prompt.setup.is_some(), cx),
            Ask::Close { targets, picks, .. } => self.close_seen(targets, picks, cx),
            Ask::Delete {
                setup, revision, ..
            } => match self.delete_setup(setup, revision, cx) {
                Ok(()) => {}
                Err(SetupUpdateError::Stale) => {
                    self.warn(Topic::Edits, "Accounts or setups changed. Try again.")
                }
                Err(error) => self.warn(Topic::Edits, error.to_string()),
            },
            Ask::Skip { tab, revision, .. } => self.skip_now(tab, revision, cx),
            Ask::Clear { tab, revision, .. } => self.clear_now(tab, revision, cx),
            Ask::Remove { account } => self.remove(&account.id(), cx),
        }
    }

    fn start_free(&mut self, cx: &mut Context<Self>) {
        if let Some(Ask::Start { setup, .. }) = self.answer(cx) {
            self.start_setup(setup, Conflicts::Skip, cx);
        }
    }

    fn start_current(&mut self, cx: &mut Context<Self>) {
        if self.page.account().is_some() || !self.picked(cx).is_empty() {
            return;
        }
        let startable = self
            .setup(cx)
            .filter(|setup| {
                !setup.queue.is_empty() && !AccountsStore::read(cx).named(&setup.members).is_empty()
            })
            .map(Setup::id);
        if let Some(id) = startable {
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
                Err(Unstarted::Unreadable) => {
                    if let Some(error) = AccountsStore::read(cx).open_error().cloned() {
                        this.refuse(error, cx);
                    }
                }
                Err(Unstarted::Gone) => this.refuse(SETUP_GONE, cx),
                Err(Unstarted::DotnetUnavailable { failure, step }) => {
                    this.runtime_failed(failure, step, cx)
                }
                Err(Unstarted::NoScript) => this.refuse(NO_SCRIPT, cx),
                Err(Unstarted::NoMembers) => this.refuse(NO_MEMBERS, cx),
                Err(Unstarted::PlayersFailed) => this.refuse(
                    "The game couldn't start. Reopen the affected tabs and try again.",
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
            "The launch stopped before .NET was ready. Try again.".into()
        };
        self.refuse(at_step(step, &message), cx);
    }

    fn refuse(&mut self, text: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.warn(Topic::Actions, text);
        cx.notify();
    }

    fn edit(&mut self, account: Option<&Account>, cx: &mut Context<Self>) {
        let draft = account.map(Draft::of).unwrap_or_default();
        let username = input(draft.username, |cx| Input::new("Username", cx), cx);
        let password = input(
            draft.password,
            |cx| Input::new("Password", cx).password(),
            cx,
        );
        let inputs = [&username, &password].map(|input| cx.subscribe(input, Self::input_event));
        let editing = account.map(Account::id);
        let saved_mode = editing.as_ref().map_or(ClientMode::default(), |id| {
            account_settings::client_mode(id, cx)
        });
        self.form = Some(Form {
            open: true,
            editing,
            username,
            password,
            server: draft.server,
            saved_mode,
            mode: draft.client_mode,
            error: None,
            _inputs: inputs,
        });
        self.check_stale_servers(cx);
        cx.notify();
    }

    fn input_event(&mut self, _: Entity<Input>, event: &InputEvent, cx: &mut Context<Self>) {
        match event {
            InputEvent::Submitted => self.save(cx),
            InputEvent::Changed => {
                if let Some(form) = &mut self.form
                    && form.error.take().is_some()
                {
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

    fn follow_rename(&mut self, from: &AccountId, to: &AccountId) {
        if self.checked.remove(from) {
            self.checked.insert(to.clone());
        }
        if self.cursor.as_ref() == Some(from) {
            self.cursor = Some(to.clone());
        }
        if let Page::Account { id, .. } = &mut self.page
            && id == from
        {
            *id = to.clone();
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
        if let Some(blocked) = renamed.and_then(|old| busy(old, cx)) {
            form.error = Some(Problem::Username(blocked.into()));
            cx.notify();
            return;
        }
        match AccountsStore::save_account(form.editing.as_ref(), draft, cx) {
            Ok(id) => {
                form.open = false;
                let username = form.username.entity_id();
                let editing = form.editing.clone();
                if let Some(old) = &editing {
                    self.follow_rename(old, &id);
                }
                let manager = cx.weak_entity();
                AccountsStore::on_failure(cx, move |error, cx| {
                    let _ = manager.update(cx, |manager, cx| {
                        if let Some(old) = &editing {
                            manager.follow_rename(&id, old);
                        }
                        if let Some(form) = &mut manager.form
                            && form.username.entity_id() == username
                        {
                            form.open = true;
                            form.error = Some(Problem::Other(error));
                            cx.notify();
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
                    SaveError::Invalid(Invalid::Missing) | SaveError::Io(_) => {
                        Problem::Other(message)
                    }
                });
            }
        }
        cx.notify();
    }

    fn remove(&mut self, id: &AccountId, cx: &mut Context<Self>) {
        self.settle(Topic::Actions);
        if let Some(blocked) = busy(id, cx) {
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
            Err(error) => self.warn(Topic::Edits, SaveError::from(error).to_string()),
        }
        cx.notify();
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
        self.new_setup(members, queue, window, cx);
    }

    fn add_to_setup(&mut self, id: SetupId, targets: Vec<Account>, cx: &mut Context<Self>) {
        let members = targets.iter().map(Account::id);
        match AccountsStore::edit_setup(id, |setup| setup.add(members), cx) {
            Ok(()) => self.settle(Topic::Edits),
            Err(error) => self.warn(Topic::Edits, SetupError::from(error).to_string()),
        }
        cx.notify();
    }

    fn duplicate_setup(&mut self, id: SetupId, cx: &mut Context<Self>) {
        match AccountsStore::duplicate_setup(id, cx) {
            Ok(Some(copy)) => {
                self.settle(Topic::Edits);
                let (manager, asked_from) = (cx.weak_entity(), self.page.clone());
                AccountsStore::after_save(cx, move |cx| {
                    let _ = manager.update(cx, |manager, cx| {
                        if manager.page == asked_from {
                            manager.set_page(Page::Overview(Scope::Setup(copy)), cx);
                        }
                    });
                });
            }
            Ok(None) => {}
            Err(error) => self.warn(Topic::Edits, SetupError::from(error).to_string()),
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
        cx: &mut Context<Self>,
    ) -> Result<(), SetupUpdateError> {
        let manager = cx.weak_entity();
        let saved = move |schedule, cx: &mut App| {
            let _ = manager.update(cx, |manager, cx| {
                manager.report_schedule_change(schedule);
                cx.notify();
            });
        };
        commands::delete_setup(id, Some(revision), saved, cx)?;
        self.leave_missing_page(cx);
        cx.notify();
        Ok(())
    }

    fn keep_clock(&mut self, ticking: bool, cx: &mut Context<Self>) {
        clock::keep(&mut self.clock, ticking, |_, cx| cx.notify(), cx);
    }
}

#[cfg(test)]
mod tests;
