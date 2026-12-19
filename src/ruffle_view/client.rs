use futures::FutureExt as _;
use mira_ui::StyledExt as _;
use std::{
    collections::HashMap,
    path::PathBuf,
    rc::Rc,
    time::{Duration, Instant},
};

use gpui::{
    AnyElement, App, AppContext as _, Bounds, Context, Entity, EntityId, FocusHandle, Focusable,
    Global, InteractiveElement as _, IntoElement, Modifiers, ModifiersChangedEvent, MouseButton,
    MouseDownEvent, ParentElement as _, Pixels, Render, Role, ScrollHandle, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, Task, TitlebarOptions, WeakEntity,
    Window, WindowBounds, WindowHandle, WindowOptions, actions, div, point,
    prelude::FluentBuilder as _, px, size,
};

use super::{RuffleView, TabRequest, Target, Tool, account_card::Glance, clock, script::Finished};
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
    accounts::{Account, AccountId, Accounts, account_settings, setups::SetupId},
    army::Armies,
    file_panel::{self, Pick},
    roster::Roster,
    ruffle::extras,
    settings::{self, TabFact, TabHeight, TabLine, TabRows},
    shared_objects,
    shortcuts::keys_for,
    tabs::{
        jobs::{JobRequest, Queue},
        launches::{self, Attention, Launch, Launches, LoginPacer},
        presence::{
            Home, MemberStatus, PlayerIdentified, Presence, PresenceChanged, ScriptState,
            TabSummaryChanged, Waits,
        },
        queue::EntryId,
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
    accounts: PathBuf,
    device: reqwest::header::HeaderValue,
    armies: Armies,
    roster: Roster,
    extras: Rc<extras::Store>,
    sessions: Vec<Session>,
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
    launches: Launches,
    pacing: Option<Task<()>>,
    ended: HashMap<AccountId, ScriptState>,
    closing: Option<Closing>,
    closing_window: bool,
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

struct Session {
    number: usize,
    view: Entity<RuffleView>,
    unseen: bool,
    _changes: Subscription,
    _moved: Subscription,
    _identified: Subscription,
    _finished: Subscription,
    _tab_requests: Subscription,
}

impl Session {
    fn title(&self, cx: &App) -> SharedString {
        self.view.read(cx).title()
    }

    fn account(&self, cx: &App) -> Option<AccountId> {
        let view = self.view.read(cx);
        if view.closing() {
            return None;
        }
        view.account_id()
    }

    fn running_script(&self, cx: &App) -> bool {
        let view = self.view.read(cx);
        !view.closing() && view.script.status().live
    }
}

struct SessionTab {
    number: usize,
    view: EntityId,
    title: SharedString,
    glance: Glance,
    unseen: bool,
    rows: TabRows,
    height: TabHeight,
    hint: Option<SharedString>,
}

impl SessionTab {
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
    let samples: Rc<[SessionTab]> = [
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
    .map(|(index, (title, glance))| SessionTab {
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
                    cx.defer(move |cx| tool.open(client, Target::Pinned(view), cx));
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

struct GameWindow {
    home: Home,
    handle: WindowHandle<Client>,
    client: WeakEntity<Client>,
    shown: bool,
}

#[derive(Clone)]
struct Shared {
    data: PathBuf,
    accounts: PathBuf,
    device: reqwest::header::HeaderValue,
    armies: Armies,
    roster: Roster,
    extras: Rc<extras::Store>,
    pace: LoginPacer,
}

type Opening = futures::future::Shared<Task<Option<WindowHandle<Client>>>>;

struct Game {
    shared: Shared,
    windows: Vec<GameWindow>,
    opening: Vec<(Home, Opening)>,
}

impl Global for Game {}

#[derive(Default)]
struct Unopened(HashMap<AccountId, SharedString>);

impl Global for Unopened {}

pub(crate) fn unopened(account: &AccountId, cx: &App) -> Option<SharedString> {
    cx.try_global::<Unopened>()?.0.get(account).cloned()
}

#[cfg(test)]
pub(super) struct DetachedTabs;

#[cfg(test)]
impl Global for DetachedTabs {}

pub(crate) fn init(
    data: PathBuf,
    accounts: PathBuf,
    device: reqwest::header::HeaderValue,
    armies: Armies,
    cx: &mut App,
) {
    script_catalog::init(cx);
    super::dotnet::init(cx);
    cx.set_global(Game {
        shared: Shared {
            extras: Rc::new(extras::Store::new(settings::extras(cx))),
            data,
            accounts,
            device,
            armies,
            roster: Roster::default(),
            pace: LoginPacer::default(),
        },
        windows: Vec::new(),
        opening: Vec::new(),
    });
    cx.on_window_closed(|cx, closed| {
        let windows = &mut cx.global_mut::<Game>().windows;
        let Some(index) = windows
            .iter()
            .position(|game| game.handle.window_id() == closed)
        else {
            return;
        };
        let client = windows.remove(index).client;
        let _ = client.update(cx, |client, cx| client.shutdown(cx));
        let client = client.entity_id();
        cx.defer(move |cx| super::tools::close(client, cx));
    })
    .detach();
}

fn live(cx: &App) -> impl Iterator<Item = (&GameWindow, Entity<Client>)> {
    cx.try_global::<Game>()
        .into_iter()
        .flat_map(|game| &game.windows)
        .filter_map(|game| Some((game, game.client.upgrade()?)))
}

pub(crate) fn clients(cx: &App) -> Vec<Entity<Client>> {
    live(cx).map(|(_, client)| client).collect()
}

pub(crate) fn refresh_clients(cx: &mut App) {
    cx.defer(|cx| {
        let windows: Vec<_> = live(cx).map(|(game, _)| game.handle).collect();
        for window in windows {
            let _ = window.update(cx, |_, window, _| window.refresh());
        }
    });
}

pub(super) fn presences_across(
    clients: &[&Client],
    accounts: impl IntoIterator<Item = AccountId>,
    cx: &App,
) -> HashMap<AccountId, Presence> {
    let mut presences: HashMap<_, _> = accounts
        .into_iter()
        .map(|id| {
            let presence = unopened(&id, cx).map_or(Presence::Closed(None), Presence::Unopened);
            (id, presence)
        })
        .collect();
    if presences.is_empty() {
        return presences;
    }
    for client in clients {
        let mut waiting = client.launches.waiting_scripts();
        for session in &client.sessions {
            if let Some(id) = session.account(cx)
                && let Some(presence) = presences.get_mut(&id)
                && !presence.opened()
            {
                let summary = session.view.read(cx).summary(cx);
                *presence = if waiting.remove(&id).is_some() {
                    Presence::Waiting(Waits::ToLogIn(summary))
                } else {
                    Presence::Open(summary)
                };
            }
        }
        for (id, script) in waiting {
            if let Some(presence) = presences.get_mut(id)
                && !presence.opened()
            {
                let queued = script.map(|entry| ScriptState::queued(entry, cx));
                *presence = Presence::Waiting(Waits::ToOpen(queued));
            }
        }
        for (id, script) in &client.ended {
            if let Some(Presence::Closed(last @ None)) = presences.get_mut(id) {
                *last = Some(script.clone());
            }
        }
    }
    presences
}

pub(crate) struct Tab {
    pub(crate) setup: Option<SharedString>,
    pub(crate) title: SharedString,
    pub(crate) view: Entity<RuffleView>,
}

pub(crate) fn tabs(cx: &App) -> Vec<Tab> {
    let mut windows: Vec<_> = live(cx).collect();
    windows.sort_by_key(|(game, _)| game.home.name().cloned());
    windows
        .into_iter()
        .flat_map(|(game, client)| {
            let setup = game.home.name().cloned();
            client
                .read(cx)
                .sessions
                .iter()
                .map(move |session| Tab {
                    setup: setup.clone(),
                    title: session.title(cx),
                    view: session.view.clone(),
                })
                .collect::<Vec<_>>()
        })
        .collect()
}

pub(crate) fn open_tabs(cx: &App) -> usize {
    live(cx)
        .map(|(_, client)| client.read(cx).sessions.len())
        .sum()
}

pub(crate) fn holding(account: &AccountId, cx: &App) -> Option<WindowHandle<Client>> {
    live(cx)
        .find(|(_, client)| client.read(cx).holds(account, cx))
        .map(|(game, _)| game.handle)
}

pub(crate) fn log_in(view: &Entity<RuffleView>, cx: &mut App) -> bool {
    if view.read(cx).closing() {
        return false;
    }
    let Some(account) = view.read(cx).account_id() else {
        return false;
    };
    let tab = view.read(cx).tab_id();
    let Some(handle) = live(cx)
        .find(|(_, client)| {
            client
                .read(cx)
                .sessions
                .iter()
                .any(|session| session.view == *view)
        })
        .map(|(game, _)| game.handle)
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

pub(crate) fn open_launch_window(cx: &mut App) -> Task<bool> {
    let front = live(cx).next().map(|(game, _)| game.handle);
    let none_shown = live(cx).all(|(game, _)| !game.shown);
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
    let Some(game) = cx.try_global::<Game>() else {
        return Task::ready(false);
    };
    let (accounts, device) = (game.shared.accounts.clone(), game.shared.device.clone());
    match settings::start(cx) {
        settings::Start::Client => {
            let opening = open(Home::Shared, true, Attention::Front, cx);
            cx.spawn(async move |_| opening.await.is_some())
        }
        settings::Start::Manager => {
            let opening = super::open_manager(accounts, device, cx);
            cx.spawn(async move |_| opening.await.is_some())
        }
    }
}

pub(super) fn frontmost(cx: &App) -> Option<Entity<Client>> {
    live(cx).next().map(|(_, client)| client)
}

pub(crate) fn show(cx: &mut App) {
    let frontmost = live(cx).next().map(|(game, _)| game.handle);
    match frontmost {
        Some(handle) => {
            handle
                .update(cx, |_, window, _| window.activate_window())
                .ok();
        }
        None => open(Home::Shared, true, Attention::Front, cx).detach(),
    }
}

pub(crate) fn rename_setup(id: SetupId, name: &str, cx: &mut App) {
    if !cx.has_global::<Game>() {
        return;
    }
    let game = cx.global_mut::<Game>();
    let home = Home::Setup {
        id,
        name: SharedString::from(name.to_owned()),
    };
    for (pending, _) in &mut game.opening {
        if pending.setup() == Some(id) {
            *pending = home.clone();
        }
    }
    let Some(window) = game
        .windows
        .iter_mut()
        .find(|game| game.home.setup() == Some(id))
    else {
        return;
    };
    window.home = home;
    let (handle, title, client) = (window.handle, window.home.title(), window.client.clone());
    client.update(cx, |_, cx| cx.emit(SessionsChanged)).ok();
    handle
        .update(cx, |_, window, _| window.set_window_title(&title))
        .ok();
}

fn activated(window: gpui::WindowId, cx: &mut App) {
    let windows = &mut cx.global_mut::<Game>().windows;
    if let Some(index) = windows
        .iter()
        .position(|game| game.handle.window_id() == window)
    {
        let mut game = windows.remove(index);
        game.shown = true;
        windows.insert(0, game);
    }
}

pub(crate) fn was_shown(window: gpui::WindowId, cx: &App) -> bool {
    live(cx).any(|(game, _)| game.handle.window_id() == window && game.shown)
}

pub(crate) fn reveal(handle: WindowHandle<Client>, cx: &mut App) {
    let windows = &mut cx.global_mut::<Game>().windows;
    let Some(game) = windows
        .iter_mut()
        .find(|game| game.handle == handle && !game.shown)
    else {
        return;
    };
    game.shown = true;
    handle
        .update(cx, |_, window, _| window.activate_window())
        .ok();
}

pub(crate) fn close(handle: WindowHandle<Client>, cx: &mut App) {
    handle
        .update(cx, |_, window, _| window.remove_window())
        .ok();
}

pub(crate) fn home_window(home: &Home, cx: &App) -> Option<WindowHandle<Client>> {
    live(cx)
        .find(|(game, client)| game.home.setup() == home.setup() && !client.read(cx).closing_window)
        .map(|(game, _)| game.handle)
}

pub(crate) fn open(
    home: Home,
    blank_tab: bool,
    attention: Attention,
    cx: &mut App,
) -> Task<Option<WindowHandle<Client>>> {
    if let Some(handle) = home_window(&home, cx) {
        if attention == Attention::Front {
            reveal(handle, cx);
        }
        return Task::ready(Some(handle));
    }
    let Some(game) = cx.try_global::<Game>() else {
        tracing::error!("couldn't open the client: it isn't set up");
        return Task::ready(None);
    };
    let pending = game
        .opening
        .iter()
        .find(|(pending, _)| pending.setup() == home.setup());
    let opening = match pending {
        Some((_, opening)) => opening.clone(),
        None => {
            let opening = open_new(home.clone(), blank_tab, attention, game.shared.clone(), cx);
            cx.global_mut::<Game>()
                .opening
                .push((home, opening.clone()));
            opening
        }
    };
    cx.spawn(async move |cx| {
        let handle = opening.await?;
        if attention == Attention::Front {
            cx.update(|cx| reveal(handle, cx));
        }
        Some(handle)
    })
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

fn open_new(
    home: Home,
    blank_tab: bool,
    attention: Attention,
    shared: Shared,
    cx: &mut App,
) -> Opening {
    let options = window_options(&home, attention, cx);
    let (setup, opened_as) = (home.setup(), home.title());
    let window = cx.open_window(options, move |window, cx| {
        settings::follow_system(window);
        let view = Client::new(shared, blank_tab, window, cx).expect("create the AQW player view");
        let weak = view.downgrade();
        window.on_window_should_close(cx, move |window, cx| {
            weak.update(cx, |client, cx| client.may_close_window(window, cx))
                .unwrap_or(true)
        });
        window.focus(&view.read(cx).focus_handle(cx), cx);
        view
    });
    cx.spawn(async move |cx| {
        let window = window.await;
        cx.update(|cx| {
            let pending = &mut cx.global_mut::<Game>().opening;
            let home = pending
                .iter()
                .position(|(pending, _)| pending.setup() == setup)
                .map_or(home, |index| pending.remove(index).0);
            let opened = window.and_then(|window| Ok((window, window.entity(cx)?.downgrade())));
            match opened {
                Ok((handle, client)) => {
                    let title = home.title();
                    if title != opened_as {
                        handle
                            .update(cx, |_, window, _| window.set_window_title(&title))
                            .ok();
                    }
                    let shown = attention == Attention::Front;
                    let game = GameWindow {
                        home,
                        handle,
                        client,
                        shown,
                    };
                    let windows = &mut cx.global_mut::<Game>().windows;
                    if shown {
                        windows.insert(0, game);
                    } else {
                        windows.push(game);
                    }
                    Some(handle)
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

impl Client {
    fn new(
        shared: Shared,
        blank_tab: bool,
        window: &mut Window,
        cx: &mut App,
    ) -> anyhow::Result<Entity<Client>> {
        let Shared {
            data,
            accounts,
            device,
            armies,
            roster,
            extras,
            pace,
        } = shared;
        let client = cx.new(|cx| {
            cx.on_release(|client: &mut Self, cx| client.shutdown(cx))
                .detach();
            cx.observe_global::<crate::updates::Updates>(|_, cx| cx.notify())
                .detach();
            cx.observe_global::<ScriptCatalog>(|_, cx| cx.notify())
                .detach();
            Client {
                dotnet: super::dotnet::Notice::watch(window, cx, |client| &mut client.dotnet),
                extras,
                data,
                accounts,
                device,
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
                launches: Launches::paced(pace),
                pacing: None,
                ended: HashMap::new(),
                closing: None,
                closing_window: false,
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
                        activated(window.window_handle().window_id(), cx);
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
            cx.observe_global::<crate::updates::Updates>(|_, cx| cx.notify())
                .detach();
            cx.observe_global::<ScriptCatalog>(|_, cx| cx.notify())
                .detach();
            Client {
                dotnet: None,
                extras: Rc::new(extras::Store::new(Default::default())),
                data: folder.to_path_buf(),
                accounts: folder.join("accounts.json"),
                device: reqwest::header::HeaderValue::from_static("test"),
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
                launches: Launches::default(),
                pacing: None,
                ended: HashMap::new(),
                closing: None,
                closing_window: false,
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
        view: Entity<RuffleView>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        view.update(cx, |view, _| view.seat = self.roster.seat());
        self.add_session(view, window, cx);
    }

    fn add_session(
        &mut self,
        view: Entity<RuffleView>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.numbered += 1;
        self.sessions.push(Session {
            number: self.numbered,
            unseen: false,
            _changes: cx.subscribe(&view, |_, _, _: &TabSummaryChanged, cx| cx.notify()),
            _moved: cx.subscribe(&view, |_, _, _: &PresenceChanged, cx| {
                cx.emit(PresenceChanged)
            }),
            _identified: cx.subscribe(&view, |this, view, PlayerIdentified(name), cx| {
                this.link(&view, name, cx)
            }),
            _finished: cx.subscribe(&view, |this, view, _: &Finished, cx| {
                let shown = this.sessions.get(this.active).map(|session| &session.view);
                if this.layout == Layout::Single
                    && shown != Some(&view)
                    && let Some(session) = this.sessions.iter_mut().find(|s| s.view == view)
                {
                    session.unseen = true;
                    cx.notify();
                }
            }),
            _tab_requests: cx.subscribe_in(&view, window, |this, view, request, window, cx| {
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
                        } => {
                            if this.launches.reload(account, pending_jobs.clone()) {
                                launches_changed(cx);
                            }
                        }
                    }
                }
            }),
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
    ) -> anyhow::Result<Entity<RuffleView>> {
        let character = account
            .filter(|_| settings::separate_aqw_settings(cx))
            .map(|account| account_settings::folder(&account.id(), cx))
            .transpose()?;
        let storage =
            shared_objects::PlayerStorage::new(shared_objects::seed(&self.data), character, cx);
        let view = RuffleView::new(
            storage,
            self.device.clone(),
            self.armies.clone(),
            &self.roster,
            Rc::clone(&self.extras),
            window,
            cx,
        );
        #[cfg(test)]
        let view = match cx.has_global::<DetachedTabs>() {
            true => Ok(cx.new(|cx| RuffleView::detached(window, cx))),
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
        cx.emit(SessionsChanged);
        if selects {
            self.active = self.sessions.len() - 1;
            self.show(window, cx);
        } else {
            self.present(window, cx);
        }
        Ok(view)
    }

    fn held_elsewhere(account: &AccountId, cx: &Context<Self>) -> bool {
        live(cx).any(|(_, client)| {
            client.entity_id() != cx.entity_id() && client.read(cx).holds(account, cx)
        })
    }

    fn link(&mut self, view: &Entity<RuffleView>, username: &str, cx: &mut Context<Self>) {
        let id = AccountId::of(username);
        if view.read(cx).closing()
            || self.session_of(&id, cx).is_some()
            || Self::held_elsewhere(&id, cx)
        {
            return;
        }
        let accounts = match Accounts::open(self.accounts.clone()) {
            Ok(accounts) => accounts,
            Err(error) => {
                tracing::warn!(%error, "couldn't match the player to an account");
                return;
            }
        };
        let Some(account) = accounts.get(&id) else {
            return;
        };
        let pending_jobs = self.launches.unload(&id);
        view.update(cx, |view, cx| view.adopt(account, pending_jobs, cx));
        if !self.needs_login(&id, cx) {
            self.cancel_launch(&id, cx);
        }
        cx.default_global::<Unopened>().0.remove(&id);
    }

    fn session_of(&self, account: &AccountId, cx: &App) -> Option<usize> {
        self.sessions
            .iter()
            .position(|session| session.account(cx).as_ref() == Some(account))
    }

    pub(crate) fn holds(&self, account: &AccountId, cx: &App) -> bool {
        self.session_of(account, cx).is_some() || self.launches.position(account).is_some()
    }

    pub(crate) fn uses_settings_of(&self, account: &AccountId, cx: &App) -> bool {
        self.sessions
            .iter()
            .any(|session| session.view.read(cx).settings_account.as_ref() == Some(account))
    }

    pub(crate) fn launch(
        &mut self,
        account: &Account,
        attention: Attention,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.closing_window && self.needs_login(&account.id(), cx) {
            self.wait_to_launch(
                account.id(),
                Some(launches::Login::Account),
                attention,
                window,
                cx,
            );
        }
    }

    pub(super) fn run_script(
        &mut self,
        account: &Account,
        request: JobRequest,
        attention: Attention,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.closing_window {
            return;
        }
        let id = account.id();
        let Some(index) = self.session_of(&id, cx) else {
            self.wait_to_launch(id, None, attention, window, cx)
                .pending_jobs
                .enqueue_request(request);
            return;
        };
        let view = self.sessions[index].view.clone();
        let signed_out = view.read(cx).signed_out();
        view.update(cx, |view, cx| {
            if signed_out {
                view.signing_in(id.clone(), Queue::default(), cx);
            }
            view.enqueue_script(request, cx);
        });
        if signed_out {
            self.wait_to_launch(id, None, attention, window, cx);
        } else {
            self.cancel_launch(&id, cx);
        }
    }

    fn needs_login(&self, account: &AccountId, cx: &App) -> bool {
        self.session_of(account, cx)
            .is_none_or(|index| self.sessions[index].view.read(cx).signed_out())
    }

    pub(crate) fn waiting(&self, account: &AccountId) -> Option<(usize, usize)> {
        self.launches.position(account)
    }

    pub(super) fn withdraw_script(
        &mut self,
        account: &AccountId,
        id: EntryId,
        restarting: bool,
        cx: &mut Context<Self>,
    ) {
        let needs_login = self.session_of(account, cx).is_some_and(|index| {
            self.sessions[index]
                .view
                .update(cx, |view, cx| view.withdraw_script(id, cx))
        });
        if self
            .launches
            .withdraw(account, id, needs_login || restarting)
        {
            launches_changed(cx);
        }
    }

    pub(crate) fn loaded_scripts(&self, cx: &App) -> Vec<PathBuf> {
        self.sessions
            .iter()
            .filter_map(|session| session.view.read(cx).script.entry().cloned())
            .collect()
    }

    fn wait_to_launch(
        &mut self,
        account: AccountId,
        login: Option<launches::Login>,
        attention: Attention,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> &mut Launch {
        cx.default_global::<Unopened>().0.remove(&account);
        launches_changed(cx);
        if self.pacing.is_none() {
            self.pace_launches(window, cx);
        }
        self.launches.add(account, login, attention)
    }

    fn pace_launches(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let path = self.accounts.clone();
        self.pacing = Some(cx.spawn_in(window, async move |this, cx| {
            while let Ok(Some(wait)) =
                this.update(cx, |client, _| client.launches.wait(Instant::now()))
            {
                if !wait.is_zero() {
                    cx.background_executor().timer(wait).await;
                    continue;
                }
                let accounts = Accounts::for_launch(&path, cx).await;
                let Ok(Ok(())) = cx.update(|window, cx| {
                    this.update(cx, |client, cx| client.launch_due(accounts, window, cx))
                }) else {
                    break;
                };
            }
            let _ = this.update(cx, |client, _| client.pacing = None);
        }));
    }

    #[cfg(test)]
    pub(super) fn take_turn(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.launches.skip_the_gap();
        self.pace_launches(window, cx);
    }

    fn launch_due(
        &mut self,
        accounts: Result<Option<Rc<Accounts>>, String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(launch) = self.launches.take_due(Instant::now(), launches::jitter()) else {
            return;
        };
        launches_changed(cx);
        let tab = launch.target_tab();
        let Launch {
            account: id,
            pending_jobs,
            attention,
            ..
        } = launch;
        let session = self.session_of(&id, cx);
        let kept = match (session, tab) {
            (Some(index), Some(tab)) => {
                let view = self.sessions[index].view.read(cx);
                view.tab_id() == tab || view.script.has_account_request()
            }
            (None, Some(_)) => false,
            (_, None) => true,
        };
        if !kept {
            return;
        }
        let accounts = match accounts {
            Ok(Some(accounts)) => accounts,
            Ok(None) => return,
            Err(error) => return self.could_not_launch(id, error, cx),
        };
        let Some(account) = accounts.get(&id) else {
            return;
        };
        match session {
            Some(index) => self.sessions[index]
                .view
                .update(cx, |view, cx| view.sign_in_again(account, cx)),
            None => {
                if let Err(error) = self.open_account(account, pending_jobs, attention, window, cx)
                {
                    self.could_not_launch(id, format!("{error:#}"), cx);
                }
            }
        }
    }

    fn could_not_launch(&mut self, account: AccountId, error: String, cx: &mut Context<Self>) {
        match self.session_of(&account, cx) {
            Some(index) => self.sessions[index]
                .view
                .update(cx, |view, cx| view.could_not_sign_in(error, cx)),
            None => {
                let errors = cx.default_global::<Unopened>();
                errors.0.insert(account, error.into());
            }
        }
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

    pub(crate) fn retry_script(&mut self, account: &AccountId, cx: &mut Context<Self>) {
        if let Some(index) = self.session_of(account, cx) {
            self.sessions[index]
                .view
                .update(cx, |view, cx| view.retry_script(cx));
        }
    }

    pub(crate) fn stop_script(&mut self, account: &AccountId, cx: &mut Context<Self>) {
        self.cancel_launch(account, cx);
        if let Some(index) = self.session_of(account, cx) {
            self.sessions[index]
                .view
                .update(cx, |view, cx| view.halt_script(cx));
        }
    }

    fn cancel_launch(&mut self, account: &AccountId, cx: &mut Context<Self>) {
        if self.launches.remove(account) {
            launches_changed(cx);
        }
    }

    pub(super) fn active_view(&self, cx: &App) -> Option<(Entity<RuffleView>, SharedString)> {
        let session = self.sessions.get(self.active)?;
        Some((session.view.clone(), session.title(cx)))
    }

    pub(super) fn titled_views(&self, cx: &App) -> Vec<(Entity<RuffleView>, SharedString)> {
        self.sessions
            .iter()
            .map(|session| (session.view.clone(), session.title(cx)))
            .collect()
    }

    pub(super) fn views(&self) -> Vec<Entity<RuffleView>> {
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
        self.closing_window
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
                .is_some_and(|(view, _)| view.read(cx).script.asking_inputs(cx))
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
        if self.closing_window {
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
            if session.view.update(cx, RuffleView::defer_close) {
                waiting += 1;
            }
        }
        if waiting == 0 {
            return false;
        }
        self.closing_window = true;
        self.pacing = None;
        self.launches = Launches::default();
        launches_changed(cx);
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
        if view.update(cx, RuffleView::defer_close) {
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
            self.ended.insert(account.clone(), last);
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

    fn shutdown(&mut self, cx: &mut App) {
        self.dotnet = None;
        for session in &self.sessions {
            session.view.update(cx, |tab, _| tab.shutdown());
        }
    }

    fn close_session(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if index >= self.sessions.len() {
            return;
        }
        if !self.sessions[index].view.read(cx).closing() {
            self.release_account(index, cx);
        }
        let session = self.sessions.remove(index);
        cx.emit(SessionsChanged);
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
        if self.closing_window && self.sessions.is_empty() {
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

    fn full_stage(view: &RuffleView, window: &Window, cx: &App) -> Bounds<Pixels> {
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
        cx.emit(SessionsChanged);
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
        let rows: Rc<[SessionTab]> = self
            .sessions
            .iter()
            .zip(glances)
            .enumerate()
            .map(|(index, (session, glance))| SessionTab {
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
                crate::updates::button(Placement::new(Side::Right, Align::End), cx).map(|update| {
                    h_flex()
                        .flex_none()
                        .justify_end()
                        .p(layout.space(2.0))
                        .child(update)
                }),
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
            .then(|| crate::updates::dot(cx))
            .flatten()
            .map(|dot| {
                dot.top(px(0.0))
                    .right(px(-1.0))
                    .opacity(crate::updates::arrival(window, cx))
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
            .child(crate::quit::Overlay)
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

fn choose_script(view: Entity<RuffleView>, start: bool, window: &Window, cx: &App) {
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
    let game = live(cx).next().map(|(game, _)| game.handle);
    if let Some(game) = game {
        let _ = game.update(cx, |client, window, cx| client.load_script(window, cx));
    }
}

impl gpui::EventEmitter<PresenceChanged> for Client {}

pub(crate) struct SessionsChanged;

fn launches_changed(cx: &mut Context<Client>) {
    cx.emit(SessionsChanged);
    cx.notify();
}

impl gpui::EventEmitter<SessionsChanged> for Client {}

impl Focusable for Client {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        script_inputs::{self, Values},
        tabs::jobs::ScriptPhase,
    };
    use std::path::Path;

    struct Shown(Entity<Client>);

    impl Render for Shown {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().size_full().child(self.0.clone())
        }
    }

    fn client_window(
        cx: &mut gpui::TestAppContext,
    ) -> (Entity<Client>, &mut gpui::VisualTestContext) {
        let folder = std::env::temp_dir().join(format!("mira-client-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        cx.update(mira_ui::init);
        let client = cx.update(|cx| {
            crate::settings::init(folder.join("settings.json"), cx);
            Client::empty_for_tests(&folder, cx)
        });
        let (_, cx) = cx.add_window_view(|_, _| Shown(client.clone()));
        cx.run_until_parked();
        (client, cx)
    }

    fn daily() -> Home {
        Home::Setup {
            id: SetupId::numbered(1),
            name: "Daily".into(),
        }
    }

    fn session(view: Entity<RuffleView>) -> Session {
        let quiet = || Subscription::new(|| {});
        Session {
            number: 1,
            view,
            unseen: false,
            _changes: quiet(),
            _moved: quiet(),
            _identified: quiet(),
            _finished: quiet(),
            _tab_requests: quiet(),
        }
    }

    fn account(name: &str) -> Account {
        Account {
            name: name.into(),
            username: name.into(),
            password: "hunter2".into(),
            server: None,
        }
    }

    fn launching<'a>(
        name: &str,
        cx: &'a mut gpui::TestAppContext,
    ) -> (Entity<Client>, &'a mut gpui::VisualTestContext, PathBuf) {
        let (client, cx) = client_window(cx);
        let folder = std::env::temp_dir().join(format!("mira-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let accounts = ["main", "alt"].map(
            |name| serde_json::json!({ "name": name, "username": name, "password": "hunter2" }),
        );
        let saved = serde_json::json!({ "accounts": accounts, "setups": [] });
        std::fs::write(folder.join("accounts.json"), saved.to_string()).unwrap();
        cx.update(|_, cx| {
            cx.set_global(DetachedTabs);
            account_settings::init(folder.join("characters"), cx);
            script_inputs::init(folder.join("inputs.json"), cx);
        });
        client.update(cx, |client, _| {
            client.accounts = folder.join("accounts.json");
            client.data = folder.clone();
            client.pacing = Some(Task::ready(()));
        });
        (client, cx, folder)
    }

    fn take_turn(client: &Entity<Client>, cx: &mut gpui::VisualTestContext) {
        cx.update(|window, cx| client.update(cx, |client, cx| client.take_turn(window, cx)));
        cx.run_until_parked();
    }

    fn listed(
        client: &Entity<Client>,
        account: &Account,
        cx: &mut gpui::VisualTestContext,
    ) -> Vec<(PathBuf, Option<Values>)> {
        client.read_with(cx, |client, cx| {
            let tab = client
                .session_of(&account.id(), cx)
                .unwrap_or_else(|| panic!("no tab opened: {:?}", unopened(&account.id(), cx)));
            let entries = client.sessions[tab].view.read(cx).script.entries();
            entries
                .into_iter()
                .map(|entry| (entry.script, entry.values))
                .collect()
        })
    }

    fn run(
        client: &Entity<Client>,
        account: &Account,
        script: &Path,
        replace: bool,
        cx: &mut gpui::VisualTestContext,
    ) {
        cx.update(|window, cx| {
            let request = JobRequest {
                claim: None,
                script: script.to_path_buf(),
                values: script_inputs::values(script, cx).unwrap().into(),
                replace,
            };
            client.update(cx, |client, cx| {
                client.run_script(account, request, Attention::Background, window, cx);
            })
        });
    }

    fn signed_out_tab(
        client: &Entity<Client>,
        account: &Account,
        cx: &mut gpui::VisualTestContext,
    ) -> Entity<RuffleView> {
        use crate::automation::sign_in::Status;

        let tab = cx.update(|window, cx| cx.new(|cx| RuffleView::detached(window, cx)));
        tab.update(cx, |tab, cx| {
            tab.adopt(account, Queue::default(), cx);
            tab.signed_in(Status::Offline, cx);
        });
        cx.update(|_, cx| {
            client.update(cx, |client, _| client.sessions.push(session(tab.clone())));
        });
        assert!(tab.read_with(cx, |tab, _| tab.signed_out()));
        tab
    }

    fn queued(tab: &Entity<RuffleView>, cx: &mut gpui::VisualTestContext) -> Option<PathBuf> {
        tab.read_with(cx, |tab, _| {
            let shown = tab.script.status().shown.clone()?;
            (shown.phase == ScriptPhase::Queued).then_some(shown.entry)
        })
    }

    #[gpui::test]
    fn manager_presences_use_the_first_window_holding_each_account(cx: &mut gpui::TestAppContext) {
        let (front, cx, folder) = launching("manager-presences", cx);
        let back = cx.update(|_, cx| Client::empty_for_tests(&folder, cx));
        let id = AccountId::of;
        signed_out_tab(&front, &account("Main"), cx);
        signed_out_tab(&back, &account("alt"), cx);
        signed_out_tab(&back, &account("login"), cx);
        signed_out_tab(&back, &account("other"), cx);
        let hunt = folder.join("hunt.ts");
        run(&front, &account("alt"), &hunt, false, cx);
        let last = ScriptState::test("last.ts", ScriptPhase::Finished, None);
        front.update(cx, |client, _| {
            for name in ["login", "broken", "closed"] {
                client.ended.insert(id(name), last.clone());
            }
        });
        back.update(cx, |client, _| {
            for name in ["main", "login", "pending"] {
                client.launches.add(id(name), None, Attention::Background);
            }
            client.ended.insert(
                id("closed"),
                ScriptState::test("older.ts", ScriptPhase::Finished, None),
            );
        });
        let accounts = [
            "main", "alt", "login", "pending", "broken", "closed", "idle",
        ];
        let states = cx.update(|_, cx| {
            for name in ["main", "login", "broken"] {
                cx.default_global::<Unopened>()
                    .0
                    .insert(id(name), "failed".into());
            }
            presences_across(&[front.read(cx), back.read(cx)], accounts.map(id), cx)
        });
        assert_eq!(states.len(), accounts.len());
        assert!(matches!(states[&id("main")], Presence::Open(_)));
        assert!(matches!(
            states[&id("alt")],
            Presence::Waiting(Waits::ToOpen(_))
        ));
        assert_eq!(states[&id("alt")].queued(), Some(hunt.as_path()));
        assert!(matches!(
            states[&id("login")],
            Presence::Waiting(Waits::ToLogIn(_))
        ));
        assert!(matches!(
            states[&id("pending")],
            Presence::Waiting(Waits::ToOpen(None))
        ));
        assert!(matches!(&states[&id("broken")], Presence::Unopened(error) if error == "failed"));
        assert!(
            matches!(&states[&id("closed")], Presence::Closed(Some(script)) if script == &last)
        );
        assert!(matches!(states[&id("idle")], Presence::Closed(None)));
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[gpui::test]
    fn a_signed_out_tab_lists_a_script_as_soon_as_it_is_asked_for(cx: &mut gpui::TestAppContext) {
        let (client, cx, folder) = launching("signed-out-entry", cx);
        let main = account("main");
        let hunt = folder.join("hunt.ts");
        let tab = signed_out_tab(&client, &main, cx);

        run(&client, &main, &hunt, false, cx);

        let asked = [(hunt.clone(), Some(Values::new()))];
        assert_eq!(listed(&client, &main, cx), asked);
        assert_eq!(queued(&tab, cx), Some(hunt.clone()));
        assert!(tab.read_with(cx, |tab, _| tab.signed_out()));
        let waits = client.read_with(cx, |client, _| client.waiting(&main.id()));
        assert_eq!(waits, Some((1, 1)), "the login waits for its turn");

        take_turn(&client, cx);

        assert!(!tab.read_with(cx, |tab, _| tab.signed_out()));
        assert_eq!(listed(&client, &main, cx), asked);
        assert_eq!(queued(&tab, cx), Some(hunt));
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[gpui::test]
    fn a_script_that_waits_for_a_login_reads_the_same_in_a_launch_and_in_a_signed_out_tab(
        cx: &mut gpui::TestAppContext,
    ) {
        use super::super::account_card::{self, Job};
        use crate::tabs::setup::{MemberAction, reach_with_inputs};

        let (client, cx, folder) = launching("waiting-readers", cx);
        let (main, alt) = (account("main"), account("alt"));
        let (hunt, farm) = (folder.join("hunt.ts"), folder.join("farm.ts"));
        let tab = signed_out_tab(&client, &alt, cx);

        run(&client, &main, &hunt, false, cx);
        run(&client, &alt, &hunt, false, cx);

        let read = |account: &Account, cx: &mut gpui::VisualTestContext| {
            client.read_with(cx, |client, cx| {
                let states = presences_across(&[client], [account.id()], cx);
                let presence = &states[&account.id()];
                let card = account_card::card(&main, presence, false, Instant::now());
                let line = match &card.job {
                    Job::Line(line) => line.text.to_string(),
                    Job::Loading(_) => String::new(),
                };
                (
                    (card.status, card.state.to_string(), line, card.actions),
                    presence.queued().map(Path::to_path_buf),
                    presence.busy_with().map(Path::to_path_buf),
                    reach_with_inputs(presence, &hunt, None) == MemberAction::Start,
                    reach_with_inputs(presence, &farm, None) == MemberAction::Start,
                )
            })
        };
        let in_a_launch = read(&main, cx);
        assert_eq!(in_a_launch.1, Some(hunt.clone()));
        assert_eq!(in_a_launch.0.2, "hunt.ts");
        assert_eq!(read(&alt, cx), in_a_launch);

        let (dashboard, sidebar) = tab.read_with(cx, |tab, cx| {
            (crate::remote::sent(tab, cx), tab.glance(Instant::now(), cx))
        });
        assert_eq!(dashboard["script"]["name"], "hunt.ts");
        assert_eq!(dashboard["script"]["phase"], "queued");
        assert_eq!(sidebar.queued, 1);
        std::fs::remove_dir_all(folder).unwrap();
    }

    fn kills(count: u32) -> Values {
        let mut values = Values::new();
        values.insert("kills".into(), count.into());
        values
    }

    #[gpui::test]
    fn a_tab_opens_with_every_script_asked_for_while_it_waited(cx: &mut gpui::TestAppContext) {
        let (client, cx, folder) = launching("launch-entries", cx);
        let main = account("main");
        let [hunt, farm, boss] = ["hunt.ts", "farm.ts", "boss.ts"].map(|name| folder.join(name));

        run(&client, &main, &hunt, false, cx);
        run(&client, &main, &farm, false, cx);
        run(&client, &main, &hunt, false, cx);
        run(&client, &main, &boss, true, cx);
        run(&client, &main, &boss, true, cx);
        take_turn(&client, cx);

        let scripts: Vec<_> = listed(&client, &main, cx)
            .into_iter()
            .map(|(script, _)| script)
            .collect();
        assert_eq!(scripts, [boss, hunt, farm]);
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[gpui::test]
    fn a_script_asked_for_before_its_tab_opens_keeps_the_inputs_it_was_asked_with(
        cx: &mut gpui::TestAppContext,
    ) {
        let (client, cx, folder) = launching("launch-inputs", cx);
        let main = account("main");
        let hunt = folder.join("hunt.ts");

        cx.update(|_, cx| script_inputs::save(&hunt, kills(1), cx));
        run(&client, &main, &hunt, false, cx);
        cx.update(|_, cx| script_inputs::save(&hunt, kills(2), cx));
        take_turn(&client, cx);

        assert_eq!(listed(&client, &main, cx), [(hunt, Some(kills(1)))]);
        std::fs::remove_dir_all(folder).unwrap();
    }

    fn opened_by_hand(
        client: &Entity<Client>,
        cx: &mut gpui::VisualTestContext,
    ) -> Entity<RuffleView> {
        cx.update(|window, cx| {
            let tab = cx.new(|cx| RuffleView::detached(window, cx));
            client.update(cx, |client, cx| client.hold(tab.clone(), window, cx));
            tab
        })
    }

    fn online_as(name: &str) -> crate::automation::sign_in::Status {
        crate::automation::sign_in::Status::Online {
            server: None,
            player: crate::domain::player::Identity {
                name: name.into(),
                guild: None,
                level: Some(100),
                class: None,
            },
        }
    }

    #[gpui::test]
    async fn relaunch_waits_for_final_saves_but_can_share_storage_with_a_live_player(
        cx: &mut gpui::TestAppContext,
    ) {
        use crate::{
            ruffle::{Msg, Runtime},
            shared_objects::PlayerStorage,
            worker::Worker,
        };
        use std::{fs, sync::mpsc};

        cx.executor().allow_parking();
        let (client, cx, folder) = launching("relaunch-saving", cx);
        let shared = shared_objects::seed(&folder);
        let separate = shared_objects::seed(&folder.join("characters/main"));
        for storage in [shared, separate] {
            fs::create_dir_all(&storage).unwrap();
            let options = storage.join("options.sol");
            fs::write(&options, "old").unwrap();
            let (finish, pending) = mpsc::channel();
            let tab = opened_by_hand(&client, cx);
            tab.update(cx, |tab, cx| {
                tab.adopt(&account("main"), Queue::default(), cx);
                let (session, player) = Runtime::observed();
                tab.session = session;
                let save = options.clone();
                Worker::spawn("player", move || {
                    assert!(player.into_iter().any(|msg| matches!(msg, Msg::Stop)));
                    pending.recv_timeout(Duration::from_secs(5)).unwrap();
                    fs::write(save, "saved").unwrap();
                })
                .unwrap()
                .track(
                    (),
                    Some((storage.clone(), tab.session.until_stop().unwrap())),
                    cx,
                );
                tab.signed_in(online_as("alt"), cx);
            });
            let (next, _) = Runtime::observed();
            let open = |path: &Path, cx: &mut gpui::VisualTestContext| {
                cx.update(|_, cx| PlayerStorage::new(path.to_owned(), None, cx))
                    .open(next.until_stop().unwrap())
            };
            assert_eq!(
                open(&storage, cx).now_or_never().unwrap().unwrap(),
                Some(storage.clone())
            );
            cx.update(|window, cx| {
                client.update(cx, |client, cx| client.close_session(0, window, cx))
            });
            let waiting = open(&storage, cx);
            futures::pin_mut!(waiting);
            assert!(futures::poll!(&mut waiting).is_pending());
            let other = shared_objects::seed(&folder.join("characters/other"));
            assert_eq!(
                open(&other, cx).now_or_never().unwrap().unwrap(),
                Some(other)
            );
            let (mut cancelled, _) = Runtime::observed();
            let pending = cx
                .update(|_, cx| PlayerStorage::new(storage.clone(), None, cx))
                .open(cancelled.until_stop().unwrap());
            futures::pin_mut!(pending);
            assert!(futures::poll!(&mut pending).is_pending());
            cancelled.stop();
            assert_eq!(pending.now_or_never().unwrap().unwrap(), None);
            finish.send(()).unwrap();
            let reopened = waiting.await.unwrap().unwrap();
            assert_eq!(
                fs::read_to_string(reopened.join("options.sol")).unwrap(),
                "saved"
            );
        }
        fs::remove_dir_all(folder).unwrap();
    }

    #[gpui::test]
    fn a_late_change_cannot_put_a_closed_tab_back_on_the_roster(cx: &mut gpui::TestAppContext) {
        let (client, cx, folder) = launching("closed-roster", cx);
        let tab = opened_by_hand(&client, cx);
        let roster = tab.update(cx, |tab, cx| {
            tab.signed_in(online_as("main"), cx);
            tab.seat.viewer()
        });
        assert!(roster.get("main").unwrap().own);
        cx.update(|window, cx| client.update(cx, |client, cx| client.close_session(0, window, cx)));
        assert!(roster.get("main").is_none());
        tab.update(cx, |tab, cx| tab.changed(cx));
        assert!(roster.get("main").is_none());
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[gpui::test]
    fn another_window_can_switch_tabs_while_a_player_is_stopping(cx: &mut gpui::TestAppContext) {
        use crate::ruffle::{Msg, Runtime};
        use std::sync::mpsc;

        cx.executor().allow_parking();
        let mut app = cx.clone();
        let (client, cx, folder) = launching("slow-shutdown", cx);
        app.update(bind_keys);
        let other = app.add_window(|window, cx| {
            let client = Client::empty_for_tests(&folder, cx);
            client.update(cx, |client, cx| {
                for _ in 0..2 {
                    let tab = cx.new(|cx| RuffleView::detached(window, cx));
                    client.hold(tab, window, cx);
                }
                client.show(window, cx);
            });
            Shown(client)
        });
        app.run_until_parked();

        let (session, player) = Runtime::observed();
        let (stopping, stopped) = mpsc::channel();
        let (resume, stalled) = mpsc::channel();
        let (exited, exit) = mpsc::channel();
        let worker = crate::worker::Worker::spawn("player", move || {
            if player.into_iter().any(|msg| matches!(msg, Msg::Stop)) {
                stopping.send(()).unwrap();
                let result = stalled.recv_timeout(Duration::from_secs(5));
                exited.send(result).unwrap();
            }
        })
        .unwrap();
        let retained = Rc::new(());
        let resource = Rc::downgrade(&retained);
        app.update(|cx| {
            crate::worker::on_quit(cx, move || assert_eq!(exit.try_recv(), Ok(Ok(()))));
            worker.track(retained, None, cx);
        });
        let tab = opened_by_hand(&client, cx);
        tab.update(cx, |tab, _| tab.session = session);
        let closed = tab.downgrade();
        drop(tab);
        cx.update(|window, cx| client.update(cx, |client, cx| client.close_session(0, window, cx)));
        stopped.recv_timeout(Duration::from_secs(2)).unwrap();
        assert!(closed.upgrade().is_none());

        app.simulate_keystrokes(other.into(), "ctrl-tab");
        assert_eq!(
            other
                .read_with(&app, |other, cx| other.0.read(cx).active)
                .unwrap(),
            1
        );
        assert!(resource.upgrade().is_some());
        resume.send(()).unwrap();
        app.quit();
        assert!(resource.upgrade().is_none());
        std::fs::remove_dir_all(folder).unwrap();
    }

    fn drops_while_signing_in(
        tab: &Entity<RuffleView>,
        name: &str,
        cx: &mut gpui::VisualTestContext,
    ) {
        tab.update(cx, |tab, cx| {
            tab.signed_in(online_as(name), cx);
            tab.signed_in(crate::automation::sign_in::Status::Offline, cx);
        });
    }

    fn places(
        client: &Entity<Client>,
        account: &Account,
        script: &Path,
        cx: &mut gpui::VisualTestContext,
    ) -> (bool, usize) {
        client.read_with(cx, |client, cx| {
            let id = account.id();
            let carried = client.launches.waiting_scripts().get(&id) == Some(&Some(script));
            let listed = client.session_of(&id, cx).map_or(0, |tab| {
                let entries = client.sessions[tab].view.read(cx).script.entries();
                entries.iter().filter(|e| e.script == script).count()
            });
            (carried, listed)
        })
    }

    fn shown_by(
        client: &Entity<Client>,
        account: &Account,
        cx: &mut gpui::VisualTestContext,
    ) -> [Option<String>; 3] {
        use super::super::account_card::{self, Job};

        client.read_with(cx, |client, cx| {
            let id = account.id();
            let states = presences_across(&[client], [id.clone()], cx);
            let card = match account_card::card(account, &states[&id], false, Instant::now()).job {
                Job::Line(line) => Some(line.text.to_string()),
                Job::Loading(_) => None,
            };
            let tab = client.session_of(&id, cx);
            let tab = tab.map(|tab| client.sessions[tab].view.read(cx));
            let sidebar = tab.map(|tab| {
                let glance = tab.glance(Instant::now(), cx);
                let about = glance.about.map(|about| about.to_string());
                about.unwrap_or_else(|| format!("{} queued", glance.queued))
            });
            let dashboard = tab.and_then(|tab| {
                let name = &crate::remote::sent(tab, cx)["script"]["name"];
                name.as_str().map(str::to_owned)
            });
            [card, sidebar, dashboard]
        })
    }

    #[gpui::test]
    fn a_tab_that_adopts_an_account_takes_the_scripts_its_launch_carries_at_once(
        cx: &mut gpui::TestAppContext,
    ) {
        let (client, cx, folder) = launching("adopted-entries", cx);
        let (main, alt) = (account("main"), account("alt"));
        let hunt = folder.join("hunt.ts");
        let waits = |account: &Account, cx: &mut gpui::VisualTestContext| {
            client.read_with(cx, |client, _| client.waiting(&account.id()).is_some())
        };
        let hunt_ts = || Some("hunt.ts".to_owned());

        run(&client, &main, &hunt, false, cx);
        assert_eq!(places(&client, &main, &hunt, cx), (true, 0));
        assert_eq!(shown_by(&client, &main, cx), [hunt_ts(), None, None]);
        let tab = opened_by_hand(&client, cx);
        tab.update(cx, |tab, cx| tab.signed_in(online_as("main"), cx));
        assert_eq!(places(&client, &main, &hunt, cx), (false, 1));
        assert_eq!(
            shown_by(&client, &main, cx),
            [hunt_ts(), hunt_ts(), hunt_ts()]
        );
        assert!(!waits(&main, cx), "no login is left to wait for");

        run(&client, &alt, &hunt, false, cx);
        let tab = opened_by_hand(&client, cx);
        drops_while_signing_in(&tab, "alt", cx);
        let listed_once = (false, 1);
        let queued = [hunt_ts(), Some("1 queued".to_owned()), hunt_ts()];
        assert_eq!(places(&client, &alt, &hunt, cx), listed_once);
        assert_eq!(shown_by(&client, &alt, cx), queued);
        assert!(waits(&alt, cx), "the login still waits for its turn");
        run(&client, &alt, &hunt, false, cx);
        assert_eq!(places(&client, &alt, &hunt, cx), listed_once);
        take_turn(&client, cx);
        assert!(!tab.read_with(cx, |tab, _| tab.signed_out()));
        assert_eq!(places(&client, &alt, &hunt, cx), listed_once);
        assert_eq!(shown_by(&client, &alt, cx)[2], hunt_ts());
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[gpui::test]
    fn a_script_asked_for_after_a_tab_adopts_an_account_joins_the_ones_its_launch_carried(
        cx: &mut gpui::TestAppContext,
    ) {
        let (client, cx, folder) = launching("asked-after-adopting", cx);
        let (main, alt) = (account("main"), account("alt"));
        let (hunt, farm) = (folder.join("hunt.ts"), folder.join("farm.ts"));
        let scripts = |account: &Account, cx: &mut gpui::VisualTestContext| -> Vec<PathBuf> {
            let listed = listed(&client, account, cx);
            listed.into_iter().map(|(script, _)| script).collect()
        };

        run(&client, &main, &hunt, false, cx);
        let tab = opened_by_hand(&client, cx);
        tab.update(cx, |tab, cx| tab.signed_in(online_as("main"), cx));
        run(&client, &main, &farm, false, cx);
        assert_eq!(scripts(&main, cx), [hunt.clone(), farm.clone()]);

        run(&client, &alt, &hunt, false, cx);
        let tab = opened_by_hand(&client, cx);
        drops_while_signing_in(&tab, "alt", cx);
        run(&client, &alt, &farm, true, cx);
        assert_eq!(scripts(&alt, cx), [farm.clone(), hunt.clone()]);
        take_turn(&client, cx);
        assert_eq!(scripts(&alt, cx), [farm, hunt]);
        std::fs::remove_dir_all(folder).unwrap();
    }

    fn request_tab_login(
        tab: &Entity<RuffleView>,
        client: &Entity<Client>,
        cx: &mut gpui::VisualTestContext,
    ) {
        cx.update(|window, cx| {
            let account = tab.read(cx).account_id().unwrap();
            let login = launches::Login::Tab(tab.read(cx).tab_id());
            client.update(cx, |client, cx| {
                client.wait_to_launch(account, Some(login), Attention::Front, window, cx);
            });
        });
    }

    #[gpui::test]
    fn a_stopped_script_cannot_redirect_a_tab_login(cx: &mut gpui::TestAppContext) {
        let (client, cx, folder) = launching("stopped-tab-login", cx);
        let main = account("main");
        let tab = opened_by_hand(&client, cx);
        drops_while_signing_in(&tab, "main", cx);
        run(&client, &main, &folder.join("hunt.ts"), false, cx);
        client.update(cx, |client, cx| client.stop_script(&main.id(), cx));
        request_tab_login(&tab, &client, cx);
        tab.update(cx, |tab, cx| tab.signed_in(online_as("alt"), cx));

        take_turn(&client, cx);

        assert!(!client.read_with(cx, |client, cx| client.holds(&main.id(), cx)));
        assert_eq!(
            tab.read_with(cx, |tab, _| tab.account_id()),
            Some(account("alt").id())
        );
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[gpui::test]
    fn an_account_script_keeps_its_login_when_another_tab_adopts_it(cx: &mut gpui::TestAppContext) {
        let (client, cx, folder) = launching("adopted-tab-login", cx);
        let main = account("main");
        let hunt = folder.join("hunt.ts");
        let first = opened_by_hand(&client, cx);
        drops_while_signing_in(&first, "main", cx);
        request_tab_login(&first, &client, cx);
        run(&client, &main, &hunt, false, cx);
        first.update(cx, |tab, cx| tab.signed_in(online_as("alt"), cx));
        let second = opened_by_hand(&client, cx);
        drops_while_signing_in(&second, "main", cx);
        assert_eq!(queued(&second, cx), Some(hunt.clone()));

        take_turn(&client, cx);

        assert!(!second.read_with(cx, |tab, _| tab.signed_out()));
        assert_eq!(listed(&client, &main, cx), [(hunt, Some(Values::new()))]);
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[gpui::test]
    fn a_script_asked_for_an_account_follows_it_when_another_character_takes_its_tab(
        cx: &mut gpui::TestAppContext,
    ) {
        let (client, cx, folder) = launching("asked-follows-account", cx);
        let (main, alt) = (account("main"), account("alt"));
        let (hunt, own) = (folder.join("hunt.ts"), folder.join("own.ts"));
        let tab = opened_by_hand(&client, cx);
        tab.update(cx, |tab, cx| {
            tab.adopt(&main, Queue::default(), cx);
            tab.signed_in(crate::automation::sign_in::Status::Offline, cx);
            tab.edit_queue(cx, |queue| {
                queue.add(own.clone(), Values::new());
            });
        });
        cx.update(|_, cx| script_inputs::save(&hunt, kills(1), cx));
        run(&client, &main, &hunt, false, cx);
        let both = [
            (own.clone(), Some(Values::new())),
            (hunt.clone(), Some(kills(1))),
        ];
        assert_eq!(listed(&client, &main, cx), both);

        tab.update(cx, |tab, cx| tab.signed_in(online_as("alt"), cx));

        let own_paused = (vec![(own, Some(Values::new()))], false, None);
        let alts = |cx: &mut gpui::VisualTestContext| {
            let playing = tab.read_with(cx, |tab, _| {
                let status = tab.script.status();
                (status.playing, status.shown.clone())
            });
            (listed(&client, &alt, cx), playing.0, playing.1)
        };
        assert_eq!(alts(cx), own_paused);
        assert_eq!(places(&client, &main, &hunt, cx), (true, 0));

        take_turn(&client, cx);

        assert_eq!(listed(&client, &main, cx), [(hunt, Some(kills(1)))]);
        assert_eq!(alts(cx), own_paused);
        std::fs::remove_dir_all(folder).unwrap();
    }

    fn player_channels(
        tab: &Entity<RuffleView>,
        cx: &mut gpui::VisualTestContext,
    ) -> (
        tokio::sync::oneshot::Sender<anyhow::Result<crate::ruffle::Shutdown>>,
        async_channel::Sender<crate::ruffle::Output>,
        tokio::sync::watch::Sender<Option<crate::ruffle::stats::Report>>,
    ) {
        let (exit, exited) = tokio::sync::oneshot::channel();
        let (send, outputs) = async_channel::unbounded();
        let (sample, stats) = tokio::sync::watch::channel(None);
        cx.update(|window, cx| {
            tab.update(cx, |tab, cx| {
                tab.outputs = Some(RuffleView::watch_player(
                    tab.session.exit.clone(),
                    exited,
                    outputs,
                    stats,
                    window,
                    cx,
                ));
            })
        });
        (exit, send, sample)
    }

    #[gpui::test]
    fn review_player_failure(cx: &mut gpui::TestAppContext) {
        use crate::ruffle::Output;
        use crate::tabs::presence::Login;

        let (client, cx, folder) = launching("player-failure", cx);
        let tab = opened_by_hand(&client, cx);
        let (exit, send, _) = player_channels(&tab, cx);
        send.try_send(Output::SignIn(online_as("main"))).unwrap();
        cx.run_until_parked();
        let revision = tab.read_with(cx, |tab, cx| {
            assert!(tab.online() && tab.can_run());
            assert!(tab.seat.viewer().get("main").is_some());
            assert_eq!(
                crate::remote::sent(tab, cx)["actions"],
                serde_json::json!(["run"])
            );
            tab.control_revision()
        });
        send.try_send(Output::SignIn(online_as("alt"))).unwrap();
        assert!(exit.send(Err(anyhow::anyhow!("Renderer failed"))).is_ok());
        cx.run_until_parked();
        tab.read_with(cx, |tab, cx| {
            let summary = tab.summary(cx);
            assert_eq!(summary.login, Login::Broken("Renderer failed".into()));
            assert!(summary.place.is_none() && summary.character.is_none());
            assert!(!tab.online() && !tab.can_run() && !tab.signed_out());
            assert!(!summary.script.can_run && !summary.script.can_stop);
            assert_eq!(tab.glance(Instant::now(), cx).status, MemberStatus::Failed);
            assert_eq!(tab.account_id(), Some(account("main").id()));
            assert!(tab.seat.viewer().get("main").is_none());
            assert!(tab.seat.viewer().get("alt").is_none());
            let row = crate::remote::sent(tab, cx);
            assert_eq!(row["login"], "broken");
            assert!(row.get("actions").is_none());
            assert!(tab.control_revision() > revision);
        });
        assert!(send.is_closed());
        run(&client, &account("main"), Path::new("hunt.ts"), true, cx);
        assert!(listed(&client, &account("main"), cx).is_empty());
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[gpui::test]
    fn player_failure_rejects_buffered_presence_and_stats_before_exit(
        cx: &mut gpui::TestAppContext,
    ) {
        use crate::domain::world::{Arrival, Location};
        use crate::ruffle::{Output, stats::Report};

        let (client, cx, folder) = launching("player-failure-outputs", cx);
        let tab = opened_by_hand(&client, cx);
        let (exit, send, sample) = player_channels(&tab, cx);
        send.try_send(Output::SignIn(online_as("main"))).unwrap();
        cx.run_until_parked();
        let crate::automation::sign_in::Status::Online { player, .. } = online_as("alt") else {
            unreachable!()
        };
        send.try_send(Output::Location(Some(Arrival {
            location: Location {
                map: "battleon".into(),
                room: None,
                house: None,
                cell: "Enter".into(),
                pad: "Spawn".into(),
            },
            identity: Some(player),
            joined: true,
        })))
        .unwrap();
        sample.send(Some(Report::sample())).unwrap();
        tab.update(cx, |tab, cx| {
            tab.player_failed("Renderer failed".into(), cx)
        });
        cx.run_until_parked();
        tab.read_with(cx, |tab, _| {
            assert!(tab.seat.viewer().get("alt").is_none());
            assert!(tab.seat.viewer().get("main").is_none());
            assert!(tab.bar.location().is_none());
            assert!(tab.stats.is_none());
        });
        assert!(exit.send(Err(anyhow::anyhow!("Renderer failed"))).is_ok());
        cx.run_until_parked();
        tab.read_with(cx, |tab, _| assert!(tab.bar.identity().is_none()));
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[gpui::test]
    fn player_failure_before_initial_sign_in_keeps_the_account_and_its_queue(
        cx: &mut gpui::TestAppContext,
    ) {
        let (client, cx, folder) = launching("failed-initial-sign-in", cx);
        let tab = opened_by_hand(&client, cx);
        let (session, player) = crate::ruffle::Runtime::observed();
        let main = account("main");
        let hunt = folder.join("hunt.ts");
        let mut queue = Queue::default();
        queue.enqueue_request(JobRequest {
            claim: None,
            script: hunt.clone(),
            values: kills(3).into(),
            replace: false,
        });
        tab.update(cx, |tab, cx| {
            tab.session = session;
            tab.session.exit.fail("Renderer failed");
            tab.sign_in(&main, queue, cx);
        });
        tab.read_with(cx, |tab, cx| {
            assert_eq!(tab.account_id(), Some(main.id()));
            assert!(matches!(
                tab.summary(cx).login,
                crate::tabs::presence::Login::Broken(_)
            ));
            assert!(!tab.script.status().playing);
            assert_eq!(tab.script.status().waiting, 1);
        });
        assert_eq!(listed(&client, &main, cx), [(hunt, Some(kills(3)))]);
        assert!(
            !player
                .try_iter()
                .any(|msg| matches!(msg, crate::ruffle::Msg::SignIn { .. }))
        );
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[gpui::test]
    fn cmd_shift_t_reopens_the_last_account_without_its_scripts(cx: &mut gpui::TestAppContext) {
        let (client, cx, folder) = launching("reopen-tab", cx);
        cx.update(|_, cx| bind_keys(cx));
        let main = account("main");
        let hunt = folder.join("hunt.ts");
        run(&client, &main, &hunt, false, cx);
        take_turn(&client, cx);
        assert_eq!(listed(&client, &main, cx), [(hunt, Some(Values::new()))]);

        cx.simulate_keystrokes("cmd-w cmd-t cmd-w");
        assert!(client.read_with(cx, |client, _| client.views().is_empty()));
        cx.simulate_keystrokes("cmd-shift-t");
        take_turn(&client, cx);
        let reopened = client.read_with(cx, |client, cx| client.active_view(cx).unwrap().0);
        reopened.update(cx, |tab, cx| tab.signed_in(online_as("main"), cx));
        assert!(listed(&client, &main, cx).is_empty());
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[gpui::test]
    fn cmd_shift_t_follows_close_order_even_when_the_first_tab_stops_last(
        cx: &mut gpui::TestAppContext,
    ) {
        let (client, cx, folder) = launching("reopen-order", cx);
        cx.update(|_, cx| bind_keys(cx));
        let first = opened_by_hand(&client, cx);
        first.update(cx, |tab, cx| {
            tab.adopt(&account("main"), Queue::default(), cx);
            tab.signed_in(online_as("main"), cx);
        });
        let alt = account("alt");
        signed_out_tab(&client, &alt, cx);
        cx.update(|window, cx| {
            client.update(cx, |client, cx| {
                client.close_account(&account("main").id(), window, cx);
                client.close_account(&alt.id(), window, cx);
            });
        });
        assert!(first.read_with(cx, |tab, _| tab.closing()));
        first.update(cx, |tab, cx| {
            tab.player_failed("Renderer failed".into(), cx)
        });
        cx.run_until_parked();
        assert!(client.read_with(cx, |client, _| client.views().is_empty()));

        cx.simulate_keystrokes("cmd-t cmd-shift-t");
        take_turn(&client, cx);
        let active = client.read_with(cx, |client, cx| client.active_view(cx).unwrap().0);
        assert_eq!(
            active.read_with(cx, |tab, _| tab.account_id()),
            Some(alt.id())
        );
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[gpui::test]
    async fn cmd_shift_t_skips_an_account_launching_in_another_window(
        cx: &mut gpui::TestAppContext,
    ) {
        let mut app = cx.clone();
        let (client, cx, folder) = launching("reopen-elsewhere", cx);
        app.update(|cx| {
            bind_keys(cx);
            init(
                folder.clone(),
                folder.join("accounts.json"),
                reqwest::header::HeaderValue::from_static("test"),
                Armies::new(folder.join("armies")),
                cx,
            );
        });
        let main = account("main");
        signed_out_tab(&client, &main, cx);
        cx.update(|window, cx| {
            client.update(cx, |client, cx| {
                client.close_account(&main.id(), window, cx)
            });
        });
        assert!(client.read_with(cx, |client, _| client.views().is_empty()));
        let other = app
            .update(|cx| open(daily(), false, Attention::Background, cx))
            .await
            .unwrap();
        other
            .update(&mut app, |other, window, cx| {
                other.pacing = Some(Task::ready(()));
                other.launch(&main, Attention::Background, window, cx);
            })
            .unwrap();
        cx.simulate_keystrokes("cmd-shift-t");
        assert!(!client.read_with(cx, |client, cx| client.holds(&main.id(), cx)));
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[gpui::test]
    fn closing_a_tab_cannot_cancel_a_new_run_for_the_same_account(cx: &mut gpui::TestAppContext) {
        let (client, cx, folder) = launching("run-during-close", cx);
        let main = account("main");
        let old = opened_by_hand(&client, cx);
        old.update(cx, |tab, cx| {
            tab.adopt(&main, Queue::default(), cx);
            tab.signed_in(online_as("main"), cx);
        });
        cx.update(|window, cx| {
            client.update(cx, |client, cx| {
                client.close_account(&main.id(), window, cx);
                assert!(!presences_across(&[client], [main.id()], cx)[&main.id()].opened());
                client.launch(&main, Attention::Background, window, cx);
                assert!(client.waiting(&main.id()).is_some());
            })
        });
        assert!(old.read_with(cx, |tab, _| tab.player_running()));

        let hunt = folder.join("hunt.ts");
        run(&client, &main, &hunt, false, cx);
        old.update(cx, |tab, cx| {
            tab.player_failed("Renderer failed".into(), cx)
        });
        cx.run_until_parked();
        assert!(!old.read_with(cx, |tab, _| tab.player_running()));
        take_turn(&client, cx);
        assert_eq!(listed(&client, &main, cx), [(hunt, Some(Values::new()))]);
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[gpui::test]
    fn player_failure_during_a_paced_login_cancels_the_retry(cx: &mut gpui::TestAppContext) {
        use crate::automation::sign_in::Status;
        let (client, cx, folder) = launching("player-failure-login", cx);
        let tab = opened_by_hand(&client, cx);
        let main = account("main");
        tab.update(cx, |tab, cx| {
            tab.adopt(&main, Queue::default(), cx);
            tab.signed_in(Status::Offline, cx);
        });
        run(&client, &main, Path::new("hunt.ts"), false, cx);
        assert!(client.read_with(cx, |client, _| client.waiting(&main.id()).is_some()));
        let (exit, _, _) = player_channels(&tab, cx);
        drop(exit);
        cx.run_until_parked();
        assert!(client.read_with(cx, |client, _| client.waiting(&main.id()).is_none()));
        tab.read_with(cx, |tab, cx| {
            assert!(matches!(
                tab.summary(cx).login,
                crate::tabs::presence::Login::Broken(_)
            ));
            assert!(!tab.script.status().playing);
            assert!(crate::remote::sent(tab, cx).get("actions").is_none());
        });
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[gpui::test]
    fn player_failure_distinguishes_panics_from_shutdown(cx: &mut gpui::TestAppContext) {
        use crate::tabs::presence::Login;
        let (client, cx, folder) = launching("player-failure-panic", cx);
        let stopped = opened_by_hand(&client, cx);
        let (exit, _, _) = player_channels(&stopped, cx);
        let before = stopped.read_with(cx, |tab, cx| tab.summary(cx));
        assert!(exit.send(Ok(crate::ruffle::Shutdown)).is_ok());

        let crashed = opened_by_hand(&client, cx);
        let (exit, _, _) = player_channels(&crashed, cx);
        let worker = std::thread::spawn(move || {
            let _exit = exit;
            panic!("player panic");
        });
        assert!(worker.join().is_err());
        cx.run_until_parked();
        assert_eq!(stopped.read_with(cx, |tab, cx| tab.summary(cx)), before);
        assert!(matches!(
            crashed.read_with(cx, |tab, cx| tab.summary(cx).login),
            Login::Broken(_)
        ));
        std::fs::remove_dir_all(folder).unwrap();
    }

    fn break_accounts(folder: &Path) {
        std::fs::write(folder.join("accounts.json"), "{").unwrap();
    }

    fn read_for_turn(client: &Entity<Client>, cx: &mut gpui::VisualTestContext) {
        use crate::accounts::READS;

        let before = READS.get();
        cx.update(|window, cx| client.update(cx, |client, cx| client.take_turn(window, cx)));
        while READS.get() == before {
            assert!(cx.executor().tick());
        }
    }

    #[gpui::test]
    fn a_paced_login_uses_the_latest_edit_even_when_the_file_changes_during_the_read(
        cx: &mut gpui::TestAppContext,
    ) {
        let (client, cx, folder) = launching("login-edited", cx);
        let alt = account("alt");
        let tab = signed_out_tab(&client, &alt, cx);
        let (player, received) = crate::ruffle::Runtime::observed();
        tab.update(cx, |tab, _| tab.session = player);
        let script = folder.join("hunt.ts");
        run(&client, &account("main"), &script, false, cx);
        run(&client, &alt, &script, false, cx);
        take_turn(&client, cx);

        let path = folder.join("accounts.json");
        let mut saved = Accounts::open(path.clone()).unwrap();
        let mut draft = crate::accounts::Draft::of(&alt);
        draft.password = "updated".into();
        draft.server = Some("Twig".into());
        saved.save(Some(&alt.id()), draft).unwrap();
        let updated = std::fs::read(&path).unwrap();
        break_accounts(&folder);
        let before = crate::accounts::READS.get();
        read_for_turn(&client, cx);
        std::fs::write(&path, updated).unwrap();
        cx.run_until_parked();
        assert_eq!(crate::accounts::READS.get() - before, 2);

        let (credentials, server) = received
            .try_iter()
            .find_map(|message| match message {
                crate::ruffle::Msg::SignIn {
                    credentials,
                    server,
                } => Some((credentials, server)),
                _ => None,
            })
            .unwrap();
        assert_eq!(credentials.username, "alt");
        assert_eq!(credentials.password, "updated");
        assert_eq!(server.as_deref(), Some("Twig"));
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[gpui::test]
    fn a_paced_login_skips_removed_accounts_and_recovers_after_a_bad_file(
        cx: &mut gpui::TestAppContext,
    ) {
        let (client, cx, folder) = launching("login-removed", cx);
        let path = folder.join("accounts.json");
        let mut saved = Accounts::open(path.clone()).unwrap();
        let removed = saved
            .save(None, crate::accounts::Draft::of(&account("removed")))
            .unwrap();
        let last = account("last");
        saved.save(None, crate::accounts::Draft::of(&last)).unwrap();
        let script = folder.join("hunt.ts");
        for name in ["main", "removed", "alt", "last"] {
            run(&client, &account(name), &script, false, cx);
        }
        take_turn(&client, cx);

        saved.remove(&removed).unwrap();
        take_turn(&client, cx);
        assert!(!client.read_with(cx, |client, cx| client.holds(&removed, cx)));

        let valid = std::fs::read(&path).unwrap();
        break_accounts(&folder);
        take_turn(&client, cx);
        let alt = AccountId::of("alt");
        assert!(!client.read_with(cx, |client, cx| client.holds(&alt, cx)));
        assert!(cx.update(|_, cx| unopened(&alt, cx)).is_some());

        std::fs::write(&path, valid).unwrap();
        take_turn(&client, cx);
        assert_eq!(listed(&client, &last, cx), [(script, Some(Values::new()))]);
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[gpui::test]
    fn a_paced_login_can_be_stopped_while_the_accounts_load(cx: &mut gpui::TestAppContext) {
        let (client, cx, folder) = launching("login-cancelled", cx);
        let main = account("main");
        run(&client, &main, &folder.join("hunt.ts"), false, cx);
        read_for_turn(&client, cx);
        client.update(cx, |client, cx| {
            assert!(client.waiting(&main.id()).is_some());
            client.stop_script(&main.id(), cx);
        });
        cx.run_until_parked();
        assert!(!client.read_with(cx, |client, cx| client.holds(&main.id(), cx)));
        std::fs::remove_dir_all(folder).unwrap();
    }

    fn login_of(
        tab: &Entity<RuffleView>,
        cx: &mut gpui::VisualTestContext,
    ) -> crate::tabs::presence::Login {
        tab.read_with(cx, |tab, cx| tab.summary(cx).login)
    }

    #[gpui::test]
    fn a_tab_that_cannot_be_logged_in_says_why_and_leaves_no_error_behind(
        cx: &mut gpui::TestAppContext,
    ) {
        use crate::tabs::presence::Login;

        let (client, cx, folder) = launching("login-error", cx);
        let main = account("main");
        let tab = signed_out_tab(&client, &main, cx);
        break_accounts(&folder);

        cx.update(|window, cx| {
            client.update(cx, |client, cx| {
                client.launch(&main, Attention::Background, window, cx);
            })
        });
        take_turn(&client, cx);

        let Login::Failed(error) = login_of(&tab, cx) else {
            panic!("the tab shows {:?}", login_of(&tab, cx));
        };
        assert!(error.contains("accounts.json isn't valid"), "{error}");
        assert_eq!(cx.update(|_, cx| unopened(&main.id(), cx)), None);
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[gpui::test]
    fn an_error_opening_an_account_lasts_until_it_is_asked_for_again_or_a_tab_holds_it(
        cx: &mut gpui::TestAppContext,
    ) {
        let (client, cx, folder) = launching("open-error", cx);
        let main = account("main");
        let valid = std::fs::read(folder.join("accounts.json")).unwrap();
        let fail_to_open = |cx: &mut gpui::VisualTestContext| {
            break_accounts(&folder);
            cx.update(|window, cx| {
                client.update(cx, |client, cx| {
                    client.launch(&main, Attention::Background, window, cx);
                })
            });
            take_turn(&client, cx);
            std::fs::write(folder.join("accounts.json"), &valid).unwrap();
            let error = cx.update(|_, cx| unopened(&main.id(), cx));
            assert!(error.is_some_and(|error| error.contains("accounts.json isn't valid")));
        };
        let error = |cx: &mut gpui::VisualTestContext| cx.update(|_, cx| unopened(&main.id(), cx));

        fail_to_open(cx);
        cx.update(|window, cx| {
            client.update(cx, |client, cx| {
                client.launch(&main, Attention::Background, window, cx);
            })
        });
        assert_eq!(error(cx), None, "asked for again");
        cx.update(|_, cx| client.update(cx, |client, cx| client.stop_script(&main.id(), cx)));

        fail_to_open(cx);
        let other = cx.update(|_, cx| Client::empty_for_tests(&folder, cx));
        cx.update(|window, cx| {
            other.update(cx, |other, cx| {
                other.pacing = Some(Task::ready(()));
                other.launch(&main, Attention::Background, window, cx);
            })
        });
        assert_eq!(error(cx), None, "asked for in another window");
        cx.update(|_, cx| other.update(cx, |other, cx| other.stop_script(&main.id(), cx)));

        fail_to_open(cx);
        let tab = cx.update(|window, cx| cx.new(|cx| RuffleView::detached(window, cx)));
        cx.update(|_, cx| {
            client.update(cx, |client, cx| {
                client.sessions.push(session(tab.clone()));
                client.link(&tab, "main", cx);
            })
        });
        assert_eq!(
            tab.read_with(cx, |tab, _| tab.account_id()),
            Some(main.id())
        );
        assert_eq!(error(cx), None, "a tab holds the account");
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[gpui::test]
    fn closing_a_tab_before_its_start_began_leaves_what_the_manager_showed(
        cx: &mut gpui::TestAppContext,
    ) {
        use crate::{automation::sign_in::Status, domain::player::Identity, scripting};

        let (client, cx) = client_window(cx);
        let folder = std::env::temp_dir().join(format!("mira-unbegun-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let hunt = folder.join("hunt.ts");
        let kills = r#"export const inputs = { kills: { type: "number", label: "Kills" } };"#;
        std::fs::write(&hunt, kills).unwrap();
        cx.update(|_, cx| {
            account_settings::init(folder.join("characters"), cx);
            script_inputs::init(folder.join("inputs.json"), cx);
        });
        let main = Account {
            name: "main".into(),
            username: "main".into(),
            password: "hunter2".into(),
            server: None,
        };
        let open = |cx: &mut gpui::VisualTestContext| {
            let tab = cx.update(|window, cx| cx.new(|cx| RuffleView::detached(window, cx)));
            let player = Identity {
                name: "main".into(),
                guild: None,
                level: Some(100),
                class: None,
            };
            tab.update(cx, |tab, cx| {
                tab.adopt(&main, Queue::default(), cx);
                let server = None;
                tab.signed_in(Status::Online { server, player }, cx);
            });
            tab
        };
        let close = |tab: Entity<RuffleView>, cx: &mut gpui::VisualTestContext| {
            cx.update(|window, cx| {
                client.update(cx, |client, cx| {
                    client.ended.clear();
                    client.sessions.push(session(tab));
                    client.close_session(0, window, cx);
                    client.ended.get(&main.id()).cloned()
                })
            })
        };

        let tab = open(cx);
        tab.update(cx, |tab, cx| tab.load_script(hunt.clone(), true, cx));
        let checking = close(tab, cx);

        let tab = open(cx);
        tab.update(cx, |tab, cx| tab.load_script(hunt.clone(), true, cx));
        cx.run_until_parked();
        assert!(tab.read_with(cx, |tab, cx| tab.script.asking_inputs(cx)));
        let asking = close(tab, cx);

        let tab = open(cx);
        let earlier = tab.update(cx, |tab, cx| {
            let inputs = script_inputs::Supplied::Values(script_inputs::Values::new());
            let entry = hunt.clone();
            tab.automation
                .update_scripts(|scripts| scripts.safe_start_stop = true);
            tab.start_script(scripting::Launch { entry, inputs }, cx);
            tab.stop_script(cx);
            let earlier = tab.closed(cx);
            tab.request_start(cx);
            earlier
        });
        cx.run_until_parked();
        assert!(tab.read_with(cx, |tab, cx| tab.script.asking_inputs(cx)));
        let asking_again = close(tab, cx);

        assert_eq!(checking, None, "closed while it checked the inputs");
        assert_eq!(asking, None, "closed while it asked for the inputs");
        let stopped = earlier.as_ref().map(|script| &script.shown.phase);
        assert_eq!(stopped, Some(&ScriptPhase::Stopped));
        assert_eq!(asking_again, earlier, "closed while it asked again");
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[gpui::test]
    fn closing_a_tab_asks_first_exactly_while_a_run_is_live(cx: &mut gpui::TestAppContext) {
        use crate::{automation::sign_in::Status, domain::player::Identity, scripting};

        cx.executor().allow_parking();
        let (client, cx) = client_window(cx);
        let folder = std::env::temp_dir().join(format!("mira-close-asks-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let (kills, forever) = (folder.join("kills.ts"), folder.join("forever.ts"));
        let inputs = r#"export const inputs = { kills: { type: "number", label: "Kills" } };"#;
        std::fs::write(&kills, inputs).unwrap();
        let never = "import { Effect } from \"effect\";\nexport default function* () {\n  yield* Effect.never;\n}\n";
        std::fs::write(&forever, never).unwrap();
        cx.update(|_, cx| {
            account_settings::init(folder.join("characters"), cx);
            script_inputs::init(folder.join("inputs.json"), cx);
            crate::packages::init_against(String::new(), folder.clone(), folder.clone(), cx);
        });
        let open = |name: &str, cx: &mut gpui::VisualTestContext| {
            let tab = cx.update(|window, cx| cx.new(|cx| RuffleView::detached(window, cx)));
            let account = Account {
                name: name.into(),
                username: name.into(),
                password: "hunter2".into(),
                server: None,
            };
            let player = Identity {
                name: name.into(),
                guild: None,
                level: Some(100),
                class: None,
            };
            tab.update(cx, |tab, cx| {
                tab.adopt(&account, Queue::default(), cx);
                let server = None;
                tab.signed_in(Status::Online { server, player }, cx);
                tab.automation.update_scripts(|scripts| {
                    scripts.safe_start_stop = false;
                    scripts.restart_after_reconnect = true;
                });
            });
            tab
        };
        let settle = |cx: &mut gpui::VisualTestContext, done: &dyn Fn(&App) -> bool| {
            for _ in 0..1000 {
                cx.run_until_parked();
                if cx.update(|_, cx| done(cx)) {
                    return;
                }
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            panic!("the tab never settled");
        };
        let asks = |tab: &Entity<RuffleView>, cx: &mut gpui::VisualTestContext| {
            let tab = tab.clone();
            cx.update(|window, cx| {
                client.update(cx, |client, cx| {
                    client.closing = None;
                    client.sessions.clear();
                    let idle = cx.new(|cx| RuffleView::detached(window, cx));
                    client.sessions.push(session(idle));
                    client.sessions.push(session(tab));
                    client.active = 0;
                    client.request_close(1, window, cx);
                    client.closing.as_ref().is_some_and(|closing| closing.open)
                })
            })
        };
        let launch = |entry: &PathBuf| scripting::Launch {
            entry: entry.clone(),
            inputs: script_inputs::Supplied::Values(script_inputs::Values::new()),
        };

        let asking = open("asking", cx);
        asking.update(cx, |tab, cx| tab.load_script(kills.clone(), true, cx));
        settle(cx, &|cx| asking.read(cx).script.asking_inputs(cx));
        assert!(!asks(&asking, cx), "a start that has not launched");

        let running = open("running", cx);
        running.update(cx, |tab, cx| tab.start_script(launch(&forever), cx));
        settle(cx, &|cx| running.read(cx).watched_run().is_some());
        assert!(asks(&running, cx), "a run");

        let stopping = open("stopping", cx);
        stopping.update(cx, |tab, cx| tab.start_script(launch(&forever), cx));
        settle(cx, &|cx| stopping.read(cx).watched_run().is_some());
        stopping.update(cx, |tab, cx| tab.stop_script(cx));
        assert!(asks(&stopping, cx), "a run that was told to stop");

        let held = open("held", cx);
        held.update(cx, |tab, cx| tab.start_script(launch(&forever), cx));
        settle(cx, &|cx| held.read(cx).watched_run().is_some());
        held.update(cx, |tab, cx| tab.signed_in(Status::Offline, cx));
        settle(cx, &|cx| {
            let lines = held.read(cx).script_log().read(cx).page(None).lines;
            lines
                .iter()
                .any(|line| line.text.contains("restarts after reconnecting"))
        });
        assert!(!asks(&held, cx), "a script waiting to restart");

        for tab in [running, stopping, held] {
            tab.update(cx, |tab, cx| tab.stop_script(cx));
        }
        cx.run_until_parked();
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[gpui::test]
    async fn cmd_w_closes_an_empty_client(cx: &mut gpui::TestAppContext) {
        let folder = std::env::temp_dir().join(format!("mira-finished-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        cx.update(|cx| {
            mira_ui::init(cx);
            bind_keys(cx);
            crate::settings::init(folder.join("settings.json"), cx);
            init(
                folder.clone(),
                folder.join("accounts.json"),
                reqwest::header::HeaderValue::from_static("test"),
                Armies::new(folder.join("armies")),
                cx,
            );
        });
        let window = cx
            .update(|cx| open(daily(), false, Attention::Front, cx))
            .await
            .unwrap();
        cx.simulate_keystrokes(window.into(), "cmd-w");
        assert!(!cx.windows().contains(&window.into()));
        assert!(cx.update(|cx| clients(cx).is_empty()));
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[gpui::test]
    async fn tab_layout_changes_refresh_client_windows_without_notifying_observers_or_other_windows(
        cx: &mut gpui::TestAppContext,
    ) {
        struct Unrelated(Rc<std::cell::Cell<usize>>);
        impl Render for Unrelated {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                self.0.set(self.0.get() + 1);
                div()
            }
        }

        let folder = crate::test_support::scratch("client-tab-layout-refresh");
        cx.update(|cx| {
            mira_ui::init(cx);
            bind_keys(cx);
            settings::load(folder.join("settings.json"), crate::settings_changed, cx);
            init(
                folder.clone(),
                folder.join("accounts.json"),
                reqwest::header::HeaderValue::from_static("test"),
                Armies::new(folder.join("armies")),
                cx,
            );
        });
        let first = cx
            .update(|cx| open(Home::Shared, false, Attention::Front, cx))
            .await
            .unwrap();
        let second = cx
            .update(|cx| open(daily(), false, Attention::Front, cx))
            .await
            .unwrap();
        let unrelated_renders = Rc::new(std::cell::Cell::new(0));
        cx.add_window(|_, _| Unrelated(unrelated_renders.clone()));
        let notifications = Rc::new(std::cell::Cell::new(0));
        let _subscriptions: Vec<_> = cx.update(|cx| {
            clients(cx)
                .into_iter()
                .map(|client| {
                    let notified = notifications.clone();
                    cx.observe(&client, move |_, _| notified.set(notified.get() + 1))
                })
                .collect()
        });
        let renders = |cx: &mut gpui::TestAppContext| {
            [first, second].map(|window| cx.update(|cx| window.root(cx).unwrap().read(cx).renders))
        };
        cx.run_until_parked();
        let unrelated_before = unrelated_renders.get();
        let before = renders(cx);

        cx.update(|cx| {
            settings::set_tab_rows(TabRows::default().without_activity(), cx);
        });
        cx.run_until_parked();
        let after_rows = renders(cx);
        assert_eq!(notifications.get(), 0);
        assert_eq!(unrelated_renders.get(), unrelated_before);
        assert!(after_rows[0] > before[0] && after_rows[1] > before[1]);

        cx.update(|cx| {
            settings::set_tab_height(TabHeight::Same, cx);
        });
        cx.run_until_parked();
        let after_height = renders(cx);
        assert_eq!(notifications.get(), 0);
        assert_eq!(unrelated_renders.get(), unrelated_before);
        assert!(after_height[0] > after_rows[0] && after_height[1] > after_rows[1]);

        cx.update(settings::reset_tab_layout);
        cx.run_until_parked();
        let after_reset = renders(cx);
        assert_eq!(notifications.get(), 0);
        assert_eq!(unrelated_renders.get(), unrelated_before);
        assert!(after_reset[0] > after_height[0] && after_reset[1] > after_height[1]);

        std::fs::remove_dir_all(folder).unwrap();
    }

    #[gpui::test]
    async fn a_setup_renamed_while_its_window_opens_names_that_window(
        cx: &mut gpui::TestAppContext,
    ) {
        let folder = std::env::temp_dir().join(format!("mira-rename-open-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        cx.update(|cx| {
            mira_ui::init(cx);
            crate::settings::init(folder.join("settings.json"), cx);
            init(
                folder.clone(),
                folder.join("accounts.json"),
                reqwest::header::HeaderValue::from_static("test"),
                Armies::new(folder.join("armies")),
                cx,
            );
        });
        let opening = cx.update(|cx| {
            let opening = open(daily(), false, Attention::Front, cx);
            rename_setup(SetupId::numbered(1), "Bosses", cx);
            opening
        });
        let window = opening.await.unwrap();
        let named: Vec<_> = cx.update(|cx| {
            live(cx)
                .map(|(game, _)| (game.handle, game.home.title()))
                .collect()
        });
        assert_eq!(named, [(window, "Bosses".into())]);
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[gpui::test]
    async fn the_sidebar_shortcut_works_after_it_hides_the_open_tab_menu(
        cx: &mut gpui::TestAppContext,
    ) {
        let folder = std::env::temp_dir().join(format!("mira-tab-menu-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        cx.update(|cx| {
            mira_ui::init(cx);
            bind_keys(cx);
            crate::settings::init(folder.join("settings.json"), cx);
            crate::shortcuts::apply(cx);
            crate::settings::set_sidebar(false, cx);
            init(
                folder.clone(),
                folder.join("accounts.json"),
                reqwest::header::HeaderValue::from_static("test"),
                Armies::new(folder.join("armies")),
                cx,
            );
        });
        let window = cx
            .update(|cx| open(daily(), false, Attention::Front, cx))
            .await
            .unwrap();
        let cx = &mut gpui::VisualTestContext::from_window(window.into(), cx);
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
        let trigger = point(
            TRAFFIC_LIGHTS_WIDTH + CONTROL_SM * 1.5 + px(2.0),
            cx.update(|_, cx| cx.theme().layout.chrome) / 2.0,
        );
        cx.simulate_click(trigger, Modifiers::none());
        assert!(cx.debug_bounds("menu-panel").is_some());
        let sidebar = |cx: &mut gpui::VisualTestContext| {
            window
                .read_with(cx, |client, _| client.sidebar == Sidebar::Full)
                .unwrap()
        };
        for open in [true, false] {
            cx.simulate_keystrokes("ctrl-cmd-s");
            cx.run_until_parked();
            assert_eq!(sidebar(cx), open);
        }
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[gpui::test]
    async fn tools_open_for_an_open_client_and_never_open_one(cx: &mut gpui::TestAppContext) {
        use crate::ruffle_view::{LoadScript, OpenTool, Tool, init_tools};
        let folder = std::env::temp_dir().join(format!("mira-tools-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        cx.update(|cx| {
            mira_ui::init(cx);
            crate::settings::init(folder.join("settings.json"), cx);
            init(
                folder.clone(),
                folder.join("accounts.json"),
                reqwest::header::HeaderValue::from_static("test"),
                Armies::new(folder.join("armies")),
                cx,
            );
            init_tools(folder.join("scripts"), folder.join("types"), cx);
        });
        for tool in Tool::ALL {
            cx.update(|cx| cx.dispatch_action(&OpenTool(tool)));
            cx.run_until_parked();
            assert!(cx.windows().is_empty(), "{tool:?} opened a window");
        }
        cx.update(|cx| cx.dispatch_action(&LoadScript));
        cx.run_until_parked();
        assert!(cx.windows().is_empty(), "Load script opened a window");
        let client = cx
            .update(|cx| open(daily(), false, Attention::Front, cx))
            .await
            .unwrap();
        cx.update(|cx| cx.dispatch_action(&LoadScript));
        cx.run_until_parked();
        assert_eq!(cx.windows(), [client.into()], "Load script opened a window");
        cx.update(|cx| cx.dispatch_action(&OpenTool(Tool::Packets)));
        cx.run_until_parked();
        assert_eq!(cx.windows().len(), 2);
        assert!(cx.windows().contains(&client.into()));
        std::fs::remove_dir_all(folder).unwrap();
    }

    fn init_tool_windows(cx: &mut gpui::TestAppContext) -> PathBuf {
        use crate::ruffle_view::init_tools;
        let folder = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(
            folder.join("settings.json"),
            r#"{"shortcuts":{"scripts":"ctrl-alt-s","environment":"ctrl-alt-e","loaderGrabber":"ctrl-alt-l","packets":"ctrl-alt-p"}}"#,
        )
        .unwrap();
        cx.update(|cx| {
            mira_ui::init(cx);
            crate::settings::init(folder.join("settings.json"), cx);
            crate::shortcuts::apply(cx);
            crate::packages::init(
                folder.join("packages"),
                folder.join("skua"),
                folder.join("github-token"),
                crate::script_inputs::PACKAGE_HOOKS,
                cx,
            );
            crate::script_inputs::init(folder.join("inputs.json"), cx);
            init(
                folder.clone(),
                folder.join("accounts.json"),
                reqwest::header::HeaderValue::from_static("test"),
                Armies::new(folder.join("armies")),
                cx,
            );
            init_tools(folder.join("scripts"), folder.join("types"), cx);
        });
        folder
    }

    #[gpui::test]
    async fn dotnet_retry_stays_in_the_client_after_scripts_reads_it(
        cx: &mut gpui::TestAppContext,
    ) {
        use crate::packages::dotnet::RuntimeState;
        use crate::ruffle_view::{dotnet::test_runtime, scripts::ScriptsWindow};
        let folder = init_tool_windows(cx);
        let progress = cx.update(|cx| {
            cx.set_reduce_motion(true);
            test_runtime(RuntimeState::Idle, cx)
        });
        let client = cx
            .update(|cx| open(daily(), false, Attention::Front, cx))
            .await
            .unwrap();
        let mut owner = gpui::VisualTestContext::from_window(client.into(), cx);
        owner.simulate_accessibility_activation();
        owner.simulate_keystrokes("ctrl-alt-s");
        cx.run_until_parked();
        let scripts = cx.update(|cx| crate::single_window::shown::<ScriptsWindow>(cx).unwrap());
        owner.update(|window, _| window.activate_window());
        cx.run_until_parked();
        scripts.update(cx, |_, window, _| window.refresh()).unwrap();
        cx.run_until_parked();

        progress.send_replace(RuntimeState::Failed("Offline".into()));
        cx.run_until_parked();
        let screen = |cx: &mut gpui::VisualTestContext| {
            cx.update(|window, _| window.debug_a11y_tree_json())
                .unwrap()
        };
        assert!(screen(&mut owner).contains("Retry"));
        owner.simulate_keystrokes("f6 escape");
        cx.run_until_parked();
        assert!(!screen(&mut owner).contains("Retry"));
        let mut scripts = gpui::VisualTestContext::from_window(scripts.into(), cx);
        scripts.update(|window, _| window.activate_window());
        scripts.simulate_accessibility_activation();
        assert!(screen(&mut scripts).contains("Retry"));
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[gpui::test]
    async fn each_tool_window_opens_from_its_saved_shortcut_and_closes_with_its_client(
        cx: &mut gpui::TestAppContext,
    ) {
        use crate::{
            ruffle_view::{
                environment::Environment, loader_grabber::LoaderGrabber, packets::Packets,
                scripts::ScriptsWindow,
            },
            single_window::shown,
        };
        let folder = init_tool_windows(cx);
        let client = cx
            .update(|cx| open(daily(), false, Attention::Front, cx))
            .await
            .unwrap();
        type Shows = fn(&App) -> bool;
        let tools: [(&str, Shows); 4] = [
            ("ctrl-alt-s", |cx| shown::<ScriptsWindow>(cx).is_some()),
            ("ctrl-alt-e", |cx| shown::<Environment>(cx).is_some()),
            ("ctrl-alt-l", |cx| shown::<LoaderGrabber>(cx).is_some()),
            ("ctrl-alt-p", |cx| shown::<Packets>(cx).is_some()),
        ];
        for (opened, (keys, shows)) in tools.into_iter().enumerate() {
            assert!(
                !cx.update(|cx| shows(cx)),
                "{keys} showed before it was pressed"
            );
            cx.simulate_keystrokes(client.into(), keys);
            cx.run_until_parked();
            assert_eq!(
                cx.windows().len(),
                opened + 2,
                "{keys} didn't open one window"
            );
            assert!(cx.update(|cx| shows(cx)), "{keys} opened another window");
        }
        client
            .update(cx, |_, window, _| window.remove_window())
            .unwrap();
        cx.run_until_parked();
        assert!(cx.windows().is_empty());
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[gpui::test]
    fn only_a_window_opened_in_front_appears_and_takes_focus(cx: &mut gpui::TestAppContext) {
        cx.update(mira_ui::init);
        let opened = |attention| {
            cx.update(|cx| {
                let options = window_options(&daily(), attention, cx);
                (options.show, options.focus)
            })
        };
        assert_eq!(opened(Attention::Front), (true, true));
        assert_eq!(opened(Attention::Background), (false, false));
    }

    #[gpui::test]
    fn a_status_fits_its_text_replaces_the_last_one_and_clears_itself(
        cx: &mut gpui::TestAppContext,
    ) {
        cx.update(|cx| cx.set_reduce_motion(true));
        let (client, cx) = client_window(cx);
        let show = |option: &str, on: bool, cx: &mut gpui::VisualTestContext| {
            client.update(cx, |client, cx| client.show_status(option, on, cx));
            cx.run_until_parked();
            cx.debug_bounds("hotkey-status")
                .map(|bounds| bounds.size.width)
        };
        let short = show("Anti-AFK", true, cx);
        cx.executor().advance_clock(STATUS_LINGER / 2);
        let long = show("Skip cutscenes", false, cx);
        assert!(short.is_some());
        assert!(long > short);
        assert_eq!(show("Skip cutscenes", true, cx), long);
        cx.executor().advance_clock(STATUS_LINGER * 3 / 4);
        cx.run_until_parked();
        assert!(cx.debug_bounds("hotkey-status").is_some());
        cx.executor().advance_clock(STATUS_LINGER / 2);
        cx.run_until_parked();
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
        assert!(cx.debug_bounds("hotkey-status").is_none());
    }

    #[test]
    fn snapshot_dotnet_download() {
        use crate::{
            packages::dotnet::RuntimeState,
            ruffle_view::dotnet::{Notice, test_runtime},
        };
        let folder = crate::test_support::scratch("client-dotnet");
        mira_ui::snapshot_with(
            "client-dotnet",
            size(px(920.), px(566.)),
            |window, cx| {
                crate::settings::init(folder.join("settings.json"), cx);
                test_runtime(
                    RuntimeState::Downloading {
                        received: 11_000_000,
                        total: 33_000_000,
                    },
                    cx,
                );
                let client = Client::empty_for_tests(&folder, cx);
                client.update(cx, |client, cx| {
                    client.dotnet = Notice::watch(window, cx, |client| &mut client.dotnet);
                });
                client
            },
            Notice::measure,
        );
    }

    #[test]
    fn snapshot_hotkey_status() {
        let folder = std::env::temp_dir().join("mira-hotkey-status-snapshot");
        std::fs::create_dir_all(&folder).unwrap();
        for path in mira_ui::snapshot(
            "hotkey-status",
            gpui::size(px(640.0), px(300.0)),
            move |_, cx| {
                crate::settings::init(folder.join("settings.json"), cx);
                let client = Client::empty_for_tests(&folder, cx);
                client.update(cx, |client, cx| {
                    client.show_status("Infinite range", true, cx)
                });
                cx.new(|_| Shown(client))
            },
        ) {
            assert!(path.exists(), "{} was not written", path.display());
        }
    }

    #[test]
    fn snapshot_close_running_scripts() {
        for (name, window) in [
            ("client-close-running-tab", false),
            ("client-close-window", true),
        ] {
            let folder = crate::test_support::scratch(name);
            for path in mira_ui::snapshot(name, gpui::size(px(920.0), px(568.0)), move |_, cx| {
                crate::settings::init(folder.join("settings.json"), cx);
                let client = Client::empty_for_tests(&folder, cx);
                client.update(cx, |client, cx| {
                    client.closing = Some(if window {
                        Closing::window(12)
                    } else {
                        Closing {
                            open: true,
                            target: CloseTarget::Tab {
                                view: cx.entity_id(),
                                title: "Close Player1?".into(),
                            },
                        }
                    });
                });
                cx.new(|_| Shown(client))
            }) {
                assert!(path.exists(), "{} was not written", path.display());
            }
        }
    }

    fn send(
        cx: &mut gpui::HeadlessAppContext,
        owner: gpui::AnyWindowHandle,
        events: impl IntoIterator<Item = gpui::PlatformInput>,
    ) {
        for event in events {
            cx.update_window(owner, |_, window, cx| {
                window.dispatch_event(event, cx);
                window.refresh();
            })
            .unwrap();
            cx.run_until_parked();
        }
    }

    fn press(button: MouseButton, x: f32, y: f32) -> gpui::PlatformInput {
        gpui::PlatformInput::MouseDown(MouseDownEvent {
            button,
            position: point(px(x), px(y)),
            click_count: 1,
            ..Default::default()
        })
    }

    fn lift(button: MouseButton, x: f32, y: f32) -> gpui::PlatformInput {
        gpui::PlatformInput::MouseUp(gpui::MouseUpEvent {
            button,
            position: point(px(x), px(y)),
            click_count: 1,
            ..Default::default()
        })
    }

    fn slide(held: Option<MouseButton>, x: f32, y: f32) -> gpui::PlatformInput {
        gpui::PlatformInput::MouseMove(gpui::MouseMoveEvent {
            position: point(px(x), px(y)),
            pressed_button: held,
            ..Default::default()
        })
    }

    fn customizing(folder: &Path, cx: &mut App) -> Entity<Shown> {
        crate::settings::init(folder.join("settings.json"), cx);
        settings::set_tab_rows(TabRows::default(), cx);
        settings::set_tab_height(TabHeight::default(), cx);
        let client = Client::empty_for_tests(folder, cx);
        client.update(cx, |client, _| {
            client.sidebar = Sidebar::Full;
            client.customizing = Some(Customizing {
                open: true,
                sample: 0,
            });
        });
        cx.new(|_| Shown(client))
    }

    const TABS_DIALOG: gpui::Size<Pixels> = gpui::size(px(860.0), px(480.0));
    const SERVER_CHIP: (f32, f32) = (262.0, 240.0);
    const THIRD_LINE_START: (f32, f32) = (250.0, 198.0);
    const SECOND_LINE_START: (f32, f32) = (250.0, 156.0);
    const STATUS_CHIP: (f32, f32) = (250.0, 114.0);
    const HIDDEN_LINE_START: (f32, f32) = (250.0, 240.0);

    #[test]
    fn right_clicking_the_sidebar_space_leads_to_the_tab_layout() {
        let folder = crate::test_support::scratch("client-customize-tabs");
        mira_ui::snapshot_with(
            "client-customize-tabs",
            TABS_DIALOG,
            |_, cx| {
                crate::settings::init(folder.join("settings.json"), cx);
                let client = Client::empty_for_tests(&folder, cx);
                client.update(cx, |client, _| client.sidebar = Sidebar::Full);
                cx.new(|_| Shown(client))
            },
            |cx, owner| {
                let (right, left) = (MouseButton::Right, MouseButton::Left);
                send(
                    cx,
                    owner,
                    [
                        press(right, 100.0, 300.0),
                        lift(right, 100.0, 300.0),
                        press(left, 130.0, 322.0),
                        lift(left, 130.0, 322.0),
                    ],
                );
                let open = cx
                    .update_window(owner, |shown, _, cx| {
                        let shown = shown.downcast::<Shown>().unwrap();
                        let client = shown.read(cx).0.read(cx);
                        client
                            .customizing
                            .as_ref()
                            .map(|customizing| customizing.open)
                    })
                    .unwrap();
                assert_eq!(open, Some(true));
            },
        );
    }

    #[test]
    fn dropping_a_fact_on_a_line_moves_it_there_in_the_sidebar_and_the_preview() {
        let folder = crate::test_support::scratch("client-customize-tabs-drop");
        let left = Some(MouseButton::Left);
        let (from, to) = (SERVER_CHIP, THIRD_LINE_START);
        mira_ui::snapshot_with(
            "client-customize-tabs-dragging",
            TABS_DIALOG,
            |_, cx| customizing(&folder, cx),
            |cx, owner| {
                cx.update_window(owner, |_, window, cx| {
                    cx.stop_active_drag(window);
                })
                .unwrap();
                send(
                    cx,
                    owner,
                    [
                        press(MouseButton::Left, from.0, from.1),
                        slide(left, from.0 + 5.0, from.1),
                        slide(left, to.0, to.1),
                    ],
                );
            },
        );
        mira_ui::snapshot_with(
            "client-customize-tabs-dropped",
            TABS_DIALOG,
            |_, cx| customizing(&folder, cx),
            |cx, owner| {
                send(
                    cx,
                    owner,
                    [
                        press(MouseButton::Left, from.0, from.1),
                        slide(left, from.0 + 5.0, from.1),
                        slide(left, to.0, to.1),
                        lift(MouseButton::Left, to.0, to.1),
                    ],
                );
                let rows = cx.update(|cx| settings::tab_rows(cx));
                assert_eq!(
                    rows.on(TabLine::Third).collect::<Vec<_>>(),
                    [TabFact::Server, TabFact::Activity]
                );
                assert_eq!(
                    rows.on(TabLine::Hidden).collect::<Vec<_>>(),
                    [TabFact::Queue]
                );
            },
        );
    }

    #[test]
    fn a_carried_fact_slides_the_others_aside_and_settles_where_it_lands() {
        use mira_ui::{FRAME, motion::TRAVEL};
        let left = Some(MouseButton::Left);
        let carry = || {
            [
                press(MouseButton::Left, SERVER_CHIP.0, SERVER_CHIP.1),
                slide(left, SERVER_CHIP.0 + 5.0, SERVER_CHIP.1),
                slide(left, SECOND_LINE_START.0, SECOND_LINE_START.1),
            ]
        };
        let at_rest = |folder: &Path, cx: &mut App| {
            cx.set_reduce_motion(true);
            customizing(folder, cx)
        };
        let animate = |cx: &mut gpui::HeadlessAppContext, owner: gpui::AnyWindowHandle| {
            cx.update(|cx| cx.set_reduce_motion(false));
            for wait in [Duration::ZERO, Duration::from_secs(1)] {
                cx.advance_clock(wait);
                cx.update_window(owner, |_, window, cx| window.simulate_next_frame(cx))
                    .unwrap();
                cx.run_until_parked();
            }
        };
        let eased = |name: &str, recording: &mira_ui::Recording| {
            let moving = recording.frames.iter().filter(|f| f.changed > 0).count();
            assert!(moving > 3, "{name} moved over {moving} frames");
            assert!(
                recording.settled_at() <= TRAVEL + FRAME,
                "{name} settled at {:?}",
                recording.settled_at()
            );
        };

        let folder = crate::test_support::scratch("client-customize-tabs-make-room");
        let making_room = mira_ui::record(
            "client-customize-tabs-make-room",
            TABS_DIALOG,
            TRAVEL * 2,
            |_, cx| at_rest(&folder, cx),
            |cx, owner| {
                animate(cx, owner);
                send(cx, owner, carry());
            },
        );
        eased("client-customize-tabs-make-room", &making_room);

        let folder = crate::test_support::scratch("client-customize-tabs-settle");
        let settling = mira_ui::record(
            "client-customize-tabs-settle",
            TABS_DIALOG,
            TRAVEL * 2,
            |_, cx| at_rest(&folder, cx),
            |cx, owner| {
                animate(cx, owner);
                send(cx, owner, carry());
                cx.advance_clock(TRAVEL);
                let (x, y) = (SECOND_LINE_START.0 + 6.0, SECOND_LINE_START.1 + 8.0);
                send(
                    cx,
                    owner,
                    [slide(left, x, y), lift(MouseButton::Left, x, y)],
                );
                let rows = cx.update(|cx| settings::tab_rows(cx));
                assert_eq!(
                    rows.on(TabLine::Second).collect::<Vec<_>>(),
                    [TabFact::Server, TabFact::Script, TabFact::Time]
                );
            },
        );
        eased("client-customize-tabs-settle", &settling);
    }

    #[test]
    fn snapshot_a_lane_wrapping_the_facts_its_row_has_no_room_for() {
        let folder = crate::test_support::scratch("client-customize-tabs-wrapped");
        let crowded = |status: TabLine| {
            TabFact::ALL
                .into_iter()
                .rev()
                .fold(TabRows::default(), |rows, fact| {
                    let line = match fact {
                        TabFact::Status => status,
                        _ => TabLine::Hidden,
                    };
                    rows.moved(fact, line, 0)
                })
        };
        let left = Some(MouseButton::Left);
        for (name, status, carry) in [
            ("client-customize-tabs-wrapped", TabLine::Hidden, None),
            (
                "client-customize-tabs-wrapping",
                TabLine::Name,
                Some((STATUS_CHIP, HIDDEN_LINE_START)),
            ),
        ] {
            mira_ui::snapshot_with(
                name,
                TABS_DIALOG,
                |_, cx| {
                    let shown = customizing(&folder, cx);
                    settings::set_tab_rows(crowded(status), cx);
                    shown
                },
                |cx, owner| {
                    cx.update_window(owner, |_, window, cx| cx.stop_active_drag(window))
                        .unwrap();
                    let Some((from, to)) = carry else {
                        return;
                    };
                    send(
                        cx,
                        owner,
                        [
                            press(MouseButton::Left, from.0, from.1),
                            slide(left, from.0 + 5.0, from.1),
                            slide(left, to.0, to.1),
                            slide(left, to.0 + 1.0, to.1),
                        ],
                    );
                },
            );
        }
    }

    #[test]
    fn a_preview_row_answers_the_pointer_like_a_sidebar_row() {
        let folder = crate::test_support::scratch("client-customize-tabs-hover");
        mira_ui::snapshot_with(
            "client-customize-tabs-hover",
            TABS_DIALOG,
            |_, cx| customizing(&folder, cx),
            |cx, owner| {
                let (x, y) = (600.0, 240.0);
                send(
                    cx,
                    owner,
                    [
                        slide(None, x, y),
                        slide(None, x + 1.0, y),
                        press(MouseButton::Left, x, y),
                        lift(MouseButton::Left, x, y),
                    ],
                );
                let sample = cx
                    .update_window(owner, |shown, _, cx| {
                        let shown = shown.downcast::<Shown>().unwrap();
                        let client = shown.read(cx).0.read(cx);
                        client
                            .customizing
                            .as_ref()
                            .map(|customizing| customizing.sample)
                    })
                    .unwrap();
                assert_eq!(sample, Some(2), "a click shows the row as the current tab");
            },
        );
    }

    #[test]
    fn snapshot_replace_running_script() {
        let folder = std::env::temp_dir().join("mira-replace-script-snapshot");
        std::fs::create_dir_all(&folder).unwrap();
        for path in mira_ui::snapshot(
            "client-replace-running-script",
            gpui::size(px(720.0), px(420.0)),
            move |_, cx| {
                crate::settings::init(folder.join("settings.json"), cx);
                let client = Client::empty_for_tests(&folder, cx);
                client.update(cx, |client, cx| {
                    client.replacing = Some(Replacing {
                        open: true,
                        view: cx.entity_id(),
                        running: Some("hunt.ts".into()),
                        queue: true,
                    });
                });
                cx.new(|_| Shown(client))
            },
        ) {
            assert!(path.exists(), "{} was not written", path.display());
        }
    }

    #[gpui::test]
    fn the_sidebar_offers_an_update_found_after_it_rendered(cx: &mut gpui::TestAppContext) {
        let (client, cx) = client_window(cx);
        client.update(cx, |client, cx| {
            client.sidebar = Sidebar::Full;
            cx.notify();
        });
        cx.run_until_parked();
        assert!(cx.debug_bounds("bar-update").is_none());
        cx.update(|_, cx| {
            cx.set_global(crate::updates::Updates::available_preview(
                semver::Version::new(0, 2, 0),
                None,
            ))
        });
        cx.run_until_parked();
        assert!(cx.debug_bounds("bar-update").is_some());
    }

    #[test]
    fn snapshot_bar_updates() {
        use crate::updates::Updates;
        use semver::Version;
        let update = |state: &str| {
            let next = Version::new(0, 2, 0);
            match state {
                "available" | "collapsed" => Updates::available_preview(next, None),
                "downloading" => Updates::downloading_preview(next, 0.4),
                "ready" => Updates::ready_preview(next),
                _ => Updates::available_preview(next, Some("Couldn’t download Mira 0.2.0".into())),
            }
        };
        for state in [
            "available",
            "downloading",
            "ready",
            "download-failed",
            "collapsed",
        ] {
            let folder = crate::test_support::scratch(&format!("client-update-{state}"));
            for path in mira_ui::snapshot(
                &format!("client-update-{state}"),
                gpui::size(px(720.0), px(360.0)),
                move |_, cx| {
                    crate::settings::init(folder.join("settings.json"), cx);
                    cx.set_global(update(state));
                    let client = Client::empty_for_tests(&folder, cx);
                    if state != "collapsed" {
                        client.update(cx, |client, _| client.sidebar = Sidebar::Full);
                    }
                    cx.new(|_| Shown(client))
                },
            ) {
                assert!(path.exists(), "{} was not written", path.display());
            }
        }
    }

    #[test]
    fn snapshot_sidebar_update_card() {
        use crate::updates::Updates;
        let folder = crate::test_support::scratch("client-update-card");
        for path in mira_ui::snapshot_with(
            "client-update-card",
            gpui::size(px(720.0), px(360.0)),
            move |_, cx| {
                crate::settings::init(folder.join("settings.json"), cx);
                cx.set_global(Updates::available_preview(
                    semver::Version::new(0, 2, 0),
                    None,
                ));
                let client = Client::empty_for_tests(&folder, cx);
                client.update(cx, |client, _| client.sidebar = Sidebar::Full);
                cx.new(|_| Shown(client))
            },
            |cx, owner| {
                for nudge in [0.0, 1.0] {
                    cx.update_window(owner, |_, window, cx| {
                        window.dispatch_event(
                            gpui::PlatformInput::MouseMove(gpui::MouseMoveEvent {
                                position: gpui::point(px(188.0 + nudge), px(340.0)),
                                ..Default::default()
                            }),
                            cx,
                        );
                        window.refresh();
                    })
                    .unwrap();
                    cx.run_until_parked();
                }
                cx.advance_clock(std::time::Duration::from_secs(1));
            },
        ) {
            assert!(path.exists(), "{} was not written", path.display());
        }
    }

    fn glance(
        status: MemberStatus,
        state: &'static str,
        about: Option<&'static str>,
        time: Option<&'static str>,
    ) -> Glance {
        Glance {
            status,
            about: about.map(Into::into),
            time: time.map(Into::into),
            ..Glance::quiet(state)
        }
    }

    #[expect(
        clippy::disallowed_methods,
        reason = "black stands in for the game beside the sidebar"
    )]
    fn rows_in_a_sidebar(
        theme: &Theme,
        rows: Vec<SessionTab>,
        current: usize,
    ) -> impl IntoElement + use<> {
        let face = theme.clone();
        div()
            .size_full()
            .window_text(theme)
            .bg(gpui::black())
            .child(
                div()
                    .w(theme.layout.sidebar)
                    .h_full()
                    .bg(theme.frame)
                    .child(
                        Tabs::new("sessions", "Tabs", rows.len(), move |index| {
                            let row = &rows[index];
                            let (view, title) = (row.view, row.title.clone());
                            let tab = row.tab(&face, index == current).context_menu(move |_, _| {
                                row_menu(&WeakEntity::new_invalid(), view, &title)
                            });
                            if row.hint.is_some() {
                                return tab;
                            }
                            tab.on_close(|_, _| {})
                        })
                        .vertical()
                        .selected(current)
                        .on_reorder(|_, _, _, _| {}),
                    ),
            )
    }

    struct SessionRow;

    impl Render for SessionRow {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let theme = cx.theme().clone();
            let row = SessionTab {
                view: cx.entity_id(),
                number: 1,
                title: "Artix".into(),
                glance: Glance {
                    server: Some("Twig".into()),
                    script: Some("~/Mira/scripts/daily.ts".into()),
                    activity: Some("18/50 Bone Dust".into()),
                    ..glance(
                        MemberStatus::Running,
                        "Running",
                        Some("daily.ts"),
                        Some("14m"),
                    )
                },
                unseen: false,
                rows: TabRows::default(),
                height: TabHeight::Fit,
                hint: None,
            };
            rows_in_a_sidebar(&theme, vec![row], 0)
        }
    }

    struct StressRows {
        rows: TabRows,
        height: TabHeight,
        hints: bool,
    }

    impl Render for StressRows {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let theme = cx.theme().clone();
            let view = cx.entity_id();
            let script = "legion-revenant-fealty-and-exalted-crown-farm.ts";
            let rows = [
                ("The Legendary Hero Of Battleon And Beyond", glance(MemberStatus::Running, "Running", Some(script), Some("11h 59m")), Some("⌘1".into())),
                ("xXx_SuperLongUsernameWithoutAnySpaces_xXx", glance(MemberStatus::NeedsYou, "Needs input", Some(script), None), Some("⌘2".into())),
                ("a", glance(MemberStatus::Failed, "Failed", Some("Couldn't join house-12345678, the room is full"), Some("59m ago")), None),
                ("Wwwwwwwwwwwwwwwwwwwwwwwwwwwwww", glance(MemberStatus::Starting, "Logging in 2/3", None, None), Some("⌘10".into())),
            ]
            .into_iter()
            .enumerate()
            .map(|(index, (title, glance, hint))| SessionTab {
                view,
                number: index + 1,
                title: title.into(),
                glance: Glance {
                    note: Some("legion-revenant-fealty-and-exalted-crown-farm.ts is waiting for you".into()),
                    server: Some("Swordhaven (EU)".into()),
                    script: Some("~/Mira/scripts/legion/daily-quests-and-weekly-bosses/legion-revenant-fealty-and-exalted-crown-farm.ts".into()),
                    queued: 12,
                    error: Some("Couldn't join house-12345678, the room is full and the fallback room house-12345679 is full too".into()),
                    ..glance
                },
                unseen: false,
                rows: self.rows,
                height: self.height,
                hint: hint.filter(|_| self.hints),
            })
            .collect();
            rows_in_a_sidebar(&theme, rows, 0)
        }
    }

    fn three_lines() -> TabRows {
        TabRows::default()
            .moved(TabFact::Server, TabLine::Third, 0)
            .moved(TabFact::Queue, TabLine::Second, 1)
    }

    fn one_line() -> TabRows {
        TabRows::default()
            .moved(TabFact::Script, TabLine::Hidden, 0)
            .moved(TabFact::Time, TabLine::Hidden, 0)
            .moved(TabFact::Activity, TabLine::Hidden, 0)
    }

    struct StatusRows {
        rows: TabRows,
        height: TabHeight,
    }

    impl Render for StatusRows {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let theme = cx.theme().clone();
            let view = cx.entity_id();
            let rows = [
                (
                    "Artix",
                    glance(
                        MemberStatus::Running,
                        "Running",
                        Some("daily.ts"),
                        Some("14m"),
                    ),
                    false,
                ),
                (
                    "Alina",
                    glance(
                        MemberStatus::Running,
                        "Running",
                        Some("legion-revenant.ts"),
                        Some("2h 5m"),
                    ),
                    false,
                ),
                (
                    "Cysero",
                    glance(
                        MemberStatus::NeedsYou,
                        "Needs input",
                        Some("daily.ts"),
                        None,
                    ),
                    false,
                ),
                (
                    "Beleen",
                    glance(MemberStatus::NeedsYou, "Disconnected", None, None),
                    false,
                ),
                (
                    "Nythera",
                    glance(
                        MemberStatus::Failed,
                        "Failed",
                        Some("Bank is full"),
                        Some("3m ago"),
                    ),
                    false,
                ),
                (
                    "Zhoom",
                    glance(
                        MemberStatus::Done,
                        "Done",
                        Some("daily.ts"),
                        Some("20m ago"),
                    ),
                    true,
                ),
                (
                    "Warlic",
                    glance(MemberStatus::Done, "Done", Some("daily.ts"), Some("1h ago")),
                    false,
                ),
                (
                    "Galanoth",
                    glance(MemberStatus::Starting, "Reconnecting", None, None),
                    false,
                ),
                (
                    "Rolith",
                    glance(
                        MemberStatus::Idle,
                        "Stopped",
                        Some("warlord.ts"),
                        Some("2m ago"),
                    ),
                    false,
                ),
                (
                    "Twilly",
                    glance(MemberStatus::Idle, "Online", None, None),
                    false,
                ),
                (
                    "Robina",
                    glance(
                        MemberStatus::NeedsYou,
                        "Disconnected",
                        Some("Waiting to restart daily.ts"),
                        None,
                    ),
                    false,
                ),
            ]
            .into_iter()
            .enumerate()
            .map(|(index, (title, glance, unseen))| SessionTab {
                view,
                number: index + 1,
                title: title.into(),
                glance: Glance {
                    server: Some(if index % 2 == 0 { "Twig" } else { "Yorumi" }.into()),
                    queued: [2, 1].get(index).copied().unwrap_or(0),
                    activity: [
                        "18/50 Bone Dust",
                        "2,146/10,000 Dark Spirit Orbs for the Blinding Light of Destiny",
                    ]
                    .get(index)
                    .map(|msg| (*msg).into()),
                    ..glance
                },
                unseen,
                rows: self.rows,
                height: self.height,
                hint: None,
            })
            .collect();
            rows_in_a_sidebar(&theme, rows, 0)
        }
    }

    #[test]
    fn snapshot_session_statuses() {
        use TabHeight::{Fit, Same};
        for (name, rows, height, tall) in [
            ("session-statuses", TabRows::default(), Fit, 676.0),
            (
                "session-statuses-same-height",
                TabRows::default(),
                Same,
                840.0,
            ),
            ("session-statuses-three-lines", three_lines(), Fit, 840.0),
            ("session-statuses-one-line", one_line(), Fit, 380.0),
        ] {
            for path in mira_ui::snapshot(name, gpui::size(px(208.0), px(tall)), move |_, cx| {
                cx.new(|_| StatusRows { rows, height })
            }) {
                assert!(path.exists(), "{} was not written", path.display());
            }
        }
    }

    #[test]
    fn a_row_shows_its_state_until_hover_swaps_it_for_close() {
        mira_ui::snapshot_with(
            "session-statuses-one-line-hover",
            gpui::size(px(208.0), px(350.0)),
            |_, cx| {
                cx.new(|_| StatusRows {
                    rows: one_line(),
                    height: TabHeight::Fit,
                })
            },
            |cx, owner| {
                fn tinted(width: u32, pixel: impl Fn(u32, u32) -> [u8; 4]) -> usize {
                    let scale = width / 208;
                    (100 * scale..200 * scale)
                        .flat_map(|x| (70 * scale..94 * scale).map(move |y| (x, y)))
                        .filter(|&(x, y)| {
                            let [r, _, b, _] = pixel(x, y);
                            r.saturating_sub(b) > 80
                        })
                        .count()
                }
                let rest = cx.capture_screenshot(owner).unwrap();
                let state = tinted(rest.width(), |x, y| rest.get_pixel(x, y).0);
                assert!(state > 0, "the state shows at rest");
                for nudge in [0.0, 1.0] {
                    cx.update_window(owner, |_, window, cx| {
                        window.dispatch_event(
                            gpui::PlatformInput::MouseMove(gpui::MouseMoveEvent {
                                position: point(px(60.0 + nudge), px(82.0)),
                                ..Default::default()
                            }),
                            cx,
                        );
                        window.refresh();
                    })
                    .unwrap();
                    cx.run_until_parked();
                }
                let hovered = cx.capture_screenshot(owner).unwrap();
                let state = tinted(hovered.width(), |x, y| hovered.get_pixel(x, y).0);
                assert_eq!(state, 0, "Close replaces the state on hover");
            },
        );
    }

    fn sized(size: f32) -> impl Fn(&mut gpui::HeadlessAppContext, gpui::AnyWindowHandle) {
        move |cx, _| {
            cx.update(|cx| {
                let mut theme = cx.theme().clone();
                theme.typography = mira_ui::theme::Typography::sized(size);
                cx.set_global(theme);
            })
        }
    }

    #[test]
    fn snapshot_large_text_in_the_tab_layout() {
        let folder = crate::test_support::scratch("client-customize-tabs-large-text");
        mira_ui::snapshot_with(
            "client-customize-tabs-large-text",
            gpui::size(px(860.0), px(640.0)),
            |_, cx| customizing(&folder, cx),
            sized(16.0),
        );
    }

    #[test]
    fn snapshot_every_fact_on_one_line() {
        let crowded = TabFact::ALL
            .into_iter()
            .rev()
            .fold(TabRows::default(), |rows, fact| {
                rows.moved(fact, TabLine::Second, 0)
            });
        for (name, size) in [
            ("stress-sessions-crowded", 13.0),
            ("stress-sessions-crowded-large-text", 16.0),
        ] {
            mira_ui::snapshot_with(
                name,
                gpui::size(px(230.0), px(280.0)),
                move |_, cx| {
                    cx.new(|_| StressRows {
                        rows: crowded,
                        height: TabHeight::Fit,
                        hints: false,
                    })
                },
                sized(size),
            );
        }
    }

    #[test]
    fn snapshot_stress_sessions() {
        mira_ui::snapshot_with(
            "stress-sessions",
            gpui::size(px(600.0), px(320.0)),
            |_, cx| {
                cx.new(|_| StressRows {
                    rows: TabRows::default(),
                    height: TabHeight::Fit,
                    hints: true,
                })
            },
            |cx, owner| {
                for nudge in [0.0, 1.0] {
                    cx.update_window(owner, |_, window, cx| {
                        window.dispatch_event(
                            gpui::PlatformInput::MouseMove(gpui::MouseMoveEvent {
                                position: point(px(42.0 + nudge), px(80.0)),
                                ..Default::default()
                            }),
                            cx,
                        );
                        window.refresh();
                    })
                    .unwrap();
                    cx.run_until_parked();
                }
                cx.advance_clock(std::time::Duration::from_secs(1));
            },
        );
    }

    #[test]
    fn session_hover_card_opens_beside_the_whole_row() {
        mira_ui::snapshot_with(
            "session-hover-card",
            gpui::size(px(600.0), px(150.0)),
            |_, cx| cx.new(|_| SessionRow),
            |cx, owner| {
                let before = cx.capture_screenshot(owner).unwrap();
                for nudge in [0.0, 1.0] {
                    cx.update_window(owner, |_, window, cx| {
                        window.dispatch_event(
                            gpui::PlatformInput::MouseMove(gpui::MouseMoveEvent {
                                position: point(px(42.0 + nudge), px(24.0)),
                                ..Default::default()
                            }),
                            cx,
                        );
                        window.refresh();
                    })
                    .unwrap();
                    cx.run_until_parked();
                }
                cx.advance_clock(std::time::Duration::from_secs(1));
                cx.update_window(owner, |_, window, _| window.refresh())
                    .unwrap();
                cx.run_until_parked();
                let after = cx.capture_screenshot(owner).unwrap();
                let scale = before.width() / 600;
                let point = |x, y| (x * scale, y * scale);
                let (x, y) = point(260, 17);
                assert_ne!(
                    before.get_pixel(x, y),
                    after.get_pixel(x, y),
                    "card alongside the row top"
                );
                let (x, y) = point(190, 33);
                assert_eq!(
                    before.get_pixel(x, y),
                    after.get_pixel(x, y),
                    "row stays uncovered"
                );
                let pixel = |x, y| {
                    let (x, y) = point(x, y);
                    after.get_pixel(x, y)
                };
                let edge = pixel(204, 40);
                assert_eq!(
                    pixel(300, 8),
                    edge,
                    "card edge over the stage matches its edge over the sidebar"
                );
                assert_ne!(pixel(208, 40), edge, "card edge stands out from its fill");
            },
        );
    }

    #[test]
    fn hovered_close_button_stands_out_from_the_current_row() {
        mira_ui::snapshot_with(
            "session-close-hover",
            gpui::size(px(220.0), px(60.0)),
            |_, cx| cx.new(|_| SessionRow),
            |cx, owner| {
                for nudge in [0.0, 1.0] {
                    cx.update_window(owner, |_, window, cx| {
                        window.dispatch_event(
                            gpui::PlatformInput::MouseMove(gpui::MouseMoveEvent {
                                position: point(px(186.0 + nudge), px(30.0)),
                                ..Default::default()
                            }),
                            cx,
                        );
                        window.refresh();
                    })
                    .unwrap();
                    cx.run_until_parked();
                }
                let image = cx.capture_screenshot(owner).unwrap();
                let scale = image.width() / 220;
                let lightness = |x: u32, y: u32| image.get_pixel(x * scale, y * scale).0[0];
                let (row, button) = (lightness(150, 24), lightness(178, 24));
                assert!(
                    row.abs_diff(button) >= 8,
                    "hover fill {button} is too close to the row fill {row}"
                );
            },
        );
    }

    #[test]
    fn snapshot_session_tool_menu() {
        mira_ui::snapshot_with(
            "session-tool-menu",
            size(px(260.0), px(196.0)),
            |_, cx| cx.new(|_| SessionRow),
            |cx, owner| {
                cx.update_window(owner, |_, window, cx| {
                    window.dispatch_event(
                        gpui::PlatformInput::MouseDown(MouseDownEvent {
                            button: MouseButton::Right,
                            position: point(px(42.0), px(16.0)),
                            click_count: 1,
                            ..Default::default()
                        }),
                        cx,
                    );
                })
                .unwrap();
                cx.run_until_parked();
            },
        );
    }

    #[test]
    fn empty_client_fills_the_stage() {
        for (sidebar, name, size) in [
            (
                Sidebar::Full,
                "empty-client",
                gpui::size(px(960.0), px(588.0)),
            ),
            (
                Sidebar::Hidden,
                "empty-client-sidebar-hidden",
                gpui::size(px(920.0), px(566.0)),
            ),
        ] {
            let folder = crate::test_support::scratch(name);
            mira_ui::snapshot_with(
                name,
                size,
                |_, cx| {
                    crate::settings::init(folder.join("settings.json"), cx);
                    let client = Client::empty_for_tests(&folder, cx);
                    client.update(cx, |client, _| client.sidebar = sidebar);
                    cx.new(|_| Shown(client))
                },
                |cx, window| {
                    let image = cx.capture_screenshot(window).unwrap();
                    let (width, height) = image.dimensions();
                    let background = image.get_pixel(width * 3 / 4, height * 31 / 32);
                    assert_eq!(
                        image.get_pixel(width * 3 / 4, height / 32),
                        background,
                        "the empty pane reaches the top of the window"
                    );

                    let scale = width as f32 / f32::from(size.width);
                    let (stage_left, chrome_bottom) = cx.update(|cx| {
                        let theme = cx.theme();
                        (
                            (f32::from(sidebar.width(theme)) * scale).round() as u32,
                            (f32::from(theme.layout.chrome) * scale).round() as u32,
                        )
                    });
                    let (left, right, top, bottom) = image
                        .enumerate_pixels()
                        .filter(|&(x, y, pixel)| {
                            x >= stage_left && y >= chrome_bottom && pixel != background
                        })
                        .map(|(x, y, _)| (x, x, y, y))
                        .reduce(|(left, right, top, bottom), (x, _, y, _)| {
                            (left.min(x), right.max(x), top.min(y), bottom.max(y))
                        })
                        .expect("the empty prompt is visible");
                    let center_x = (left + right + 1) as f32 / 2.0;
                    let center_y = (top + bottom + 1) as f32 / 2.0;
                    let tolerance = 4.0 * scale;
                    assert!(
                        (center_x - (stage_left + width) as f32 / 2.0).abs() <= tolerance
                            && (center_y - height as f32 / 2.0).abs() <= tolerance,
                        "the empty prompt is centered in the stage, got ({center_x}, {center_y})"
                    );
                },
            );
        }
    }

    #[test]
    fn snapshot_player_and_chrome_share_the_same_frame() {
        use crate::ruffle::{Runtime, Surface};
        let folder = crate::test_support::scratch("player-frame");
        let messages = std::cell::RefCell::new(None);
        mira_ui::snapshot_with(
            "player-frame",
            gpui::size(px(960.0), px(588.0)),
            |window, cx| {
                crate::settings::init(folder.join("settings.json"), cx);
                let client = Client::empty_for_tests(&folder, cx);
                let (runtime, received) = Runtime::observed();
                messages.replace(Some(received));
                client.update(cx, |client, cx| {
                    client.sidebar = Sidebar::Full;
                    hold_player(client, runtime, window, cx);
                    client.show(window, cx);
                });
                client
            },
            |cx, window| {
                let messages = messages.take().unwrap();
                let (size, frames) = next_frame_request(&messages);
                let red = ruffle_core::Color::from_rgb(0xd41a35, 255);
                let frame = Surface::rendered(size, red);
                frames.try_send(frame).unwrap();
                cx.update(|cx| cx.spawn(async move |_| frames.closed().await).detach());
                cx.run_until_parked();
                let image = cx.capture_screenshot(window).unwrap();
                let (w, h) = image.dimensions();
                let player = [red.r, red.g, red.b, red.a];
                assert_eq!(image.get_pixel(w / 2, h / 2).0, player, "stage");
                assert_ne!(image.get_pixel(w / 12, h / 2).0, player, "sidebar");
                assert_ne!(image.get_pixel(w / 2, h / 32).0, player, "game bar");
            },
        );
    }

    fn movie_stage() -> crate::ruffle::view::StageFit {
        crate::ruffle::view::StageFit {
            width: 958.try_into().unwrap(),
            height: 550.try_into().unwrap(),
            align: Default::default(),
        }
    }

    #[test]
    fn snapshot_focusing_a_grid_tile_keeps_thin_strokes_visible() {
        use crate::ruffle::{Runtime, Surface};
        let folder = crate::test_support::scratch("grid-focus");
        let channels = std::cell::RefCell::new(Vec::new());
        mira_ui::snapshot_with(
            "grid-focus",
            size(px(960.), px(600.)),
            |window, cx| {
                crate::settings::init(folder.join("settings.json"), cx);
                let client = Client::empty_for_tests(&folder, cx);
                client.update(cx, |client, cx| {
                    client.sidebar = Sidebar::Full;
                    client.layout = Layout::Grid;
                    for _ in 0..8 {
                        let (runtime, messages) = Runtime::observed();
                        channels.borrow_mut().push(messages);
                        let tab = hold_player(client, runtime, window, cx);
                        tab.update(cx, |view, _| view.stage = Some(movie_stage()));
                    }
                    client.select(1, window, cx);
                });
                client
            },
            |cx, window| {
                let channels = channels.take();
                let (size, frames) = next_frame_request(&channels[0]);
                let stripes = Surface::stripes(size, 2);
                frames.try_send(stripes.clone()).unwrap();
                for messages in &channels[1..] {
                    let (size, other) = next_frame_request(messages);
                    other.try_send(Surface::stripes(size, 2)).unwrap();
                    cx.update(|cx| cx.spawn(async move |_| other.closed().await).detach());
                }
                cx.run_until_parked();
                let inactive = cx.capture_screenshot(window).unwrap();
                let tile = cx
                    .update_window(window, |root, window, cx| {
                        root.downcast::<Client>().unwrap().update(cx, |client, cx| {
                            client.select(0, window, cx);
                            client.sessions[0]
                                .view
                                .read(cx)
                                .player_bounds
                                .to_device_pixels(window.scale_factor())
                        })
                    })
                    .unwrap();
                cx.run_until_parked();
                assert!(!frames.is_closed(), "focus resized the game");
                frames.try_send(stripes).unwrap();
                cx.run_until_parked();
                let active = cx.capture_screenshot(window).unwrap();
                let y = u32::from(tile.center().y);
                let left = u32::from(tile.left());
                assert_eq!(size.width(), u32::from(tile.size.width));
                assert_eq!(size.height(), u32::from(tile.size.height));
                for x in left..u32::from(tile.right()) {
                    let white = (x - left) % 2 == 0;
                    assert_eq!(
                        inactive.get_pixel(x, y)[0],
                        if white { 153 } else { 0 },
                        "inactive column {x}"
                    );
                    assert_eq!(
                        active.get_pixel(x, y)[0],
                        if white { 255 } else { 0 },
                        "active column {x}"
                    );
                }
                cx.update(|cx| cx.spawn(async move |_| frames.closed().await).detach());
            },
        );
    }

    #[test]
    fn snapshot_grid_and_sidebar_restore_one_pixel_detail_without_a_new_game_frame() {
        use crate::ruffle::{Runtime, Surface};
        let folder = crate::test_support::scratch("stage-detail");
        let channel = std::cell::RefCell::new(None);
        mira_ui::snapshot_with(
            "stage-detail",
            size(px(960.), px(600.)),
            |window, cx| {
                crate::settings::init(folder.join("settings.json"), cx);
                let client = Client::empty_for_tests(&folder, cx);
                let (runtime, messages) = Runtime::observed();
                client.update(cx, |client, cx| {
                    client.sidebar = Sidebar::Full;
                    let active = hold_player(client, runtime, window, cx);
                    active.update(cx, |view, _| view.stage = Some(movie_stage()));
                    for _ in 1..8 {
                        hold_player(client, Runtime::observed().0, window, cx);
                    }
                    client.show(window, cx);
                });
                channel.replace(Some(messages));
                client
            },
            |cx, window| {
                let messages = channel.take().unwrap();
                let (viewport, frames) = next_frame_request(&messages);
                frames.try_send(Surface::stripes(viewport, 3)).unwrap();
                cx.run_until_parked();
                cx.update_window(window, |root, window, cx| {
                    root.downcast::<Client>().unwrap().update(cx, |client, cx| {
                        client.toggle_sidebar(window, cx);
                        assert!(!frames.is_closed(), "sidebar resized the single game");
                        client.toggle_grid(window, cx);
                    })
                })
                .unwrap();
                cx.run_until_parked();
                let grid = cx.capture_screenshot(window).unwrap();
                let (_, pending) = next_frame_request(&messages);
                // Until the tile arrives, each pixel covers about three source columns.
                for x in 0..grid.width() / 3 - viewport.scale() as u32 {
                    let value = grid.get_pixel(x, grid.height() / 5)[0];
                    assert!(value.abs_diff(85) <= 2, "column {x} changed to {value}");
                }
                cx.update_window(window, |root, window, cx| {
                    root.downcast::<Client>().unwrap().update(cx, |client, cx| {
                        client.toggle_grid(window, cx);
                    })
                })
                .unwrap();
                cx.run_until_parked();
                assert!(
                    pending.is_closed(),
                    "the late tile must not replace the full frame"
                );
                let (_, resumed) = next_frame_request(&messages);
                let image = cx.capture_screenshot(window).unwrap();
                let (w, h) = image.dimensions();
                assert_eq!(viewport.width(), w);
                for x in 0..w {
                    let value = if x % 3 == 0 { 255 } else { 0 };
                    assert_eq!(
                        image.get_pixel(x, h / 2).0,
                        [value, value, value, 255],
                        "column {x}"
                    );
                }
                assert_eq!(image.get_pixel(w / 2, h - 1).0, [0, 0, 0, 255], "letterbox");
                cx.update(|cx| cx.spawn(async move |_| resumed.closed().await).detach());
            },
        );
    }

    struct CollapsedBar(Entity<Client>, Option<Unsettled>);

    impl Render for CollapsedBar {
        #[expect(
            clippy::disallowed_methods,
            reason = "black stands in for the game under the bar"
        )]
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let unsettled = self.1;
            let (inset, start) = self.0.update(cx, |client, cx| {
                let inset = bar_layout(window, client.sidebar, cx.theme()).inset;
                (inset, client.bar_start(unsettled, window, cx))
            });
            div()
                .window_text(cx.theme())
                .relative()
                .size_full()
                .bg(gpui::black())
                .child(super::super::game_bar::preview(inset, cx))
                .child(start)
        }
    }

    #[test]
    fn an_update_settles_into_the_sidebar_once() {
        use crate::updates::Updates;
        let update = || Updates::available_preview(semver::Version::new(0, 2, 0), None);
        let client_with = |folder: std::path::PathBuf, sidebar: Sidebar| {
            move |_: &mut Window, cx: &mut App| {
                crate::settings::init(folder.join("settings.json"), cx);
                crate::updates::init(cx);
                let client = Client::empty_for_tests(&folder, cx);
                client.update(cx, |client, _| client.sidebar = sidebar);
                cx.new(|_| Shown(client))
            }
        };

        for (name, sidebar) in [
            ("client-update-arrives", Sidebar::Full),
            ("client-update-dot-arrives", Sidebar::Hidden),
        ] {
            let arriving = mira_ui::record(
                name,
                gpui::size(px(720.0), px(360.0)),
                Duration::from_millis(400),
                client_with(crate::test_support::scratch(name), sidebar),
                |cx, _| cx.update(|cx| cx.set_global(update())),
            );
            let moving = arriving.frames.iter().filter(|f| f.changed > 0).count();
            assert!(moving > 3, "{name} eased in over {moving} frames");
            assert!(
                arriving.settled_at() <= mira_ui::motion::SETTLE + Duration::from_millis(17),
                "{name} settled at {:?}",
                arriving.settled_at()
            );
        }

        let revealed = mira_ui::record(
            "client-update-revealed",
            gpui::size(px(720.0), px(360.0)),
            Duration::from_millis(400),
            client_with(
                crate::test_support::scratch("client-update-revealed"),
                Sidebar::Hidden,
            ),
            |cx, owner| {
                cx.update(|cx| cx.set_global(update()));
                cx.advance_clock(Duration::from_secs(1));
                cx.update_window(owner, |root, window, cx| {
                    let client = root.downcast::<Shown>().unwrap().read(cx).0.clone();
                    client.update(cx, |client, cx| client.toggle_sidebar(window, cx));
                })
                .unwrap();
            },
        );
        assert_eq!(
            revealed.frames.iter().filter(|f| f.changed > 0).count(),
            1,
            "showing the sidebar later shows the button at rest"
        );
    }

    #[test]
    fn snapshot_collapsed_bar() {
        let needs_you = Unsettled {
            worst: Notice::NeedsYou,
            tabs: 2,
        };
        for (name, unsettled) in [
            ("client-collapsed-bar", None),
            ("client-collapsed-bar-needs-you", Some(needs_you)),
        ] {
            let folder = crate::test_support::scratch(name);
            for path in mira_ui::snapshot(name, gpui::size(px(720.0), px(80.0)), move |_, cx| {
                crate::settings::init(folder.join("settings.json"), cx);
                let client = Client::empty_for_tests(&folder, cx);
                cx.new(|_| CollapsedBar(client, unsettled))
            }) {
                assert!(path.exists(), "{} was not written", path.display());
            }
        }
    }

    #[test]
    fn the_hidden_sidebar_reports_the_tab_that_most_needs_a_look() {
        let says = |tabs: &[(MemberStatus, bool)]| {
            Unsettled::among(tabs.iter().copied()).map(Unsettled::says)
        };
        assert_eq!(
            says(&[(MemberStatus::Running, false), (MemberStatus::Idle, false)]),
            None
        );
        assert_eq!(
            says(&[(MemberStatus::Done, false)]),
            None,
            "a finished run already seen"
        );
        assert_eq!(
            says(&[(MemberStatus::Done, true)]).as_deref(),
            Some("1 finished")
        );
        assert_eq!(
            says(&[
                (MemberStatus::Done, true),
                (MemberStatus::NeedsYou, false),
                (MemberStatus::NeedsYou, false)
            ])
            .as_deref(),
            Some("2 need you")
        );
        assert_eq!(
            says(&[
                (MemberStatus::NeedsYou, false),
                (MemberStatus::Failed, false),
                (MemberStatus::Done, true)
            ])
            .as_deref(),
            Some("1 failed")
        );
    }

    struct TabMenu {
        extra: usize,
        active: usize,
    }

    impl Render for TabMenu {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let theme = cx.theme().clone();
            let menu = DropdownMenu::new("tab-menu")
                .trigger(bar_icon_button(
                    "tab-menu",
                    Icon::GalleryVerticalEnd,
                    "Tabs",
                ))
                .width(TAB_MENU_WIDTH)
                .default_open(true)
                .items({
                    let (extra, active) = (self.extra, self.active);
                    move |_, cx| {
                        let tab = |title: &str, glance: &str, number: usize| MenuTab {
                            title: title.to_owned().into(),
                            glance: glance.to_owned().into(),
                            active: number == active,
                            shortcut: keys_for(&SelectSession(number - 1), cx),
                        };
                        let mut tabs = vec![
                            tab("Artix", "Running · hunt.ts · 18/50 Bone Dust", 1),
                            tab("Zorbak", "Logging in 2/3", 2),
                            tab("Warlic", "Twig", 3),
                        ];
                        tabs.extend((4..4 + extra).map(|number| {
                            tab(
                                &format!("Farmer{number}"),
                                "Running · daily.ts · 2h 5m",
                                number,
                            )
                        }));
                        tab_items(&WeakEntity::new_invalid(), tabs, Layout::Single, cx)
                    }
                });
            div()
                .window_text(&theme)
                .size_full()
                .bg(theme.background)
                .child(
                    window_bar(window, cx)
                        .gap(theme.layout.space(0.5))
                        .child(bar_icon_button(
                            "sidebar-toggle",
                            Icon::Sidebar,
                            "Show sidebar",
                        ))
                        .child(menu),
                )
        }
    }

    #[test]
    fn snapshot_tab_menu() {
        let folder = crate::test_support::scratch("client-tab-menu");
        mira_ui::snapshot_with(
            "client-tab-menu",
            gpui::size(px(480.0), px(260.0)),
            move |_, cx| {
                crate::settings::init(folder.join("settings.json"), cx);
                bind_keys(cx);
                crate::shortcuts::apply(cx);
                cx.new(|_| TabMenu {
                    extra: 0,
                    active: 1,
                })
            },
            |cx, owner| {
                for nudge in [0.0, 1.0] {
                    cx.update_window(owner, |_, window, cx| {
                        window.dispatch_event(
                            gpui::PlatformInput::MouseMove(gpui::MouseMoveEvent {
                                position: point(px(160.0 + nudge), px(104.0)),
                                ..Default::default()
                            }),
                            cx,
                        );
                        window.refresh();
                    })
                    .unwrap();
                    cx.run_until_parked();
                }
            },
        );
    }

    #[test]
    fn snapshot_long_tab_menu() {
        let folder = crate::test_support::scratch("client-tab-menu-long");
        for path in mira_ui::snapshot(
            "client-tab-menu-long",
            gpui::size(px(480.0), px(400.0)),
            move |_, cx| {
                crate::settings::init(folder.join("settings.json"), cx);
                bind_keys(cx);
                crate::shortcuts::apply(cx);
                cx.new(|_| TabMenu {
                    extra: 9,
                    active: 11,
                })
            },
        ) {
            assert!(path.exists(), "{} was not written", path.display());
        }
    }

    fn hold_player(
        client: &mut Client,
        runtime: crate::ruffle::Runtime,
        window: &mut Window,
        cx: &mut Context<Client>,
    ) -> Entity<RuffleView> {
        let tab = cx.new(|cx| {
            let mut view = RuffleView::detached(window, cx);
            view.session = runtime;
            view
        });
        client.hold(tab.clone(), window, cx);
        tab
    }

    fn next_frame_request(
        messages: &std::sync::mpsc::Receiver<crate::ruffle::Msg>,
    ) -> (
        crate::ruffle::view::Viewport,
        async_channel::Sender<crate::ruffle::Surface>,
    ) {
        messages
            .try_iter()
            .find_map(|message| match message {
                crate::ruffle::Msg::Resize(viewport, Some(reply)) => Some((viewport, reply)),
                _ => None,
            })
            .expect("the player was asked for a frame")
    }

    #[gpui::test]
    fn a_stalled_tile_joins_without_blocking_the_grid(cx: &mut gpui::TestAppContext) {
        use crate::ruffle::{Runtime, Surface};
        let (client, cx) = client_window(cx);
        let (first, messages) = Runtime::observed();
        let (second, neighbor) = Runtime::observed();
        let (active, slow) = cx.update(|window, cx| {
            client.update(cx, |client, cx| {
                let active = hold_player(client, first, window, cx);
                let slow = hold_player(client, second, window, cx);
                client.show(window, cx);
                (active, slow)
            })
        });
        cx.run_until_parked();
        let (full, old) = next_frame_request(&messages);
        old.try_send(Surface::new(full)).unwrap();
        cx.run_until_parked();
        cx.update(|window, cx| client.update(cx, |client, cx| client.toggle_grid(window, cx)));
        cx.run_until_parked();
        let (left, frames) = next_frame_request(&messages);
        let (right, delayed) = next_frame_request(&neighbor);
        assert!(old.is_closed());
        assert!(active.read_with(cx, |view, _| view.picture.is_some()
            && !view.pointer_ready()));
        frames.try_send(Surface::new(left)).unwrap();
        cx.run_until_parked();
        assert!(client.read_with(cx, |client, _| client.layout == Layout::Grid));
        assert!(active.read_with(cx, |view, _| view.pointer_ready()));
        assert!(!slow.read_with(cx, |view, _| view.pointer_ready()));
        delayed.try_send(Surface::new(right)).unwrap();
        cx.run_until_parked();
        assert!(slow.read_with(cx, |view, _| view.pointer_ready()));
    }

    #[gpui::test]
    fn a_closed_frame_stream_can_be_retried_without_restarting_the_player(
        cx: &mut gpui::TestAppContext,
    ) {
        use crate::ruffle::{Runtime, Surface};
        let (client, cx) = client_window(cx);
        let (runtime, messages) = Runtime::observed();
        let active = cx.update(|window, cx| {
            client.update(cx, |client, cx| {
                let active = hold_player(client, runtime, window, cx);
                client.show(window, cx);
                active
            })
        });
        cx.run_until_parked();
        let (original, reply) = next_frame_request(&messages);
        drop(reply);
        cx.run_until_parked();
        let retry = cx
            .debug_bounds("retry-display")
            .expect("retry control")
            .center();
        cx.simulate_click(retry, Modifiers::none());
        cx.run_until_parked();
        let (again, reply) = next_frame_request(&messages);
        assert_eq!(again, original);
        assert!(reply.try_send(Surface::new(again)).is_ok());
        cx.run_until_parked();
        assert!(active.read_with(cx, |view, _| view.pointer_ready()));
        assert!(cx.debug_bounds("retry-display").is_none());
    }

    #[test]
    fn snapshot_unavailable_game_frame() {
        let folder = crate::test_support::scratch("unavailable-frame");
        mira_ui::snapshot(
            "unavailable-frame",
            size(px(700.), px(380.)),
            |window, cx| {
                crate::settings::init(folder.join("settings.json"), cx);
                let client = Client::empty_for_tests(&folder, cx);
                let (runtime, _) = crate::ruffle::Runtime::observed();
                client.update(cx, |client, cx| {
                    hold_player(client, runtime, window, cx);
                    client.show(window, cx);
                });
                client
            },
        );
    }

    fn mounted_grid<const N: usize>(
        client: &Entity<Client>,
        selected: usize,
        cx: &mut gpui::VisualTestContext,
    ) -> [(
        Entity<RuffleView>,
        std::sync::mpsc::Receiver<crate::ruffle::Msg>,
    ); N] {
        use crate::ruffle::{Runtime, Surface};
        let tabs = cx.update(|window, cx| {
            client.update(cx, |client, cx| {
                let tabs = std::array::from_fn(|_| {
                    let (runtime, messages) = Runtime::observed();
                    (hold_player(client, runtime, window, cx), messages)
                });
                client.layout = Layout::Grid;
                client.select(selected, window, cx);
                tabs
            })
        });
        cx.run_until_parked();
        for (_, messages) in &tabs {
            let (tile, reply) = next_frame_request(messages);
            reply.try_send(Surface::new(tile)).unwrap();
            cx.spawn(async move |_| reply.closed().await).detach();
        }
        cx.run_until_parked();
        tabs
    }

    #[gpui::test]
    fn repeated_grid_toggles_do_not_wait_for_a_busy_game(cx: &mut gpui::TestAppContext) {
        use crate::ruffle::{Msg, Surface};
        let (client, cx) = client_window(cx);
        let tabs = mounted_grid::<8>(&client, 0, cx);
        let mut missed = vec![];
        for press in 1..=14 {
            cx.update(|window, cx| client.update(cx, |client, cx| client.toggle_grid(window, cx)));
            cx.run_until_parked();
            for (_, messages) in &tabs[..7] {
                for msg in messages.try_iter() {
                    if let Msg::Resize(size, Some(reply)) = msg {
                        reply.try_send(Surface::new(size)).unwrap();
                        cx.spawn(async move |_| reply.closed().await).detach();
                    }
                }
            }
            cx.run_until_parked();
            cx.executor()
                .advance_clock(std::time::Duration::from_millis(83));
            cx.run_until_parked();
            if client.read_with(cx, |client, _| client.layout == Layout::Grid) != (press % 2 == 0) {
                missed.push(press);
            }
        }
        assert!(missed.is_empty(), "missed presses {missed:?}");
    }

    #[gpui::test]
    fn a_grid_expansion_can_be_cancelled_or_outlive_a_stalled_player(
        cx: &mut gpui::TestAppContext,
    ) {
        use crate::ruffle::{Runtime, Surface};
        let (client, cx) = client_window(cx);
        let (player, messages) = Runtime::observed();
        let active = cx.update(|window, cx| {
            client.update(cx, |client, cx| {
                let active = hold_player(client, player, window, cx);
                active.update(cx, |view, _| view.stage = Some(movie_stage()));
                hold_player(client, Runtime::observed().0, window, cx);
                client.set_layout(Layout::Grid, window, cx);
                active
            })
        });
        let toggle = |cx: &mut gpui::VisualTestContext| {
            cx.update(|window, cx| client.update(cx, |client, cx| client.toggle_grid(window, cx)));
            cx.run_until_parked();
        };
        let (tile, first) = next_frame_request(&messages);
        first.try_send(Surface::new(tile)).unwrap();
        cx.run_until_parked();
        toggle(cx);
        let (full, stale) = next_frame_request(&messages);
        assert!(full.width() > tile.width());
        toggle(cx);
        let (small, resumed) = next_frame_request(&messages);
        assert_eq!(small, tile);
        assert!(stale.is_closed());
        resumed.try_send(Surface::new(tile)).unwrap();
        cx.executor().advance_clock(EXPANSION_TIMEOUT);
        cx.run_until_parked();
        assert!(client.read_with(cx, |client, _| client.layout == Layout::Grid));

        toggle(cx);
        let (size, delayed) = next_frame_request(&messages);
        assert_eq!(size, full);
        cx.executor().advance_clock(EXPANSION_TIMEOUT);
        cx.run_until_parked();
        assert!(client.read_with(cx, |client, _| client.layout == Layout::Single));
        assert!(active.read_with(cx, |view, _| view.picture.is_none()
            && !view.pointer_ready()));
        delayed.try_send(Surface::new(full)).unwrap();
        cx.run_until_parked();
        assert!(active.read_with(cx, |view, _| view.pointer_ready()));
    }

    #[gpui::test]
    fn closing_a_grid_tab_moves_clicks_with_the_surviving_players(cx: &mut gpui::TestAppContext) {
        let (client, cx) = client_window(cx);
        let [(closed, _), (visible, _), _, _] = mounted_grid(&client, 3, cx);
        let upper_left = closed.read_with(cx, |view, _| view.player_bounds.center());
        cx.update(|window, cx| client.update(cx, |client, cx| client.close_session(0, window, cx)));
        cx.run_until_parked();
        cx.simulate_click(upper_left, Modifiers::none());
        cx.run_until_parked();
        client.read_with(cx, |client, cx| {
            assert_eq!(client.sessions[client.active].view, visible);
            assert_eq!(visible.read(cx).player_bounds.center(), upper_left);
        });
        assert!(cx.update(|window, cx| visible.focus_handle(cx).is_focused(window)));
    }

    #[gpui::test]
    fn a_click_hits_the_same_spot_even_if_the_player_skips_a_resize(cx: &mut gpui::TestAppContext) {
        use crate::ruffle::{
            Msg, Runtime, Surface,
            view::{Effect, ViewEvent, translate},
        };
        let (client, cx) = client_window(cx);
        cx.simulate_resize(size(px(960.), px(600.)));
        let (runtime, messages) = Runtime::observed();
        let active = cx.update(|window, cx| {
            client.update(cx, |client, cx| {
                client.layout = Layout::Grid;
                client.sidebar = Sidebar::Full;
                hold_player(client, Runtime::observed().0, window, cx);
                let tab = hold_player(client, runtime, window, cx);
                tab.update(cx, |view, _| view.stage = Some(movie_stage()));
                client.select(1, window, cx);
                tab
            })
        });
        cx.run_until_parked();
        let (original, frames) = next_frame_request(&messages);
        frames.try_send(Surface::new(original)).unwrap();
        cx.run_until_parked();
        cx.simulate_resize(size(px(1440.), px(900.)));
        cx.run_until_parked();
        let (larger, pending) = next_frame_request(&messages);
        assert!(larger.width() > original.width());
        let bounds = active.read_with(cx, |view, _| view.player_bounds);
        cx.simulate_click(bounds.center(), Modifiers::none());
        cx.simulate_resize(size(px(960.), px(600.)));
        cx.run_until_parked();
        assert!(pending.is_closed());
        let click = messages
            .try_iter()
            .find_map(|msg| match msg {
                Msg::View(event @ ViewEvent::MouseDown { .. }) => Some(event),
                _ => None,
            })
            .unwrap();
        for viewport in [larger, original] {
            let mut effects = Vec::new();
            translate(click.clone(), viewport, &mut effects);
            let Some(Effect::Event(ruffle_core::PlayerEvent::MouseDown { x, y, .. })) =
                effects.last()
            else {
                panic!("missing mouse press");
            };
            assert_eq!(
                (*x, *y),
                (
                    f64::from(viewport.width()) / 2.,
                    f64::from(viewport.height()) / 2.
                )
            );
        }
    }

    #[gpui::test]
    fn double_clicking_a_grid_tile_shows_that_account_single_without_clicking_its_game(
        cx: &mut gpui::TestAppContext,
    ) {
        use crate::ruffle::{Msg, Surface, view::ViewEvent};
        let (client, cx) = client_window(cx);
        let [(first, _), (second, messages)] = mounted_grid(&client, 0, cx);
        second.update(cx, |view, cx| {
            view.stage = Some(movie_stage());
            cx.notify();
        });
        cx.run_until_parked();
        for message in messages.try_iter() {
            if let Msg::Resize(size, Some(reply)) = message {
                reply.try_send(Surface::new(size)).unwrap();
                cx.spawn(async move |_| reply.closed().await).detach();
            }
        }
        cx.run_until_parked();
        let tile = second.read_with(cx, |view, _| view.player_bounds);
        let at = tile.center();
        cx.simulate_click(at, Modifiers::none());
        cx.run_until_parked();
        cx.simulate_event(gpui::MouseDownEvent {
            position: at,
            button: MouseButton::Left,
            click_count: 2,
            ..Default::default()
        });
        cx.simulate_event(gpui::MouseUpEvent {
            position: at,
            button: MouseButton::Left,
            click_count: 2,
            ..Default::default()
        });
        cx.run_until_parked();
        let mut requests = messages.try_iter().filter_map(|message| match message {
            Msg::View(ViewEvent::MouseDown { .. } | ViewEvent::MouseUp { .. }) => {
                panic!("double click reached the game")
            }
            Msg::Resize(size, Some(reply)) => Some((size, reply)),
            _ => None,
        });
        let (full, reply) = requests.next().unwrap();
        assert!(requests.next().is_none(), "focus also requested a resize");
        assert_eq!(second.read_with(cx, |view, _| view.player_bounds), tile);
        reply.try_send(Surface::new(full)).unwrap();
        cx.run_until_parked();
        client.read_with(cx, |client, cx| {
            assert!(client.layout == Layout::Single);
            assert_eq!(client.sessions[client.active].view, second);
            assert!(second.read(cx).pointer_ready());
            assert!(second.read(cx).player_bounds.size.width > tile.size.width);
            assert!(!first.read(cx).selected);
        });
    }

    #[gpui::test]
    fn double_clicking_a_minimal_grid_tile_shows_that_account_single(
        cx: &mut gpui::TestAppContext,
    ) {
        use crate::automation::game_settings::RenderingMode;
        let (client, cx) = client_window(cx);
        let [_, (second, _)] = mounted_grid(&client, 0, cx);
        second.update(cx, |view, cx| {
            view.change_game_settings(|game| game.rendering.set(RenderingMode::Minimal), cx);
            view.sync_minimal_state();
        });
        cx.run_until_parked();
        let at = second.read_with(cx, |view, _| view.player_bounds.origin) + point(px(8.), px(8.));
        cx.simulate_click(at, Modifiers::none());
        cx.run_until_parked();
        cx.simulate_event(gpui::MouseDownEvent {
            position: at,
            button: MouseButton::Left,
            click_count: 2,
            ..Default::default()
        });
        cx.simulate_event(gpui::MouseUpEvent {
            position: at,
            button: MouseButton::Left,
            click_count: 2,
            ..Default::default()
        });
        cx.run_until_parked();
        client.read_with(cx, |client, _| {
            assert!(client.layout == Layout::Single);
            assert_eq!(client.sessions[client.active].view, second);
        });
    }

    #[gpui::test]
    fn adding_a_grid_row_moves_hitboxes_even_while_the_new_tile_is_loading(
        cx: &mut gpui::TestAppContext,
    ) {
        use crate::ruffle::{Runtime, Surface};
        let (client, cx) = client_window(cx);
        let [(_, a), (right, b)] = mounted_grid(&client, 0, cx);
        let original = right.read_with(cx, |view, _| view.player_bounds);
        let (third, c) = Runtime::observed();
        cx.update(|window, cx| {
            client.update(cx, |client, cx| {
                hold_player(client, third, window, cx);
                client.show(window, cx);
            });
        });
        cx.run_until_parked();
        let (tile, delayed) = next_frame_request(&c);
        for messages in [&a, &b] {
            let (smaller, reply) = next_frame_request(messages);
            reply.try_send(Surface::new(smaller)).unwrap();
            cx.spawn(async move |_| reply.closed().await).detach();
        }
        cx.run_until_parked();
        let lower_right = original.center() + point(px(0.), original.size.height / 4.);
        cx.simulate_click(lower_right, Modifiers::none());
        cx.run_until_parked();
        assert!(!right.read_with(cx, |view, _| view.selected));
        assert!(delayed.try_send(Surface::new(tile)).is_ok());
        cx.run_until_parked();
        assert!(right.read_with(cx, |view, _| {
            view.pointer_ready() && view.player_bounds.center().y < original.center().y
        }));
    }

    #[gpui::test]
    fn grid_reordering_keeps_each_player_with_its_hitbox_during_a_resize(
        cx: &mut gpui::TestAppContext,
    ) {
        use crate::ruffle::Surface;
        let (client, cx) = client_window(cx);
        let [(active, a), (other, b)] = mounted_grid(&client, 0, cx);
        let check_positions = |cx: &mut gpui::VisualTestContext, index: usize| {
            client.read_with(cx, |client, cx| {
                assert_eq!(client.active, index);
                assert_eq!(client.sessions[index].view, active);
                let left = client.sessions[0].view.read(cx);
                let right = client.sessions[1].view.read(cx);
                assert!(left.player_bounds.origin.x < right.player_bounds.origin.x);
                for tab in [left, right] {
                    assert!(tab.pointer_ready());
                }
            });
        };
        check_positions(cx, 0);
        cx.update(|window, cx| client.update(cx, |client, cx| client.toggle_sidebar(window, cx)));
        cx.run_until_parked();
        let (first_size, first_frame) = next_frame_request(&a);
        let (second_size, second_frame) = next_frame_request(&b);
        assert_eq!(first_size, second_size);
        cx.update(|_, cx| client.update(cx, |client, cx| client.move_session(0, 1, cx)));
        cx.run_until_parked();
        client.read_with(cx, |client, _| assert_eq!(client.sessions[1].view, active));
        assert!(first_frame.try_send(Surface::new(first_size)).is_ok());
        assert!(second_frame.try_send(Surface::new(second_size)).is_ok());
        cx.run_until_parked();
        check_positions(cx, 1);
        cx.update(|_, cx| {
            client.update(cx, |client, cx| {
                client.move_session(1, 0, cx);
                assert_eq!(client.sessions[1].view, other);
            });
        });
        cx.run_until_parked();
        check_positions(cx, 0);
    }

    #[gpui::test]
    fn switching_accounts_during_a_sidebar_resize_removes_the_outgoing_player(
        cx: &mut gpui::TestAppContext,
    ) {
        use crate::ruffle::{Runtime, Surface};
        let (client, cx) = client_window(cx);
        let (first, messages) = Runtime::observed();
        let (second, incoming) = Runtime::observed();
        let (outgoing, selected) = cx.update(|window, cx| {
            client.update(cx, |client, cx| {
                let a = hold_player(client, first, window, cx);
                let b = hold_player(client, second, window, cx);
                client.show(window, cx);
                (a, b)
            })
        });
        cx.run_until_parked();
        let (size, send) = next_frame_request(&messages);
        assert!(send.try_send(Surface::new(size)).is_ok());
        cx.run_until_parked();
        assert!(outgoing.read_with(cx, |view, _| view.pointer_ready()));
        cx.update(|window, cx| client.update(cx, |client, cx| client.toggle_sidebar(window, cx)));
        cx.run_until_parked();
        let (smaller, late) = next_frame_request(&messages);
        cx.update(|window, cx| client.update(cx, |client, cx| client.select(1, window, cx)));
        cx.run_until_parked();
        assert!(!outgoing.read_with(cx, |view, _| view.pointer_ready()));
        let _ = late.try_send(Surface::new(smaller));
        let (size, send) = next_frame_request(&incoming);
        assert!(send.try_send(Surface::new(size)).is_ok());
        cx.run_until_parked();
        assert!(selected.read_with(cx, |view, _| view.pointer_ready()));
    }

    #[gpui::test]
    fn a_hidden_tab_needs_a_fresh_frame_even_when_its_size_is_unchanged(
        cx: &mut gpui::TestAppContext,
    ) {
        use crate::ruffle::{Runtime, Surface};
        let (client, cx) = client_window(cx);
        let (runtime, messages) = Runtime::observed();
        let active = cx.update(|window, cx| {
            client.update(cx, |client, cx| {
                let active = hold_player(client, runtime, window, cx);
                let other = cx.new(|cx| RuffleView::detached(window, cx));
                client.hold(other, window, cx);
                client.show(window, cx);
                active
            })
        });
        cx.run_until_parked();
        let (original, reply) = next_frame_request(&messages);
        let old = Surface::new(original);
        assert!(reply.try_send(old.clone()).is_ok());
        cx.run_until_parked();
        assert!(active.read_with(cx, |view, _| view.pointer_ready()));
        let select = |index, cx: &mut gpui::VisualTestContext| {
            cx.update(|window, cx| {
                client.update(cx, |client, cx| client.select(index, window, cx))
            });
            cx.run_until_parked();
        };
        select(1, cx);
        select(0, cx);
        let (again, late) = next_frame_request(&messages);
        assert_eq!(original, again);
        assert!(active.read_with(cx, |view, _| view.picture.is_none()
            && !view.pointer_ready()));
        select(1, cx);
        select(0, cx);
        let (again, latest) = next_frame_request(&messages);
        let current = Surface::new(again);
        assert!(latest.try_send(current.clone()).is_ok());
        cx.run_until_parked();
        assert!(late.try_send(old).is_err());
        cx.run_until_parked();
        assert!(active.read_with(cx, |view, _| {
            view.picture
                .as_ref()
                .is_some_and(|frame| std::ptr::eq(&*frame.0, &*current.0))
                && view.pointer_ready()
        }));
    }

    #[gpui::test]
    fn resuming_minimal_requires_a_fresh_frame(cx: &mut gpui::TestAppContext) {
        use crate::automation::game_settings::RenderingMode;
        use crate::ruffle::{Runtime, Surface};
        let (client, cx) = client_window(cx);
        let (runtime, messages) = Runtime::observed();
        let active = cx.update(|window, cx| {
            client.update(cx, |client, cx| {
                let active = hold_player(client, runtime, window, cx);
                client.show(window, cx);
                active
            })
        });
        cx.run_until_parked();
        let (viewport, reply) = next_frame_request(&messages);
        let picture = Surface::new(viewport);
        assert!(reply.try_send(picture.clone()).is_ok());
        cx.run_until_parked();
        active.update(cx, |view, cx| {
            view.change_game_settings(|game| game.rendering.set(RenderingMode::Minimal), cx);
            view.sync_minimal_state();
            view.change_game_settings(|game| game.rendering.resume(), cx);
        });
        cx.run_until_parked();
        assert!(active.read_with(cx, |view, _| view.covering_minimal && !view.pointer_ready()));
        let (again, reply) = next_frame_request(&messages);
        assert_eq!(again, viewport);
        assert!(reply.try_send(picture).is_ok());
        cx.run_until_parked();
        assert!(active.read_with(cx, |view, _| !view.covering_minimal && view.pointer_ready()));
    }

    #[test]
    fn snapshot_leaving_grid_clears_the_dividers_with_the_new_frame() {
        record_leaving_grid("leaving-grid", None, 1);
        record_leaving_grid("expanding-tile", Some(movie_stage()), 2);
    }

    fn record_leaving_grid(
        name: &'static str,
        stage: Option<crate::ruffle::view::StageFit>,
        change_frame: usize,
    ) {
        use crate::ruffle::{Runtime, Surface};
        use ruffle_core::Color;
        let folder = crate::test_support::scratch("leaving-grid");
        let (player, messages) = Runtime::observed();
        let recording = mira_ui::record(
            name,
            size(px(921.), px(569.)),
            mira_ui::FRAME * 5,
            |window, cx| {
                crate::settings::init(folder.join("settings.json"), cx);
                let client = Client::empty_for_tests(&folder, cx);
                client.update(cx, |client, cx| {
                    let active = hold_player(client, player, window, cx);
                    active.update(cx, |view, _| view.stage = stage);
                    let others = [Color::GREEN, Color::BLUE, Color::WHITE].map(|color| {
                        let (runtime, messages) = Runtime::observed();
                        hold_player(client, runtime, window, cx);
                        (color, messages)
                    });
                    client.layout = Layout::Grid;
                    client.show(window, cx);
                    for (color, messages) in std::iter::once((Color::RED, &messages))
                        .chain(others.iter().map(|(c, m)| (*c, m)))
                    {
                        let (tile, frames) = next_frame_request(messages);
                        frames.try_send(Surface::rendered(tile, color)).unwrap();
                        cx.spawn(async move |_, _| frames.closed().await).detach();
                    }
                });
                client
            },
            |cx, owner| {
                cx.update_window(owner, |_, window, cx| {
                    let client = window.root::<Client>().unwrap().unwrap();
                    client.update(cx, |client, cx| client.toggle_grid(window, cx));
                    let (full, frames) = next_frame_request(&messages);
                    window.on_next_frame(move |window, _| {
                        window.on_next_frame(move |_, cx| {
                            frames
                                .try_send(Surface::rendered(
                                    full,
                                    if stage.is_some() {
                                        Color::GREEN
                                    } else {
                                        Color::RED
                                    },
                                ))
                                .unwrap();
                            cx.spawn(async move |_| frames.closed().await).detach();
                        });
                    });
                })
                .unwrap();
            },
        );
        let change = recording.frames[change_frame]
            .bounds
            .expect("the grid disappeared");
        assert_eq!(change.size.width, px(921.));
        assert!(
            recording.frames[..change_frame]
                .iter()
                .all(|frame| frame.changed == 0)
        );
        assert_eq!(recording.settled_at(), mira_ui::FRAME * change_frame as u32);
    }

    #[gpui::test]
    fn rapid_grid_switches_follow_the_last_request(cx: &mut gpui::TestAppContext) {
        let (client, cx) = client_window(cx);
        cx.update(|window, cx| {
            client.update(cx, |client, cx| {
                client.set_layout(Layout::Grid, window, cx);
                assert!(client.layout == Layout::Grid);
                client.toggle_grid(window, cx);
            });
        });
        cx.update(|window, cx| window.simulate_next_frame(cx));
        cx.run_until_parked();
        assert!(client.read_with(cx, |client, _| client.layout == Layout::Single));
        cx.update(|window, cx| client.update(cx, |client, cx| client.toggle_grid(window, cx)));
        cx.update(|window, cx| window.simulate_next_frame(cx));
        cx.run_until_parked();
        assert!(client.read_with(cx, |client, _| client.layout == Layout::Grid));
    }

    #[test]
    fn a_background_tab_takes_the_selection_only_in_a_window_without_tabs() {
        assert!(Attention::Background.selects_new_tab(0));
        assert!(!Attention::Background.selects_new_tab(1));
        assert!(!Attention::Background.selects_new_tab(3));
        assert!(Attention::Front.selects_new_tab(0));
        assert!(Attention::Front.selects_new_tab(3));
    }

    #[gpui::test]
    async fn a_background_start_leaves_the_layout_of_a_window_the_user_has_seen(
        cx: &mut gpui::TestAppContext,
    ) {
        let folder =
            std::env::temp_dir().join(format!("mira-background-grid-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let accounts = folder.join("accounts.json");
        std::fs::write(
            &accounts,
            serde_json::json!({
                "accounts": [{ "name": "main", "username": "main", "password": "saved" }],
                "setups": [{
                    "name": "Farm",
                    "script": folder.join("farm.ts"),
                    "members": [{ "username": "main" }],
                    "launch": { "newWindow": true, "grid": true },
                }],
            })
            .to_string(),
        )
        .unwrap();
        cx.update(|cx| {
            mira_ui::init(cx);
            crate::settings::init(folder.join("settings.json"), cx);
            crate::script_inputs::init(folder.join("script-inputs.json"), cx);
            init(
                folder.clone(),
                accounts.clone(),
                reqwest::header::HeaderValue::from_static("test"),
                Armies::new(folder.join("armies")),
                cx,
            );
        });
        let saved = Accounts::open(accounts).unwrap();
        let setup = saved.setup_named("Farm").unwrap();
        let home = Home::Setup {
            id: setup.id(),
            name: "Farm".into(),
        };
        let start = async |attention, cx: &mut gpui::TestAppContext| {
            use crate::tabs::setup::{Conflicts, DispatchOutcome, StartMode};
            let started = cx.update(|cx| {
                super::super::start_saved_setup(
                    setup,
                    &saved,
                    StartMode::Fresh,
                    Conflicts::Ask,
                    attention,
                    cx,
                )
            });
            let Ok(started) = started else {
                panic!("the setup should start");
            };
            assert_eq!(started.await, DispatchOutcome::Reached);
            let window = cx.update(|cx| home_window(&home, cx)).unwrap();
            let layout = window.read_with(cx, |client, _| client.layout).unwrap();
            (window, layout)
        };

        let seen = cx
            .update(|cx| open(home.clone(), false, Attention::Front, cx))
            .await
            .unwrap();
        let (window, layout) = start(Attention::Background, cx).await;
        assert_eq!(window, seen);
        assert!(layout == Layout::Single);
        let (_, layout) = start(Attention::Front, cx).await;
        assert!(layout == Layout::Grid);

        seen.update(cx, |_, window, _| window.remove_window())
            .unwrap();
        let (window, layout) = start(Attention::Background, cx).await;
        assert_ne!(window, seen);
        assert!(layout == Layout::Grid);
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn grid_is_as_square_as_the_session_count_allows() {
        assert_eq!(grid_shape(1), (1, 1));
        assert_eq!(grid_shape(2), (2, 1));
        assert_eq!(grid_shape(3), (2, 2));
        assert_eq!(grid_shape(4), (2, 2));
        assert_eq!(grid_shape(5), (3, 2));
        assert_eq!(grid_shape(7), (3, 3));
    }
}
