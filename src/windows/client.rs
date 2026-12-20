use mira_ui::StyledExt as _;
use std::{
    collections::HashMap,
    path::PathBuf,
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};

use gpui::{
    AnyElement, App, AppContext as _, Bounds, Context, Entity, EntityId, FocusHandle, Focusable,
    InteractiveElement as _, IntoElement, Modifiers, ModifiersChangedEvent, MouseButton,
    MouseDownEvent, ParentElement as _, Pixels, Render, Role, ScrollHandle, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, Task, TitlebarOptions, WeakEntity,
    Window, WindowBounds, WindowHandle, WindowOptions, actions, div, point,
    prelude::FluentBuilder as _, px, size,
};

use super::{
    PlayerView, TabRequest, Tool, ToolTarget,
    account_card::Glance,
    clock,
    file_panel::{self, Pick},
    shortcuts::keys_for,
};
use mira_ui::{
    ActiveTheme as _, Theme, Tone,
    components::Empty,
    h_flex,
    primitives::{
        Align, Button, Checkbox, CheckedState, ContextMenu, Dialog, DropdownMenu, Field, HoverCard,
        Icon, Kbd, Lane, Lanes, MenuItem, Placement, Radio, RadioGroup, Side, Tab as TabItem, Tabs,
        button::{Size, Variant},
        icon,
    },
    theme::{CONTROL_SM, tabular},
    v_flex,
};

use crate::{
    accounts::{Account, AccountId, account_settings},
    army::Armies,
    domain::roster::Roster,
    ruffle::{extras::ExtrasStore, net::PlayerNetwork, shared_objects},
    settings::{self, TabFact, TabHeight, TabLine, TabRows},
    tabs::{
        jobs::Queue,
        launches::{self, Attention},
        presence::{
            Home, MemberStatus, PlayerIdentified, Presence, PresenceChanged, TabSummaryChanged,
        },
        registry::{
            GameTab, TabPlayer, TabRegistry, TabResources, TabWindow, TabsChanged, WindowEffect,
            WindowTabs,
        },
        script::{Finished, ScriptHost},
        script_catalog::{self, ScriptCatalog},
    },
};

actions!(
    mira,
    [
        OpenClient,
        NewSession,
        ReopenSession,
        CloseSession,
        NextSession,
        PreviousSession,
        ToggleSidebar,
        ToggleGrid
    ]
);

#[derive(Clone, PartialEq, gpui::Action)]
#[action(namespace = mira, no_json)]
struct SelectSession(usize);

const BAR_PADDING: Pixels = px(6.0);
pub(super) const TRAFFIC_LIGHTS_WIDTH: Pixels = px(78.0);
const SHORTCUT_HINT_DELAY: Duration = Duration::from_millis(400);
const EXPANSION_TIMEOUT: Duration = Duration::from_millis(80);
const STATUS_LINGER: Duration = Duration::from_millis(1500);
const STATUS_PADDING: Pixels = px(16.0);
const TAB_MENU_WIDTH: Pixels = px(304.0);
const TAB_LINE_GAP: Pixels = px(2.0);
const TABS_DIALOG_WIDTH: Pixels = px(620.0);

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
    data: PathBuf,
    group: WindowTabs,
    network: Arc<PlayerNetwork>,
    armies: Armies,
    roster: Roster,
    extras: Rc<ExtrasStore>,
    sessions: Vec<GameTab<PlayerView>>,
    last_closed: Option<AccountId>,
    active: usize,
    layout: Layout,
    expanding: Option<Task<()>>,
    sidebar: Sidebar,
    numbered: usize,
    focus: FocusHandle,
    tab_scroll: ScrollHandle,
    shortcut_hints: bool,
    shortcut_hint_delay: Option<Task<()>>,
    status: Option<Status>,
    closing: Option<Closing>,
    replacing: Option<Replacing>,
    clock: Option<Task<()>>,
    customizing: Option<Customizing>,
    #[cfg(test)]
    renders: usize,
    _activation: Subscription,
    _visibility: Subscription,
    _focus_lost: Subscription,
}

struct Customizing {
    open: bool,
    sample: usize,
}

struct Closing {
    open: bool,
    target: CloseTarget,
}

enum CloseTarget {
    Tab { view: EntityId, title: SharedString },
    Window { description: SharedString },
}

impl Closing {
    fn window(running: usize) -> Self {
        let scripts = if running == 1 { "script" } else { "scripts" };
        let description = format!(
            "This stops {running} running {scripts} and logs out all accounts in this window."
        );
        Self {
            open: true,
            target: CloseTarget::Window {
                description: description.into(),
            },
        }
    }
}

struct Replacing {
    open: bool,
    view: EntityId,
    running: Option<SharedString>,
    queue: bool,
}

struct Status {
    session: Option<usize>,
    states: [SharedString; 2],
    on: bool,
    entered: Instant,
    left: Option<Instant>,
    _hide: Task<()>,
}

struct TabPresentation {
    number: usize,
    view: EntityId,
    title: SharedString,
    glance: Glance,
    unseen: bool,
    rows: TabRows,
    height: TabHeight,
    hint: Option<SharedString>,
}

impl TabPresentation {
    fn row(&self, theme: &Theme, active: bool) -> TabItem {
        let end = match &self.hint {
            Some(hint) => Kbd::new(hint.clone()).into_any_element(),
            None => self.name_end(theme).into_any_element(),
        };
        let tab = TabItem::new(self.title.clone())
            .description(self.glance.sentence())
            .child(tab_title(theme, &self.title, active))
            .end_slot(end);
        let blank = match self.height {
            TabHeight::Fit => None,
            TabHeight::Same => Some(theme.typography.secondary_line),
        };
        let lines: Vec<gpui::Div> = self
            .rows
            .below_name()
            .filter_map(|line| {
                self.line(theme, line)
                    .or_else(|| blank.map(|height| div().h(height)))
            })
            .collect();
        if lines.is_empty() {
            return tab;
        }
        tab.detail(
            v_flex()
                .mt(theme.space(1.0))
                .gap(TAB_LINE_GAP)
                .children(lines),
        )
    }

    fn tab(&self, theme: &Theme, active: bool) -> TabItem {
        let tab = self.row(theme, active);
        let Glance {
            status,
            note,
            activity,
            server,
            script,
            queued,
            error,
            ..
        } = &self.glance;
        if note.is_none()
            && server.is_none()
            && script.is_none()
            && activity.is_none()
            && error.is_none()
        {
            return tab;
        }
        let mut card = HoverCard::new(("tab-card", self.number), self.title.clone())
            .placement(Placement::new(Side::Right, Align::Start));
        if let Some(note) = note {
            let tone = match status {
                MemberStatus::NeedsYou => Tone::Attention,
                _ => Tone::Neutral,
            };
            card = card.row("Status", note.clone(), tone);
        }
        if let Some(server) = server {
            card = card.row("Server", server.clone(), Tone::Neutral);
        }
        if let Some(script) = script {
            card = card.path_row("Script", script.clone());
        }
        if let Some(activity) = activity {
            card = card.row("Activity", activity.clone(), Tone::Neutral);
        }
        match queued {
            0 => {}
            1 => card = card.row("Queue", "1 script waiting", Tone::Neutral),
            queued => card = card.row("Queue", format!("{queued} scripts waiting"), Tone::Neutral),
        }
        if let Some(error) = error {
            card = card.row("Error", error.clone(), Tone::Danger);
        }
        tab.hover_card(card)
    }

    fn fact(&self, theme: &Theme, fact: TabFact) -> Option<gpui::Div> {
        let glance = &self.glance;
        let text = |text: &SharedString, ink| {
            div()
                .min_w_0()
                .truncate()
                .text_color(ink)
                .child(text.clone())
        };
        match fact {
            TabFact::Status => Some(tab_state(theme, glance, self.unseen)),
            TabFact::Script => glance
                .about
                .as_ref()
                .map(|about| text(about, voice(theme, glance, self.unseen).about)),
            TabFact::Activity => glance
                .activity
                .as_ref()
                .map(|message| text(message, theme.foreground)),
            TabFact::Time => glance.time.clone().map(|time| tab_figure(theme, time)),
            TabFact::Server => glance
                .server
                .as_ref()
                .map(|server| text(server, theme.muted_foreground)),
            TabFact::Queue => (glance.queued > 0)
                .then(|| tab_figure(theme, format!("{} queued", glance.queued).into())),
        }
    }

    fn name_end(&self, theme: &Theme) -> impl IntoElement + use<> {
        h_flex().gap(theme.space(1.5)).children(
            self.rows
                .on(TabLine::Name)
                .filter_map(|fact| self.fact(theme, fact)),
        )
    }

    fn line(&self, theme: &Theme, line: TabLine) -> Option<gpui::Div> {
        let facts: Vec<TabFact> = self.rows.on(line).collect();
        let last = facts.len().checked_sub(1).filter(|last| *last > 0);
        let typography = theme.typography;
        let floor = typography.secondary_line * 1.5;
        let mut start: Vec<gpui::Div> = Vec::new();
        let mut end = None;
        for (at, fact) in facts.into_iter().enumerate() {
            let ends = last == Some(at);
            let Some(mut drawn) = self.fact(theme, fact) else {
                continue;
            };
            let (gives, least) = match (fact, ends) {
                (TabFact::Script | TabFact::Activity | TabFact::Server, false) => (4000.0, floor),
                (TabFact::Script | TabFact::Activity | TabFact::Server, true) => (1000.0, floor),
                (TabFact::Status | TabFact::Time | TabFact::Queue, _) => (1.0, px(0.0)),
            };
            let style = drawn.style();
            style.flex_grow = Some(0.0);
            style.flex_shrink = Some(gives);
            let drawn = drawn.min_w(least);
            if ends {
                end = Some(drawn);
                continue;
            }
            if !start.is_empty() {
                start.push(
                    div()
                        .flex_none()
                        .text_color(theme.muted_foreground)
                        .child("·"),
                );
            }
            start.push(drawn);
        }
        if start.is_empty() && end.is_none() {
            return None;
        }
        Some(
            h_flex()
                .h(typography.secondary_line)
                .gap(px(3.0))
                .text_caption(typography)
                .font_weight(gpui::FontWeight::NORMAL)
                .children(start)
                .when(end.is_some(), |line| {
                    line.child(div().flex_1().min_w(theme.space(1.0)))
                })
                .children(end),
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Notice {
    Finished,
    NeedsYou,
    Failed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Unsettled {
    worst: Notice,
    tabs: usize,
}

impl Unsettled {
    fn among(tabs: impl IntoIterator<Item = (MemberStatus, bool)>) -> Option<Self> {
        let mut found: Option<Self> = None;
        for (status, unseen) in tabs {
            let notice = match status {
                MemberStatus::Failed => Notice::Failed,
                MemberStatus::NeedsYou => Notice::NeedsYou,
                MemberStatus::Done if unseen => Notice::Finished,
                _ => continue,
            };
            match &mut found {
                Some(found) if found.worst == notice => found.tabs += 1,
                Some(found) if found.worst > notice => {}
                _ => {
                    found = Some(Self {
                        worst: notice,
                        tabs: 1,
                    })
                }
            }
        }
        found
    }

    fn says(self) -> String {
        match (self.worst, self.tabs) {
            (Notice::Failed, tabs) => format!("{tabs} failed"),
            (Notice::NeedsYou, 1) => "1 needs you".to_owned(),
            (Notice::NeedsYou, tabs) => format!("{tabs} need you"),
            (Notice::Finished, tabs) => format!("{tabs} finished"),
        }
    }
}

fn customize_item(client: &WeakEntity<Client>) -> MenuItem {
    let client = client.clone();
    MenuItem::action("Customize tabs…", move |_, cx| {
        client
            .update(cx, |client, cx| client.customize_tabs(cx))
            .ok();
    })
}

fn row_menu(client: &WeakEntity<Client>, view: EntityId, title: &SharedString) -> Vec<MenuItem> {
    let mut items = tool_menu(client, view, title);
    items.extend([MenuItem::separator(), customize_item(client)]);
    items
}

fn height_sketch(theme: &Theme, height: TabHeight) -> gpui::Div {
    let bar = |ink: gpui::Hsla, width: f32| {
        div()
            .h(px(2.0))
            .w(gpui::relative(width))
            .rounded_full()
            .bg(ink)
    };
    v_flex()
        .w(px(72.0))
        .h(px(52.0))
        .justify_center()
        .gap(px(2.0))
        .p(px(5.0))
        .bg(theme.frame)
        .children([true, false, true].map(|detailed| {
            let detail = match (detailed, height) {
                (true, _) => Some(theme.muted_foreground.opacity(0.5)),
                (false, TabHeight::Same) => Some(gpui::transparent_black()),
                (false, TabHeight::Fit) => None,
            };
            v_flex()
                .gap(px(2.0))
                .p(px(3.0))
                .rounded(px(2.0))
                .bg(theme.sidebar_accent)
                .child(bar(theme.foreground.opacity(0.7), 0.55))
                .children(detail.map(|ink| bar(ink, 0.85)))
        }))
}

fn tab_preview(
    theme: &Theme,
    rows: TabRows,
    height: TabHeight,
    view: EntityId,
    selected: usize,
    client: WeakEntity<Client>,
) -> impl IntoElement + use<> {
    let sample =
        |status, state: &'static str, about: Option<&'static str>, time: Option<&'static str>| {
            Glance {
                status,
                about: about.map(Into::into),
                time: time.map(Into::into),
                server: Some("Twig".into()),
                queued: if status == MemberStatus::Running {
                    2
                } else {
                    0
                },
                activity: (status == MemberStatus::Running).then(|| "18/50 Bone Dust".into()),
                ..Glance::quiet(state)
            }
        };
    let samples: Rc<[TabPresentation]> = [
        (
            "Artix",
            sample(
                MemberStatus::Running,
                "Running",
                Some("daily.ts"),
                Some("14m"),
            ),
        ),
        (
            "Cysero",
            sample(
                MemberStatus::NeedsYou,
                "Needs input",
                Some("daily.ts"),
                None,
            ),
        ),
        (
            "Nythera",
            sample(
                MemberStatus::Failed,
                "Failed",
                Some("Bank is full"),
                Some("3m ago"),
            ),
        ),
        ("Twilly", sample(MemberStatus::Idle, "Online", None, None)),
    ]
    .into_iter()
    .enumerate()
    .map(|(index, (title, glance))| TabPresentation {
        number: index,
        view,
        title: title.into(),
        glance,
        unseen: false,
        rows,
        height,
        hint: None,
    })
    .collect();
    let face = theme.clone();
    let typography = theme.typography;
    let tallest = theme.space(3.0)
        + typography.body_line
        + theme.space(1.0)
        + typography.secondary_line * 2.0
        + TAB_LINE_GAP;
    let count = samples.len() as f32;
    div()
        .flex_none()
        .w(theme.layout.sidebar)
        .min_h(tallest * count + px(count - 1.0) + theme.space(4.0))
        .rounded(theme.radius.control)
        .border_1()
        .border_color(theme.border)
        .bg(theme.frame)
        .text_color(theme.sidebar_foreground)
        .child(
            Tabs::new("tab-preview", "Preview", samples.len(), move |index| {
                samples[index]
                    .row(&face, index == selected)
                    .on_close(|_, _| {})
            })
            .vertical()
            .selected(selected)
            .on_select(move |index, _, cx| {
                client
                    .update(cx, |client, cx| {
                        if let Some(customizing) = &mut client.customizing {
                            customizing.sample = index;
                            cx.notify();
                        }
                    })
                    .ok();
            }),
        )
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

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Layout {
    Single,
    Grid,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Sidebar {
    Hidden,
    Full,
}

impl Sidebar {
    fn game_area(self, window: &Window, cx: &App) -> Bounds<Pixels> {
        let window_size = window.viewport_size();
        let left = self.width(cx.theme());
        Bounds::new(
            point(left, cx.theme().layout.chrome),
            gpui::size(
                (window_size.width - left).max(px(1.0)),
                (window_size.height - cx.theme().layout.chrome).max(px(1.0)),
            ),
        )
    }

    fn width(self, theme: &Theme) -> Pixels {
        match self {
            Sidebar::Hidden => px(0.0),
            Sidebar::Full => theme.layout.sidebar,
        }
    }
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
pub(crate) fn init(
    data: PathBuf,
    accounts: PathBuf,
    device: reqwest::header::HeaderValue,
    armies: Armies,
    cx: &mut App,
) {
    cx.set_global(ScriptCatalog::default());
    let tabs = TabRegistry::new(data, accounts, device, armies, Default::default(), cx);
    register(tabs, cx);
}

pub(crate) fn register(tabs: TabRegistry, cx: &mut App) {
    super::dotnet::init(cx);
    Client::register(tabs, cx);
}

pub(crate) fn refresh_clients(cx: &mut App) {
    cx.defer(|cx| {
        let windows: Vec<_> = Client::live(cx).map(|game| game.handle).collect();
        for window in windows {
            let _ = window.update(cx, |_, window, _| window.refresh());
        }
    });
}

pub(crate) fn open_launch_window(cx: &mut App) -> Task<bool> {
    let front = Client::live(cx).next().map(|game| game.handle);
    let none_shown = Client::live(cx).all(|game| !game.shown);
    if let Some(front) = front.filter(|_| none_shown) {
        front
            .update(cx, |_, window, _| window.activate_window())
            .ok();
        return Task::ready(true);
    }
    if !cx.windows().is_empty() {
        return Task::ready(true);
    }
    open_initial_window(cx)
}

pub(crate) fn open_initial_window(cx: &mut App) -> Task<bool> {
    let Some(resources) = TabRegistry::resources(cx) else {
        return Task::ready(false);
    };
    let (accounts, device) = (resources.accounts.clone(), resources.device.clone());
    match settings::start(cx) {
        settings::Start::Client => {
            let opening = Client::open(Home::Shared, true, Attention::Front, cx);
            cx.spawn(async move |_| opening.await.is_some())
        }
        settings::Start::Manager => {
            let opening = super::open_manager(accounts, device, cx);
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
            title: Some(home.title()),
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
    type Manager = super::manager::Manager;

    fn saved_setups(cx: &App) -> Option<&[crate::accounts::setups::Setup]> {
        super::manager::saved_setups(cx)
    }

    fn open_manager(cx: &mut App) -> Option<Entity<Self::Manager>> {
        super::manager::open_manager_entity(cx)
    }

    fn setup_presences(
        setup: &crate::accounts::setups::Setup,
        cx: &App,
    ) -> HashMap<AccountId, Presence> {
        super::manager::presences_of(
            setup
                .members
                .iter()
                .map(crate::accounts::setups::Member::id),
            cx,
        )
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
            .update(cx, |_, window, _| match effect {
                WindowEffect::Title(title) => window.set_window_title(&title),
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
        cx.open_window(options, move |window, cx| {
            settings::follow_system(window);
            let view =
                Client::new(shared, blank_tab, window, cx).expect("create the AQW player view");
            let weak = view.downgrade();
            window.on_window_should_close(cx, move |window, cx| {
                weak.update(cx, |client, cx| client.may_close_window(window, cx))
                    .unwrap_or(true)
            });
            window.focus(&view.read(cx).focus_handle(cx), cx);
            view
        })
    }

    fn open_account(
        &mut self,
        account: &Account,
        pending_jobs: Queue,
        attention: Attention,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> anyhow::Result<()> {
        let view = self.open_session(Some(account), attention, window, cx)?;
        view.update(cx, |view, cx| view.sign_in(account, pending_jobs, cx));
        Ok(())
    }

    fn shutdown(&mut self, cx: &mut App) {
        self.dotnet = None;
        for session in &self.sessions {
            session.view.update(cx, |tab, _| tab.shutdown());
        }
    }
}

impl Client {
    fn new(
        shared: TabResources,
        blank_tab: bool,
        window: &mut Window,
        cx: &mut App,
    ) -> anyhow::Result<Entity<Client>> {
        let TabResources {
            data,
            accounts,
            network,
            armies,
            roster,
            extras,
            ..
        } = shared;
        let client = cx.new(|cx| {
            cx.on_release(|client: &mut Self, cx| client.shutdown(cx))
                .detach();
            cx.observe_global::<crate::updates::UpdateController>(|_, cx| cx.notify())
                .detach();
            cx.observe_global::<ScriptCatalog>(|_, cx| cx.notify())
                .detach();
            Client {
                dotnet: super::dotnet::Notice::watch(window, cx, |client| &mut client.dotnet),
                extras,
                data,
                group: WindowTabs::new(accounts, cx),
                network,
                armies,
                roster,
                sessions: Vec::new(),
                last_closed: None,
                active: 0,
                layout: Layout::Single,
                expanding: None,
                sidebar: if settings::sidebar(cx) {
                    Sidebar::Full
                } else {
                    Sidebar::Hidden
                },
                numbered: 0,
                focus: cx.focus_handle(),
                tab_scroll: ScrollHandle::new(),
                shortcut_hints: false,
                shortcut_hint_delay: None,
                status: None,
                closing: None,
                replacing: None,
                clock: None,
                customizing: None,
                #[cfg(test)]
                renders: 0,
                _visibility: cx.observe_window_visibility(
                    window,
                    |this: &mut Self, visibility, _, cx| {
                        if !visibility.is_visible() {
                            this.clock = None;
                        }
                        cx.notify();
                    },
                ),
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
            }
        });
        if blank_tab {
            client.update(cx, |client, cx| {
                client.open_session(None, Attention::Front, window, cx)
            })?;
        }
        Ok(client)
    }

    #[cfg(test)]
    pub(crate) fn empty_for_tests(folder: &std::path::Path, cx: &mut App) -> Entity<Client> {
        cx.new(|cx| {
            cx.observe_global::<crate::updates::UpdateController>(|_, cx| cx.notify())
                .detach();
            cx.observe_global::<ScriptCatalog>(|_, cx| cx.notify())
                .detach();
            Client {
                dotnet: None,
                extras: Rc::new(ExtrasStore::new(Default::default())),
                data: folder.to_path_buf(),
                group: WindowTabs::new(folder.join("accounts.json"), cx),
                network: Arc::new(PlayerNetwork::new(
                    Arc::default(),
                    reqwest::header::HeaderValue::from_static("test"),
                )),
                armies: Armies::new(folder.join("armies")),
                roster: Roster::default(),
                sessions: Vec::new(),
                last_closed: None,
                active: 0,
                layout: Layout::Single,
                expanding: None,
                sidebar: Sidebar::Hidden,
                numbered: 0,
                focus: cx.focus_handle(),
                tab_scroll: ScrollHandle::new(),
                shortcut_hints: false,
                shortcut_hint_delay: None,
                status: None,
                closing: None,
                replacing: None,
                clock: None,
                customizing: None,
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
        view.update(cx, |view, _| view.seat = self.roster.seat());
        self.add_session(view, window, cx);
    }

    fn add_session(
        &mut self,
        view: Entity<PlayerView>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.numbered += 1;
        self.sessions.push(GameTab {
            number: self.numbered,
            unseen: false,
            _subscriptions: [
                cx.subscribe(&view, |_, _, _: &TabSummaryChanged, cx| cx.notify()),
                cx.subscribe(&view, |_, _, _: &PresenceChanged, cx| {
                    cx.emit(PresenceChanged)
                }),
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
                            TabRequest::CancelLogin => {
                                if view.read(cx).status.is_err()
                                    && this
                                        .replacing
                                        .as_ref()
                                        .is_some_and(|request| request.view == view.entity_id())
                                {
                                    this.dismiss_replace(cx);
                                }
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
        });
    }

    fn new_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.asking(cx) {
            return;
        }
        if let Err(error) = self.open_session(None, Attention::Front, window, cx) {
            tracing::error!(%error, "couldn't open a session");
        }
    }

    fn reopen_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.asking(cx) {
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
        let character = account
            .filter(|_| settings::separate_aqw_settings(cx))
            .map(|account| account_settings::folder(&account.id(), cx))
            .transpose()?;
        let storage = TabRegistry::storage(shared_objects::seed(&self.data), character, cx);
        let view = PlayerView::new(
            storage,
            self.network.clone(),
            self.armies.clone(),
            &self.roster,
            Rc::clone(&self.extras),
            window,
            cx,
        );
        #[cfg(test)]
        let view = match cx.default_global::<TabRegistry>().detached {
            true => Ok(cx.new(|cx| PlayerView::detached(window, cx))),
            false => view,
        };
        let view = view?;
        let player = self.sidebar.game_area(window, cx);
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

    pub(crate) fn loaded_scripts(&self, cx: &App) -> Vec<PathBuf> {
        self.sessions
            .iter()
            .filter_map(|session| session.view.read(cx).script.entry().cloned())
            .collect()
    }

    pub(super) fn active_view(&self, cx: &App) -> Option<(Entity<PlayerView>, SharedString)> {
        let session = self.sessions.get(self.active)?;
        Some((session.view.clone(), session.title(cx)))
    }

    pub(super) fn titled_views(&self, cx: &App) -> Vec<(Entity<PlayerView>, SharedString)> {
        self.sessions
            .iter()
            .map(|session| (session.view.clone(), session.title(cx)))
            .collect()
    }

    pub(super) fn views(&self) -> Vec<Entity<PlayerView>> {
        self.sessions
            .iter()
            .map(|session| session.view.clone())
            .collect()
    }

    pub(crate) fn show_account(
        &mut self,
        account: &AccountId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(index) = self.session_of(account, cx) {
            self.select(index, window, cx);
            window.activate_window();
        }
    }

    pub(crate) fn close_account(
        &mut self,
        account: &AccountId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(index) = self.session_of(account, cx) {
            self.close_tab(index, window, cx);
        } else {
            self.cancel_launch(account, cx);
        }
    }

    fn asking(&self, cx: &App) -> bool {
        self.group.closing
            || self.closing.as_ref().is_some_and(|closing| closing.open)
            || self
                .customizing
                .as_ref()
                .is_some_and(|customizing| customizing.open)
            || self
                .replacing
                .as_ref()
                .is_some_and(|replacing| replacing.open)
            || self
                .active_view(cx)
                .is_some_and(|(view, _)| view.read(cx).asking_inputs(cx))
    }

    fn load_script(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((view, _)) = self.active_view(cx).filter(|_| !self.asking(cx)) else {
            return;
        };
        if !view.read(cx).player_running() {
            return;
        }
        window.activate_window();
        let status = view.read(cx).script.status();
        let running = status
            .shown
            .as_ref()
            .filter(|_| !status.can_run)
            .map(|shown| script_catalog::name(&shown.entry, cx));
        let queue = status.playing;
        if running.is_none() && !queue {
            return choose_script(view, false, window, cx);
        }
        self.replacing = Some(Replacing {
            open: true,
            view: view.entity_id(),
            running,
            queue,
        });
        cx.notify();
    }

    fn confirm_replace(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(replacing) = self.replacing.as_mut().filter(|replacing| replacing.open) else {
            return;
        };
        replacing.open = false;
        let view = replacing.view;
        cx.notify();
        if let Some(session) = self
            .sessions
            .iter()
            .find(|session| session.view.entity_id() == view)
        {
            choose_script(
                session.view.clone(),
                settings::start_replacements(cx),
                window,
                cx,
            );
        }
    }

    fn dismiss_replace(&mut self, cx: &mut Context<Self>) {
        if let Some(replacing) = &mut self.replacing {
            replacing.open = false;
            cx.notify();
        }
    }

    fn replace_dialog(&self, cx: &mut Context<Self>) -> Option<Dialog> {
        let replacing = self.replacing.as_ref()?;
        let dismiss = cx.weak_entity();
        let toggled = cx.weak_entity();
        let (title, description) = match (&replacing.running, replacing.queue) {
            (Some(name), false) => (
                format!("Replace {name}?"),
                format!("{name} keeps running until you choose a file to load in its place."),
            ),
            (Some(name), true) => (
                format!("Replace {name}?"),
                format!(
                    "{name} keeps running until you choose a file. Then it stops and the queue pauses."
                ),
            ),
            (None, _) => (
                "Pause the queue?".to_owned(),
                "The queue pauses once you choose a file to load.".to_owned(),
            ),
        };
        let start = if settings::start_replacements(cx) {
            CheckedState::Checked
        } else {
            CheckedState::Unchecked
        };
        Some(
            Dialog::new("replace-script", replacing.open, title)
                .alert()
                .description(description)
                .footer_start_slot(
                    Checkbox::new("replace-script-start", "Start it once it loads", start)
                        .on_toggle(move |on, _, cx| {
                            settings::set_start_replacements(on, cx);
                            toggled.update(cx, |_, cx| cx.notify()).ok();
                        }),
                )
                .action(
                    Button::new("replace-script-cancel", "Cancel")
                        .on_click(cx.listener(|this, _, _, cx| this.dismiss_replace(cx))),
                )
                .action(
                    Button::new("replace-script-confirm", "Replace…")
                        .variant(Variant::Danger)
                        .on_click(
                            cx.listener(|this, _, window, cx| this.confirm_replace(window, cx)),
                        ),
                )
                .on_close(move |_, cx| {
                    dismiss.update(cx, |this, cx| this.dismiss_replace(cx)).ok();
                }),
        )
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
                if !self.asking(cx) {
                    self.closing = Some(Closing::window(running));
                    cx.notify();
                }
                return false;
            }
        }
        !self.defer_window_close(window, cx)
    }

    fn defer_window_close(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let mut waiting = 0;
        for session in &self.sessions {
            if session.view.update(cx, PlayerView::defer_close) {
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

    fn close_tab(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let view = &self.sessions[index].view;
        if view.read(cx).closing() {
            return;
        }
        if view.update(cx, PlayerView::defer_close) {
            self.release_account(index, cx);
        } else {
            self.close_session(index, window, cx);
        }
    }

    fn release_account(&mut self, index: usize, cx: &mut Context<Self>) {
        let view = self.sessions[index].view.read(cx);
        let Some(account) = view.account_id() else {
            return;
        };
        let last = view.closed(cx);
        self.cancel_launch(&account, cx);
        if let Some(last) = last {
            self.group.ended.insert(account.clone(), last);
        }
        self.last_closed = Some(account);
    }

    fn request_close(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.sessions.get(index).filter(|_| !self.asking(cx)) else {
            return;
        };
        if settings::confirm_close(cx) && session.running_script(cx) {
            self.closing = Some(Closing {
                open: true,
                target: CloseTarget::Tab {
                    view: session.view.entity_id(),
                    title: format!("Close {}?", session.title(cx)).into(),
                },
            });
            cx.notify();
        } else {
            self.close_tab(index, window, cx);
        }
    }

    fn confirm_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(closing) = self.closing.as_mut().filter(|closing| closing.open) else {
            return;
        };
        closing.open = false;
        cx.notify();
        let CloseTarget::Tab { view, .. } = closing.target else {
            if !self.defer_window_close(window, cx) {
                window.remove_window();
            }
            return;
        };
        if let Some(index) = self
            .sessions
            .iter()
            .position(|session| session.view.entity_id() == view)
        {
            self.close_tab(index, window, cx);
        }
    }

    fn dismiss_close(&mut self, cx: &mut Context<Self>) {
        if let Some(closing) = &mut self.closing {
            closing.open = false;
            cx.notify();
        }
    }

    fn close_dialog(&self, cx: &mut Context<Self>) -> Option<Dialog> {
        let closing = self.closing.as_ref()?;
        let (title, description, action) = match &closing.target {
            CloseTarget::Tab { title, .. } => (
                title.clone(),
                "A script is still running. Closing this tab will stop it and log out of the game."
                    .into(),
                "Close tab",
            ),
            CloseTarget::Window { description } => {
                ("Close window?".into(), description.clone(), "Close window")
            }
        };
        let dismiss = cx.weak_entity();
        Some(
            Dialog::new("close-session", closing.open, title)
                .alert()
                .description(description)
                .action(
                    Button::new("close-session-cancel", "Cancel")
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

    fn customize_tabs(&mut self, cx: &mut Context<Self>) {
        if !self.asking(cx) {
            self.customizing = Some(Customizing {
                open: true,
                sample: 0,
            });
            cx.notify();
        }
    }

    fn dismiss_customize(&mut self, cx: &mut Context<Self>) {
        if let Some(customizing) = self
            .customizing
            .as_mut()
            .filter(|customizing| customizing.open)
        {
            customizing.open = false;
            cx.notify();
        }
    }

    fn tabs_dialog(&self, cx: &mut Context<Self>) -> Option<Dialog> {
        let customizing = self.customizing.as_ref()?;
        let rows = settings::tab_rows(cx);
        let height = settings::tab_height(cx);
        let theme = cx.theme().clone();
        let client = cx.weak_entity();
        let heights = RadioGroup::new(
            "tab-height",
            "Row height",
            TabHeight::ALL
                .map(|choice| Radio::new(choice.label()).preview(height_sketch(&theme, choice)))
                .into(),
            TabHeight::ALL.iter().position(|choice| *choice == height),
        )
        .captioned()
        .on_select(move |index, window, cx| {
            settings::set_tab_height(TabHeight::ALL[index], cx);
            window.refresh();
        });
        let id = |fact: TabFact| TabFact::ALL.iter().position(|other| *other == fact);
        let lanes = Lanes::new(
            "tab-lines",
            "Tab layout",
            TabLine::ALL.map(|line| {
                let lane = Lane::new(line.label(), rows.on(line).filter_map(id));
                match line {
                    TabLine::Hidden => lane.apart().hint("Drop a fact here to hide it."),
                    _ => lane,
                }
            }),
            |fact| TabFact::ALL[fact].label().into(),
        )
        .accepts(|fact, line| TabFact::ALL[fact].fits(TabLine::ALL[line]))
        .on_move(move |fact, line, index, window, cx| {
            let rows = settings::tab_rows(cx).moved(TabFact::ALL[fact], TabLine::ALL[line], index);
            settings::set_tab_rows(rows, cx);
            window.refresh();
        });
        let dismiss = client.clone();
        Some(
            Dialog::new("customize-tabs", customizing.open, "Customize tabs")
                .width(TABS_DIALOG_WIDTH)
                .description(
                    "Drag a fact to the line it should sit on. Every tab uses the same layout.",
                )
                .body(
                    h_flex()
                        .items_start()
                        .gap(theme.space(4.0))
                        .child(
                            v_flex()
                                .flex_1()
                                .min_w_0()
                                .gap(theme.space(4.0))
                                .child(lanes)
                                .child(Field::new("Row height", heights)),
                        )
                        .child(tab_preview(
                            &theme,
                            rows,
                            height,
                            cx.entity_id(),
                            customizing.sample,
                            client,
                        )),
                )
                .footer_start_slot(
                    Button::new("customize-tabs-reset", "Reset")
                        .disabled(rows == TabRows::default() && height == TabHeight::default())
                        .on_click(move |_, window, cx| {
                            settings::reset_tab_layout(cx);
                            window.refresh();
                        }),
                )
                .default_action(
                    Button::new("customize-tabs-done", "Done")
                        .variant(Variant::Primary)
                        .on_click(cx.listener(|this, _, _, cx| this.dismiss_customize(cx))),
                )
                .on_close(move |_, cx| {
                    dismiss
                        .update(cx, |this, cx| this.dismiss_customize(cx))
                        .ok();
                }),
        )
    }

    fn close_session(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if index >= self.sessions.len() {
            return;
        }
        if !self.sessions[index].view.read(cx).closing() {
            self.release_account(index, cx);
        }
        let session = self.sessions.remove(index);
        cx.emit(TabsChanged);
        if let Some(Closing {
            target: CloseTarget::Tab { view, .. },
            ..
        }) = &self.closing
            && *view == session.view.entity_id()
        {
            self.dismiss_close(cx);
        }
        if let Some(replacing) = self
            .replacing
            .as_mut()
            .filter(|replacing| replacing.view == session.view.entity_id())
        {
            replacing.open = false;
        }
        session.view.update(cx, |tab, _| tab.shutdown());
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
        if index < self.sessions.len() && !self.asking(cx) {
            self.active = index;
            self.show(window, cx);
        }
    }

    fn show_single(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.select(index, window, cx);
        if self.active == index {
            self.set_layout(Layout::Single, window, cx);
        }
    }

    pub(crate) fn set_layout(
        &mut self,
        layout: Layout,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if layout == Layout::Single
            && self.layout == Layout::Grid
            && self.needs_full_frame(window, cx)
        {
            // Keep the grid and its hitboxes in place until the selected player
            // delivers a full-size frame. A stalled player gets the loading view.
            self.expanding = Some(cx.spawn_in(window, async move |this, cx| {
                cx.background_executor().timer(EXPANSION_TIMEOUT).await;
                let _ = cx.update(|window, cx| {
                    this.update(cx, |client, cx| {
                        if client.needs_full_frame(window, cx) {
                            client.sessions[client.active]
                                .view
                                .update(cx, |view, _| view.picture = None);
                        }
                        client.layout = Layout::Single;
                        client.show(window, cx);
                    })
                });
            }));
            self.prepare_players(window, cx);
        } else if self.layout != layout || self.expanding.is_some() {
            self.layout = layout;
            self.show(window, cx);
        }
    }

    fn needs_full_frame(&self, window: &Window, cx: &App) -> bool {
        let Some(session) = self.sessions.get(self.active) else {
            return false;
        };
        let view = session.view.read(cx);
        let Some(frame) = &view.picture else {
            return false;
        };
        view.stage.is_some()
            && !view.minimal()
            && super::input::viewport(Self::full_stage(view, window, cx), window.scale_factor())
                .is_some_and(|full| !frame.covers(full))
    }

    fn full_stage(view: &PlayerView, window: &Window, cx: &App) -> Bounds<Pixels> {
        let area = Sidebar::Hidden.game_area(window, cx);
        super::input::stage_bounds(area, view.stage, window.scale_factor())
    }

    fn show(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.expanding = None;
        self.present(window, cx);
        if !self.sessions.is_empty() {
            reveal_tab(&self.tab_scroll, self.active, self.sessions.len());
        }
        self.focus_active(window, cx);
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

    fn prepare_players(&self, window: &Window, cx: &mut Context<Self>) {
        let area = self.sidebar.game_area(window, cx);
        let shape = grid_shape(self.sessions.len());
        let scale = window.scale_factor();
        for (index, session) in self.sessions.iter().enumerate() {
            let area = match self.layout {
                Layout::Single if index != self.active => continue,
                Layout::Single => area,
                Layout::Grid => Tile::new(area, shape, index, scale).game_area(),
            };
            session.view.update(cx, |view, cx| {
                let bounds = view.layout(area, window);
                let full = self.layout == Layout::Single
                    || self.expanding.is_some() && index == self.active;
                let target = if full && view.stage.is_some() {
                    Self::full_stage(view, window, cx)
                } else {
                    bounds
                };
                view.prepare(target, window, cx);
            });
        }
    }

    fn focus_active(&self, window: &mut Window, cx: &mut Context<Self>) {
        match self.sessions.get(self.active) {
            Some(session) => window.focus(&session.view.focus_handle(cx), cx),
            None => window.focus(&self.focus, cx),
        }
    }

    fn toggle_sidebar(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.sidebar = match self.sidebar {
            Sidebar::Hidden => Sidebar::Full,
            Sidebar::Full => Sidebar::Hidden,
        };
        settings::set_sidebar(self.sidebar == Sidebar::Full, cx);
        self.prepare_players(window, cx);
        cx.notify();
    }

    fn move_session(&mut self, from: usize, to: usize, cx: &mut Context<Self>) {
        let active = self.sessions[self.active].number;
        let session = self.sessions.remove(from);
        self.sessions.insert(to, session);
        cx.emit(TabsChanged);
        self.active = self
            .sessions
            .iter()
            .position(|s| s.number == active)
            .unwrap_or(0);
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
        let session = self.sessions.get(self.active).map(|session| session.number);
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
        let mut font = window.text_style().font();
        font.weight = gpui::FontWeight::MEDIUM;
        let widest = status
            .states
            .iter()
            .map(|state| {
                let run = gpui::TextRun {
                    len: state.len(),
                    font: font.clone(),
                    color: gpui::Hsla::default(),
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                };
                window
                    .text_system()
                    .shape_line(state.clone(), typography.body, &[run], None)
                    .width
            })
            .fold(Pixels::ZERO, Pixels::max);
        let text = status.states[usize::from(status.on)].clone();
        let theme = cx.theme();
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
            .text_size(typography.body)
            .line_height(typography.body_line)
            .font_weight(gpui::FontWeight::MEDIUM)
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
            let index = (self.active as isize + by).rem_euclid(count) as usize;
            self.select(index, window, cx);
        }
    }

    fn glances(&self, cx: &App) -> Vec<Glance> {
        let now = Instant::now();
        self.sessions
            .iter()
            .map(|session| session.view.read(cx).glance(now, cx))
            .collect()
    }

    fn sidebar(&self, glances: Vec<Glance>, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let theme = cx.theme().clone();
        let layout = theme.layout;
        let mut tab_rows = settings::tab_rows(cx);
        let tab_height = settings::tab_height(cx);
        if tab_height == TabHeight::Same && glances.iter().all(|tab| tab.activity.is_none()) {
            tab_rows = tab_rows.without_activity();
        }
        let rows: Rc<[TabPresentation]> = self
            .sessions
            .iter()
            .zip(glances)
            .enumerate()
            .map(|(index, (session, glance))| TabPresentation {
                number: session.number,
                view: session.view.entity_id(),
                title: session.title(cx),
                glance,
                unseen: session.unseen,
                rows: tab_rows,
                height: tab_height,
                hint: self
                    .shortcut_hints
                    .then(|| keys_for(&SelectSession(index), cx))
                    .flatten(),
            })
            .collect();
        let active = self.active;
        let client = cx.weak_entity();
        let selector = client.clone();
        let opener = client.clone();
        let mover = client.clone();
        let customizer = client.clone();
        let face_theme = theme.clone();
        let tabs = Tabs::new("sessions", "Tabs", rows.len(), move |index| {
            let row = &rows[index];
            let tab = row.tab(&face_theme, index == active).context_menu({
                let client = client.clone();
                let (view, title) = (row.view, row.title.clone());
                move |_, _| row_menu(&client, view, &title)
            });
            if row.hint.is_some() {
                return tab;
            }
            let client = client.clone();
            tab.on_close(move |window, cx| {
                client
                    .update(cx, |client, cx| client.request_close(index, window, cx))
                    .ok();
            })
        })
        .vertical()
        .selected(active)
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
        .on_reorder(move |from, to, _, cx| {
            mover
                .update(cx, |client, cx| client.move_session(from, to, cx))
                .ok();
        });
        theme
            .sidebar_pane()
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
                            .on_click(cx.listener(|this, _, window, cx| this.new_tab(window, cx))),
                    )
                    .child(self.grid_toggle(cx)),
            )
            .child(tabs)
            .child(
                div().flex_1().min_h_0().child(
                    ContextMenu::new("sessions-space", "Tabs")
                        .fill()
                        .items(move |_, _| vec![customize_item(&customizer)])
                        .child(drag_area().size_full()),
                ),
            )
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

    fn bar_start(
        &self,
        unsettled: Option<Unsettled>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let layout = cx.theme().layout;
        let label = match self.sidebar {
            Sidebar::Hidden => "Show sidebar",
            Sidebar::Full => "Hide sidebar",
        };
        let glyph = match self.sidebar {
            Sidebar::Hidden => Icon::Sidebar,
            Sidebar::Full => Icon::SidebarOpen,
        };
        let dot = (self.sidebar == Sidebar::Hidden)
            .then(|| crate::windows::updates::dot(cx))
            .flatten()
            .map(|dot| {
                dot.top(px(0.0))
                    .right(px(-1.0))
                    .opacity(crate::windows::updates::arrival(window, cx))
            });
        let mut toggle = bar_icon_button("sidebar-toggle", glyph, label)
            .on_click(cx.listener(|this, _, window, cx| this.toggle_sidebar(window, cx)));
        if dot.is_some() {
            toggle = toggle.tooltip("Show sidebar · an update is available");
        }
        h_flex()
            .absolute()
            .left(traffic_lights_inset(window))
            .top((cx.theme().layout.chrome - layout.control_sm) / 2.0)
            .gap(layout.space(0.5))
            .occlude()
            .child(div().relative().child(toggle).children(dot))
            .when(self.sidebar == Sidebar::Hidden, |row| {
                let theme = cx.theme();
                let dot = unsettled.map(|unsettled| {
                    div()
                        .absolute()
                        .top_0()
                        .right(px(-1.0))
                        .size(px(6.0))
                        .rounded_full()
                        .bg(match unsettled.worst {
                            Notice::Failed => theme.destructive,
                            Notice::NeedsYou => theme.warning,
                            Notice::Finished => theme.foreground,
                        })
                });
                row.child(
                    div()
                        .relative()
                        .child(self.tab_menu(unsettled, cx))
                        .children(dot),
                )
            })
    }

    fn tab_menu(&self, unsettled: Option<Unsettled>, cx: &mut Context<Self>) -> DropdownMenu {
        let client = cx.weak_entity();
        let mut trigger = bar_icon_button("tab-menu", Icon::GalleryVerticalEnd, "Tabs");
        if let Some(unsettled) = unsettled {
            trigger = trigger.tooltip(format!("Tabs · {}", unsettled.says()));
        }
        DropdownMenu::new("tab-menu")
            .trigger(trigger)
            .disabled(self.asking(cx))
            .width(TAB_MENU_WIDTH)
            .items(move |_, cx| {
                let Some(this) = client.upgrade() else {
                    return Vec::new();
                };
                let this = this.read(cx);
                let tabs = this
                    .sessions
                    .iter()
                    .zip(this.glances(cx))
                    .enumerate()
                    .map(|(index, (session, glance))| MenuTab {
                        title: session.title(cx),
                        glance: glance.sentence(),
                        active: index == this.active,
                        shortcut: keys_for(&SelectSession(index), cx),
                    })
                    .collect();
                tab_items(&client, tabs, this.layout, cx)
            })
    }

    fn toggle_grid(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let next = match self.layout {
            Layout::Single => Layout::Grid,
            Layout::Grid if self.expanding.is_some() => Layout::Grid,
            Layout::Grid => Layout::Single,
        };
        self.set_layout(next, window, cx);
    }

    fn grid_toggle(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let (label, glyph) = match self.layout {
            Layout::Single => ("Grid view", Icon::LayoutGrid),
            Layout::Grid => ("Single view", Icon::Square),
        };
        bar_icon_button("grid", glyph, label)
            .on_click(cx.listener(|this, _, window, cx| this.toggle_grid(window, cx)))
    }

    fn grid(
        &self,
        mut status: Option<AnyElement>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let theme = cx.theme().clone();
        let area = self.sidebar.game_area(window, cx);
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
                        .child(session.view.clone()),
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
            .bg(cx.theme().background)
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

struct MenuTab {
    title: SharedString,
    glance: SharedString,
    active: bool,
    shortcut: Option<SharedString>,
}

fn tab_items(
    client: &WeakEntity<Client>,
    tabs: Vec<MenuTab>,
    layout: Layout,
    cx: &App,
) -> Vec<MenuItem> {
    let shortcut = |item: MenuItem, action: &dyn gpui::Action| match keys_for(action, cx) {
        Some(keys) => item.shortcut(keys),
        None => item,
    };
    let mut items: Vec<MenuItem> = tabs
        .into_iter()
        .enumerate()
        .map(|(index, tab)| {
            let select = on_client(client, move |client, window, cx| {
                client.select(index, window, cx)
            });
            let close = on_client(client, move |client, window, cx| {
                client.request_close(index, window, cx)
            });
            let mut item = MenuItem::action(tab.title, select)
                .checked(tab.active)
                .description(tab.glance)
                .dismiss("Close tab", close);
            if let Some(keys) = tab.shortcut {
                item = item.shortcut(keys);
            }
            item
        })
        .collect();
    if !items.is_empty() {
        items.push(MenuItem::separator().pinned());
    }
    let new_tab = on_client(client, Client::new_tab);
    items.push(shortcut(
        MenuItem::action("New tab", new_tab).pinned(),
        &NewSession,
    ));
    let grid = match layout {
        Layout::Single => "Grid view",
        Layout::Grid => "Single view",
    };
    let toggle_grid = on_client(client, Client::toggle_grid);
    items.push(shortcut(
        MenuItem::action(grid, toggle_grid).pinned(),
        &ToggleGrid,
    ));
    items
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

fn tab_title(theme: &Theme, label: &SharedString, active: bool) -> impl IntoElement {
    let typography = theme.typography;
    div()
        .h(typography.body_line)
        .line_height(typography.body_line)
        .truncate()
        .when(active, |name| name.font_weight(gpui::FontWeight::MEDIUM))
        .child(label.clone())
}

struct Voice {
    mark: Option<Icon>,
    state: gpui::Hsla,
    about: gpui::Hsla,
}

fn voice(theme: &Theme, glance: &Glance, unseen: bool) -> Voice {
    let quiet = theme.muted_foreground;
    let (mark, state, about) = match glance.status {
        MemberStatus::Failed => (
            Some(Icon::CircleAlert),
            theme.destructive,
            theme.destructive,
        ),
        MemberStatus::NeedsYou => (Some(Icon::TriangleAlert), theme.warning, theme.warning),
        MemberStatus::Done if unseen => (Some(Icon::CircleCheck), theme.foreground, quiet),
        _ => (None, quiet, quiet),
    };
    Voice { mark, state, about }
}

pub(super) fn tab_state(theme: &Theme, glance: &Glance, unseen: bool) -> gpui::Div {
    let voice = voice(theme, glance, unseen);
    h_flex()
        .flex_none()
        .max_w_full()
        .gap(theme.space(1.0))
        .text_caption(theme.typography)
        .font_weight(gpui::FontWeight::NORMAL)
        .text_color(voice.state)
        .children(
            voice
                .mark
                .map(|mark| icon(mark, voice.state).size(px(12.0))),
        )
        .child(div().truncate().child(glance.state.clone()))
}

fn tab_figure(theme: &Theme, figure: SharedString) -> gpui::Div {
    div()
        .flex_none()
        .text_caption(theme.typography)
        .font_weight(gpui::FontWeight::NORMAL)
        .font_features(tabular())
        .text_color(theme.muted_foreground)
        .truncate()
        .child(figure)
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

fn bar_icon_button(id: &'static str, glyph: Icon, label: &'static str) -> Button {
    Button::icon(id, glyph, label)
        .size(Size::Small)
        .icon_size(px(14.0))
}

fn traffic_lights_inset(window: &Window) -> Pixels {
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
        inset: match sidebar {
            Sidebar::Hidden => lights + CONTROL_SM * 2.0 + theme.layout.space(0.5),
            Sidebar::Full => (lights + CONTROL_SM - theme.layout.sidebar).max(BAR_PADDING),
        },
        sidebar_hidden: sidebar == Sidebar::Hidden,
    }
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
        .text_size(typography.body)
        .line_height(typography.body_line)
        .font_weight(gpui::FontWeight::MEDIUM)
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
        if self.expanding.is_some() && !self.needs_full_frame(window, cx) {
            self.layout = Layout::Single;
            self.show(window, cx);
        } else {
            self.prepare_players(window, cx);
        }
        let bar = bar_layout(window, self.sidebar, cx.theme());
        for session in &self.sessions {
            if session.view.read(cx).bar_layout != bar {
                session.view.update(cx, |view, _| view.bar_layout = bar);
            }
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
            let bar = self.sessions[self.active]
                .view
                .update(cx, |view, cx| view.bar(cx));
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
        let glances = self.glances(cx);
        let shown = self.sidebar == Sidebar::Full;
        let timed = settings::tab_rows(cx)
            .on(TabLine::Hidden)
            .all(|fact| fact != TabFact::Time);
        let ticking = shown
            && timed
            && window.is_visible()
            && glances.iter().any(|glance| glance.time.is_some());
        clock::keep(&mut self.clock, ticking, cx);
        let unsettled = Unsettled::among(
            glances
                .iter()
                .zip(&self.sessions)
                .map(|(glance, session)| (glance.status, session.unseen)),
        );
        let sidebar = shown.then(|| self.sidebar(glances, cx));
        div()
            .window_text(cx.theme())
            .id("client")
            .role(Role::Group)
            .track_focus(&self.focus)
            .flex()
            .size_full()
            .child(mira_ui::nav::pointer_probe())
            .child(crate::windows::quit::Overlay)
            .on_action(cx.listener(|this, _: &NewSession, window, cx| this.new_tab(window, cx)))
            .on_action(
                cx.listener(|this, _: &ReopenSession, window, cx| this.reopen_tab(window, cx)),
            )
            .on_action(cx.listener(|this, _: &CloseSession, window, cx| {
                if this.sessions.is_empty() {
                    window.remove_window();
                } else {
                    this.request_close(this.active, window, cx);
                }
            }))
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
            .when_some(
                self.sessions
                    .get(self.active)
                    .map(|session| session.view.clone()),
                |root, view| {
                    let has_inputs = view.read(cx).script.has_inputs();
                    super::game_bar::on_actions(root, view, has_inputs, cx.weak_entity())
                },
            )
            .on_action(cx.listener(|this, action: &SelectSession, window, cx| {
                this.select(action.0, window, cx)
            }))
            .children(sidebar)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .relative()
                    .min_w_0()
                    .h_full()
                    .child(body)
                    .children(status),
            )
            .child(self.bar_start(unsettled, window, cx))
            .children(
                self.dotnet
                    .as_ref()
                    .and_then(|notice| notice.layer(window, cx)),
            )
            .children(self.close_dialog(cx))
            .children(self.replace_dialog(cx))
            .children(self.tabs_dialog(cx))
    }
}

fn choose_script(view: Entity<PlayerView>, start: bool, window: &Window, cx: &App) {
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

impl gpui::EventEmitter<PresenceChanged> for Client {}

impl gpui::EventEmitter<TabsChanged> for Client {}

impl Focusable for Client {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus.clone()
    }
}

#[cfg(test)]
mod tests;
