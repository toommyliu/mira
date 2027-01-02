#[cfg(test)]
use crate::army::Armies;
#[cfg(test)]
use std::path::PathBuf;

use mira_ui::StyledExt as _;
use std::{
    collections::{HashMap, HashSet},
    rc::Rc,
    time::{Duration, Instant},
};

use gpui::{
    AnyElement, App, AppContext as _, BorrowAppContext as _, Bounds, ClickEvent, Context, Entity,
    EntityId, FocusHandle, Focusable, Hsla, InteractiveElement as _, IntoElement, Modifiers,
    ModifiersChangedEvent, MouseButton, MouseDownEvent, ParentElement as _, Pixels, Render, Role,
    ScrollHandle, SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, Task,
    TitlebarOptions, WeakEntity, Window, WindowBounds, WindowHandle, WindowOptions, actions, div,
    point, prelude::FluentBuilder as _, px, size,
};

mod carry;
#[cfg(test)]
pub(crate) mod driver;
mod edge_pills;
mod sidebar;
mod tab_row;

use self::{
    carry::{Carrying, Peek, Visit, held_tabs},
    edge_pills::EdgePills,
    sidebar::{Resize, Sidebar},
    tab_row::{TabRow, Tally},
};
use super::{
    PlayerView, Region, TabRequest, Tool, ToolTarget, clock,
    display::FrameRequest,
    file_panel::{self, Pick},
    glance::Glance,
    script::DialogArea,
    shortcuts::keys_for,
};
use mira_ui::{
    ActiveTheme as _, Theme,
    components::Empty,
    h_flex,
    primitives::{
        Align, Button, Carry, Dialog, DropdownMenu, Icon, MenuItem, Placement, Side, Tabs, ToastId,
        button::{Size, Variant},
    },
    theme::CONTROL_SM,
};

use crate::{
    accounts::{
        Account, AccountId, AccountsStore,
        account_settings::{self, ClientMode},
    },
    settings,
    tabs::{
        access::PendingRuns,
        jobs::Queue,
        launches::{self, Attention},
        presence::{Home, PlayerIdentified, Presence, Standing, TabSummaryChanged},
        registry::{
            GameTab, TabPlayer, TabRegistry, TabResources, TabWindow, TabsChanged, WindowEffect,
            WindowTabs,
        },
        resume::RestoredWork,
        script::{Finished, ScriptHost},
        script_catalog::ScriptCatalog,
    },
};

actions!(
    mira,
    [
        OpenClient,
        NewSession,
        ReopenSession,
        CloseSession,
        MoveToNewWindow,
        NextSession,
        PreviousSession,
        ToggleSidebar,
        ToggleGrid,
        ToggleTabMenu
    ]
);

#[derive(Clone, PartialEq, gpui::Action)]
#[action(namespace = mira, no_json)]
struct SelectSession(usize);

#[derive(Clone, PartialEq, gpui::Action)]
#[action(namespace = mira, no_json)]
pub(super) struct SwitchMode {
    pub(super) view: EntityId,
    pub(super) to: ClientMode,
}

const BAR_PADDING: Pixels = px(6.0);
pub(super) const TRAFFIC_LIGHTS_WIDTH: Pixels = px(78.0);
const SHORTCUT_HINT_DELAY: Duration = Duration::from_millis(400);
const FRAME_TIMEOUT: Duration = Duration::from_millis(80);
const STATUS_LINGER: Duration = Duration::from_millis(1500);
const STATUS_PADDING: Pixels = px(16.0);
pub(super) const TAB_MENU_WIDTH: Pixels = px(304.0);

pub(crate) fn bind_keys(cx: &mut App) {
    super::script_dialog::bind_keys(cx);
    super::manager::bind_keys(cx);
    super::scripts::bind_keys(cx);
    cx.bind_keys([
        gpui::KeyBinding::new("cmd-t", NewSession, None),
        gpui::KeyBinding::new("cmd-shift-t", ReopenSession, None),
        gpui::KeyBinding::new("cmd-w", CloseSession, None),
        gpui::KeyBinding::new("ctrl-tab", NextSession, None),
        gpui::KeyBinding::new("ctrl-shift-tab", PreviousSession, None),
    ]);
    cx.bind_keys(
        [
            "cmd-1", "cmd-2", "cmd-3", "cmd-4", "cmd-5", "cmd-6", "cmd-7", "cmd-8", "cmd-9",
        ]
        .into_iter()
        .enumerate()
        .map(|(index, keys)| gpui::KeyBinding::new(keys, SelectSession(index), None)),
    );
}

pub struct Client {
    dotnet: Option<super::dotnet::Notice>,
    notices: super::notices::Notices,
    save_toast: Option<ToastId>,
    resources: TabResources,
    group: WindowTabs,
    sessions: Vec<GameTab<PlayerView>>,
    last_closed: Option<AccountId>,
    active: usize,
    picked: HashSet<EntityId>,
    carrying: Option<Carrying>,
    visit: Option<Visit>,
    peek: Option<Peek>,
    layout: Layout,
    transition: Option<Transition>,
    sidebar: Sidebar,
    resizing: Option<Resize>,
    numbered: usize,
    focus: FocusHandle,
    tab_scroll: ScrollHandle,
    toggle_tab_menu: bool,
    shortcut_hints: bool,
    shortcut_hint_delay: Option<Task<()>>,
    status: Option<Status>,
    closing: Option<Closing>,
    clock: Option<Task<()>>,
    sidebar_view: Entity<Region<Self>>,
    tab_controls: Entity<Region<Self>>,
    timed_rows: Option<Rc<[TabRow]>>,
    #[cfg(test)]
    renders: usize,
    _activation: Subscription,
    _visibility: Subscription,
    _focus_lost: Subscription,
}

struct Closing {
    open: bool,
    target: CloseTarget,
}

enum CloseTarget {
    Switch {
        views: Vec<EntityId>,
        to: ClientMode,
        running: usize,
    },
    Tabs {
        views: Vec<EntityId>,
        description: SharedString,
    },
    Window {
        description: SharedString,
    },
}

fn running_scripts(running: usize) -> String {
    match running {
        1 => "1 running script".to_owned(),
        _ => format!("{running} running scripts"),
    }
}

pub(super) fn games_close(tabs: usize, running: usize) -> SharedString {
    match (tabs, running) {
        (1, 0) => "Closing this tab logs out its account.".into(),
        (1, 1) => "Closing this tab stops its running script and logs out its account.".into(),
        (1, _) => format!(
            "Closing this tab stops {} and logs out its account.",
            running_scripts(running)
        )
        .into(),
        (_, 0) => "Closing these tabs logs out their accounts.".into(),
        _ => format!(
            "Closing these tabs stops {} and logs out their accounts.",
            running_scripts(running)
        )
        .into(),
    }
}

fn window_closes(tabs: usize, running: usize) -> SharedString {
    match (tabs, running) {
        (1, 0) => "Closing this window logs out the account.".into(),
        (1, _) => "Closing this window stops the running script and logs out the account.".into(),
        (_, 0) => "Closing this window logs out all accounts in this window.".into(),
        _ => format!(
            "Closing this window stops {} and logs out all accounts in this window.",
            running_scripts(running)
        )
        .into(),
    }
}

fn switch_restarts(tabs: usize, running: usize) -> SharedString {
    let (tabs_back, accounts) = if tabs == 1 {
        ("this tab", "This account keeps")
    } else {
        ("these tabs", "These accounts keep")
    };
    let restarts = match running {
        0 => String::new(),
        1 if tabs == 1 => " and restarts its running script".to_owned(),
        _ => format!(" and restarts {}", running_scripts(running)),
    };
    format!("Switching logs {tabs_back} back in{restarts}. {accounts} the new mode.").into()
}

impl Closing {
    fn tab(view: EntityId) -> Self {
        Self {
            open: true,
            target: CloseTarget::Tabs {
                views: vec![view],
                description: games_close(1, 1),
            },
        }
    }

    fn tabs(views: Vec<EntityId>, running: usize) -> Self {
        Self {
            open: true,
            target: CloseTarget::Tabs {
                description: games_close(views.len(), running),
                views,
            },
        }
    }

    fn window(tabs: usize, running: usize) -> Self {
        Self {
            open: true,
            target: CloseTarget::Window {
                description: window_closes(tabs, running),
            },
        }
    }
}

struct Status {
    session: Option<usize>,
    states: [SharedString; 2],
    on: bool,
    entered: Instant,
    left: Option<Instant>,
    _hide: Task<()>,
}

fn tool_menu(client: &WeakEntity<Client>, view: EntityId, title: &SharedString) -> Vec<MenuItem> {
    let tools = [Tool::Environment, Tool::LoaderGrabber, Tool::Packets];
    std::iter::once(MenuItem::header(format!("Open for {title}")))
        .chain(tools.into_iter().map(|tool| {
            let client = client.clone();
            MenuItem::action(tool.label(), move |_, cx| {
                if let Some(client) = client.upgrade() {
                    cx.defer(move |cx| tool.open(client, ToolTarget::Pinned(view), cx));
                }
            })
        }))
        .collect()
}

fn mode_menu(client: &WeakEntity<Client>, tabs: &[EntityId], cx: &App) -> Vec<MenuItem> {
    let Some(owner) = client.upgrade() else {
        return Vec::new();
    };
    let targets: Vec<_> = owner
        .read(cx)
        .switch_targets(tabs, cx)
        .map(|(tab, _)| (tab.view.entity_id(), tab.view.read(cx).session.mode()))
        .collect();
    let switch = |views: Vec<EntityId>, to| {
        on_client(client, move |client, _, cx| {
            client.request_switch(&views, to, false, cx);
        })
    };
    let lite = settings::lite_tabs(cx);
    if lite
        && tabs.len() == 1
        && let &[(view, current)] = targets.as_slice()
    {
        let choices = ClientMode::ALL
            .map(|mode| MenuItem::radio(mode.label(), mode == current, switch(vec![view], mode)));
        return vec![MenuItem::submenu("Tab mode", choices.into())];
    }
    let mut items = Vec::new();
    for to in ClientMode::ALL {
        if to == ClientMode::Lite && !lite {
            continue;
        }
        let views: Vec<_> = targets
            .iter()
            .filter_map(|&(id, mode)| (mode != to).then_some(id))
            .collect();
        let label = match (tabs.len(), views.len()) {
            (_, 0) => continue,
            (1, _) => to.switch_label().to_owned(),
            (_, 1) => format!("Switch 1 tab to {}", to.label()),
            (_, count) => format!("Switch {count} tabs to {}", to.label()),
        };
        items.push(MenuItem::action(label, switch(views, to)));
    }
    if tabs.len() > 1 && !items.is_empty() {
        items.push(MenuItem::separator());
    }
    items
}

fn row_menu(
    client: &WeakEntity<Client>,
    view: EntityId,
    title: &SharedString,
    cx: &App,
) -> Vec<MenuItem> {
    let tabs = client
        .upgrade()
        .map_or_else(|| vec![view], |client| client.read(cx).chosen_with(view));
    let label = match tabs.len() {
        1 => "Close tab".into(),
        count => format!("Close {count} tabs"),
    };
    let mut items = if tabs.len() == 1 {
        let mut tools = tool_menu(client, view, title);
        tools.push(MenuItem::separator());
        tools
    } else {
        Vec::new()
    };
    items.extend(mode_menu(client, &tabs, cx));
    items.extend(carry::move_menu(client, &tabs, cx));
    let close = MenuItem::action(
        label,
        on_client(client, move |client, window, cx| {
            client.request_close(tabs.clone(), window, cx);
        }),
    );
    items.push(with_shortcut(close, &CloseSession, cx));
    items
}

pub(super) fn with_shortcut(item: MenuItem, action: &dyn gpui::Action, cx: &App) -> MenuItem {
    match keys_for(action, cx) {
        Some(keys) => item.shortcut(keys),
        None => item,
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Layout {
    Single,
    Grid,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Arrangement {
    active: usize,
    layout: Layout,
    sidebar: Sidebar,
}

impl Arrangement {
    fn visible(self, count: usize) -> std::ops::Range<usize> {
        match self.layout {
            Layout::Single => self.active..(self.active + 1).min(count),
            Layout::Grid => 0..count,
        }
    }
}

struct Transition {
    to: Arrangement,
    deadline: Option<Task<()>>,
}

fn game_area(left: Pixels, window: &Window, cx: &App) -> Bounds<Pixels> {
    let window_size = window.viewport_size();
    let top = cx.theme().layout.chrome;
    Bounds::new(
        point(left, top),
        gpui::size(
            (window_size.width - left).max(px(1.0)),
            (window_size.height - top).max(px(1.0)),
        ),
    )
}

fn grid_shape(count: usize) -> (usize, usize) {
    let columns = (count as f64).sqrt().ceil().max(1.0) as usize;
    (columns, count.div_ceil(columns).max(1))
}

struct Tile {
    bounds: Bounds<Pixels>,
    border: gpui::Edges<Pixels>,
}

impl Tile {
    fn new(area: Bounds<Pixels>, shape: (usize, usize), index: usize, scale: f32) -> Self {
        let (columns, rows) = shape;
        let (row, column) = (index / columns, index % columns);
        let edge = |length: Pixels, cells: usize, i: usize| {
            if i == cells {
                return length;
            }
            let value = f32::from(length) * scale * i as f32 / cells as f32;
            px((value - 0.5).ceil() / scale)
        };
        let corner = |x, y| {
            area.origin
                + point(
                    edge(area.size.width, columns, x),
                    edge(area.size.height, rows, y),
                )
        };
        let line = |inside| if inside { px(1.) } else { px(0.) };
        Self {
            bounds: Bounds::from_corners(corner(column, row), corner(column + 1, row + 1)),
            border: gpui::Edges {
                left: line(column > 0),
                right: line(column + 1 < columns),
                top: line(row > 0),
                bottom: line(row + 1 < rows),
            },
        }
    }

    fn game_area(&self) -> Bounds<Pixels> {
        self.bounds.extend(self.border.map(|width| -*width))
    }
}

#[cfg(test)]
pub(crate) fn init(data: PathBuf, armies: Armies, cx: &mut App) {
    cx.set_global(ScriptCatalog::new(data.join("scripts")));
    if !cx.has_global::<crate::accounts::AccountsStore>() {
        crate::accounts::install_from(&data, cx);
    }
    if !cx.has_global::<account_settings::AccountSettingsStore>() {
        account_settings::init(data.join("characters"), cx);
    }
    if !cx.has_global::<super::CombatProfileStore>() {
        crate::accounts::combat_profiles::init(data.join("combat-profiles.json"), cx);
    }
    let tabs = TabRegistry::new(data, armies, Default::default(), cx);
    register(tabs, cx);
}

pub(crate) fn register(tabs: TabRegistry, cx: &mut App) {
    super::redacted::init(cx);
    super::dotnet::init(cx);
    Client::register(tabs, cx);
}

pub(super) fn retitle(cx: &mut App) {
    cx.defer(|cx| {
        let windows: Vec<_> = Client::live(cx)
            .map(|game| (game.handle, game.home.clone()))
            .collect();
        for (handle, home) in windows {
            Client::apply(handle, WindowEffect::Title(home), cx);
        }
    });
}

pub(crate) fn open_launch_window(cx: &mut App) -> Task<bool> {
    let front = Client::live(cx).next().map(|game| game.handle);
    let none_shown = Client::live(cx).all(|game| !game.shown);
    if let Some(front) = front.filter(|_| none_shown) {
        Client::apply(front, WindowEffect::Activate, cx);
        return Task::ready(true);
    }
    if !cx.windows().is_empty() {
        return Task::ready(true);
    }
    open_initial_window(cx)
}

pub(crate) fn open_initial_window(cx: &mut App) -> Task<bool> {
    if TabRegistry::resources(cx).is_none() {
        return Task::ready(false);
    }
    match settings::start(cx) {
        settings::Start::Client => {
            let opening = Client::open(Home::Shared, true, Attention::Front, cx);
            cx.spawn(async move |cx| {
                let Some(client) = opening.await else {
                    return false;
                };
                client
                    .update(cx, |client, window, cx| {
                        if client.vacated() {
                            client.new_tab(window, cx);
                        }
                    })
                    .is_ok()
            })
        }
        settings::Start::Manager => {
            let opening = super::open_manager(cx);
            cx.spawn(async move |_| opening.await.is_some())
        }
    }
}

pub(super) fn frontmost(cx: &App) -> Option<Entity<Client>> {
    Client::live(cx).next().map(|game| game.client)
}

pub(crate) fn show(cx: &mut App) {
    let frontmost = Client::live(cx).next().map(|game| game.handle);
    match frontmost {
        Some(handle) => Client::apply(handle, WindowEffect::Activate, cx),
        None => Client::open(Home::Shared, true, Attention::Front, cx).detach(),
    }
}

fn window_options(home: &Home, attention: Attention, cx: &App) -> WindowOptions {
    let chrome = cx.theme().layout.chrome;
    let front = attention == Attention::Front;
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
            None,
            size(px(960.0), px(550.0) + chrome),
            cx,
        ))),
        titlebar: Some(TitlebarOptions {
            title: Some(super::redacted::home(home, cx)),
            appears_transparent: true,
            traffic_light_position: Some(point(px(12.0), px(12.0))),
        }),
        focus: front,
        show: front,
        window_min_size: Some(size(px(920.0), px(528.0) + chrome)),
        app_owns_titlebar_drag: true,
        ..Default::default()
    }
}

impl TabWindow for Client {
    type Player = PlayerView;

    fn close_tab(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let view = &self.sessions[index].view;
        if view.read(cx).closing() {
            return;
        }
        if view.update(cx, PlayerView::close_tab) {
            self.release_account(index, cx);
        } else {
            self.close_session(index, window, cx);
        }
    }

    fn new_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.asking() {
            return;
        }
        if let Err(error) = self.open_session(None, Attention::Front, window, cx) {
            tracing::error!(%error, "couldn't open a session");
        }
    }

    fn show_account(&mut self, account: &AccountId, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(index) = self.session_of(account, cx) {
            self.select(index, window, cx);
            window.activate_window();
        }
    }

    fn show_grid(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.set_layout(Layout::Grid, window, cx);
    }

    fn sessions(&self) -> &[GameTab<PlayerView>] {
        &self.sessions
    }

    fn group(&self) -> &WindowTabs {
        &self.group
    }

    fn group_mut(&mut self) -> &mut WindowTabs {
        &mut self.group
    }

    fn apply(handle: WindowHandle<Self>, effect: WindowEffect, cx: &mut App) {
        handle
            .update(cx, |_, window, cx| match effect {
                WindowEffect::Title(home) => {
                    window.set_window_title(&super::redacted::home(&home, cx));
                    cx.notify();
                }
                WindowEffect::Activate => window.activate_window(),
                WindowEffect::Close => window.remove_window(),
            })
            .ok();
    }

    fn window_closed(client: EntityId, cx: &mut App) {
        cx.defer(move |cx| super::tools::close(client, cx));
    }

    fn create_window(
        home: &Home,
        blank_tab: bool,
        attention: Attention,
        shared: TabResources,
        cx: &mut App,
    ) -> Task<anyhow::Result<WindowHandle<Self>>> {
        let options = window_options(home, attention, cx);
        Self::create(options, blank_tab, shared, cx)
    }

    fn open_account(
        &mut self,
        account: &Account,
        pending_jobs: Queue,
        restored: Option<RestoredWork>,
        attention: Attention,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> anyhow::Result<()> {
        let view = self.open_session(Some(account), attention, window, cx)?;
        view.update(cx, |view, cx| {
            if let Some(work) = restored {
                view.restore_jobs(account.id(), work, cx);
            }
            view.sign_in(account, pending_jobs, cx)
        });
        Ok(())
    }

    fn shutdown(&mut self, cx: &mut App) {
        self.abandon_drag(cx);
        if !self.group.closing {
            self.cancel_pending_runs(cx);
            self.group.close();
        }
        self.dotnet = None;
        for session in &self.sessions {
            session.view.update(cx, |tab, _| tab.shutdown());
        }
    }
}

impl Client {
    fn create(
        options: WindowOptions,
        blank_tab: bool,
        shared: TabResources,
        cx: &mut App,
    ) -> Task<anyhow::Result<WindowHandle<Self>>> {
        cx.open_window(options, move |window, cx| {
            settings::follow_system(window);
            super::native::anchor_content_during_resize(window, cx);
            let view =
                Client::new(shared, blank_tab, window, cx).expect("create the AQW player view");
            let weak = view.downgrade();
            window.on_window_should_close(cx, move |window, cx| {
                weak.update(cx, |client, cx| client.may_close_window(window, cx))
                    .unwrap_or(true)
            });
            if window.focused(cx).is_none() {
                window.focus(&view.read(cx).focus_handle(cx), cx);
            }
            view
        })
    }

    fn new(
        shared: TabResources,
        blank_tab: bool,
        window: &mut Window,
        cx: &mut App,
    ) -> anyhow::Result<Entity<Client>> {
        super::redacted::init(cx);
        let client = cx.new(|cx| {
            cx.on_release(|client: &mut Self, cx| client.shutdown(cx))
                .detach();
            cx.observe_global::<crate::updates::UpdateController>(|_, cx| cx.notify())
                .detach();
            cx.observe_global::<ScriptCatalog>(|_, cx| cx.notify())
                .detach();
            let mut client = Client {
                dotnet: None,
                notices: Default::default(),
                save_toast: None,
                resources: shared,
                group: WindowTabs::new(cx),
                sessions: Vec::new(),
                last_closed: None,
                active: 0,
                picked: HashSet::new(),
                carrying: None,
                visit: None,
                peek: None,
                layout: Layout::Single,
                transition: None,
                sidebar: Sidebar::saved(cx),
                resizing: None,
                numbered: 0,
                focus: cx.focus_handle(),
                tab_scroll: ScrollHandle::new(),
                toggle_tab_menu: false,
                shortcut_hints: false,
                shortcut_hint_delay: None,
                status: None,
                closing: None,
                clock: None,
                sidebar_view: Region::new(cx, Self::render_sidebar),
                tab_controls: Region::new(cx, Self::render_tab_controls),
                timed_rows: None,
                #[cfg(test)]
                renders: 0,
                _visibility: Self::watch_visibility(window, cx),
                _activation: cx.observe_window_activation(window, |this: &mut Self, window, cx| {
                    if window.is_window_active() {
                        TabRegistry::activated(window.window_handle().window_id(), cx);
                    } else {
                        this.hide_shortcut_hints(cx);
                    }
                }),
                _focus_lost: cx.on_focus_lost(window, |this: &mut Self, window, cx| {
                    match window
                        .focus_lost_restore_target(cx)
                        .filter(|target| *target != this.focus)
                    {
                        Some(target) => window.focus(&target, cx),
                        None => this.focus_active(window, cx),
                    }
                }),
            };
            client.watch_notices(window, cx);
            client
        });
        if blank_tab {
            client.update(cx, |client, cx| {
                client.open_session(None, Attention::Front, window, cx)
            })?;
        }
        Ok(client)
    }

    fn watch_visibility(window: &mut Window, cx: &mut Context<Self>) -> Subscription {
        cx.observe_window_visibility(window, |this: &mut Self, visibility, window, cx| {
            if visibility.is_visible() {
                this.start_deadline(window, cx);
            } else {
                this.clock = None;
                if let Some(change) = &mut this.transition {
                    change.deadline = None;
                }
            }
            cx.notify();
        })
    }

    fn watch_notices(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.dotnet = Some(super::dotnet::Notice::watch_in(
            self.notices.clone(),
            window,
            cx,
            |client| &mut client.dotnet,
        ));
        cx.observe_global_in::<settings::save::SaveProblemsChanged>(window, Self::save_changed)
            .detach();
        self.save_changed(window, cx);
    }

    fn save_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(toast) = super::settings::save_toast(cx) {
            self.save_toast = Some(self.notices.show(self.save_toast, toast, window, cx));
        } else if let Some(id) = self.save_toast.take() {
            self.notices.close(id, window, cx);
        } else {
            return;
        }
        cx.notify();
    }

    #[cfg(test)]
    pub(crate) fn empty_for_tests(folder: &std::path::Path, cx: &mut App) -> Entity<Client> {
        super::redacted::init(cx);
        cx.new(|cx| {
            cx.observe_global::<crate::updates::UpdateController>(|_, cx| cx.notify())
                .detach();
            cx.observe_global::<ScriptCatalog>(|_, cx| cx.notify())
                .detach();
            Client {
                dotnet: None,
                notices: Default::default(),
                save_toast: None,
                resources: TabResources::new(
                    folder.to_path_buf(),
                    Armies::new(folder.join("armies")),
                    Default::default(),
                    Default::default(),
                ),
                group: WindowTabs::new(cx),
                sessions: Vec::new(),
                last_closed: None,
                active: 0,
                picked: HashSet::new(),
                carrying: None,
                visit: None,
                peek: None,
                layout: Layout::Single,
                transition: None,
                sidebar: Sidebar {
                    open: false,
                    width: Default::default(),
                },
                resizing: None,
                numbered: 0,
                focus: cx.focus_handle(),
                tab_scroll: ScrollHandle::new(),
                toggle_tab_menu: false,
                shortcut_hints: false,
                shortcut_hint_delay: None,
                status: None,
                closing: None,
                clock: None,
                sidebar_view: Region::new(cx, Self::render_sidebar),
                tab_controls: Region::new(cx, Self::render_tab_controls),
                timed_rows: None,
                #[cfg(test)]
                renders: 0,
                _activation: Subscription::new(|| {}),
                _visibility: Subscription::new(|| {}),
                _focus_lost: Subscription::new(|| {}),
            }
        })
    }

    #[cfg(test)]
    pub(super) fn hold(
        &mut self,
        view: Entity<PlayerView>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        view.update(cx, |view, _| view.seat = self.resources.roster.seat());
        self.add_session(view, window, cx);
    }

    fn add_session(
        &mut self,
        view: Entity<PlayerView>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let session = self.session(view, window, cx);
        self.sessions.push(session);
    }

    fn session(
        &mut self,
        view: Entity<PlayerView>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> GameTab<PlayerView> {
        self.numbered += 1;
        GameTab {
            number: self.numbered,
            unseen: false,
            _subscriptions: [
                cx.subscribe(&view, |_, _, _: &TabSummaryChanged, cx| cx.notify()),
                cx.subscribe(&view, |this, view, PlayerIdentified(name), cx| {
                    this.link(&view, name, cx)
                }),
                cx.subscribe(&view, |this, view, _: &Finished, cx| {
                    let shown = this.sessions.get(this.active).map(|session| &session.view);
                    if this.layout == Layout::Single
                        && shown != Some(&view)
                        && let Some(session) = this.sessions.iter_mut().find(|s| s.view == view)
                    {
                        session.unseen = true;
                        cx.notify();
                    }
                }),
                cx.subscribe_in(&view, window, |this, view, request, window, cx| {
                    if let Some(index) = this.sessions.iter().position(|s| &s.view == view) {
                        match request {
                            TabRequest::Select => this.select(index, window, cx),
                            TabRequest::ShowSingle => this.show_single(index, window, cx),
                            TabRequest::Close => this.close_session(index, window, cx),
                            TabRequest::Reopen => {
                                view.update(cx, |view, cx| view.reopen(&this.resources, cx))
                            }
                            TabRequest::CancelLogin => {
                                if let Some(account) = this.sessions[index].account(cx) {
                                    this.cancel_launch(&account, cx);
                                }
                            }
                            TabRequest::Return {
                                account,
                                pending_jobs,
                            } => this.return_jobs(account, pending_jobs.clone(), cx),
                        }
                    }
                }),
            ],
            view,
        }
    }

    fn reopen_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.asking() {
            return;
        }
        let Some(account) = self.last_closed.take() else {
            return;
        };
        if !self.holds(&account, cx) && !Self::held_elsewhere(&account, cx) {
            self.wait_to_launch(
                account,
                Some(launches::Login::Account),
                Attention::Front,
                window,
                cx,
            );
        }
    }

    fn open_session(
        &mut self,
        account: Option<&Account>,
        attention: Attention,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> anyhow::Result<Entity<PlayerView>> {
        let mode = account
            .filter(|account| settings::lite_tabs(cx) && account.has_credentials())
            .map_or(ClientMode::Standard, |account| {
                account_settings::client_mode(&account.id(), cx)
            });
        let view = PlayerView::new(mode, account.map(Account::id), &self.resources, window, cx)?;
        let player = self.games_area(window, cx);
        let bar = bar_layout(window, self.sidebar, cx.theme());
        view.update(cx, |view, _| {
            view.bar_layout = bar;
            view.seed_layout(player, window);
        });
        let selects = attention.selects_new_tab(self.sessions.len());
        self.add_session(view.clone(), window, cx);
        cx.emit(TabsChanged);
        if selects {
            self.active = self.sessions.len() - 1;
            self.picked.clear();
            self.show(window, cx);
        } else {
            self.present(window, cx);
        }
        Ok(view)
    }

    pub(crate) fn uses_settings_of(&self, account: &AccountId, cx: &App) -> bool {
        self.sessions
            .iter()
            .any(|session| session.view.read(cx).settings_account.as_ref() == Some(account))
    }

    pub(super) fn active_view(&self, cx: &App) -> Option<(Entity<PlayerView>, SharedString)> {
        let session = self.sessions.get(self.active)?;
        Some((
            session.view.clone(),
            super::redacted::tab(session.view.read(cx), cx),
        ))
    }

    pub(super) fn titled_views(&self, cx: &App) -> Vec<(Entity<PlayerView>, SharedString)> {
        self.sessions
            .iter()
            .map(|session| {
                let title = super::redacted::tab(session.view.read(cx), cx);
                (session.view.clone(), title)
            })
            .collect()
    }

    pub(super) fn tab_choices(
        &self,
        target: ToolTarget,
        choose: impl Fn(ToolTarget, &mut App) + Clone + 'static,
        cx: &App,
    ) -> Vec<MenuItem> {
        tab_choices(&self.rows(cx), self.active, target, choose, cx.theme())
    }

    pub(super) fn views(&self) -> Vec<Entity<PlayerView>> {
        self.sessions
            .iter()
            .map(|session| session.view.clone())
            .collect()
    }

    fn asking(&self) -> bool {
        self.group.closing || self.closing.as_ref().is_some_and(|closing| closing.open)
    }

    fn load_script(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(view) = self.requested_view().filter(|_| !self.asking()).cloned() else {
            return;
        };
        if !view.read(cx).player_running() || !view.read(cx).can_load(cx) {
            return;
        }
        window.activate_window();
        match view.read(cx).replaced() {
            Some(replaced) => view.update(cx, |view, cx| view.ask_to_replace(replaced, cx)),
            None => choose_script(view, false, window, cx),
        }
    }

    fn may_close_window(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.group.closing {
            return false;
        }
        if settings::confirm_close(cx) {
            let running = self
                .sessions
                .iter()
                .filter(|session| session.running_script(cx))
                .count();
            if running != 0 {
                if !self.asking() {
                    self.closing = Some(Closing::window(self.sessions.len(), running));
                    cx.notify();
                }
                return false;
            }
        }
        !self.defer_window_close(window, cx)
    }

    fn cancel_pending_runs(&self, cx: &mut App) {
        if cx.has_global::<PendingRuns>() {
            cx.update_global::<PendingRuns, _>(|pending, cx| {
                for session in &self.sessions {
                    if let Some(account) = session.account(cx) {
                        pending.cancel(&account);
                    }
                }
                for account in self.group.launches.queue.accounts() {
                    pending.cancel(account);
                }
            });
        }
    }

    fn defer_window_close(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        self.cancel_pending_runs(cx);
        let mut waiting = 0;
        for session in &self.sessions {
            if session.view.update(cx, PlayerView::close_tab) {
                waiting += 1;
            }
        }
        if waiting == 0 {
            return false;
        }
        self.group.close();
        Self::launches_changed(cx);
        if waiting < self.sessions.len() {
            self.sessions.retain(|session| {
                if session.view.read(cx).closing() {
                    return true;
                }
                session.view.update(cx, |tab, _| tab.shutdown());
                false
            });
            self.active = 0;
            self.show(window, cx);
        }
        true
    }

    fn release_account(&mut self, index: usize, cx: &mut Context<Self>) {
        let view = self.sessions[index].view.read(cx);
        let Some(account) = view.account_id() else {
            return;
        };
        let last = view.closed(cx);
        PendingRuns::edit(cx).cancel(&account);
        self.cancel_launch(&account, cx);
        if let Some(last) = last {
            self.group.ended.insert(account.clone(), last);
        }
        self.last_closed = Some(account);
    }

    fn switch_targets<'a>(
        &'a self,
        views: &[EntityId],
        cx: &'a App,
    ) -> impl Iterator<Item = (&'a GameTab<PlayerView>, &'a Account)> {
        let selected: HashSet<_> = views.iter().copied().collect();
        self.sessions.iter().filter_map(move |tab| {
            if !selected.contains(&tab.view.entity_id()) || tab.view.read(cx).switching() {
                return None;
            }
            let id = tab.account(cx)?;
            let account = AccountsStore::read(cx).account(&id)?;
            (account.has_credentials() && !account_settings::move_failed(&id, cx))
                .then_some((tab, account))
        })
    }

    fn request_switch(
        &mut self,
        views: &[EntityId],
        to: ClientMode,
        confirmed: bool,
        cx: &mut Context<Self>,
    ) {
        if self.asking() || (to == ClientMode::Lite && !settings::lite_tabs(cx)) {
            return;
        }
        let mut targets = Vec::new();
        let mut running = 0;
        let ask = !confirmed && settings::confirm_close(cx);
        for (tab, account) in self.switch_targets(views, cx) {
            let player = tab.view.read(cx);
            if player.session.mode() == to && player.player_running() {
                continue;
            }
            if ask && tab.running_script(cx) {
                running += 1;
            }
            targets.push((tab.view.clone(), account.id(), account.server.clone()));
        }
        if running > 0 {
            let views = targets.iter().map(|(view, ..)| view.entity_id()).collect();
            self.closing = Some(Closing {
                open: true,
                target: CloseTarget::Switch { views, to, running },
            });
            cx.notify();
            return;
        }
        for (view, id, server) in targets {
            account_settings::change(&id, cx, move |settings| settings.client_mode = to);
            self.cancel_launch(&id, cx);
            view.update(cx, |view, cx| view.switch_mode(to, id, server, cx));
        }
    }

    fn request_close(&mut self, tabs: Vec<EntityId>, window: &mut Window, cx: &mut Context<Self>) {
        if self.asking() {
            return;
        }
        let running: Vec<_> = self
            .sessions
            .iter()
            .filter(|session| tabs.contains(&session.view.entity_id()))
            .filter(|session| settings::confirm_close(cx) && session.running_script(cx))
            .collect();
        let closing = match (&running[..], &tabs[..]) {
            ([], _) => return self.close_tabs(&tabs, window, cx),
            ([_], [tab]) => Closing::tab(*tab),
            (running, _) => Closing::tabs(tabs.clone(), running.len()),
        };
        self.closing = Some(closing);
        cx.notify();
    }

    fn close_tabs(&mut self, tabs: &[EntityId], window: &mut Window, cx: &mut Context<Self>) {
        self.picked.clear();
        for tab in tabs {
            let index = self
                .sessions
                .iter()
                .position(|session| session.view.entity_id() == *tab);
            if let Some(index) = index {
                self.close_tab(index, window, cx);
            }
        }
    }

    fn confirm_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(closing) = self.closing.as_mut().filter(|closing| closing.open) else {
            return;
        };
        closing.open = false;
        cx.notify();
        match &closing.target {
            CloseTarget::Switch { views, to, .. } => {
                let (views, to) = (views.clone(), *to);
                self.request_switch(&views, to, true, cx);
            }
            CloseTarget::Tabs { views, .. } => {
                let views = views.clone();
                self.close_tabs(&views, window, cx);
            }
            CloseTarget::Window { .. } => {
                if !self.defer_window_close(window, cx) {
                    window.remove_window();
                }
            }
        }
    }

    fn dismiss_close(&mut self, cx: &mut Context<Self>) {
        if let Some(closing) = &mut self.closing {
            closing.open = false;
            cx.notify();
        }
    }

    fn tab_name(&self, view: EntityId, cx: &App) -> SharedString {
        self.sessions
            .iter()
            .find(|session| session.view.entity_id() == view)
            .map_or_else(
                || "this tab".into(),
                |session| super::redacted::tab(session.view.read(cx), cx),
            )
    }

    fn close_title(&self, views: &[EntityId], cx: &App) -> SharedString {
        match views {
            [view] => format!("Close {}?", self.tab_name(*view, cx)).into(),
            _ => format!("Close {} tabs?", views.len()).into(),
        }
    }

    fn close_dialog(&self, cx: &mut Context<Self>) -> Option<Dialog> {
        let closing = self.closing.as_ref()?;
        let (title, description, action) = match &closing.target {
            CloseTarget::Switch { views, to, running } => {
                let title = match views.as_slice() {
                    [view] => format!("Switch {} to {}?", self.tab_name(*view, cx), to.label()),
                    _ => format!("Switch {} tabs to {}?", views.len(), to.label()),
                };
                let description = switch_restarts(views.len(), *running);
                (title.into(), description, to.switch_label().into())
            }
            CloseTarget::Tabs { views, description } => {
                let action: SharedString = match views.len() {
                    1 => "Close tab".into(),
                    count => format!("Close {count} tabs").into(),
                };
                (self.close_title(views, cx), description.clone(), action)
            }
            CloseTarget::Window { description } => (
                "Close window?".into(),
                description.clone(),
                "Close window".into(),
            ),
        };
        let dismiss = cx.weak_entity();
        Some(
            Dialog::new("close-session", closing.open, title)
                .alert()
                .description(description)
                .action(
                    Button::new("close-session-cancel", "Cancel")
                        .variant(Variant::Ghost)
                        .on_click(cx.listener(|this, _, _, cx| this.dismiss_close(cx))),
                )
                .action(
                    Button::new("close-session-confirm", action)
                        .variant(Variant::Danger)
                        .on_click(
                            cx.listener(|this, _, window, cx| this.confirm_close(window, cx)),
                        ),
                )
                .on_close(move |_, cx| {
                    dismiss.update(cx, |this, cx| this.dismiss_close(cx)).ok();
                }),
        )
    }

    fn close_session(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if !self.sessions[index].view.read(cx).closing() {
            self.release_account(index, cx);
        }
        let session = self.sessions.remove(index);
        cx.emit(TabsChanged);
        if self
            .closing
            .as_ref()
            .is_some_and(|closing| match &closing.target {
                CloseTarget::Switch { views, .. } | CloseTarget::Tabs { views, .. } => !self
                    .sessions
                    .iter()
                    .any(|tab| views.contains(&tab.view.entity_id())),
                CloseTarget::Window { .. } => false,
            })
        {
            self.dismiss_close(cx);
        }
        session.view.update(cx, |tab, _| tab.shutdown());
        if index == self.active {
            self.picked.clear();
        }
        if index < self.active || self.active == self.sessions.len() {
            self.active = self.active.saturating_sub(1);
        }
        if self.group.closing && self.sessions.is_empty() {
            window.remove_window();
        } else {
            self.show(window, cx);
        }
    }

    fn select(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if index < self.sessions.len() && !self.asking() {
            self.picked.clear();
            self.arrange(
                Arrangement {
                    active: index,
                    ..self.wanted()
                },
                window,
                cx,
            );
        }
    }

    fn show_single(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.select(index, window, cx);
        if self.wanted().active == index {
            self.set_layout(Layout::Single, window, cx);
        }
    }

    pub(crate) fn set_layout(
        &mut self,
        layout: Layout,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if layout != self.wanted().layout {
            self.arrange(
                Arrangement {
                    layout,
                    ..self.wanted()
                },
                window,
                cx,
            );
        }
    }

    fn shown(&self) -> Arrangement {
        Arrangement {
            active: self.active,
            layout: self.layout,
            sidebar: self.sidebar,
        }
    }

    fn wanted(&self) -> Arrangement {
        self.transition
            .as_ref()
            .map_or_else(|| self.shown(), |change| change.to)
    }

    // A second shortcut can arrive before the first one's frame does.
    fn requested_view(&self) -> Option<&Entity<PlayerView>> {
        self.sessions.get(self.wanted().active).map(|tab| &tab.view)
    }

    // Keep the current selection, chrome and games together until the destination
    // can be painted. Never lend a picture from one account to another.
    fn arrange(&mut self, to: Arrangement, window: &mut Window, cx: &mut Context<Self>) {
        let from = self.shown();
        let can_hold = self.sessions.get(from.active).is_some_and(|tab| {
            let view = tab.view.read(cx);
            view.picture().is_some()
                || view.covering_minimal
                || view.session.mode() == ClientMode::Lite
        });
        let focusing_tile =
            from.layout == Layout::Grid && to.layout == Layout::Grid && from.sidebar == to.sidebar;
        if from == to || focusing_tile || !can_hold || self.prepare_change(to, window, cx) {
            self.commit(to, window, cx);
            return;
        }
        if from.active != to.active {
            window.focus(&self.focus, cx);
        }
        if from.layout == Layout::Single && to.layout == Layout::Single {
            // Stop the outgoing game or any superseded requests once. Keep
            // the old picture until the selection actually changes.
            for index in self.wanted().visible(self.sessions.len()) {
                if index != to.active {
                    self.sessions[index].view.update(cx, |view, _| view.hide());
                }
            }
        }
        self.transition = Some(Transition { to, deadline: None });
        self.start_deadline(window, cx);
        cx.notify();
    }

    // Occluded players don't draw. Give them the same chance to supply a
    // first frame when the window actually becomes visible.
    fn start_deadline(&mut self, window: &Window, cx: &mut Context<Self>) {
        let Some(change) = &mut self.transition else {
            return;
        };
        if !window.is_visible() || change.deadline.is_some() {
            return;
        }
        change.deadline = Some(cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(FRAME_TIMEOUT).await;
            let _ = cx.update(|window, cx| {
                this.update(cx, |client, cx| {
                    if let Some(change) = client.transition.take() {
                        client.commit(change.to, window, cx);
                    }
                })
            });
        }));
    }

    fn prepare_change(&self, mut to: Arrangement, window: &Window, cx: &mut Context<Self>) -> bool {
        // The sidebar follows the pointer, but a pending switch can finish
        // at its original size. Resize the games once on release.
        if let Some(Resize::Dragging { before, .. }) = self.resizing {
            to.sidebar = before;
        }
        let mut ready = true;
        for (index, area) in self.slots(to, window, cx) {
            let request = FrameRequest::Pending {
                selected: index == to.active,
            };
            ready &= self.sessions[index]
                .view
                .update(cx, |view, cx| view.prepare(area.tile, request, window, cx));
        }
        ready
    }

    fn commit(&mut self, to: Arrangement, window: &mut Window, cx: &mut Context<Self>) {
        self.transition = None;
        let sidebar_only =
            self.sidebar != to.sidebar && self.layout == to.layout && self.active == to.active;
        self.sidebar = to.sidebar;
        if sidebar_only {
            self.prepare_players(window, cx);
            if self.focus.is_focused(window) {
                self.focus_active(window, cx);
            }
            cx.notify();
        } else {
            self.layout = to.layout;
            self.active = to.active;
            self.show(window, cx);
        }
    }

    fn show(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(change) = self.transition.take() {
            // Opening, closing or moving a tab chooses its own selection.
            self.sidebar = change.to.sidebar;
            self.layout = change.to.layout;
        }
        self.present(window, cx);
        if !self.sessions.is_empty() {
            reveal_tab(&self.tab_scroll, self.active, self.sessions.len());
        }
        if !self.asking() {
            self.focus_active(window, cx);
        }
    }

    fn present(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let tiled = self.layout == Layout::Grid;
        for (index, session) in self.sessions.iter_mut().enumerate() {
            let active = index == self.active;
            if tiled || active {
                session.unseen = false;
            }
            session.view.update(cx, |view, cx| {
                view.present(tiled, active, window, cx);
            });
        }
        self.prepare_players(window, cx);
        cx.notify();
    }

    fn games_area(&self, window: &Window, cx: &App) -> Bounds<Pixels> {
        game_area(self.sidebar.shown_width(window, cx.theme()), window, cx)
    }

    fn slots(
        &self,
        arrangement: Arrangement,
        window: &Window,
        cx: &App,
    ) -> impl Iterator<Item = (usize, DialogArea)> + use<> {
        let area = game_area(
            arrangement.sidebar.shown_width(window, cx.theme()),
            window,
            cx,
        );
        let shape = grid_shape(self.sessions.len());
        let scale = window.scale_factor();
        let bottom_left_radius = arrangement.sidebar.stage_radius(cx.theme());
        arrangement.visible(self.sessions.len()).map(move |index| {
            let tile = match arrangement.layout {
                Layout::Single => area,
                Layout::Grid => Tile::new(area, shape, index, scale).game_area(),
            };
            (
                index,
                DialogArea {
                    tile,
                    games: area,
                    bottom_left_radius,
                },
            )
        })
    }

    fn prepare_players(&self, window: &Window, cx: &mut Context<Self>) {
        for (index, area) in self.slots(self.shown(), window, cx) {
            self.sessions[index].view.update(cx, |view, cx| {
                view.dialog_area = Some(area);
                if self.transition.is_none() {
                    if matches!(self.resizing, Some(Resize::Dragging { .. })) {
                        view.take_frame();
                    } else {
                        view.prepare(area.tile, FrameRequest::Current, window, cx);
                    }
                }
                view.layout(area.tile, window);
            });
        }
    }

    fn focus_active(&self, window: &mut Window, cx: &mut Context<Self>) {
        match self.sessions.get(self.active) {
            Some(session) => window.focus(&session.view.focus_handle(cx), cx),
            None => window.focus(&self.focus, cx),
        }
    }

    fn move_sessions(&mut self, rows: &[usize], to: usize, cx: &mut Context<Self>) {
        let active = self.sessions[self.active].number;
        let target = self.sessions[self.wanted().active].number;
        let (moving, mut order): (Vec<_>, Vec<_>) = std::mem::take(&mut self.sessions)
            .into_iter()
            .enumerate()
            .partition(|(row, _)| rows.contains(row));
        order.splice(to..to, moving);
        self.sessions = order.into_iter().map(|(_, session)| session).collect();
        cx.emit(TabsChanged);
        self.active = self
            .sessions
            .iter()
            .position(|s| s.number == active)
            .unwrap_or(0);
        if let Some(change) = &mut self.transition {
            change.to.active = self
                .sessions
                .iter()
                .position(|s| s.number == target)
                .unwrap();
        }
        cx.notify();
    }

    fn modifiers_changed(&mut self, modifiers: Modifiers, cx: &mut Context<Self>) {
        if modifiers != Modifiers::command() {
            self.hide_shortcut_hints(cx);
        } else if self.shortcut_hint_delay.is_none() {
            self.shortcut_hint_delay = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(SHORTCUT_HINT_DELAY).await;
                let _ = this.update(cx, |this: &mut Self, cx| {
                    this.shortcut_hints = true;
                    cx.notify();
                });
            }));
        }
    }

    pub(super) fn show_status(&mut self, option: &str, on: bool, cx: &mut Context<Self>) {
        let hide = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(STATUS_LINGER).await;
            let _ = this.update(cx, |this: &mut Self, cx| {
                if let Some(status) = &mut this.status {
                    status.left = Some(Instant::now());
                }
                cx.notify();
            });
        });
        let session = self
            .sessions
            .get(self.wanted().active)
            .map(|session| session.number);
        let entered = match &self.status {
            Some(status) if status.left.is_none() && status.session == session => status.entered,
            _ => cx.background_executor().now(),
        };
        self.status = Some(Status {
            session,
            states: [
                format!("{option}: Off").into(),
                format!("{option}: On").into(),
            ],
            on,
            entered,
            left: None,
            _hide: hide,
        });
        cx.notify();
    }

    fn status(
        &mut self,
        top: Pixels,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<impl IntoElement + use<>> {
        let layout = cx.theme().layout;
        let typography = cx.theme().typography;
        let status = self
            .status
            .as_ref()
            .filter(|status| status.session == self.sessions.get(self.active).map(|s| s.number))?;
        let progress = match status.left {
            None => mira_ui::motion::settling(status.entered, window, cx),
            Some(since) => match mira_ui::motion::leaving(since, window, cx) {
                Some(opacity) => opacity,
                None => {
                    self.status = None;
                    return None;
                }
            },
        };
        let theme = cx.theme();
        let widest = status
            .states
            .iter()
            .map(|state| {
                super::text_width(
                    state,
                    typography.body,
                    gpui::FontWeight::MEDIUM,
                    window,
                    theme,
                )
            })
            .fold(Pixels::ZERO, Pixels::max);
        let text = status.states[usize::from(status.on)].clone();
        let pill = div()
            .id("hotkey-status")
            .debug_selector(|| "hotkey-status".into())
            .role(Role::Status)
            .aria_label(text.clone())
            .w(widest.ceil() + STATUS_PADDING * 2.0)
            .max_w_full()
            .px(STATUS_PADDING)
            .py(layout.space(2.0))
            .rounded(theme.radius.panel)
            .bg(theme.popover)
            .shadow(theme.popup_shadow())
            .child(theme.surface_ring(theme.radius.panel))
            .text_title(typography)
            .text_color(theme.foreground)
            .whitespace_nowrap()
            .child(div().overflow_hidden().child(text));
        Some(
            h_flex()
                .absolute()
                .top(top + px(12.0))
                .left_0()
                .right_0()
                .justify_center()
                .px(layout.space(3.0))
                .child(mira_ui::motion::from_above(pill, progress)),
        )
    }

    fn hide_shortcut_hints(&mut self, cx: &mut Context<Self>) {
        self.shortcut_hint_delay = None;
        if std::mem::take(&mut self.shortcut_hints) {
            cx.notify();
        }
    }

    fn step(&mut self, by: isize, window: &mut Window, cx: &mut Context<Self>) {
        let count = self.sessions.len() as isize;
        if count > 1 {
            let index = (self.wanted().active as isize + by).rem_euclid(count) as usize;
            self.select(index, window, cx);
        }
    }

    fn tab_presence(&self, session: &GameTab<PlayerView>, cx: &App) -> Presence {
        let queue = &self.group.launches.queue;
        let queued = !queue.is_empty()
            && session
                .account(cx)
                .is_some_and(|account| queue.position(&account).is_some());
        session.view.read(cx).summary(cx).into_presence(queued)
    }

    fn standing(&self, session: &GameTab<PlayerView>, cx: &App) -> Standing {
        self.tab_presence(session, cx).standing()
    }

    fn rows(&self, cx: &App) -> Rc<[TabRow]> {
        self.rows_at(Instant::now(), cx)
    }

    fn rows_at(&self, now: Instant, cx: &App) -> Rc<[TabRow]> {
        (0..self.sessions.len())
            .map(|index| self.row(index, now, cx))
            .collect()
    }

    fn tick_sidebar(&mut self, cx: &mut Context<Self>) {
        let now = cx.background_executor().now();
        if let Some(rows) = &self.timed_rows
            && rows.iter().any(|row| row.glance.time_changed(now))
        {
            App::notify(cx, self.sidebar_view.entity_id());
        }
    }

    fn render_sidebar(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let rows = self.rows_at(cx.background_executor().now(), cx);
        let ticking = window.is_visible() && rows.iter().any(|row| row.glance.time.is_some());
        self.timed_rows = ticking.then(|| rows.clone());
        clock::keep(&mut self.clock, ticking, Self::tick_sidebar, cx);
        self.sidebar(rows, window, cx).into_any_element()
    }

    fn row(&self, index: usize, now: Instant, cx: &App) -> TabRow {
        let session = &self.sessions[index];
        let view = session.view.read(cx);
        let dialog = view.dialog_queue().read(cx).active();
        let question = dialog.as_ref().map(|dialog| dialog.request.message());
        let presence = super::redacted::presence(self.tab_presence(session, cx), cx);
        TabRow {
            number: session.number,
            view: session.view.entity_id(),
            title: super::redacted::tab(view, cx),
            glance: Glance::of(&presence, question, now),
            unseen: session.unseen,
            hint: self
                .shortcut_hints
                .then(|| keys_for(&SelectSession(index), cx))
                .flatten(),
        }
    }

    fn sidebar(
        &self,
        rows: Rc<[TabRow]>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let theme = cx.theme().clone();
        let layout = theme.layout;
        let needy = rows
            .iter()
            .enumerate()
            .filter(|(_, row)| row.glance.standing.needs_you())
            .map(|(index, _)| index)
            .collect();
        let active = self.active;
        let client = cx.weak_entity();
        let selector = client.clone();
        let opener = client.clone();
        let mover = client.clone();
        let picker = client.clone();
        let carrier = client.clone();
        let host = client.clone();
        let keys: Vec<_> = rows.iter().map(|row| ("session", row.number)).collect();
        let face_theme = theme.clone();
        let held_rows = rows.clone();
        let (moved_rows, carried_rows) = (rows.clone(), rows.clone());
        let card_is_drawn = self.card_is_drawn();
        let guests = self.visit.as_ref().map(|visit| visit.guests.clone());
        let tabs = Tabs::new("sessions", "Tabs", rows.len(), move |index| {
            let row = &rows[index];
            let tab = row.tab(&face_theme).context_menu({
                let client = client.clone();
                let (view, title) = (row.view, row.title.clone());
                move |_, cx| row_menu(&client, view, &title, cx)
            });
            if row.hint.is_some() {
                return tab;
            }
            tab.on_close(on_client(&client, {
                let view = row.view;
                move |client, window, cx| client.request_close(vec![view], window, cx)
            }))
        })
        .vertical()
        .keys(keys)
        .selected(active)
        .picked(self.picked_rows())
        .hosts(guests, move |at, window, cx| {
            host.update(cx, |client, cx| client.arrive(at, window, cx))
                .ok();
        })
        .track_scroll(&self.tab_scroll)
        .on_select(move |index, window, cx| {
            selector
                .update(cx, |client, cx| client.select(index, window, cx))
                .ok();
        })
        .on_activate(move |index, window, cx| {
            opener
                .update(cx, |client, cx| client.show_single(index, window, cx))
                .ok();
        })
        .on_pick(move |pick, _, cx| {
            picker.update(cx, |client, cx| client.pick(pick, cx)).ok();
        })
        .on_move(move |rows, to, _, cx| {
            mover
                .update(cx, |client, cx| {
                    if client.lists(&moved_rows) {
                        client.move_sessions(rows, to, cx);
                    }
                })
                .ok();
        })
        .roams(
            self.sidebar_bounds(window, cx),
            move |carried, _, cx| {
                let row = held_rows.get(carried.grabbed).filter(|_| !card_is_drawn)?;
                let held = held_tabs(row, carried.rows.len(), cx.theme());
                let size = carried.size();
                Some(held.w(size.width).h(size.height).into_any_element())
            },
            move |carry, window, cx| {
                carrier
                    .update(cx, |client, cx| {
                        let carry = if client.lists(&carried_rows) {
                            carry
                        } else {
                            Carry::Ended
                        };
                        client.carry(carry, window, cx);
                    })
                    .ok();
            },
        );
        let list = EdgePills::over(
            tabs,
            &self.tab_scroll,
            needy,
            cx.listener(|client, event: &ClickEvent, window, cx| {
                if !matches!(event, ClickEvent::Keyboard(_)) {
                    client.focus_active(window, cx);
                }
            }),
        );
        theme
            .sidebar_pane()
            .when(self.sidebar.open, |sidebar| sidebar.border_r_0())
            .w(self.sidebar.full_width(window, cx.theme()))
            .h_full()
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(layout.space(0.5))
                    .h(cx.theme().layout.chrome)
                    .pr(layout.space(2.0))
                    .child(drag_area().flex_1())
                    .child(
                        bar_icon_button("new-session", Icon::Plus, "New tab")
                            .when_some(keys_for(&NewSession, cx), Button::shortcut)
                            .on_click(cx.listener(|this, _, window, cx| this.new_tab(window, cx))),
                    )
                    .when(self.sidebar.open, |row| row.child(self.grid_toggle(cx))),
            )
            .child(list)
            .child(div().flex_1())
            .children(
                crate::windows::updates::button(Placement::new(Side::Right, Align::End), cx).map(
                    |update| {
                        h_flex()
                            .flex_none()
                            .justify_end()
                            .p(layout.space(2.0))
                            .child(update)
                    },
                ),
            )
    }

    fn render_tab_controls(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let tally = if self.sidebar.open || self.peek.is_some() {
            None
        } else {
            Tally::of(
                self.sessions
                    .iter()
                    .map(|session| (self.standing(session, cx), session.unseen)),
            )
        };
        div()
            .size_full()
            .child(self.bar_start(tally, window, cx))
            .into_any_element()
    }

    fn bar_start(
        &mut self,
        tally: Option<Tally>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let layout = cx.theme().layout;
        let (label, glyph) = if self.sidebar.open {
            ("Hide sidebar", Icon::SidebarOpen)
        } else {
            ("Show sidebar", Icon::Sidebar)
        };
        let dot = (!self.sidebar.open)
            .then(|| crate::windows::updates::dot(cx))
            .flatten()
            .map(|dot| {
                dot.top(px(0.0))
                    .right(px(-1.0))
                    .opacity(crate::windows::updates::arrival(window, cx))
            });
        let toggle = bar_icon_button("sidebar-toggle", glyph, label)
            .when_some(keys_for(&ToggleSidebar, cx), Button::shortcut)
            .on_click(cx.listener(|this, _, window, cx| this.toggle_sidebar(window, cx)));
        let toggle_menu = std::mem::take(&mut self.toggle_tab_menu);
        h_flex()
            .absolute()
            .left(traffic_lights_inset(window))
            .top((cx.theme().layout.chrome - layout.control_sm) / 2.0)
            .gap(layout.space(0.5))
            .occlude()
            .child(div().relative().child(toggle).children(dot))
            .when(!self.sidebar.open, |row| {
                let menu = self.tab_menu(tally, cx).toggle(toggle_menu);
                row.child(with_tally_dot(menu, tally, cx.theme()))
            })
    }

    fn tab_menu(&self, tally: Option<Tally>, cx: &mut Context<Self>) -> DropdownMenu {
        let client = cx.weak_entity();
        DropdownMenu::new("tab-menu")
            .trigger(tab_menu_button(tally, cx))
            .disabled(self.asking())
            .width(TAB_MENU_WIDTH)
            .refreshes_every(clock::TICK)
            .items(move |_, cx| {
                let Some(this) = client.upgrade() else {
                    return Vec::new();
                };
                let this = this.read(cx);
                tab_items(&client, &this.rows(cx), this.active, cx)
            })
    }

    fn toggled_layout(&self) -> Layout {
        match self.wanted().layout {
            Layout::Single => Layout::Grid,
            Layout::Grid => Layout::Single,
        }
    }

    fn toggle_grid(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.set_layout(self.toggled_layout(), window, cx);
    }

    fn grid_toggle(&self, cx: &mut Context<Self>) -> Button {
        let (label, glyph) = match self.toggled_layout() {
            Layout::Grid => ("Show grid view", Icon::LayoutGrid),
            Layout::Single => ("Show single view", Icon::Square),
        };
        bar_icon_button("grid", glyph, label)
            .when_some(keys_for(&ToggleGrid, cx), Button::shortcut)
            .on_click(cx.listener(|this, _, window, cx| this.toggle_grid(window, cx)))
    }

    fn grid(
        &self,
        mut status: Option<AnyElement>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let theme = cx.theme().clone();
        let area = self.games_area(window, cx);
        let shape = grid_shape(self.sessions.len());
        div()
            .relative()
            .flex_1()
            .w_full()
            .min_h_0()
            .children((0..shape.0 * shape.1).map(|index| {
                let tile = Tile::new(area, shape, index, window.scale_factor());
                let Tile { bounds, border } = tile;
                let origin = bounds.origin - area.origin;
                let cell = div()
                    .absolute()
                    .left(origin.x)
                    .top(origin.y)
                    .w(bounds.size.width)
                    .h(bounds.size.height);
                let Some(session) = self.sessions.get(index) else {
                    return cell.bg(theme.background);
                };
                cell.child(
                    div()
                        .id(("tile", session.number))
                        .relative()
                        .flex()
                        .size_full()
                        .border_color(theme.border)
                        .border_l(border.left)
                        .border_r(border.right)
                        .border_t(border.top)
                        .border_b(border.bottom)
                        .child(
                            session
                                .view
                                .read(cx)
                                .game
                                .clone()
                                .cached(gpui::StyleRefinement::default().size_full()),
                        ),
                )
                .when(index == self.active, |cell| cell.children(status.take()))
            }))
    }

    fn empty(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        div()
            .relative()
            .flex()
            .flex_1()
            .w_full()
            .items_center()
            .justify_center()
            .child(
                drag_area()
                    .absolute()
                    .top_0()
                    .w_full()
                    .h(cx.theme().layout.chrome),
            )
            .child(
                Empty::new("No tabs open", "Open a tab to play.").action(
                    Button::new("open-session", "New tab")
                        .variant(Variant::Outline)
                        .on_click(cx.listener(|this, _, window, cx| this.new_tab(window, cx))),
                ),
            )
    }
}

fn with_tally_dot(menu: DropdownMenu, tally: Option<Tally>, theme: &Theme) -> gpui::Div {
    div()
        .relative()
        .debug_selector(|| "tab-menu".into())
        .child(menu)
        .children(tally.map(|tally| tally.dot(theme).absolute().top(px(2.0)).right(px(2.0))))
}

fn tab_menu_button(tally: Option<Tally>, cx: &App) -> Button {
    let label = match tally {
        Some(tally) => format!("Tabs · {}", tally.says()).into(),
        None => SharedString::from("Tabs"),
    };
    bar_icon_button("tab-menu", Icon::GalleryVerticalEnd, label)
        .when_some(keys_for(&ToggleTabMenu, cx), Button::shortcut)
}

fn tab_items(
    client: &WeakEntity<Client>,
    rows: &[TabRow],
    active: usize,
    cx: &App,
) -> Vec<MenuItem> {
    let theme = cx.theme();
    let mut items: Vec<MenuItem> = rows
        .iter()
        .enumerate()
        .map(|(index, row)| {
            let select = on_client(client, move |client, window, cx| {
                client.select(index, window, cx)
            });
            let item = row.item(theme, index == active, select);
            let item = if row.hint.is_some() {
                item
            } else {
                let view = row.view;
                item.dismiss(
                    "Close tab",
                    on_client(client, move |client, window, cx| {
                        client.request_close(vec![view], window, cx)
                    }),
                )
            };
            match keys_for(&SelectSession(index), cx) {
                Some(keys) => item.key(keys),
                None => item,
            }
        })
        .collect();
    if !items.is_empty() {
        items.push(MenuItem::separator().pinned());
    }
    let new_tab = on_client(client, Client::new_tab);
    items.push(with_shortcut(
        MenuItem::action("New tab", new_tab).pinned(),
        &NewSession,
        cx,
    ));
    items
}

pub(super) fn numbered_title(title: &SharedString, index: usize) -> SharedString {
    format!("{title} ({})", index + 1).into()
}

fn tab_choices(
    rows: &[TabRow],
    active: usize,
    target: ToolTarget,
    choose: impl Fn(ToolTarget, &mut App) + Clone + 'static,
    theme: &Theme,
) -> Vec<MenuItem> {
    let choice = |target| {
        let choose = choose.clone();
        move |_: &mut Window, cx: &mut App| choose(target, cx)
    };
    let mut counts = HashMap::new();
    for row in rows {
        *counts.entry(&row.title).or_insert(0) += 1;
    }
    let numbered =
        |index, row: &TabRow| (counts[&row.title] > 1).then(|| numbered_title(&row.title, index));
    let following = target == ToolTarget::Selected;
    let mut follow = MenuItem::radio(
        "Follow selected tab",
        following,
        choice(ToolTarget::Selected),
    )
    .pinned();
    if following {
        follow = follow.lead_slot(Icon::Check);
    }
    if let Some(selected) = rows.get(active) {
        let title = numbered(active, selected).unwrap_or_else(|| selected.title.clone());
        let now = SharedString::from(format!("Now on {title}"));
        follow = follow.description(now.clone()).detail(
            div()
                .truncate()
                .text_caption(theme.typography)
                .text_color(theme.muted_foreground)
                .child(now),
        );
    }
    [follow, MenuItem::separator().pinned()]
        .into_iter()
        .chain(rows.iter().enumerate().map(|(index, row)| {
            let tab = ToolTarget::Pinned(row.view);
            let item = if let Some(title) = numbered(index, row) {
                TabRow {
                    title,
                    glance: row.glance.clone(),
                    hint: row.hint.clone(),
                    ..*row
                }
                .item(theme, target == tab, choice(tab))
            } else {
                row.item(theme, target == tab, choice(tab))
            };
            item.id(("tab", row.view))
        }))
        .collect()
}

fn on_client(
    client: &WeakEntity<Client>,
    f: impl Fn(&mut Client, &mut Window, &mut Context<Client>) + 'static,
) -> impl Fn(&mut Window, &mut App) + 'static {
    let client = client.clone();
    move |window, cx| {
        client.update(cx, |client, cx| f(client, window, cx)).ok();
    }
}

pub(super) fn reveal_tab(scroll: &ScrollHandle, index: usize, count: usize) {
    if index == 0 {
        scroll.set_offset(gpui::Point::default());
    } else if index + 1 == count {
        scroll.scroll_to_bottom();
    } else {
        scroll.scroll_to_item(index);
    }
}

pub(super) fn bar_icon_button(
    id: &'static str,
    glyph: Icon,
    label: impl Into<SharedString>,
) -> Button {
    Button::icon(id, glyph, label).size(Size::Small)
}

pub(super) fn traffic_lights_inset(window: &Window) -> Pixels {
    if window.is_fullscreen() {
        BAR_PADDING
    } else {
        TRAFFIC_LIGHTS_WIDTH
    }
}

#[derive(Clone, Copy, Default, PartialEq)]
pub(super) struct BarLayout {
    pub(super) inset: Pixels,
    pub(super) sidebar_hidden: bool,
}

fn bar_layout(window: &Window, sidebar: Sidebar, theme: &Theme) -> BarLayout {
    let lights = traffic_lights_inset(window);
    BarLayout {
        inset: if sidebar.open {
            (lights + CONTROL_SM - sidebar.shown_width(window, theme)).max(BAR_PADDING)
        } else {
            lights + CONTROL_SM * 2.0 + theme.layout.space(0.5)
        },
        sidebar_hidden: !sidebar.open,
    }
}

// GPUI clips children to rectangles, so the game would square off the stage's rounded corner.
fn bottom_left_corner(radius: Pixels, outside: Hsla) -> gpui::Div {
    let border = radius / 2.0;
    div()
        .absolute()
        .left_0()
        .bottom_0()
        .size(radius)
        .overflow_hidden()
        .child(
            div()
                .absolute()
                .left(-border)
                .bottom(-border)
                .size((radius + border) * 2.0)
                .rounded_bl(radius + border)
                .border_l(border)
                .border_b(border)
                .border_color(outside),
        )
}

pub(crate) fn drag_area() -> gpui::Div {
    div()
        .h_full()
        .on_mouse_down(MouseButton::Left, |event: &MouseDownEvent, window, _| {
            if event.click_count == 2 {
                window.titlebar_double_click();
            } else {
                super::window_drag::start(window);
            }
        })
}

pub(crate) fn bar(cx: &App) -> gpui::Div {
    let theme = cx.theme();
    let layout = theme.layout;
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(layout.space(0.5))
        .h(cx.theme().layout.chrome)
        .pr(BAR_PADDING)
        .bg(theme.frame)
        .border_b_1()
        .border_color(theme.border)
}

pub(crate) fn window_bar(window: &Window, cx: &App) -> gpui::Div {
    bar(cx).child(drag_area().flex_none().w(traffic_lights_inset(window)))
}

pub(crate) fn bar_title(title: impl Into<SharedString>, cx: &App) -> gpui::Div {
    let layout = cx.theme().layout;
    let typography = cx.theme().typography;
    drag_area()
        .flex_none()
        .flex()
        .items_center()
        .px(layout.space(2.0))
        .text_title(typography)
        .text_color(cx.theme().muted_foreground)
        .child(title.into())
}

pub(crate) fn bar_separator(cx: &App) -> gpui::Div {
    let layout = cx.theme().layout;
    div()
        .flex_none()
        .mx(layout.space(1.0))
        .w(px(1.0))
        .h(px(16.0))
        .bg(cx.theme().border)
}

impl Render for Client {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        #[cfg(test)]
        {
            self.renders += 1;
        }
        if let Some(to) = self.transition.as_ref().map(|change| change.to)
            && self.prepare_change(to, window, cx)
        {
            self.commit(to, window, cx);
        } else {
            self.prepare_players(window, cx);
        }
        let bar = bar_layout(window, self.sidebar, cx.theme());
        if let Some(active) = self.sessions.get(self.active)
            && active.view.read(cx).bar_layout != bar
        {
            active.view.update(cx, |view, cx| {
                view.bar_layout = bar;
                App::notify(cx, view.toolbar.entity_id());
            });
        }
        let tiled = self.layout == Layout::Grid && !self.sessions.is_empty();
        let status_top = if tiled {
            Pixels::ZERO
        } else {
            cx.theme().layout.chrome
        };
        let mut status = self
            .status(status_top, window, cx)
            .map(IntoElement::into_any_element);
        let body = if self.sessions.is_empty() {
            self.empty(cx).into_any_element()
        } else if tiled {
            let bar = self.sessions[self.active].view.read(cx).toolbar(cx);
            div()
                .flex()
                .flex_col()
                .flex_1()
                .w_full()
                .min_h_0()
                .child(bar)
                .child(self.grid(status.take(), window, cx))
                .into_any_element()
        } else {
            let active = &self.sessions[self.active].view;
            div()
                .flex()
                .flex_1()
                .w_full()
                .min_h_0()
                .child(active.clone())
                .into_any_element()
        };
        self.frame(body, status, window, cx)
    }
}

impl Client {
    fn frame(
        &mut self,
        body: impl IntoElement,
        status: Option<AnyElement>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let peeked = self.peeked(window, cx);
        let shown = self.sidebar.open || peeked.is_some();
        if !shown && self.carrying.is_some() {
            cx.stop_active_drag(window);
            self.put_down(cx);
        }
        if !shown {
            self.clock = None;
            self.timed_rows = None;
        }
        let edge = self.sidebar.open.then(|| self.sidebar_edge(window, cx));
        let sidebar = shown.then(|| {
            let width = self.sidebar.full_width(window, cx.theme());
            self.sidebar_view.clone().cached(
                gpui::StyleRefinement::default()
                    .flex_none()
                    .w(width)
                    .h_full(),
            )
        });
        let (beside, over) = match peeked {
            Some(shown) => (None, sidebar.map(|sidebar| (sidebar, shown))),
            None => (sidebar, None),
        };
        let over = over.map(|(sidebar, shown)| {
            let theme = cx.theme();
            div()
                .absolute()
                .top_0()
                .left_0()
                .h_full()
                .w(self.sidebar.full_width(window, theme) * shown)
                .overflow_hidden()
                .occlude()
                .shadow(theme.popup_shadow())
                .child(sidebar)
        });
        let dialogs = self
            .sessions
            .get(self.active)
            .map(|session| session.view.update(cx, |view, cx| view.dialogs(cx)))
            .into_iter()
            .flatten()
            .flatten();
        let theme = cx.theme();
        let radius = self.sidebar.stage_radius(theme);
        let stage = div()
            .flex()
            .flex_col()
            .flex_1()
            .relative()
            .min_w_0()
            .h_full()
            .bg(theme.background)
            .rounded_l(radius)
            .child(body)
            .when(self.sidebar.open, |stage| {
                stage.child(bottom_left_corner(radius, theme.frame))
            })
            .children(status)
            .children(
                self.visit
                    .is_some()
                    .then(|| div().absolute().inset_0().occlude()),
            );
        div()
            .window_text(theme)
            .bg(theme.frame)
            .id("client")
            .role(Role::Group)
            .track_focus(&self.focus)
            .flex()
            .size_full()
            .child(mira_ui::nav::pointer_probe())
            .child(Self::missed_release())
            .child(crate::windows::quit::Overlay)
            .on_action(cx.listener(|this, _: &NewSession, window, cx| this.new_tab(window, cx)))
            .on_action(
                cx.listener(|this, _: &ReopenSession, window, cx| this.reopen_tab(window, cx)),
            )
            .on_action(cx.listener(
                |this, _: &CloseSession, window, cx| match this.requested_view() {
                    None => window.remove_window(),
                    Some(view) => {
                        let tabs = this.chosen_with(view.entity_id());
                        this.request_close(tabs, window, cx);
                    }
                },
            ))
            .when(!self.sidebar.open, |root| {
                root.on_action(cx.listener(|this, _: &ToggleTabMenu, window, cx| {
                    if !mira_ui::nav::in_modal(window) {
                        this.toggle_tab_menu = true;
                        cx.notify();
                    }
                }))
            })
            .when(self.can_move_out(), |root| {
                root.on_action(cx.listener(|this, _: &MoveToNewWindow, _, cx| this.move_out(cx)))
            })
            .on_action(cx.listener(|this, _: &NextSession, window, cx| this.step(1, window, cx)))
            .on_action(
                cx.listener(|this, _: &PreviousSession, window, cx| this.step(-1, window, cx)),
            )
            .on_modifiers_changed(cx.listener(|this, event: &ModifiersChangedEvent, _, cx| {
                this.modifiers_changed(event.modifiers, cx)
            }))
            .on_action(
                cx.listener(|this, _: &ToggleSidebar, window, cx| this.toggle_sidebar(window, cx)),
            )
            .on_action(cx.listener(|this, _: &ToggleGrid, window, cx| this.toggle_grid(window, cx)))
            .when_some(self.requested_view().cloned(), |root, view| {
                let can_edit = view.read(cx).can_edit_inputs(cx);
                super::game_bar::on_actions(root, view, can_edit, cx.weak_entity())
            })
            .on_action(cx.listener(|this, action: &SwitchMode, _, cx| {
                this.request_switch(&[action.view], action.to, false, cx)
            }))
            .on_action(cx.listener(|this, action: &SelectSession, window, cx| {
                this.select(action.0, window, cx)
            }))
            .children(beside)
            .child(stage)
            .children(edge)
            .children(over)
            .child(
                self.tab_controls.clone().cached(
                    gpui::StyleRefinement::default()
                        .absolute()
                        .top_0()
                        .left_0()
                        .w_full()
                        .h(theme.layout.chrome),
                ),
            )
            .children(self.sidebar_drag(cx))
            .children(self.notices.layer(window, cx))
            .children(dialogs)
            .children(self.close_dialog(cx))
    }
}

pub(super) fn choose_script(view: Entity<PlayerView>, start: bool, window: &Window, cx: &App) {
    let chosen = file_panel::open(Pick::File, "Load", window, cx);
    let view = view.downgrade();
    cx.spawn(async move |cx| {
        if let Some(path) = chosen.await {
            let _ = view.update(cx, |view, cx| view.load_script(path, start, cx));
        }
    })
    .detach();
}

pub(super) fn load_script(cx: &mut App) {
    let game = Client::live(cx).next().map(|game| game.handle);
    if let Some(game) = game {
        let _ = game.update(cx, |client, window, cx| client.load_script(window, cx));
    }
}

impl gpui::EventEmitter<TabsChanged> for Client {}

impl Focusable for Client {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus.clone()
    }
}

#[cfg(test)]
mod tests;
