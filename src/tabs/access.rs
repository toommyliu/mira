use std::{collections::HashMap, path::PathBuf, sync::Arc};

use gpui::{App, Entity, EntityId, SharedString, Subscription};

use super::{
    dialogs::{ActiveDialog, DialogQueueChanged},
    inspector::{self, InputRead},
    presence::{Presence, PresenceChanged, Summary, TabSummaryChanged},
    registry::{TabPlayer, TabRegistry, TabWindow, TabsChanged},
    script::ScriptHost,
    script_log::ScriptLog,
    setup::SetupWindows,
};
use crate::{
    accounts::{Account, AccountId, AccountsStore},
    ids::TabId,
    ruffle::PlayerExit,
    scripting::{Launch, SkuaDiscovery},
};

type PresenceSource = Box<dyn Fn(&mut HashMap<AccountId, Presence>, &App)>;

pub(super) struct TabAccess {
    stop_accounts: fn(&[AccountId], &mut App),
    pub(super) setup: &'static SetupWindows,
    pub(super) count: fn(&App) -> usize,
    presences: PresenceSource,
    collect: fn(&mut TabObserver, &mut TabState, &mut App),
    find: fn(u64, &App) -> Option<TabHandle>,
    observe: fn(fn(&mut App), &mut App) -> TabObserver,
}

impl TabAccess {
    pub(super) fn new<W: TabWindow>() -> Self {
        Self {
            setup: &W::SETUP_WINDOWS,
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
            observe: TabObserver::new::<W>,
        }
    }
}

pub(crate) fn stop_accounts(accounts: &[AccountId], cx: &mut App) {
    if let Some(access) = TabRegistry::access(cx) {
        (access.stop_accounts)(accounts, cx);
    }
}

impl TabRegistry {
    pub(super) fn access(cx: &App) -> Option<&TabAccess> {
        cx.try_global::<Self>()?.access.as_ref()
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
        };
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

    pub(crate) fn observe(mark: fn(&mut App), cx: &mut App) -> Option<TabObserver> {
        Some((Self::access(cx)?.observe)(mark, cx))
    }
}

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
    pub(crate) active_dialog: Option<Arc<ActiveDialog>>,
    pub(crate) id: TabId,
    pub(crate) setup: Option<SharedString>,
    pub(crate) title: SharedString,
    pub(crate) status: Summary,
    pub(crate) controls: TabControls,
}

impl TabSummary {
    pub(crate) fn read(tab: &impl TabPlayer, setup: Option<SharedString>, cx: &App) -> Self {
        Self {
            active_dialog: tab.dialog_queue().read(cx).active(),
            id: tab.tab_id(),
            setup,
            title: tab.title(),
            status: tab.summary(cx),
            controls: TabControls::read(tab),
        }
    }
}

pub(crate) enum TabCommand {
    Run(Launch),
    Replace(PathBuf),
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
    pub(crate) log: Entity<ScriptLog>,
    exit: PlayerExit,
    dispatch: Dispatch,
}

impl TabHandle {
    fn find<W: TabWindow>(number: u64, cx: &App) -> Option<Self> {
        let view = W::live(cx).find_map(|game| {
            let tab = game
                .client
                .read(cx)
                .sessions()
                .iter()
                .find(|tab| tab.view.read(cx).tab_id().number() == number)?;
            Some(tab.view.clone())
        })?;
        let tab = view.read(cx);
        Some(Self {
            controls: TabControls::read(tab),
            log: tab.script_log().clone(),
            exit: tab.runtime().exit.clone(),
            dispatch: Box::new(move |command, cx| {
                match command {
                    TabCommand::Stop => match view.read(cx).account_id() {
                        Some(account) => W::stop_accounts(&[account], cx),
                        None => view.update(cx, |view, cx| view.stop_script(cx)),
                    },
                    TabCommand::Login => return W::log_in(&view, cx),
                    TabCommand::Replace(entry) => {
                        view.update(cx, |view, cx| view.load_script(entry, true, cx))
                    }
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
        if !(self.dispatch)(command, cx) {
            return Err(Rejected::Gone);
        }
        if self.exit.stopped() {
            return Err(Rejected::Stopped);
        }
        Ok(())
    }
}

pub(crate) struct TabObserver {
    mark: fn(&mut App),
    clients: HashMap<EntityId, [Subscription; 2]>,
    views: HashMap<EntityId, [Subscription; 3]>,
    _new_clients: Subscription,
}

impl TabObserver {
    fn new<W: TabWindow>(mark: fn(&mut App), cx: &mut App) -> Self {
        Self {
            mark,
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
                    let tab = TabSummary::read(player, setup.clone(), cx);
                    let summary = linked.then(|| tab.status.clone());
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
                        cx.subscribe(&view, move |_, _: &TabSummaryChanged, cx| mark(cx)),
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
            find,
            stop_accounts,
            count: |_| 0,
            presences: Box::new(|_, _| {}),
            collect: |_, _, _| unreachable!(),
            observe: |_, _| unreachable!(),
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
            log,
            exit: PlayerExit::default(),
            dispatch: Box::new(dispatch),
        }
    }
}
