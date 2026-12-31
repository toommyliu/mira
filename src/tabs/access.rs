use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, HashSet},
    path::PathBuf,
    rc::{Rc, Weak},
    sync::Arc,
};

use futures::{FutureExt as _, channel::oneshot, future::Shared};
use gpui::{App, Entity, EntityId, SharedString, Subscription, Task};

use super::{
    dialogs::{ActiveDialog, DialogQueueChanged, DialogReply},
    inspector::{self, InputRead},
    jobs::{BatchMode, JobEvent, JobRequest, Queue, ResolvedStep},
    launches::Attention,
    presence::{Home, Login, Presence, PresenceChanged, Summary, TabSummaryChanged},
    queue::QueuedJobId,
    registry::{TabPlayer, TabRegistry, TabWindow, TabsChanged},
    resume::{CapturedWork, RestoredWork},
    script::{QueuedJobSummary, ScriptHost},
    script_log::ScriptLog,
    setup::{Dispatch, DispatchOutcome},
};
use crate::{
    accounts::{Account, AccountId, AccountsStore, setups::SetupId},
    ids::TabId,
    script_inputs::Values,
    scripting::{DialogId, Launch, SkuaDiscovery},
    session::PlayerExit,
};

pub(super) struct PendingWork {
    run: PendingRun,
    jobs: PendingJobs,
}

enum PendingJobs {
    New(Queue),
    Restored(RefCell<Option<RestoredWork>>),
}

impl PendingWork {
    pub(super) fn take_restored(&self) -> Option<RestoredWork> {
        match &self.jobs {
            PendingJobs::New(_) => None,
            PendingJobs::Restored(work) => work.take(),
        }
    }

    pub(super) fn stop_restored(&self, ids: &HashSet<QueuedJobId>) {
        if let PendingJobs::Restored(work) = &self.jobs {
            work.borrow_mut()
                .take_if(|work| work.jobs().any(|(id, _)| ids.contains(&id)));
        }
    }

    fn restores(&self) -> bool {
        matches!(self.jobs, PendingJobs::Restored(_))
    }

    fn cancelled(&self) -> bool {
        matches!(&self.jobs, PendingJobs::Restored(work) if work.borrow().is_none())
    }

    pub(super) fn capture(&self) -> Option<CapturedWork> {
        if !self.run.wanted() {
            return None;
        }
        match &self.jobs {
            PendingJobs::New(jobs) => Some(jobs.capture()),
            PendingJobs::Restored(work) => work.borrow().as_ref().map(RestoredWork::capture),
        }
    }
}

type OnActivity = fn(TabId, Option<SharedString>, &mut App);
type ObserveTabs = fn(fn(&mut App), OnActivity, &mut App) -> TabObserver;
type PresenceSource = Box<dyn Fn(&mut HashMap<AccountId, Presence>, &App)>;

pub(super) struct TabAccess {
    stop_accounts: fn(&[AccountId], &mut App),
    account_command: fn(Vec<Target>, AccountCommand, Attention, &mut App) -> Task<DispatchOutcome>,
    rename_setup: fn(crate::accounts::setups::SetupId, &str, &mut App),
    dispatch_setup: fn(Dispatch, &mut App) -> Task<DispatchOutcome>,
    pub(super) restore_accounts: fn(Vec<Target>, Attention, &mut App) -> Task<DispatchOutcome>,
    pub(super) stop_restored: fn(&HashSet<QueuedJobId>, &mut App),
    pub(super) capture_work: fn(&App) -> Vec<(AccountId, CapturedWork)>,
    pub(super) count: fn(&App) -> usize,
    presences: PresenceSource,
    collect: fn(&mut TabObserver, &mut TabState, &mut App),
    find: fn(u64, &App) -> Option<TabHandle>,
    account_tab: fn(&AccountId, &App) -> Option<u64>,
    observe: ObserveTabs,
}

impl TabAccess {
    pub(super) fn new<W: TabWindow>() -> Self {
        Self {
            dispatch_setup: W::dispatch_setup,
            account_command: dispatch_account::<W>,
            rename_setup: W::rename_setup,
            stop_accounts: W::stop_accounts,
            restore_accounts: W::restore_accounts,
            stop_restored: W::stop_restored,
            capture_work: W::capture_work,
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
            observe: TabObserver::new::<W>,
        }
    }
}

pub(super) type Landing = Shared<Task<DispatchOutcome>>;

#[derive(Default)]
struct Pending {
    script: Rc<()>,
    login: Rc<()>,
    latest: Accepted,
    landing: Option<Landing>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Accepted(u64);

#[derive(Default)]
struct Watermarks {
    cancelled: Accepted,
    latest_script: Accepted,
}

type Gate = Cell<Option<oneshot::Sender<()>>>;
pub(crate) type Validated = Shared<oneshot::Receiver<()>>;

struct Validating {
    accepted: Accepted,
    show_setup: Option<SetupId>,
    gate: Weak<Gate>,
    done: Validated,
}

impl Validating {
    fn live(&self) -> bool {
        self.gate.strong_count() > 0
    }

    fn withdraw(&self) {
        if let Some(gate) = self.gate.upgrade() {
            gate.take();
        }
    }
}

#[must_use]
pub(crate) struct Validation {
    pub(crate) accepted: Accepted,
    _gate: Rc<Gate>,
}

#[derive(Default)]
pub(crate) struct PendingRuns {
    accounts: HashMap<AccountId, Pending>,
    validating: HashMap<AccountId, Vec<Validating>>,
    accepted: u64,
    watermarks: HashMap<AccountId, Watermarks>,
}

impl gpui::Global for PendingRuns {}

#[derive(Clone)]
pub(crate) struct PendingRun(Weak<()>);

impl PendingRun {
    pub(crate) fn wanted(&self) -> bool {
        self.0.strong_count() > 0
    }
}

impl PendingRuns {
    pub(crate) fn edit(cx: &mut App) -> &mut Self {
        let runs = cx.default_global::<Self>();
        runs.accounts.retain(|_, pending| {
            Rc::weak_count(&pending.script) > 0 || Rc::weak_count(&pending.login) > 0
        });
        runs.validating.retain(|_, validating| {
            validating.retain(Validating::live);
            !validating.is_empty()
        });
        runs
    }

    pub(crate) fn settle(cx: &mut App) {
        Self::edit(cx);
    }

    pub(crate) fn accept(&mut self) -> Accepted {
        self.accepted += 1;
        Accepted(self.accepted)
    }

    pub(crate) fn superseded(&self, account: &AccountId, accepted: Accepted) -> bool {
        self.watermarks
            .get(account)
            .is_some_and(|marks| marks.cancelled > accepted)
    }

    pub(crate) fn superseded_replace(&self, account: &AccountId, accepted: Accepted) -> bool {
        self.watermarks
            .get(account)
            .is_some_and(|marks| marks.latest_script > accepted)
    }

    pub(crate) fn validate(&mut self, account: &AccountId, accepted: Accepted) -> Validation {
        self.validate_for_setup(account, accepted, None)
    }

    pub(crate) fn validate_for_setup(
        &mut self,
        account: &AccountId,
        accepted: Accepted,
        show_setup: Option<SetupId>,
    ) -> Validation {
        let (open, done) = oneshot::channel();
        let gate = Rc::new(Cell::new(Some(open)));
        if !self.superseded(account, accepted) {
            let validating = self.validating.entry(account.clone()).or_default();
            validating.push(Validating {
                accepted,
                show_setup,
                gate: Rc::downgrade(&gate),
                done: done.shared(),
            });
        }
        Validation {
            accepted,
            _gate: gate,
        }
    }

    pub(super) fn requested_in_front(
        &self,
        account: &AccountId,
        setup: SetupId,
        accepted: Accepted,
    ) -> bool {
        self.validating_before(accepted, account)
            .any(|check| check.show_setup == Some(setup))
    }

    pub(crate) fn earlier_validations(
        accepted: Accepted,
        accounts: &[AccountId],
        cx: &App,
    ) -> Vec<Validated> {
        let Some(runs) = cx.try_global::<Self>() else {
            return Vec::new();
        };
        accounts
            .iter()
            .flat_map(|account| runs.validating_before(accepted, account))
            .map(|validating| validating.done.clone())
            .collect()
    }

    pub(crate) fn start_accepted(&mut self, account: &AccountId, by: Accepted) -> PendingRun {
        self.supersede(account, by);
        self.append_accepted(account, by)
    }

    pub(crate) fn append_accepted(&mut self, account: &AccountId, by: Accepted) -> PendingRun {
        let marks = self.watermarks.entry(account.clone()).or_default();
        marks.latest_script = marks.latest_script.max(by);
        self.track_script(account)
    }

    pub(crate) fn track_script(&mut self, account: &AccountId) -> PendingRun {
        let latest = self.accept();
        let pending = self.accounts.entry(account.clone()).or_default();
        pending.latest = latest;
        PendingRun(Rc::downgrade(&pending.script))
    }

    pub(super) fn note_queue(&mut self, account: &AccountId) {
        let by = self.accept();
        self.watermarks
            .entry(account.clone())
            .or_default()
            .latest_script = by;
    }

    pub(crate) fn log_in(&mut self, account: &AccountId) -> PendingRun {
        let pending = self.accounts.entry(account.clone()).or_default();
        PendingRun(Rc::downgrade(&pending.login))
    }

    pub(crate) fn cancel(&mut self, account: &AccountId) {
        let accepted = self.accept();
        self.supersede(account, accepted);
    }

    fn supersede(&mut self, account: &AccountId, by: Accepted) {
        self.accounts.remove(account);
        if let Some(validating) = self.validating.get_mut(account) {
            validating.retain(|validating| {
                let kept = validating.accepted >= by;
                if !kept {
                    validating.withdraw();
                }
                kept
            });
        }
        let marks = self.watermarks.entry(account.clone()).or_default();
        marks.cancelled = marks.cancelled.max(by);
        marks.latest_script = marks.latest_script.max(by);
    }

    pub(crate) fn pending_script(account: &AccountId, cx: &App) -> Option<Accepted> {
        Self::pending_before(account, Accepted(u64::MAX), cx)
    }

    pub(crate) fn dispatched_script(account: &AccountId, cx: &App) -> Option<Accepted> {
        let pending = cx.try_global::<Self>()?.accounts.get(account)?;
        (Rc::weak_count(&pending.script) > 0).then_some(pending.latest)
    }

    pub(super) fn pending_before(
        account: &AccountId,
        accepted: Accepted,
        cx: &App,
    ) -> Option<Accepted> {
        let validating = cx
            .try_global::<Self>()?
            .validating_before(accepted, account);
        let validating = validating.map(|validating| validating.accepted).max();
        Self::dispatched_script(account, cx).max(validating)
    }

    fn validating_before(
        &self,
        accepted: Accepted,
        account: &AccountId,
    ) -> impl Iterator<Item = &Validating> {
        self.validating
            .get(account)
            .into_iter()
            .flatten()
            .filter(move |validating| validating.live() && validating.accepted < accepted)
    }

    pub(super) fn landing(account: &AccountId, cx: &App) -> Option<Landing> {
        let pending = cx.try_global::<Self>()?.accounts.get(account)?;
        pending
            .landing
            .clone()
            .filter(|landing| landing.peek().is_none())
    }

    pub(super) fn land_after(&mut self, account: &AccountId, landing: Landing) {
        if let Some(pending) = self.accounts.get_mut(account) {
            pending.landing = Some(landing);
        }
    }
}

pub(crate) struct Target {
    pub(crate) account: Account,
    pub(crate) run: Option<PendingRun>,
    pub(super) work: Option<Rc<PendingWork>>,
}

impl From<Account> for Target {
    fn from(account: Account) -> Self {
        Self {
            account,
            run: None,
            work: None,
        }
    }
}

impl Target {
    pub(crate) fn logging_in(account: Account, run: PendingRun) -> Self {
        Self {
            account,
            run: Some(run),
            work: None,
        }
    }

    pub(crate) fn running(account: Account, run: PendingRun, jobs: Queue) -> Self {
        Self {
            account,
            run: Some(run.clone()),
            work: Some(Rc::new(PendingWork {
                run,
                jobs: PendingJobs::New(jobs),
            })),
        }
    }

    pub(crate) fn restoring(account: Account, run: PendingRun, work: RestoredWork) -> Self {
        Self {
            account,
            run: Some(run.clone()),
            work: Some(Rc::new(PendingWork {
                run,
                jobs: PendingJobs::Restored(RefCell::new(Some(work))),
            })),
        }
    }

    pub(crate) fn wanted(&self, cx: &App) -> bool {
        self.run.as_ref().is_none_or(PendingRun::wanted)
            && !self.work.as_ref().is_some_and(|work| work.cancelled())
            && AccountsStore::read(cx)
                .account(&self.account.id())
                .is_some_and(|account| {
                    account.has_credentials()
                        || !self.work.as_ref().is_some_and(|work| work.restores())
                })
    }
}

pub(crate) enum AccountCommand {
    Launch,
    Run {
        job: JobRequest,
        require_idle: bool,
    },
    RunBatch {
        modes: HashMap<AccountId, BatchMode>,
        step: ResolvedStep,
    },
    Close,
    Show,
}

fn dispatch_account<W: TabWindow>(
    targets: Vec<Target>,
    command: AccountCommand,
    attention: Attention,
    cx: &mut App,
) -> Task<DispatchOutcome> {
    let home = match command {
        AccountCommand::Close | AccountCommand::Show => None,
        _ => Some(Home::Shared),
    };
    let (joins_tab, require_idle) = match &command {
        // A foreground request still needs to reveal a window opened in the meantime.
        AccountCommand::Launch => (attention == Attention::Front, false),
        AccountCommand::Run { job, require_idle } => (!job.replace && !require_idle, *require_idle),
        AccountCommand::RunBatch { .. } | AccountCommand::Close | AccountCommand::Show => {
            (true, false)
        }
    };
    W::act_on(
        targets,
        home,
        attention,
        move |id, cx| {
            (joins_tab || TabRegistry::account_tab(id, cx).is_none())
                && (!require_idle
                    || TabRegistry::presences([id.clone()], cx)[id]
                        .queued()
                        .is_none())
        },
        move |client, account, window, cx| match &command {
            AccountCommand::Launch => client.launch(account, attention, window, cx),
            AccountCommand::Run { job, .. } => {
                client.run_script(account, job.clone(), attention, window, cx)
            }
            AccountCommand::RunBatch { modes, step } => match modes.get(&account.id()) {
                Some(mode) => client.run_batch(
                    account,
                    *mode,
                    std::slice::from_ref(step),
                    attention,
                    window,
                    cx,
                ),
                None => client.launch(account, attention, window, cx),
            },
            AccountCommand::Close => client.close_account(&account.id(), window, cx),
            AccountCommand::Show => client.show_account(&account.id(), window, cx),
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
        targets: Vec<Target>,
        command: AccountCommand,
        attention: Attention,
        cx: &mut App,
    ) -> Task<DispatchOutcome> {
        let Some(access) = Self::access(cx) else {
            return Task::ready(DispatchOutcome::Unreached);
        };
        (access.account_command)(targets, command, attention, cx)
    }

    pub(super) fn dispatch_setup(dispatch: Dispatch, cx: &mut App) -> Task<DispatchOutcome> {
        let Some(access) = Self::access(cx) else {
            return Task::ready(DispatchOutcome::Unreached);
        };
        (access.dispatch_setup)(dispatch, cx)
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
    pub(crate) fn supply_tabs(tabs: Vec<TabSummary>, cx: &mut App) {
        cx.set_global(SuppliedTabs(tabs));
        cx.global_mut::<Self>();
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
    pub(crate) fn supply_account_commands(
        stop_accounts: fn(&[AccountId], &mut App),
        account_command: fn(
            Vec<Target>,
            AccountCommand,
            Attention,
            &mut App,
        ) -> Task<DispatchOutcome>,
        cx: &mut App,
    ) {
        let access = cx.global_mut::<Self>().access.as_mut().unwrap();
        access.stop_accounts = stop_accounts;
        access.account_command = account_command;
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
        activity: OnActivity,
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
    pub(crate) input_job: Option<QueuedJobId>,
    pub(crate) waiting_jobs: Arc<[QueuedJobSummary]>,
    pub(crate) queue_paused: bool,
    pub(crate) id: TabId,
    pub(crate) setup: Option<SharedString>,
    pub(crate) title: SharedString,
    pub(crate) status: Summary,
    pub(crate) controls: TabControls,
}

impl TabSummary {
    pub(crate) fn can_pause_queue(&self) -> bool {
        let script = &self.status.script;
        !self.queue_paused && (script.waiting > 0 || script.can_stop_queue)
    }

    pub(crate) fn read(tab: &impl TabPlayer, setup: Option<SharedString>, cx: &App) -> Self {
        let jobs = tab.queue_jobs();
        let status = jobs.status();
        Self {
            account: None,
            active_dialog: tab.dialog_queue().read(cx).active(),
            input_job: jobs.input_job(),
            waiting_jobs: tab.script().queue_summary(jobs, cx),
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
    AnswerInputs {
        job: QueuedJobId,
        launch: Launch,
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
    RestartScript,
    Run(Launch),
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

type Command = Box<dyn FnOnce(TabCommand, &mut App) -> bool>;

pub(crate) struct TabHandle {
    pub(crate) controls: TabControls,
    pub(crate) account: Option<AccountId>,
    pub(crate) log: Entity<ScriptLog>,
    exit: PlayerExit,
    pub(crate) switching: bool,
    dispatch: Command,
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
        let switching = tab.switching();
        Some(Self {
            controls: TabControls::read(tab),
            account: tab.account_id(),
            log: tab.script_log().clone(),
            exit: tab.runtime().exit().clone(),
            switching,
            dispatch: Box::new(move |command, cx| {
                let player = view.read(cx);
                if !matches!(command, TabCommand::Close)
                    && (player.closing() || player.switching() != switching)
                {
                    return false;
                }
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
                            | Login::Joining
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
                    TabCommand::AnswerInputs { job, launch } => {
                        return view.update(cx, |view, cx| view.answer_inputs(job, launch, cx));
                    }
                    TabCommand::Enqueue(entry, values) => {
                        view.update(cx, |view, cx| {
                            view.apply_queue_edit(cx, |queue| {
                                queue.add(entry, values);
                            })
                        });
                    }
                    TabCommand::PauseQueue => {
                        view.update(cx, |view, cx| view.edit_queue(cx, Queue::pause))
                    }
                    TabCommand::ResumeQueue => view.update(cx, |view, cx| {
                        let active = view.queue_jobs().has_active_row();
                        view.edit_queue(cx, |queue| queue.resume(active));
                    }),
                    TabCommand::SkipCurrent => {
                        if !player.queue_jobs().status().can_skip {
                            return false;
                        }
                        view.update(cx, ScriptHost::skip_script);
                    }
                    TabCommand::MoveQueued { id, to_index } => {
                        let Some(to) = player.queue_jobs().movable_target(id, to_index) else {
                            return false;
                        };
                        view.update(cx, |view, cx| {
                            view.edit_queue(cx, |queue| queue.move_entry(id, to))
                        });
                    }
                    TabCommand::RemoveQueued(id) => {
                        if !player.queue_jobs().removable(id) {
                            return false;
                        }
                        view.update(cx, |view, cx| view.edit_queue(cx, |queue| queue.remove(id)));
                    }
                    TabCommand::ClearQueue => {
                        view.update(cx, |view, cx| view.edit_queue(cx, Queue::clear))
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
                        view.supersede_pending_runs(cx);
                    }),
                    TabCommand::Run(launch) => {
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
        let needs_player = match command {
            TabCommand::Close => false,
            TabCommand::Enqueue(..)
            | TabCommand::PauseQueue
            | TabCommand::ResumeQueue
            | TabCommand::SkipCurrent
            | TabCommand::MoveQueued { .. }
            | TabCommand::RemoveQueued(_)
            | TabCommand::ClearQueue
            | TabCommand::AnswerInputs { .. }
            | TabCommand::Stop => !self.switching,
            _ if self.switching => return Err(Rejected::Stopped),
            _ => true,
        };
        if needs_player && self.exit.stopped() {
            return Err(Rejected::Stopped);
        }
        let window = matches!(command, TabCommand::Login | TabCommand::Close);
        if !(self.dispatch)(command, cx) {
            return Err(if window {
                Rejected::Gone
            } else {
                Rejected::Stopped
            });
        }
        if needs_player && self.exit.stopped() {
            return Err(Rejected::Stopped);
        }
        Ok(())
    }
}

pub(crate) struct TabObserver {
    mark: fn(&mut App),
    activity: OnActivity,
    clients: HashMap<EntityId, [Subscription; 2]>,
    views: HashMap<EntityId, [Subscription; 3]>,
    _new_clients: Subscription,
}

impl TabObserver {
    fn new<W: TabWindow>(mark: fn(&mut App), activity: OnActivity, cx: &mut App) -> Self {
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
                    let mut tab = TabSummary::read(player, setup.clone(), cx);
                    tab.account = linked;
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
                            move |v, change: &TabSummaryChanged, cx| match change {
                                TabSummaryChanged::Activity => {
                                    let player = v.read(cx);
                                    activity(player.tab_id(), player.script_activity(), cx);
                                }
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
        dispatch_setup: fn(Dispatch, &mut App) -> Task<DispatchOutcome>,
        find: fn(u64, &App) -> Option<TabHandle>,
        stop_accounts: fn(&[AccountId], &mut App),
        cx: &mut App,
    ) {
        cx.default_global::<Self>().access = Some(TabAccess {
            dispatch_setup,
            account_command: |_, _, _, _| Task::ready(DispatchOutcome::Unreached),
            rename_setup: |_, _, _| {},
            find,
            account_tab: |_, _| None,
            stop_accounts,
            restore_accounts: |_, _, _| Task::ready(DispatchOutcome::Unreached),
            stop_restored: |_, _| {},
            capture_work: |_| Vec::new(),
            count: |_| 0,
            presences: Box::new(|_, _| {}),
            collect: |_, _, _| unreachable!(),
            observe: |_, _, _| unreachable!(),
        });
    }
}

#[cfg(test)]
pub(crate) fn tab_for(username: &str, presence: &Presence) -> TabSummary {
    let Presence::Open(status) = presence else {
        panic!("{username} has no tab");
    };
    TabSummary {
        account: Some(AccountId::of(username)),
        active_dialog: None,
        input_job: status.asking().then(QueuedJobId::next),
        waiting_jobs: Arc::from([]),
        queue_paused: false,
        id: TabId::next(),
        setup: None,
        title: username.to_owned().into(),
        status: status.clone(),
        controls: TabControls {
            revision: 0,
            run: true,
            replace: true,
            stop: true,
            login: false,
        },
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
            account: None,
            log,
            exit: PlayerExit::default(),
            switching: false,
            dispatch: Box::new(dispatch),
        }
    }
}
