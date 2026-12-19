use std::{collections::HashMap, path::PathBuf};

use gpui::{App, Entity, EntityId, SharedString, Subscription};

use super::{
    inspector::{self, InputRead},
    presence::{PresenceChanged, Summary, TabSummaryChanged},
    registry::{TabPlayer, TabRegistry, TabWindow, TabsChanged},
    script::ScriptHost,
    script_log::ScriptLog,
    setup::SetupWindows,
};
use crate::{
    accounts::setups::Setup,
    ids::TabId,
    ruffle::PlayerExit,
    scripting::{Launch, SkuaDiscovery},
};

pub(super) struct TabAccess {
    pub(super) setup: &'static SetupWindows,
    pub(super) count: fn(&App) -> usize,
    find: fn(u64, &App) -> Option<TabHandle>,
    saved: fn(&App) -> Option<&[Setup]>,
    observe: fn(fn(&mut App), &mut App) -> TabObserver,
}

impl TabAccess {
    pub(super) fn new<W: TabWindow>() -> Self {
        Self {
            setup: &W::SETUP_WINDOWS,
            count: |cx| {
                W::live(cx)
                    .map(|game| game.client.read(cx).sessions().len())
                    .sum()
            },
            find: TabHandle::find::<W>,
            saved: W::saved_setups,
            observe: TabObserver::new::<W>,
        }
    }
}

impl TabRegistry {
    pub(super) fn access(cx: &App) -> Option<&TabAccess> {
        cx.try_global::<Self>()?.access.as_ref()
    }

    pub(crate) fn find(number: u64, cx: &App) -> Option<TabHandle> {
        (Self::access(cx)?.find)(number, cx)
    }

    pub(crate) fn saved_setups(cx: &App) -> Option<&[Setup]> {
        (Self::access(cx)?.saved)(cx)
    }

    pub(crate) fn observe(mark: fn(&mut App), cx: &mut App) -> Option<TabObserver> {
        Some((Self::access(cx)?.observe)(mark, cx))
    }
}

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

pub(crate) struct TabSummary {
    pub(crate) id: TabId,
    pub(crate) setup: Option<SharedString>,
    pub(crate) title: SharedString,
    pub(crate) status: Summary,
    pub(crate) controls: TabControls,
}

impl TabSummary {
    pub(crate) fn read(tab: &impl TabPlayer, setup: Option<SharedString>, cx: &App) -> Self {
        Self {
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
    collect: fn(&mut Self, &mut App) -> Vec<TabSummary>,
    clients: HashMap<EntityId, [Subscription; 2]>,
    views: HashMap<EntityId, [Subscription; 2]>,
    manager: Option<(EntityId, Subscription)>,
    _new_clients: Subscription,
    _new_managers: Subscription,
}

impl TabObserver {
    fn new<W: TabWindow>(mark: fn(&mut App), cx: &mut App) -> Self {
        Self {
            mark,
            collect: Self::follow::<W>,
            clients: HashMap::new(),
            views: HashMap::new(),
            manager: None,
            _new_clients: cx.observe_new::<W>(move |_, _, cx| mark(cx)),
            _new_managers: cx.observe_new::<W::Manager>(move |_, _, cx| mark(cx)),
        }
    }

    pub(crate) fn summaries(&mut self, cx: &mut App) -> Vec<TabSummary> {
        (self.collect)(self, cx)
    }

    fn follow<W: TabWindow>(&mut self, cx: &mut App) -> Vec<TabSummary> {
        let mark = self.mark;
        match W::open_manager(cx) {
            Some(manager)
                if self.manager.as_ref().map(|(id, _)| *id) == Some(manager.entity_id()) => {}
            Some(manager) => {
                self.manager = Some((
                    manager.entity_id(),
                    cx.observe(&manager, move |_, cx| mark(cx)),
                ));
            }
            None => self.manager = None,
        }
        let mut clients: Vec<_> = W::live(cx)
            .map(|game| (game.home.name().cloned(), game.client))
            .collect();
        clients.sort_by(|a, b| a.0.cmp(&b.0));
        self.clients
            .retain(|id, _| clients.iter().any(|(_, client)| client.entity_id() == *id));
        let mut tabs = Vec::new();
        for (setup, client) in clients {
            self.clients.entry(client.entity_id()).or_insert_with(|| {
                [
                    cx.subscribe(&client, move |_, _: &TabsChanged, cx| mark(cx)),
                    cx.observe_release(&client, move |_, cx| mark(cx)),
                ]
            });
            tabs.extend(
                client
                    .read(cx)
                    .sessions()
                    .iter()
                    .map(|tab| (setup.clone(), tab.view.clone())),
            );
        }
        self.views
            .retain(|id, _| tabs.iter().any(|(_, view)| view.entity_id() == *id));
        tabs.into_iter()
            .map(|(setup, view)| {
                self.views.entry(view.entity_id()).or_insert_with(|| {
                    [
                        cx.subscribe(&view, move |_, _: &TabSummaryChanged, cx| mark(cx)),
                        cx.subscribe(&view, move |_, _: &PresenceChanged, cx| mark(cx)),
                    ]
                });
                TabSummary::read(view.read(cx), setup, cx)
            })
            .collect()
    }
}
