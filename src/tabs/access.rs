use std::{
    collections::HashMap,
    path::PathBuf,
    rc::{Rc, Weak},
    sync::Arc,
};

use gpui::{App, Entity, EntityId, SharedString, Subscription, Task};

use super::{
    dialogs::{ActiveDialog, DialogQueueChanged, DialogReply},
    inspector::{self, InputRead},
    jobs::{JobEvent, JobRequest, Queue, ScriptPhase},
    launches::Attention,
    presence::{Home, Login, Presence, PresenceChanged, Summary, TabSummaryChanged},
    queue::QueuedJobId,
    registry::{TabPlayer, TabRegistry, TabWindow, TabsChanged},
    script::{QueuedJobSummary, ScriptHost},
    script_log::ScriptLog,
    setup::{DispatchOutcome, SetupWindows},
};
use crate::{
    accounts::{Account, AccountId, AccountsStore},
    ids::TabId,
    ruffle::PlayerExit,
    script_inputs::Values,
    scripting::{DialogId, Launch, SkuaDiscovery},
};

type ObserveTabs = fn(fn(&mut App), fn(&mut App), &mut App) -> TabObserver;
type PresenceSource = Box<dyn Fn(&mut HashMap<AccountId, Presence>, &App)>;

pub(super) struct TabAccess {
    stop_accounts: fn(&[AccountId], &mut App),
    account_command: fn(Account, AccountCommand, Attention, &mut App) -> Task<DispatchOutcome>,
    rename_setup: fn(crate::accounts::setups::SetupId, &str, &mut App),
    pub(super) setup: &'static SetupWindows,
    pub(super) count: fn(&App) -> usize,
    presences: PresenceSource,
    collect: fn(&mut TabObserver, &mut TabState, &mut App),
    find: fn(u64, &App) -> Option<TabHandle>,
    account_tab: fn(&AccountId, &App) -> Option<u64>,
    waiting_request: fn(&AccountId, &App) -> Option<QueuedJobId>,
    observe: ObserveTabs,
}

impl TabAccess {
    pub(super) fn new<W: TabWindow>() -> Self {
        Self {
            setup: &W::SETUP_WINDOWS,
            account_command: dispatch_account::<W>,
            rename_setup: W::rename_setup,
            stop_accounts: W::stop_accounts,
            count: |cx| {
                W::live(cx)
                    .map(|game| game.client.read(cx).sessions().len())
                    .sum()
            },
            presences: Box::new(|presences, cx| {
                W::read_presences(W::live(cx).map(|game| game.client.read(cx)), presences, cx);
            }),
            collect: TabObserver::follow::<W>,
            find: TabHandle::find::<W>,
            account_tab: |id, cx| {
                W::live(cx).find_map(|game| {
                    let client = game.client.read(cx);
                    let tab = &client.sessions()[client.session_of(id, cx)?];
                    Some(tab.view.read(cx).tab_id().number())
                })
            },
            waiting_request: |id, cx| {
                W::live(cx).find_map(|game| {
                    let launches = &game.client.read(cx).group().launches;
                    launches.queue.latest_request(id)
                })
            },
            observe: TabObserver::new::<W>,
        }
    }
}

#[derive(Default)]
pub(crate) struct PendingRuns(HashMap<AccountId, Rc<()>>);

impl gpui::Global for PendingRuns {}

#[derive(Clone, Debug)]
pub(crate) struct PendingRun(Weak<()>);

impl PendingRun {
    pub(crate) fn wanted(&self) -> bool {
        self.0.strong_count() > 0
    }
}

impl PartialEq for PendingRun {
    fn eq(&self, other: &Self) -> bool {
        Weak::ptr_eq(&self.0, &other.0)
    }
}

impl PendingRuns {
    pub(crate) fn edit(cx: &mut App) -> &mut Self {
        let runs = cx.default_global::<Self>();
        runs.0.retain(|_, run| Rc::weak_count(run) > 0);
        runs
    }

    pub(crate) fn start(&mut self, account: &AccountId) -> PendingRun {
        self.cancel(account);
        self.append(account)
    }

    pub(crate) fn append(&mut self, account: &AccountId) -> PendingRun {
        PendingRun(Rc::downgrade(self.0.entry(account.clone()).or_default()))
    }

    pub(crate) fn cancel(&mut self, account: &AccountId) {
        self.0.remove(account);
    }

    pub(crate) fn current(account: &AccountId, cx: &App) -> Option<PendingRun> {
        let run = cx.try_global::<Self>()?.0.get(account)?;
        Some(PendingRun(Rc::downgrade(run)))
    }
}

pub(crate) enum AccountCommand {
    Launch,
    Run {
        job: JobRequest,
        wanted: PendingRun,
        require_idle: bool,
    },
    Close,
}

fn dispatch_account<W: TabWindow>(
    account: Account,
    command: AccountCommand,
    attention: Attention,
    cx: &mut App,
) -> Task<DispatchOutcome> {
    let home = (!matches!(command, AccountCommand::Close)).then_some(Home::Shared);
    let pending = match &command {
        AccountCommand::Launch => {
            let id = account.id();
            let wanted = PendingRuns::edit(cx).append(&id);
            Some((id, wanted, false))
        }
        AccountCommand::Run {
            wanted,
            require_idle,
            ..
        } => Some((account.id(), wanted.clone(), *require_idle)),
        AccountCommand::Close => None,
    };
    W::act_on(
        vec![account],
        home,
        attention,
        move |cx| {
            pending.as_ref().is_none_or(|(id, wanted, require_idle)| {
                wanted.wanted()
                    && AccountsStore::read(cx).account(id).is_some()
                    && TabRegistry::account_tab(id, cx).is_none()
                    && (!*require_idle
                        || TabRegistry::presences([id.clone()], cx)[id]
                            .queued()
                            .is_none())
            })
        },
        move |client, account, window, cx| match &command {
            AccountCommand::Launch => client.launch(account, attention, window, cx),
            AccountCommand::Run { job, .. } => {
                client.run_script(account, job.clone(), attention, window, cx)
            }
            AccountCommand::Close => client.close_account(&account.id(), window, cx),
        },
        cx,
    )
}

pub(crate) fn stop_accounts(accounts: &[AccountId], cx: &mut App) {
    let pending = PendingRuns::edit(cx);
    for account in accounts {
        pending.cancel(account);
    }
    if let Some(access) = TabRegistry::access(cx) {
        (access.stop_accounts)(accounts, cx);
    }
}

impl TabRegistry {
    pub(super) fn access(cx: &App) -> Option<&TabAccess> {
        cx.try_global::<Self>()?.access.as_ref()
    }

    pub(crate) fn account_command(
        account: Account,
        command: AccountCommand,
        attention: Attention,
        cx: &mut App,
    ) -> Task<DispatchOutcome> {
        let Some(access) = Self::access(cx) else {
            return Task::ready(DispatchOutcome::Unreached);
        };
        (access.account_command)(account, command, attention, cx)
    }

    pub(crate) fn rename_setup(id: crate::accounts::setups::SetupId, name: &str, cx: &mut App) {
        if let Some(access) = Self::access(cx) {
            (access.rename_setup)(id, name, cx);
        }
    }

    pub(crate) fn account_tab(account: &AccountId, cx: &App) -> Option<u64> {
        (Self::access(cx)?.account_tab)(account, cx)
    }

    pub(crate) fn find(number: u64, cx: &App) -> Option<TabHandle> {
        (Self::access(cx)?.find)(number, cx)
    }

    pub(crate) fn waiting_request(account: &AccountId, cx: &App) -> Option<QueuedJobId> {
        (Self::access(cx)?.waiting_request)(account, cx)
    }

    #[cfg(test)]
    pub(crate) fn supply_presences(
        source: impl Fn(&AccountId) -> Presence + 'static,
        cx: &mut App,
    ) {
        let access = cx.global_mut::<Self>().access.as_mut().unwrap();
        access.presences = Box::new(move |presences, _| {
            for (id, presence) in presences {
                *presence = source(id);
            }
        });
        access.collect = |_, state, cx| {
            (Self::access(cx).unwrap().presences)(&mut state.presences, cx);
            if let Some(tabs) = cx.try_global::<SuppliedTabs>() {
                state.tabs = tabs.0.clone();
            }
        };
    }

    #[cfg(test)]
    pub(crate) fn supply_handles(
        account_tab: fn(&AccountId, &App) -> Option<u64>,
        find: fn(u64, &App) -> Option<TabHandle>,
        cx: &mut App,
    ) {
        let access = cx.global_mut::<Self>().access.as_mut().unwrap();
        access.account_tab = account_tab;
        access.find = find;
    }

    #[cfg(test)]
    pub(crate) fn supply_tabs(tabs: Vec<TabSummary>, cx: &mut App) {
        use gpui::BorrowAppContext as _;
        cx.set_global(SuppliedTabs(tabs));
        cx.update_global::<Self, _>(|_, _| {});
    }

    pub(crate) fn presences(
        accounts: impl IntoIterator<Item = AccountId>,
        cx: &App,
    ) -> HashMap<AccountId, Presence> {
        let mut presences = Self::initial(accounts, cx);
        if let Some(access) = Self::access(cx) {
            (access.presences)(&mut presences, cx);
        }
        presences
    }

    pub(crate) fn observe(
        mark: fn(&mut App),
        activity: fn(&mut App),
        cx: &mut App,
    ) -> Option<TabObserver> {
        Some((Self::access(cx)?.observe)(mark, activity, cx))
    }
}

#[cfg(test)]
struct SuppliedTabs(Vec<TabSummary>);

#[cfg(test)]
impl gpui::Global for SuppliedTabs {}

#[derive(Clone, PartialEq)]
pub(crate) struct TabControls {
    pub(crate) revision: u64,
    pub(crate) run: bool,
    pub(crate) replace: bool,
    pub(crate) stop: bool,
    pub(crate) login: bool,
}

impl TabControls {
    fn read(tab: &impl TabPlayer) -> Self {
        Self {
            revision: tab.control_revision(),
            run: tab.can_run(),
            replace: tab.can_replace(),
            stop: tab.can_stop(),
            login: tab.signed_out(),
        }
    }
}

#[derive(Default)]
pub(crate) struct TabState {
    pub(crate) presences: HashMap<AccountId, Presence>,
    pub(crate) tabs: Vec<TabSummary>,
    pub(crate) loaded: Vec<PathBuf>,
}

#[derive(Clone, PartialEq)]
pub(crate) struct TabSummary {
    pub(crate) account: Option<AccountId>,
    pub(crate) active_dialog: Option<Arc<ActiveDialog>>,
    pub(crate) queue: Arc<[QueuedJobSummary]>,
    pub(crate) queue_paused: bool,
    pub(crate) id: TabId,
    pub(crate) setup: Option<SharedString>,
    pub(crate) title: SharedString,
    pub(crate) status: Summary,
    pub(crate) controls: TabControls,
}

impl TabSummary {
    pub(crate) fn read(
        tab: &impl TabPlayer,
        account: Option<AccountId>,
        setup: Option<SharedString>,
        cx: &App,
    ) -> Self {
        let status = tab.script().status();
        Self {
            account,
            active_dialog: tab.dialog_queue().read(cx).active(),
            queue: tab.script().queue_summary(cx),
            queue_paused: !status.playing && (status.waiting > 0 || status.can_stop_queue),
            id: tab.tab_id(),
            setup,
            title: tab.title(),
            status: tab.summary(cx),
            controls: TabControls::read(tab),
        }
    }
}

pub(crate) enum TabCommand {
    ReplyDialog {
        reply_id: DialogId,
        reply: DialogReply,
    },
    Enqueue(PathBuf, Values),
    PauseQueue,
    ResumeQueue,
    SkipCurrent,
    MoveQueued {
        id: QueuedJobId,
        to_index: usize,
    },
    RemoveQueued(QueuedJobId),
    ClearQueue,
    ClearWaiting,
    RestartScript,
    Run(Launch),
    Answer(Launch),
    ReplaceWith(Launch),
    Close,
    SelectServer(String),
    Stop,
    Login,
}

pub(crate) enum Rejected {
    Gone,
    Stopped,
}

type Dispatch = Box<dyn FnOnce(TabCommand, &mut App) -> bool>;

pub(crate) struct TabHandle {
    pub(crate) controls: TabControls,
    pub(crate) latest_request: Option<QueuedJobId>,
    pub(crate) account: Option<AccountId>,
    pub(crate) log: Entity<ScriptLog>,
    exit: PlayerExit,
    dispatch: Dispatch,
}

impl TabHandle {
    fn find<W: TabWindow>(number: u64, cx: &App) -> Option<Self> {
        let (handle, view) = W::live(cx).find_map(|game| {
            let tab = game
                .client
                .read(cx)
                .sessions()
                .iter()
                .find(|tab| tab.view.read(cx).tab_id().number() == number)?;
            Some((game.handle, tab.view.clone()))
        })?;
        let tab = view.read(cx);
        if tab.closing() {
            return None;
        }
        Some(Self {
            controls: TabControls::read(tab),
            latest_request: tab.script().jobs.latest_request(),
            account: tab.account_id(),
            log: tab.script_log().clone(),
            exit: tab.runtime().exit.clone(),
            dispatch: Box::new(move |command, cx| {
                match command {
                    TabCommand::Close => {
                        return handle
                            .update(cx, |client, window, cx| {
                                let Some(index) =
                                    client.sessions().iter().position(|tab| tab.view == view)
                                else {
                                    return false;
                                };
                                client.close_tab(index, window, cx);
                                true
                            })
                            .unwrap_or(false);
                    }
                    TabCommand::SelectServer(server) => {
                        let player = view.read(cx);
                        let Some(account) = player
                            .account_id()
                            .and_then(|id| AccountsStore::read(cx).account(&id))
                        else {
                            return false;
                        };
                        let summary = player.summary(cx);
                        match summary.login {
                            Login::Online
                                if summary
                                    .place
                                    .and_then(|place| place.server)
                                    .is_some_and(|here| here.eq_ignore_ascii_case(&server)) => {}
                            Login::ChooseServer
                            | Login::Online
                            | Login::LoggingIn { .. }
                            | Login::Retrying { .. }
                            | Login::Reconnecting => player
                                .runtime()
                                .sign_in(account.credentials(), Some(server)),
                            _ => return false,
                        }
                    }
                    TabCommand::ReplyDialog { reply_id, reply } => {
                        let queue = view.read(cx).dialog_queue().clone();
                        return queue.update(cx, |queue, cx| queue.reply(reply_id, reply, cx));
                    }
                    TabCommand::Enqueue(entry, values) => {
                        view.update(cx, |view, cx| {
                            view.edit_queue(cx, |queue| {
                                queue.add(entry, values);
                            })
                        });
                    }
                    TabCommand::PauseQueue => {
                        view.update(cx, |view, cx| view.edit_queue(cx, Queue::pause))
                    }
                    TabCommand::ResumeQueue => view.update(cx, |view, cx| {
                        let active = view.script().jobs.has_active_row();
                        view.edit_queue(cx, |queue| queue.resume(active));
                    }),
                    TabCommand::SkipCurrent => {
                        if !view.read(cx).script().status().can_skip {
                            return false;
                        }
                        view.update(cx, ScriptHost::skip_script);
                    }
                    TabCommand::MoveQueued { id, to_index } => {
                        let Some(to) = view.read(cx).script().jobs.movable_target(id, to_index)
                        else {
                            return false;
                        };
                        view.update(cx, |view, cx| {
                            view.edit_queue(cx, |queue| queue.move_entry(id, to))
                        });
                    }
                    TabCommand::RemoveQueued(id) => {
                        if !view.read(cx).script().jobs.removable(id) {
                            return false;
                        }
                        view.update(cx, |view, cx| view.edit_queue(cx, |queue| queue.remove(id)));
                    }
                    TabCommand::ClearQueue => {
                        view.update(cx, |view, cx| view.edit_queue(cx, Queue::clear))
                    }
                    TabCommand::ClearWaiting => {
                        view.update(cx, |view, cx| view.edit_queue(cx, Queue::clear_waiting))
                    }
                    TabCommand::RestartScript => {
                        if !view.read(cx).script().status().can_retry {
                            return false;
                        }
                        view.update(cx, ScriptHost::retry_script);
                    }
                    TabCommand::Stop => match view.read(cx).account_id() {
                        Some(account) => W::stop_accounts(&[account], cx),
                        None => view.update(cx, |view, cx| view.stop_script(cx)),
                    },
                    TabCommand::Login => return W::log_in(&view, cx),
                    TabCommand::ReplaceWith(launch) => view.update(cx, |view, cx| {
                        view.script_event(JobEvent::Replace(launch), cx);
                        view.changed(cx);
                    }),
                    TabCommand::Run(launch) => {
                        view.update(cx, |view, cx| view.start_script(launch, cx))
                    }
                    TabCommand::Answer(launch) => {
                        let asking =
                            view.read(cx)
                                .script()
                                .status()
                                .shown
                                .as_ref()
                                .is_some_and(|shown| {
                                    shown.phase == ScriptPhase::Asking
                                        && shown.entry == launch.entry
                                });
                        if !asking {
                            return false;
                        }
                        view.update(cx, |view, cx| view.start_script(launch, cx))
                    }
                }
                true
            }),
        })
    }

    pub(crate) fn check_inputs(
        self,
        entry: PathBuf,
        cx: &mut App,
    ) -> impl Future<Output = Option<InputRead>> + use<> {
        let read = inspector::read_for_tab(entry, self.exit, SkuaDiscovery::Explicit, cx);
        async move { read.await.map(|(read, _)| read) }
    }

    pub(crate) fn dispatch(self, command: TabCommand, cx: &mut App) -> Result<(), Rejected> {
        let closing = matches!(command, TabCommand::Close);
        if !closing && self.exit.stopped() {
            return Err(Rejected::Stopped);
        }
        let login = matches!(command, TabCommand::Login);
        let supersedes = matches!(
            command,
            TabCommand::Close
                | TabCommand::RestartScript
                | TabCommand::Stop
                | TabCommand::Run(_)
                | TabCommand::Answer(_)
                | TabCommand::ReplaceWith(_)
        );
        if !(self.dispatch)(command, cx) {
            return Err(if login || closing {
                Rejected::Gone
            } else {
                Rejected::Stopped
            });
        }
        if supersedes && let Some(id) = &self.account {
            PendingRuns::edit(cx).cancel(id);
        }
        if !closing && self.exit.stopped() {
            return Err(Rejected::Stopped);
        }
        Ok(())
    }
}

pub(crate) struct TabObserver {
    mark: fn(&mut App),
    activity: fn(&mut App),
    clients: HashMap<EntityId, [Subscription; 2]>,
    views: HashMap<EntityId, [Subscription; 3]>,
    _new_clients: Subscription,
}

impl TabObserver {
    fn new<W: TabWindow>(mark: fn(&mut App), activity: fn(&mut App), cx: &mut App) -> Self {
        Self {
            mark,
            activity,
            clients: HashMap::new(),
            views: HashMap::new(),
            _new_clients: cx.observe_new::<W>(move |_, _, cx| mark(cx)),
        }
    }

    pub(crate) fn scan(observer: Option<&mut Self>, cx: &mut App) -> TabState {
        let accounts = AccountsStore::read(cx).accounts().iter().map(Account::id);
        let mut state = TabState {
            presences: TabRegistry::initial(accounts, cx),
            ..Default::default()
        };
        if let (Some(observer), Some(access)) = (observer, TabRegistry::access(cx)) {
            (access.collect)(observer, &mut state, cx);
        }
        state
    }

    fn follow<W: TabWindow>(&mut self, state: &mut TabState, cx: &mut App) {
        let mark = self.mark;
        let activity = self.activity;
        let mut clients = std::mem::take(&mut self.clients);
        let mut views = std::mem::take(&mut self.views);
        let mut subscriptions = Vec::new();
        let mut live = Vec::new();
        for game in W::live(cx) {
            let setup = game.home.name().cloned();
            let client = game.client;
            client.read(cx).collect_presences(
                &mut state.presences,
                |session, linked| {
                    let view = &session.view;
                    let player = view.read(cx);
                    state.loaded.extend(player.script().entry().cloned());
                    let tab = TabSummary::read(player, linked, setup.clone(), cx);
                    let summary = tab.account.as_ref().map(|_| tab.status.clone());
                    state.tabs.push(tab);
                    subscriptions.push(view.clone());
                    summary
                },
                cx,
            );
            live.push(client);
        }
        for client in live {
            let id = client.entity_id();
            self.clients.insert(
                id,
                clients.remove(&id).unwrap_or_else(|| {
                    [
                        cx.subscribe(&client, move |_, _: &TabsChanged, cx| mark(cx)),
                        cx.observe_release(&client, move |_, cx| mark(cx)),
                    ]
                }),
            );
        }
        for view in subscriptions {
            let id = view.entity_id();
            self.views.insert(
                id,
                views.remove(&id).unwrap_or_else(|| {
                    [
                        cx.subscribe(
                            &view.read(cx).dialog_queue().clone(),
                            move |_, _: &DialogQueueChanged, cx| mark(cx),
                        ),
                        cx.subscribe(
                            &view,
                            move |_, change: &TabSummaryChanged, cx| match change {
                                TabSummaryChanged::Activity => activity(cx),
                                TabSummaryChanged::State => mark(cx),
                            },
                        ),
                        cx.subscribe(&view, move |_, _: &PresenceChanged, cx| mark(cx)),
                    ]
                }),
            );
        }
        state.tabs.sort_by(|a, b| a.setup.cmp(&b.setup));
    }
}

#[cfg(test)]
impl TabRegistry {
    pub(crate) fn bind_commands(
        setup: &'static SetupWindows,
        find: fn(u64, &App) -> Option<TabHandle>,
        stop_accounts: fn(&[AccountId], &mut App),
        cx: &mut App,
    ) {
        cx.default_global::<Self>().access = Some(TabAccess {
            setup,
            account_command: |_, _, _, _| Task::ready(DispatchOutcome::Unreached),
            rename_setup: |_, _, _| {},
            find,
            account_tab: |_, _| None,
            waiting_request: |_, _| None,
            stop_accounts,
            count: |_| 0,
            presences: Box::new(|_, _| {}),
            collect: |_, _, _| unreachable!(),
            observe: |_, _, _| unreachable!(),
        });
    }
}

#[cfg(test)]
impl TabHandle {
    pub(crate) fn test(
        controls: TabControls,
        log: Entity<ScriptLog>,
        dispatch: impl FnOnce(TabCommand, &mut App) -> bool + 'static,
    ) -> Self {
        Self {
            controls,
            latest_request: None,
            account: None,
            log,
            exit: PlayerExit::default(),
            dispatch: Box::new(dispatch),
        }
    }
}
