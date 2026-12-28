use super::{
    access::{PendingRuns, PendingWork, Target},
    jobs::{BatchMode, JobRequest, Queue, ResolvedStep},
    launches::{self, Attention, Launch, Launches, LoginPacer},
    presence::{Home, Login, Presence, PresenceChanged, QueuedLaunch, ScriptState, Waits},
    queue::QueuedJobId,
    resume::{CapturedWork, RestoredWork},
    script::ScriptHost,
    setup::{Dispatch, DispatchOutcome},
    workers::Workers,
};
use crate::{
    accounts::{Account, AccountId, AccountsStore, account_settings, setups::SetupId},
    army::Armies,
    domain::roster::Roster,
    net::PlayerNetwork,
    ruffle::{
        extras::{ExtrasStore, Presentation},
        shared_objects::Folders,
    },
    scripting::Run,
    settings,
    worker::AppIoRuntime,
};
use futures::FutureExt as _;
use gpui::{
    AnyWeakEntity, AnyWindowHandle, App, Context, Entity, EntityId, EventEmitter, Global, Render,
    SharedString, Subscription, Task, Window, WindowHandle, WindowId,
};
use std::{
    cell::Cell,
    collections::{HashMap, HashSet},
    path::PathBuf,
    rc::{Rc, Weak},
    sync::Arc,
    time::Instant,
};

pub(crate) struct TabsChanged;

pub(crate) struct GameTab<V: 'static> {
    pub(crate) number: usize,
    pub(crate) view: Entity<V>,
    pub(crate) unseen: bool,
    pub(crate) _subscriptions: [Subscription; 4],
}

impl<V: TabPlayer> GameTab<V> {
    pub(crate) fn account(&self, cx: &App) -> Option<AccountId> {
        let view = self.view.read(cx);
        if view.closing() {
            return None;
        }
        view.account_id()
    }

    pub(crate) fn running_script(&self, cx: &App) -> bool {
        let view = self.view.read(cx);
        !view.closing() && view.script().status().live
    }
}

pub(crate) trait TabPlayer: ScriptHost + EventEmitter<PresenceChanged> {
    fn title(&self) -> SharedString;
    fn account_id(&self) -> Option<AccountId>;
    fn claims_account(&self, account: &AccountId) -> bool;
    fn summary(&self, cx: &App) -> super::presence::Summary;
    fn signed_out(&self) -> bool;
    fn control_revision(&self) -> u64;
    fn can_run(&self) -> bool;
    fn can_stop(&self) -> bool;
    fn can_replace(&self) -> bool;
    fn tab_id(&self) -> crate::ids::TabId;
    fn adopt(&mut self, account: &Account, jobs: Queue, cx: &mut Context<Self>);
    fn sign_in_again(&mut self, account: &Account, cx: &mut Context<Self>);
    fn could_not_sign_in(&mut self, error: String, cx: &mut Context<Self>);
}

#[derive(Clone)]
pub(crate) struct TabResources {
    pub(crate) data: PathBuf,
    pub(crate) network: Arc<PlayerNetwork>,
    pub(crate) armies: Armies,
    pub(crate) roster: Roster,
    pub(crate) extras: Rc<ExtrasStore>,
}

pub(crate) struct WindowTabs {
    pub(crate) launches: WindowLaunches,
    pub(crate) ended: HashMap<AccountId, ScriptState>,
    pub(crate) closing: bool,
}

#[derive(Default)]
pub(crate) struct WindowLaunches {
    pub(crate) queue: Launches,
    pub(crate) pacing: Option<Task<()>>,
}

impl WindowTabs {
    pub(crate) fn new(cx: &mut App) -> Self {
        Self {
            launches: WindowLaunches {
                queue: Launches::paced(cx.default_global::<TabRegistry>().pace.clone()),
                pacing: None,
            },
            ended: HashMap::new(),
            closing: false,
        }
    }

    pub(crate) fn close(&mut self) {
        self.closing = true;
        self.launches = WindowLaunches::default();
    }
}

pub(crate) struct LiveWindow<'a, W: TabWindow> {
    pub(crate) home: &'a Home,
    pub(crate) handle: WindowHandle<W>,
    pub(crate) client: Entity<W>,
    pub(crate) shown: bool,
}

struct GameWindow {
    home: Home,
    handle: AnyWindowHandle,
    client: AnyWeakEntity,
    shown: bool,
}

type Opening = futures::future::Shared<Task<Option<AnyWindowHandle>>>;

type AwaitedWindow = Cell<Option<AnyWindowHandle>>;

#[derive(Default)]
pub(crate) struct TabRegistry {
    pub(super) inspector: super::inspector::ScriptInspector,
    resources: Option<TabResources>,
    pub(super) access: Option<super::access::TabAccess>,
    pace: LoginPacer,
    windows: Vec<GameWindow>,
    opening: Vec<(Home, Opening)>,
    awaited: HashMap<Option<SetupId>, Weak<AwaitedWindow>>,
    requested: Vec<(AccountId, Weak<PendingWork>)>,
    resume_ready: bool,
    unopened: HashMap<AccountId, SharedString>,
    pub(super) workers: Workers,
    pub(super) folders: Folders,
    #[cfg(test)]
    pub(crate) detached: bool,
}

impl Global for TabRegistry {}

impl TabRegistry {
    pub(crate) fn new(data: PathBuf, armies: Armies, io: Arc<AppIoRuntime>, cx: &App) -> Self {
        let resources = TabResources {
            extras: Rc::new(ExtrasStore::new(Presentation {
                extras: settings::extras(cx),
                redact: settings::redact(cx),
            })),
            data,
            network: Arc::new(PlayerNetwork::new(io)),
            armies,
            roster: Roster::default(),
        };
        Self {
            resources: Some(resources),
            ..Self::default()
        }
    }

    pub(crate) fn resources(cx: &App) -> Option<&TabResources> {
        cx.try_global::<Self>()?.resources.as_ref()
    }

    #[cfg(test)]
    pub(crate) fn use_test_network(&mut self, network: Arc<PlayerNetwork>) {
        self.resources.as_mut().unwrap().network = network;
    }

    pub(crate) fn unopened(account: &AccountId, cx: &App) -> Option<SharedString> {
        cx.try_global::<Self>()?.unopened.get(account).cloned()
    }

    pub(super) fn initial(
        accounts: impl IntoIterator<Item = AccountId>,
        cx: &App,
    ) -> HashMap<AccountId, Presence> {
        accounts
            .into_iter()
            .map(|id| {
                let presence =
                    Self::unopened(&id, cx).map_or(Presence::Closed(None), Presence::Unopened);
                (id, presence)
            })
            .collect()
    }

    pub(crate) fn failed(account: AccountId, error: SharedString, cx: &mut App) {
        cx.default_global::<Self>().unopened.insert(account, error);
    }

    pub(crate) fn activated(window: WindowId, cx: &mut App) {
        let windows = &mut cx.global_mut::<Self>().windows;
        if let Some(index) = windows
            .iter()
            .position(|game| game.handle.window_id() == window)
        {
            let mut game = windows.remove(index);
            game.shown = true;
            windows.insert(0, game);
        }
    }

    pub(crate) fn was_shown(window: WindowId, cx: &App) -> bool {
        cx.try_global::<Self>().is_some_and(|registry| {
            registry.windows.iter().any(|game| {
                game.handle.window_id() == window && game.shown && game.client.is_upgradable()
            })
        })
    }

    fn await_window(setup: Option<SetupId>, cx: &mut App) -> Rc<AwaitedWindow> {
        let awaited = &mut cx.global_mut::<Self>().awaited;
        awaited.retain(|_, waiting| waiting.strong_count() > 0);
        let waiting = awaited.get(&setup).and_then(Weak::upgrade);
        waiting.unwrap_or_else(|| {
            let waiting = Rc::default();
            awaited.insert(setup, Rc::downgrade(&waiting));
            waiting
        })
    }

    fn awaiting(setup: Option<SetupId>, cx: &App) -> bool {
        cx.global::<Self>()
            .awaited
            .get(&setup)
            .is_some_and(|waiting| waiting.strong_count() > 0)
    }

    fn request(targets: &[Target], cx: &mut App) {
        let requested = &mut cx.default_global::<Self>().requested;
        requested.retain(|(_, work)| work.strong_count() > 0);
        requested.extend(targets.iter().filter_map(|target| {
            let work = Rc::downgrade(target.work.as_ref()?);
            Some((target.account.id(), work))
        }));
    }

    pub(crate) fn mark_resume_ready(cx: &mut App) {
        cx.default_global::<Self>().resume_ready = true;
    }

    pub(super) fn capture_for_resume(
        cx: &App,
    ) -> Option<(PathBuf, Vec<(AccountId, CapturedWork)>)> {
        let registry = cx.try_global::<Self>()?;
        if !registry.resume_ready
            || !cx.has_global::<settings::PreferencesStore>()
            || !settings::restart_scripts_at_launch(cx)
        {
            return None;
        }
        let data = registry.resources.as_ref()?.data.clone();
        let open = (registry.access.as_ref()?.capture_work)(cx);
        let requested = registry
            .requested
            .iter()
            .filter_map(|(account, work)| Some((account.clone(), work.upgrade()?.capture()?)));
        let library = AccountsStore::read(cx);
        let mut captured: Vec<(AccountId, CapturedWork)> = Vec::new();
        for (account, work) in open.into_iter().chain(requested) {
            if !library
                .account(&account)
                .is_some_and(Account::has_credentials)
            {
                continue;
            }
            match captured.iter().position(|(id, _)| *id == account) {
                Some(at) => {
                    let (account, earlier) = captured.remove(at);
                    captured.insert(at, (account, earlier.followed_by(work)));
                }
                None => captured.push((account, work)),
            }
        }
        Some((data, captured))
    }

    pub(crate) fn restore_accounts(
        targets: Vec<Target>,
        attention: Attention,
        cx: &mut App,
    ) -> Task<DispatchOutcome> {
        let Some(access) = Self::access(cx) else {
            return Task::ready(DispatchOutcome::Unreached);
        };
        (access.restore_accounts)(targets, attention, cx)
    }

    pub(crate) fn stop_restored(ids: &HashSet<QueuedJobId>, cx: &mut App) {
        let Some(registry) = cx.try_global::<Self>() else {
            return;
        };
        for work in registry
            .requested
            .iter()
            .filter_map(|(_, work)| work.upgrade())
        {
            work.stop_restored(ids);
        }
        if let Some(access) = &registry.access {
            (access.stop_restored)(ids, cx);
        }
    }

    pub(crate) fn open_tabs(cx: &App) -> usize {
        Self::access(cx).map_or(0, |access| (access.count)(cx))
    }
}

pub(crate) enum WindowEffect {
    Title(Home),
    Activate,
    Close,
}

pub(crate) trait TabWindow: Render + Sized + EventEmitter<TabsChanged> {
    type Player: TabPlayer;

    fn close_tab(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>);
    fn new_tab(&mut self, window: &mut Window, cx: &mut Context<Self>);
    fn show_account(&mut self, account: &AccountId, window: &mut Window, cx: &mut Context<Self>);
    fn show_grid(&mut self, window: &mut Window, cx: &mut Context<Self>);

    fn sessions(&self) -> &[GameTab<Self::Player>];
    fn group(&self) -> &WindowTabs;
    fn group_mut(&mut self) -> &mut WindowTabs;
    fn create_window(
        home: &Home,
        blank_tab: bool,
        attention: Attention,
        shared: TabResources,
        cx: &mut App,
    ) -> Task<anyhow::Result<WindowHandle<Self>>>;
    fn apply(handle: WindowHandle<Self>, effect: WindowEffect, cx: &mut App);
    fn window_closed(client: EntityId, cx: &mut App);
    fn shutdown(&mut self, cx: &mut App);
    fn open_account(
        &mut self,
        account: &Account,
        pending_jobs: Queue,
        restored: Option<RestoredWork>,
        attention: Attention,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> anyhow::Result<()>;

    fn register(tabs: TabRegistry, cx: &mut App) {
        cx.set_global(tabs);
        Self::bind(cx);
        cx.on_window_closed(|cx, closed| {
            let windows = &mut cx.global_mut::<TabRegistry>().windows;
            let Some(index) = windows
                .iter()
                .position(|game| game.handle.window_id() == closed)
            else {
                return;
            };
            let client = windows.remove(index).client;
            if let Some(entity) = client
                .upgrade()
                .and_then(|entity| entity.downcast::<Self>().ok())
            {
                entity.update(cx, |client, cx| client.shutdown(cx));
            }
            Self::window_closed(client.entity_id(), cx);
        })
        .detach();
    }

    fn bind(cx: &mut App) {
        cx.default_global::<TabRegistry>().access = Some(super::access::TabAccess::new::<Self>());
    }

    fn rename_setup(id: SetupId, name: &str, cx: &mut App) {
        let home = Home::Setup {
            id,
            name: name.into(),
        };
        let active = Self::home_window(&home, cx);
        let game = cx.global_mut::<TabRegistry>();
        for (pending, _) in &mut game.opening {
            if pending.setup() == Some(id) {
                *pending = home.clone();
            }
        }
        let Some(handle) = active else {
            return;
        };
        let Some(window) = game
            .windows
            .iter_mut()
            .find(|game| game.handle == handle.into())
        else {
            return;
        };
        window.home = home.clone();
        if let Some(client) = window
            .client
            .upgrade()
            .and_then(|entity| entity.downcast::<Self>().ok())
        {
            client.update(cx, |_, cx| cx.emit(TabsChanged));
        }
        Self::apply(handle, WindowEffect::Title(home), cx);
    }

    fn live(cx: &App) -> impl Iterator<Item = LiveWindow<'_, Self>> {
        cx.try_global::<TabRegistry>()
            .into_iter()
            .flat_map(|game| &game.windows)
            .filter_map(|game| {
                Some(LiveWindow {
                    home: &game.home,
                    handle: game.handle.downcast()?,
                    client: game.client.upgrade()?.downcast().ok()?,
                    shown: game.shown,
                })
            })
    }

    fn clients(cx: &App) -> Vec<Entity<Self>> {
        Self::live(cx).map(|game| game.client).collect()
    }

    fn holding(account: &AccountId, cx: &App) -> Option<WindowHandle<Self>> {
        Self::live(cx)
            .find(|game| game.client.read(cx).holds(account, cx))
            .map(|game| game.handle)
    }

    fn home_window(home: &Home, cx: &App) -> Option<WindowHandle<Self>> {
        Self::live(cx)
            .find(|game| game.home.setup() == home.setup() && !game.client.read(cx).group().closing)
            .map(|game| game.handle)
    }

    fn reveal(handle: WindowHandle<Self>, cx: &mut App) {
        let windows = &mut cx.global_mut::<TabRegistry>().windows;
        let Some(game) = windows
            .iter_mut()
            .find(|game| game.handle == handle.into() && !game.shown)
        else {
            return;
        };
        game.shown = true;
        Self::apply(handle, WindowEffect::Activate, cx);
    }

    fn open(
        home: Home,
        blank_tab: bool,
        attention: Attention,
        cx: &mut App,
    ) -> Task<Option<WindowHandle<Self>>> {
        if let Some(handle) = Self::home_window(&home, cx) {
            if attention == Attention::Front {
                Self::reveal(handle, cx);
            }
            return Task::ready(Some(handle));
        }
        let Some(resources) = TabRegistry::resources(cx) else {
            tracing::error!("couldn't open the client: it isn't set up");
            return Task::ready(None);
        };
        let pending = cx
            .global::<TabRegistry>()
            .opening
            .iter()
            .find(|(pending, _)| pending.setup() == home.setup());
        let opening = match pending {
            Some((_, opening)) => opening.clone(),
            None => {
                let opening =
                    Self::open_new(home.clone(), blank_tab, attention, resources.clone(), cx);
                cx.global_mut::<TabRegistry>()
                    .opening
                    .push((home, opening.clone()));
                opening
            }
        };
        cx.spawn(async move |cx| {
            let handle = opening.await?.downcast::<Self>()?;
            if attention == Attention::Front {
                cx.update(|cx| Self::reveal(handle, cx));
            }
            Some(handle)
        })
    }

    fn open_new(
        home: Home,
        blank_tab: bool,
        attention: Attention,
        shared: TabResources,
        cx: &mut App,
    ) -> Opening {
        let setup = home.setup();
        let window = Self::create_window(&home, blank_tab, attention, shared, cx);
        cx.spawn(async move |cx| {
            let window = window.await;
            cx.update(|cx| {
                let pending = &mut cx.global_mut::<TabRegistry>().opening;
                let home = pending
                    .iter()
                    .position(|(pending, _)| pending.setup() == setup)
                    .map_or(home, |index| pending.remove(index).0);
                let enrolled = window.and_then(|handle| {
                    Self::enroll(home.clone(), handle, attention == Attention::Front, cx)?;
                    Ok(handle)
                });
                match enrolled {
                    Ok(handle) => {
                        Self::apply(handle, WindowEffect::Title(home), cx);
                        Some(handle.into())
                    }
                    Err(error) => {
                        tracing::error!(%error, "couldn't open the client");
                        None
                    }
                }
            })
        })
        .shared()
    }

    fn enroll(
        home: Home,
        handle: WindowHandle<Self>,
        shown: bool,
        cx: &mut App,
    ) -> anyhow::Result<()> {
        let game = GameWindow {
            home,
            handle: handle.into(),
            client: handle.entity(cx)?.downgrade().into(),
            shown,
        };
        let windows = &mut cx.global_mut::<TabRegistry>().windows;
        if shown {
            windows.insert(0, game);
        } else {
            windows.push(game);
        }
        Ok(())
    }

    #[cfg(test)]
    fn presences_across(
        clients: &[&Self],
        accounts: impl IntoIterator<Item = AccountId>,
        cx: &App,
    ) -> HashMap<AccountId, Presence> {
        let mut presences = TabRegistry::initial(accounts, cx);
        Self::read_presences(clients.iter().copied(), &mut presences, cx);
        presences
    }

    fn read_presences<'a>(
        clients: impl Iterator<Item = &'a Self>,
        presences: &mut HashMap<AccountId, Presence>,
        cx: &App,
    ) {
        if !presences.is_empty() {
            for client in clients {
                client.collect_presences(
                    presences,
                    |session, linked| linked.map(|_| session.view.read(cx).summary(cx)),
                    cx,
                );
            }
        }
    }

    fn collect_presences(
        &self,
        presences: &mut HashMap<AccountId, Presence>,
        mut read: impl FnMut(
            &GameTab<Self::Player>,
            Option<AccountId>,
        ) -> Option<super::presence::Summary>,
        cx: &App,
    ) {
        let mut waiting = self.group().launches.queue.by_account();
        for session in self.sessions() {
            let account = session.account(cx);
            let target = account
                .as_ref()
                .and_then(|id| presences.get_mut(id))
                .filter(|p| !p.opened());
            let queued = account
                .as_ref()
                .is_some_and(|id| waiting.remove(id).is_some());
            if let Some(summary) = read(session, account.filter(|_| target.is_some()))
                && let Some(presence) = target
            {
                *presence = summary.into_presence(queued);
            }
        }
        for (id, launch) in waiting {
            if let Some(presence) = presences.get_mut(id)
                && !presence.opened()
            {
                *presence = Presence::Waiting(Waits::ToOpen(QueuedLaunch::read(launch, cx)));
            }
        }
        for (id, script) in &self.group().ended {
            if let Some(Presence::Closed(last @ None)) = presences.get_mut(id) {
                *last = Some(script.clone());
            }
        }
    }

    fn log_in(view: &Entity<Self::Player>, cx: &mut App) -> bool {
        if view.read(cx).closing() {
            return false;
        }
        let Some(account) = view.read(cx).account_id() else {
            return false;
        };
        let tab = view.read(cx).tab_id();
        let Some(handle) = Self::live(cx)
            .find(|game| {
                game.client
                    .read(cx)
                    .sessions()
                    .iter()
                    .any(|session| session.view == *view)
            })
            .map(|game| game.handle)
        else {
            return false;
        };
        handle
            .update(cx, |client, window, cx| {
                client.wait_to_launch(
                    account,
                    Some(launches::Login::Tab(tab)),
                    Attention::Front,
                    window,
                    cx,
                );
            })
            .is_ok()
    }

    fn held_elsewhere(account: &AccountId, cx: &Context<Self>) -> bool {
        Self::live(cx).any(|game| {
            game.client.entity_id() != cx.entity_id() && game.client.read(cx).holds(account, cx)
        })
    }

    fn can_reconnect(
        &self,
        view: &Entity<Self::Player>,
        account: &AccountId,
        cx: &Context<Self>,
    ) -> bool {
        // A manual login can recover even if another tab owns the saved account.
        let claimed = |client: &Self| {
            client
                .sessions()
                .iter()
                .any(|other| other.view != *view && other.view.read(cx).claims_account(account))
        };
        if claimed(self)
            || Self::live(cx).any(|window| {
                if window.client.entity_id() == cx.entity_id() {
                    return false;
                }
                let client = window.client.read(cx);
                client.holds(account, cx) || claimed(client)
            })
        {
            return false;
        }
        match self.session_of(account, cx) {
            Some(index) => self.sessions()[index].view == *view,
            // A manual login can have a captured password without a saved account.
            None => self.waiting(account).is_none() && PendingRuns::landing(account, cx).is_none(),
        }
    }

    fn link(&mut self, view: &Entity<Self::Player>, username: &str, cx: &mut Context<Self>) {
        let id = AccountId::of(username);
        if view.read(cx).closing()
            || self.session_of(&id, cx).is_some()
            || Self::held_elsewhere(&id, cx)
        {
            return;
        }
        let library = AccountsStore::read(cx);
        if let Some(error) = library.open_error() {
            tracing::warn!(%error, "couldn't match the player to an account");
            return;
        }
        let Some(account) = library.account(&id).cloned() else {
            return;
        };
        let launches = &mut self.group_mut().launches.queue;
        let restored = launches
            .take_restored(&id)
            .filter(|_| account.has_credentials());
        let pending_jobs = launches.unload(&id);
        view.update(cx, |view, cx| {
            if let Some(work) = restored {
                view.restore_jobs(id.clone(), work, cx);
            }
            view.adopt(&account, pending_jobs, cx)
        });
        if !self.needs_login(&id, cx) {
            self.cancel_launch(&id, cx);
        }
        cx.default_global::<TabRegistry>().unopened.remove(&id);
    }

    fn close_account(&mut self, account: &AccountId, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(index) = self.session_of(account, cx) {
            self.close_tab(index, window, cx);
        } else {
            self.cancel_launch(account, cx);
        }
    }

    fn session_of(&self, account: &AccountId, cx: &App) -> Option<usize> {
        self.sessions()
            .iter()
            .position(|session| session.account(cx).as_ref() == Some(account))
    }

    fn holds(&self, account: &AccountId, cx: &App) -> bool {
        self.session_of(account, cx).is_some() || self.waiting(account).is_some()
    }

    fn launch(
        &mut self,
        account: &Account,
        attention: Attention,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.group().closing && self.needs_login(&account.id(), cx) {
            self.wait_to_launch(
                account.id(),
                Some(launches::Login::Account),
                attention,
                window,
                cx,
            );
        }
    }

    fn run_script(
        &mut self,
        account: &Account,
        request: JobRequest,
        attention: Attention,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.group().closing {
            return;
        }
        let id = account.id();
        match self.session_for_work(&id, cx) {
            Some(view) => {
                view.update(cx, |view, cx| view.enqueue_script(request, cx));
                self.sign_in_for_work(id, attention, window, cx);
            }
            None => {
                let launch = self.wait_to_launch(id, None, attention, window, cx);
                if request.replace {
                    launch.restored = None;
                }
                launch.pending_jobs.enqueue_request(request);
            }
        }
    }

    fn run_batch(
        &mut self,
        account: &Account,
        mode: BatchMode,
        steps: &[ResolvedStep],
        attention: Attention,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.group().closing {
            return;
        }
        let id = account.id();
        match self.session_for_work(&id, cx) {
            Some(view) => {
                view.update(cx, |view, cx| view.run_batch(mode, steps, cx));
                self.sign_in_for_work(id, attention, window, cx);
            }
            None => {
                let launch = self.wait_to_launch(id, None, attention, window, cx);
                if mode == BatchMode::Replace {
                    launch.restored = None;
                }
                launch.pending_jobs.batch(mode, steps);
            }
        }
    }

    fn session_for_work(
        &self,
        account: &AccountId,
        cx: &mut Context<Self>,
    ) -> Option<Entity<Self::Player>> {
        let view = self.sessions()[self.session_of(account, cx)?].view.clone();
        if view.read(cx).signed_out() {
            view.update(cx, |view, cx| {
                view.signing_in(account.clone(), Queue::default(), cx)
            });
        }
        Some(view)
    }

    fn sign_in_for_work(
        &mut self,
        account: AccountId,
        attention: Attention,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.needs_login(&account, cx) {
            self.wait_to_launch(account, None, attention, window, cx);
        } else {
            self.cancel_launch(&account, cx);
        }
    }

    fn needs_login(&self, account: &AccountId, cx: &App) -> bool {
        self.session_of(account, cx)
            .is_none_or(|index| self.sessions()[index].view.read(cx).signed_out())
    }

    fn waiting(&self, account: &AccountId) -> Option<(usize, usize)> {
        self.group().launches.queue.position(account)
    }

    fn wait_to_launch(
        &mut self,
        account: AccountId,
        login: Option<launches::Login>,
        attention: Attention,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> &mut Launch {
        cx.default_global::<TabRegistry>().unopened.remove(&account);
        Self::launches_changed(cx);
        if self.group().launches.pacing.is_none() {
            self.pace_launches(window, cx);
        }
        self.group_mut()
            .launches
            .queue
            .add(account, login, attention)
    }

    fn pace_launches(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let pacing = cx.spawn_in(window, async move |this, cx| {
            while let Ok(Some(wait)) = this.update(cx, |client, _| {
                client.group().launches.queue.wait(Instant::now())
            }) {
                if !wait.is_zero() {
                    cx.background_executor().timer(wait).await;
                    continue;
                }
                let _ = AccountsStore::flush(cx).await;
                if let Ok(Some(pending)) = cx.update(|_, cx| account_settings::pending_folders(cx))
                {
                    pending.await;
                    continue;
                }
                let Ok(Ok(())) = cx.update(|window, cx| {
                    this.update(cx, |client, cx| client.launch_due(window, cx))
                }) else {
                    break;
                };
            }
            let _ = this.update(cx, |client, _| client.group_mut().launches.pacing = None);
        });
        self.group_mut().launches.pacing = Some(pacing);
    }

    #[cfg(test)]
    fn take_turn(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.group_mut().launches.queue.skip_the_gap();
        self.pace_launches(window, cx);
    }

    fn launch_due(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(mut launch) = self
            .group_mut()
            .launches
            .queue
            .take_due(Instant::now(), launches::jitter())
        else {
            return;
        };
        Self::launches_changed(cx);
        if launch.restored.is_some()
            && AccountsStore::read(cx)
                .account(&launch.account)
                .is_some_and(|account| !account.has_credentials())
            && !launch.drop_restored()
        {
            return self.launch_dropped(window, cx);
        }
        let tab = launch.target_tab();
        let Launch {
            account: id,
            pending_jobs,
            restored,
            attention,
            ..
        } = launch;
        let session = self.session_of(&id, cx);
        let kept = match (session, tab) {
            (Some(index), Some(tab)) => {
                let view = self.sessions()[index].view.read(cx);
                view.tab_id() == tab || view.script().has_account_request()
            }
            (None, Some(_)) => false,
            (_, None) => true,
        };
        if !kept {
            return;
        }
        let library = AccountsStore::read(cx);
        if let Some(error) = library.open_error() {
            return self.could_not_launch(id, error.to_string(), cx);
        }
        let Some(account) = library.account(&id).cloned() else {
            return self.launch_dropped(window, cx);
        };
        if account_settings::move_failed(&id, cx) {
            return self.could_not_launch(
                id,
                "Retry saving account settings before signing in.".into(),
                cx,
            );
        }
        match session {
            Some(index) => self.sessions()[index]
                .view
                .update(cx, |view, cx| view.sign_in_again(&account, cx)),
            None => {
                let opened =
                    self.open_account(&account, pending_jobs, restored, attention, window, cx);
                if let Err(error) = opened {
                    self.could_not_launch(id, format!("{error:#}"), cx);
                }
            }
        }
    }

    fn vacated(&self) -> bool {
        self.sessions().is_empty() && self.group().launches.queue.is_empty()
    }

    fn launch_dropped(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.vacated() {
            return;
        }
        let id = window.window_handle().window_id();
        let Some((setup, shown)) = Self::live(cx)
            .find(|game| game.handle.window_id() == id)
            .map(|game| (game.home.setup(), game.shown))
        else {
            return;
        };
        if shown {
            if setup.is_none() {
                self.new_tab(window, cx);
            }
        } else if !TabRegistry::awaiting(setup, cx) {
            window.remove_window();
        }
    }

    fn could_not_launch(&mut self, account: AccountId, error: String, cx: &mut Context<Self>) {
        match self.session_of(&account, cx) {
            Some(index) => self.sessions()[index]
                .view
                .update(cx, |view, cx| view.could_not_sign_in(error, cx)),
            None => {
                TabRegistry::failed(account, error.into(), cx);
            }
        }
    }

    fn stop_script(&mut self, account: &AccountId, cx: &mut Context<Self>) {
        PendingRuns::edit(cx).cancel(account);
        self.cancel_launch(account, cx);
        if let Some(index) = self.session_of(account, cx) {
            self.sessions()[index]
                .view
                .update(cx, |view, cx| view.halt_script(cx));
        }
    }

    fn return_jobs(&mut self, account: &AccountId, pending_jobs: Queue, cx: &mut Context<Self>) {
        if self
            .group_mut()
            .launches
            .queue
            .reload(account, pending_jobs)
        {
            Self::launches_changed(cx);
        }
    }

    fn cancel_launch(&mut self, account: &AccountId, cx: &mut Context<Self>) {
        if self.group_mut().launches.queue.remove(account) {
            Self::launches_changed(cx);
        }
    }

    fn launches_changed(cx: &mut Context<Self>) {
        cx.emit(TabsChanged);
        cx.notify();
    }

    fn act_on(
        targets: Vec<Target>,
        home: Option<Home>,
        attention: Attention,
        admit: impl Fn(&AccountId, &App) -> bool + 'static,
        mut act: impl FnMut(&mut Self, &Account, &mut Window, &mut Context<Self>) + 'static,
        cx: &mut App,
    ) -> Task<DispatchOutcome> {
        if attention == Attention::Front
            && let Some(game) = home.as_ref().and_then(|home| Self::home_window(home, cx))
        {
            Self::reveal(game, cx);
        }
        let mut outcome = DispatchOutcome::Reached;
        let mut waiting = Vec::new();
        let mut earlier = Vec::new();
        for target in targets {
            let id = target.account.id();
            if home.is_some()
                && let Some(landing) = PendingRuns::landing(&id, cx)
            {
                earlier.push(landing);
                waiting.push(target);
                continue;
            }
            let game = Self::holding(&id, cx).or_else(|| Self::home_window(home.as_ref()?, cx));
            match game {
                Some(game) => {
                    if !Self::act_in(game, &target.account, attention, &mut act, cx) {
                        outcome = DispatchOutcome::Unreached;
                    }
                }
                None => waiting.push(target),
            }
        }
        let Some(home) = home.filter(|_| !waiting.is_empty()) else {
            return Task::ready(outcome);
        };
        let opening =
            (waiting.len() > earlier.len()).then(|| Self::open(home.clone(), false, attention, cx));
        TabRegistry::request(&waiting, cx);
        let awaited = TabRegistry::await_window(home.setup(), cx);
        let accounts: Vec<_> = waiting
            .iter()
            .filter(|target| target.run.is_some())
            .map(|target| target.account.id())
            .collect();
        let landing = cx.spawn(async move |cx| {
            futures::future::join_all(earlier).await;
            let mut opened = None;
            if let Some(opening) = opening {
                opened = opening.await;
                if opened.is_none() {
                    return DispatchOutcome::Unreached;
                }
            }
            let _ = AccountsStore::flush(cx).await;
            let wanted =
                |target: &Target, cx: &App| target.wanted(cx) && admit(&target.account.id(), cx);
            let opening = cx.update(|cx| {
                waiting.retain(|target| wanted(target, cx));
                let homeless = opened.is_none()
                    && waiting
                        .iter()
                        .any(|target| Self::holding(&target.account.id(), cx).is_none());
                homeless.then(|| Self::open(home.clone(), false, attention, cx))
            });
            if let Some(opening) = opening {
                opened = opening.await;
            }
            cx.update(|cx| {
                waiting.retain(|target| wanted(target, cx));
                if waiting.is_empty() && outcome == DispatchOutcome::Reached {
                    outcome = DispatchOutcome::Withdrawn;
                }
                for target in waiting {
                    let reached = Self::holding(&target.account.id(), cx)
                        .or(opened)
                        .is_some_and(|game| {
                            Self::act_in(game, &target.account, attention, &mut act, cx)
                        });
                    if !reached {
                        outcome = DispatchOutcome::Unreached;
                    }
                }
                if let Some(opened) = opened {
                    awaited.set(Some(opened.into()));
                }
                if Rc::strong_count(&awaited) == 1
                    && let Some(opened) = awaited.get()
                    && (home.setup().is_some() || !TabRegistry::was_shown(opened.window_id(), cx))
                    && let Some(opened) = opened.downcast()
                    && opened.read(cx).is_ok_and(Self::vacated)
                {
                    Self::apply(opened, WindowEffect::Close, cx);
                }
                outcome
            })
        });
        let landing = cx
            .spawn(async move |cx| {
                let outcome = landing.await;
                cx.update(PendingRuns::settle);
                outcome
            })
            .shared();
        let runs = PendingRuns::edit(cx);
        for account in &accounts {
            runs.land_after(account, landing.clone());
        }
        cx.spawn(async move |_| landing.await)
    }

    fn act_in(
        game: WindowHandle<Self>,
        account: &Account,
        attention: Attention,
        act: &mut impl FnMut(&mut Self, &Account, &mut Window, &mut Context<Self>),
        cx: &mut App,
    ) -> bool {
        if attention == Attention::Front {
            Self::reveal(game, cx);
        }
        game.update(cx, |client, window, cx| act(client, account, window, cx))
            .inspect_err(|error| tracing::error!(%error, "couldn't open the client"))
            .is_ok()
    }

    fn dispatch_setup(dispatch: Dispatch, cx: &mut App) -> Task<DispatchOutcome> {
        let Dispatch {
            home,
            grid,
            attention,
            targets,
            mode,
            steps,
        } = dispatch;
        Self::act_on(
            targets,
            Some(home),
            attention,
            |_, _| true,
            move |client, account, window, cx| {
                client.run_batch(account, mode, &steps, attention, window, cx);
                if grid
                    && (attention == Attention::Front
                        || !TabRegistry::was_shown(window.window_handle().window_id(), cx))
                {
                    client.show_grid(window, cx);
                }
            },
            cx,
        )
    }

    fn restore_accounts(
        targets: Vec<Target>,
        attention: Attention,
        cx: &mut App,
    ) -> Task<DispatchOutcome> {
        let works: HashMap<_, _> = targets
            .iter()
            .filter_map(|target| Some((target.account.id(), target.work.clone()?)))
            .collect();
        Self::act_on(
            targets,
            Some(Home::Shared),
            attention,
            |_, _| true,
            move |client, account, window, cx| {
                let id = account.id();
                let Some(work) = works.get(&id).and_then(|work| work.take_restored()) else {
                    return;
                };
                if !client.group().closing
                    && !client.holds(&id, cx)
                    && !Self::held_elsewhere(&id, cx)
                {
                    client
                        .wait_to_launch(id, None, Attention::Background, window, cx)
                        .restored = Some(work);
                }
            },
            cx,
        )
    }

    fn stop_restored(ids: &HashSet<QueuedJobId>, cx: &mut App) {
        for client in Self::clients(cx) {
            client.update(cx, |client, cx| {
                if client.group_mut().launches.queue.stop_restored(ids) {
                    Self::launches_changed(cx);
                }
                for session in client.sessions() {
                    let view = &session.view;
                    if view.read(cx).script().jobs.has_any(ids) {
                        view.update(cx, |view, cx| view.stop_restored(ids, cx));
                    }
                }
            });
        }
    }

    fn capture_work(cx: &App) -> Vec<(AccountId, CapturedWork)> {
        let clients: Vec<_> = Self::live(cx)
            .map(|game| game.client.read(cx))
            .filter(|client| !client.group().closing)
            .collect();
        for session in clients.iter().flat_map(|client| client.sessions()) {
            if let Some(run) = session.view.read(cx).script().jobs.run() {
                run.shut_down();
            }
        }
        let mut captured = Vec::new();
        for client in clients {
            let launches = &client.group().launches.queue;
            for session in client.sessions() {
                let Some(account) = session.account(cx) else {
                    continue;
                };
                let view = session.view.read(cx);
                let left = match view.summary(cx).login {
                    Login::Broken(_) => true,
                    Login::LoggedOut => launches.position(&account).is_none(),
                    _ => false,
                };
                if !left && let Some(work) = view.script().jobs.capture(&account, Run::terminal) {
                    captured.push((account, work));
                }
            }
            captured.extend(
                launches
                    .iter()
                    .map(|launch| (launch.account.clone(), launch.capture())),
            );
        }
        captured
    }

    fn stop_accounts(accounts: &[AccountId], cx: &mut App) {
        for account in accounts {
            if let Some(game) = Self::holding(account, cx) {
                let _ = game.update(cx, |client, _, cx| client.stop_script(account, cx));
            }
        }
    }
}
