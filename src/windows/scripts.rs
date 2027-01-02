use mira_ui::StyledExt as _;
use std::{
    cell::{Cell, LazyCell, OnceCell},
    collections::{HashMap, HashSet},
    fs,
    hash::BuildHasher as _,
    iter, mem,
    ops::Range,
    os::unix::fs::MetadataExt as _,
    path::{Path, PathBuf},
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};

use gpui::{
    AnyElement, App, AppContext as _, Context, Div, Entity, EntityId, FocusHandle, Focusable as _,
    FontWeight, Hsla, InteractiveElement as _, IntoElement, KeyDownEvent, ParentElement as _,
    Pixels, Render, ScrollHandle, SharedString, StatefulInteractiveElement as _, Styled as _,
    Subscription, Task, WeakEntity, Window, actions, div, linear_color_stop, linear_gradient,
    prelude::FluentBuilder as _, px, size,
};
use mira_ui::{
    ActiveTheme as _, FOCUS_SCOPE, Theme, Tone,
    components::{Disclosure, Empty, StatusLabel},
    h_flex,
    primitives::{
        Activity, Alert, Align, Button, DropdownMenu, HoverCard, Icon, Input, InputEvent, List,
        ListItem, Marquee, MenuItem, Numeric, Placement, Popover, Scrollbar, Side, Switch, Tab,
        Tabs, Toaster, ToggleGroup, VirtualList, VirtualListState,
        button::{Size, Variant},
        icon, small_icon,
        text_field::Find,
    },
    text_width,
    theme::RING_ROOM,
    v_flex,
};

use super::{
    Client, PlayerView,
    client::CloseSession,
    core_bots::CoreBotsPage,
    file_panel::{self, Pick},
    form::{muted, note, row, row_label, scroll_fade},
    inputs_form::{self, Edited, FormState, InputsForm, reveal_item},
    log_page::LogPage,
    package_dialogs::{PackageDialogs, PackageEvent, Pending},
    script::failure,
    script_form::{ROOM_NOTE, room_text, rows},
    shortcuts,
    shown_tab::{self, Followed, ShownTab, TabBinding, TabTool, ToolTarget},
    single_window::{self, Spec},
};
use crate::{
    accounts::AccountId,
    automation::{
        scripts::Settings as ScriptOptions,
        watchdog::{Rule, WatchdogAction},
    },
    domain::rooms::{PrivateRoom, Rooms},
    packages::{self, PackageStatus},
    script_inputs::{Declared, Supplied, Values},
    scripting::{
        self, Launch, Outcome, SkuaDiscovery,
        catalog::{ScriptSource, SourceKind, file_name},
    },
    settings::{self, CollapsedSources},
    tabs::{
        inspector::{self, InputRead},
        jobs::{Queue, ScriptPhase},
        presence::{PresenceChanged, TabSummaryChanged},
        queue::{QueueState, QueuedJob, QueuedJobId},
        script::ScriptHost,
        script_catalog::{self, LibraryEntry, LibrarySnapshot, ScriptCatalog},
        script_log::duration,
    },
};

actions!(mira, [LoadScript, AddToQueue]);

const CONTEXT: &str = "Scripts";

pub(super) fn bind_keys(cx: &mut App) {
    cx.bind_keys([gpui::KeyBinding::new(
        "cmd-enter",
        AddToQueue,
        Some(CONTEXT),
    )]);
}

const WIDTH: f32 = 880.0;
const HEIGHT: f32 = 560.0;
const MIN_WIDTH: f32 = 800.0;
const MIN_HEIGHT: f32 = 400.0;
const QUEUE_RUN_WIDTH: Pixels = px(104.0);
const QUALIFIER_SHRINK: f32 = 1000.0;
const PATIENCE: Duration = Duration::from_millis(150);
const SKUA_OPTIONS_DELAY: Duration = Duration::from_millis(350);

#[derive(Clone, Debug, PartialEq, Eq)]
struct Entry {
    source: Option<usize>,
    path: PathBuf,
    name: SharedString,
    folder: Option<SharedString>,
}

impl From<&LibraryEntry> for Entry {
    fn from(entry: &LibraryEntry) -> Self {
        Self {
            source: entry.source,
            path: entry.path.clone(),
            name: entry.name.clone(),
            folder: entry.folder.clone(),
        }
    }
}

struct About<'a> {
    name: SharedString,
    description: Option<SharedString>,
    tags: &'a [SharedString],
}

fn scope(library: &LibrarySnapshot, root: Option<&Path>, built_in: &Path) -> Option<Scope> {
    match root {
        None => Some(Scope::All),
        Some(root) if root == built_in => Some(Scope::BuiltIn),
        Some(root) => library
            .sources
            .iter()
            .position(|source| source.root == root)
            .map(Scope::Source),
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Row {
    Source(usize),
    Script(Entry),
}

struct Listing {
    scope: Scope,
    query: String,
    rows: Rc<[Row]>,
    selected: OnceCell<Option<usize>>,
}

fn script_paths(rows: &[Row]) -> impl Iterator<Item = &Path> + Clone {
    rows.iter().filter_map(|row| match row {
        Row::Script(entry) => Some(entry.path.as_path()),
        Row::Source(_) => None,
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Scope {
    All,
    BuiltIn,
    Source(usize),
}

impl Scope {
    fn entries(self, entries: &[LibraryEntry]) -> &[LibraryEntry] {
        let source = match self {
            Self::All => return entries,
            Self::BuiltIn => None,
            Self::Source(index) => Some(index),
        };
        // The catalog appends each source in order after the built-in scripts.
        let start = entries.partition_point(|entry| entry.source < source);
        let end = entries.partition_point(|entry| entry.source <= source);
        &entries[start..end]
    }
}

fn library_rows(
    entries: &[LibraryEntry],
    sources: &[ScriptSource],
    query: &str,
    scope: Scope,
) -> Vec<Row> {
    let entries = scope.entries(entries);
    let mut rows = Vec::new();
    if query.is_empty() {
        let headers = if scope == Scope::All {
            sources.len().min(entries.len())
        } else {
            0
        };
        rows.reserve(entries.len() + headers);
    }
    for group in entries.chunk_by(|a, b| a.source == b.source) {
        let header = group[0].source.filter(|_| scope == Scope::All);
        let all = query.is_empty()
            || header.is_some_and(|i| sources[i].name.to_lowercase().contains(query));
        let mut listed = group
            .iter()
            .filter(|entry| all || entry.matches(query))
            .peekable();
        if listed.peek().is_some() {
            rows.extend(header.map(Row::Source));
            rows.extend(listed.map(Entry::from).map(Row::Script));
        }
    }
    rows
}

fn source_headings(
    library: &LibrarySnapshot,
    (folders, installed): (&[SourceRow], &[SourceRow]),
) -> Rc<[(SharedString, Option<SharedString>)]> {
    let qualified: HashMap<&Path, SharedString> = folders
        .iter()
        .chain(installed)
        .filter_map(|row| Some((row.root.as_path(), row.qualifier.clone()?)))
        .collect();
    library
        .sources
        .iter()
        .map(|source| {
            (
                SharedString::from(&source.name),
                qualified.get(source.root.as_path()).cloned(),
            )
        })
        .collect()
}

pub(super) fn home_relative(path: &Path) -> SharedString {
    dirs::home_dir()
        .and_then(|home| path.strip_prefix(home).ok())
        .map_or_else(
            || path.display().to_string(),
            |rest| Path::new("~").join(rest).display().to_string(),
        )
        .into()
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Page {
    Library(Option<PathBuf>),
    CoreBots,
    Queue,
    Log,
}

const PAGES: [Page; 3] = [Page::Library(None), Page::Queue, Page::Log];
const SKUA_PAGES: [&str; 2] = ["Scripts", "CoreBots"];
const SKUA_ROOMS: &str = "Skua scripts use the room settings in CoreBots.";

#[derive(Clone)]
enum SourceState {
    Problem(SharedString),
    UpToDate,
    UpdateAvailable,
    UpdateFailed(SharedString),
}

impl SourceState {
    fn description(&self) -> SharedString {
        match self {
            SourceState::Problem(text) | SourceState::UpdateFailed(text) => text.clone(),
            SourceState::UpToDate => "Up to date".into(),
            SourceState::UpdateAvailable => "Update available".into(),
        }
    }
}

struct SourceRow {
    root: PathBuf,
    name: SharedString,
    qualifier: Option<SharedString>,
    description: Option<SharedString>,
    path: SharedString,
    release: Option<(&'static str, SharedString)>,
    state: Option<SourceState>,
}

fn release(kind: &SourceKind) -> Option<(&'static str, SharedString)> {
    match kind {
        SourceKind::Package {
            version: Some(version),
            ..
        } => Some(("Version", version.into())),
        _ => kind
            .origin()
            .map(|origin| ("Commit", origin.commit.clone().into())),
    }
}

fn qualifiers(rows: &[(SharedString, Vec<String>)]) -> Vec<Option<SharedString>> {
    let suffix = |segments: &[String], depth: usize| {
        let mut taken: Vec<&str> = segments.iter().take(depth).map(String::as_str).collect();
        taken.reverse();
        taken.join("/")
    };
    rows.iter()
        .map(|(name, segments)| {
            let rivals: Vec<&[String]> = rows
                .iter()
                .filter(|(other, _)| other == name)
                .map(|(_, segments)| segments.as_slice())
                .collect();
            if rivals.len() < 2 {
                return None;
            }
            let deepest = rivals.iter().map(|segments| segments.len()).max()?;
            let depth = (1..=deepest)
                .find(|&depth| {
                    let mine = suffix(segments, depth);
                    rivals
                        .iter()
                        .filter(|other| suffix(other, depth) == mine)
                        .count()
                        == 1
                })
                .unwrap_or(deepest);
            Some(suffix(segments, depth).into())
        })
        .collect()
}

fn parent_segments(root: &Path) -> Vec<String> {
    root.parent()
        .map(|parent| {
            home_relative(parent)
                .split('/')
                .rev()
                .filter(|segment| !segment.is_empty())
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

fn source_mark(theme: &Theme, state: &SourceState) -> Option<impl IntoElement> {
    let (glyph, label, tone) = match state {
        SourceState::Problem(_) => (Icon::CircleAlert, "Problem", Tone::Danger),
        SourceState::UpdateFailed(_) => (Icon::TriangleAlert, "Update problem", Tone::Warning),
        SourceState::UpToDate | SourceState::UpdateAvailable => return None,
    };
    Some(
        div()
            .id(label)
            .debug_selector(|| "source-mark".into())
            .role(gpui::Role::Image)
            .aria_label(label)
            .flex_none()
            .flex()
            .items_center()
            .child(icon(glyph, theme.tone(tone).0).size(px(12.0))),
    )
}

pub(super) fn open(
    client: Entity<Client>,
    folder: PathBuf,
    types: PathBuf,
    target: ToolTarget,
    cx: &mut App,
) {
    shown_tab::open(
        Spec {
            name: "scripts",
            title: "Scripts",
            size: size(px(WIDTH), px(HEIGHT)),
            min_size: size(px(MIN_WIDTH), px(MIN_HEIGHT)),
            root: |scripts: &ScriptsWindow| &scripts.focus,
        },
        client,
        target,
        move |client, target, window, cx| {
            let scripts =
                cx.new(|cx| ScriptsWindow::new(client, folder, types, target, window, cx));
            window.focus(&scripts.read(cx).search.focus_handle(cx), cx);
            scripts
        },
        cx,
    );
}

pub(super) fn load(cx: &mut App) {
    let scripts = single_window::shown::<ScriptsWindow>(cx);
    match scripts.filter(|scripts| cx.active_window() == Some((*scripts).into())) {
        Some(scripts) => {
            let _ = scripts.update(cx, |scripts, window, cx| {
                if scripts.shown.is_some() && scripts.can_run(cx) {
                    scripts.choose_file(window, cx);
                }
            });
        }
        None => super::client::load_script(cx),
    }
}

pub(super) struct ScriptsWindow {
    client: Followed,
    focus: FocusHandle,
    results_focus: FocusHandle,
    #[cfg(test)]
    launches: Option<Vec<(EntityId, PathBuf)>>,
    tab: ToolTarget,
    shown: Option<ShownTab>,
    folder: PathBuf,
    skua: PathBuf,
    types: PathBuf,
    library: Option<Arc<LibrarySnapshot>>,
    listing: Cell<Option<Listing>>,
    scanning: Option<Task<()>>,
    search: Entity<Input>,
    room: Entity<Input>,
    shown_rooms: Option<Rooms>,
    minutes: [Entity<Input>; 2],
    shown_minutes: Option<[u32; 2]>,
    picks: HashMap<PathBuf, u64>,
    pick_order: u64,
    page: Page,
    library_views: HashMap<Option<PathBuf>, LibraryNavigation>,
    search_view: LibraryNavigation,
    queues: HashMap<EntityId, QueueNavigation>,
    chosen: Option<(Option<PathBuf>, PathBuf)>,
    forms: HashMap<FormKey, Form>,
    generation: u64,
    loading: HashMap<PathBuf, Task<()>>,
    declarations: HashMap<PathBuf, InputRead>,
    skua_options: HashMap<PathBuf, Arc<SkuaOptions>>,
    unfinished: HashMap<FormKey, inputs_form::Unfinished>,
    retry_button: Option<(FormKey, FocusHandle)>,
    inspecting: Option<Inspection>,
    visible: Range<usize>,
    waiting: Option<(PathBuf, Instant, Task<()>)>,
    folder_scroll: ScrollHandle,
    package_scroll: ScrollHandle,
    package_dialogs: Entity<PackageDialogs>,
    core_bots: Entity<CoreBotsPage>,
    log: Entity<LogPage>,
    toasts: Entity<Toaster>,
    dotnet: Option<Entity<super::dotnet::Setup>>,
    _view_changes: Option<Vec<Subscription>>,
    _subscriptions: Vec<Subscription>,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum FormKey {
    Script(PathBuf),
    Entry(QueuedJobId),
}

struct Form {
    source: FormSource,
    inputs: Entity<InputsForm>,
    _watch: Vec<Subscription>,
}

enum FormSource {
    Static(u64),
    Skua(Arc<SkuaOptions>),
    Failed(u64),
}

#[derive(Default)]
struct LibraryNavigation {
    list: VirtualListState,
    displayed: Option<Entry>,
    detail: ScrollHandle,
    error_cursor: Cell<Option<usize>>,
    fallback: Option<(PathBuf, u64)>,
}

fn pick_rank(
    path: &Path,
    picks: &HashMap<PathBuf, u64>,
    fallback: Option<&(PathBuf, u64)>,
) -> Option<u64> {
    picks.get(path).copied().max(
        fallback
            .filter(|(next, _)| next == path)
            .map(|(_, order)| *order),
    )
}

fn remember_neighbor<'a>(
    navigation: &mut LibraryNavigation,
    previous: impl Iterator<Item = &'a Path> + Clone,
    picks: &HashMap<PathBuf, u64>,
    present: impl Fn(&Path) -> bool,
) {
    let Some((index, path, order)) = previous
        .clone()
        .enumerate()
        .map(|(index, path)| {
            (
                index,
                path,
                pick_rank(path, picks, navigation.fallback.as_ref()),
            )
        })
        .max_by_key(|(index, _, order)| (*order, std::cmp::Reverse(*index)))
    else {
        return;
    };
    if !present(path) {
        let previous: Vec<_> = previous.collect();
        navigation.fallback = previous[index + 1..]
            .iter()
            .chain(previous[..index].iter().rev())
            .find(|path| present(path))
            .map(|path| (path.to_path_buf(), order.unwrap_or(0)));
    }
}

#[derive(Default)]
struct QueueNavigation {
    selected: Option<(QueuedJobId, usize)>,
    list: ScrollHandle,
    detail: ScrollHandle,
    _release: Option<Subscription>,
}

impl QueueNavigation {
    fn locate(&self, at: impl Fn(usize) -> Option<QueuedJobId>) -> Option<(QueuedJobId, usize)> {
        let Some((wanted, previous)) = self.selected else {
            return at(0).map(|id| (id, 0));
        };
        if at(previous) == Some(wanted) {
            return self.selected;
        }
        let mut fallback = None;
        for (index, id) in (0..).map_while(at).enumerate() {
            if id == wanted {
                return Some((id, index));
            }
            if index <= previous {
                fallback = Some((id, index));
            }
        }
        fallback
    }

    fn index(&self, queue: &[QueuedJob]) -> Option<usize> {
        self.locate(|i| queue.get(i).map(|job| job.id))
            .map(|(_, index)| index)
    }

    #[cfg(test)]
    fn pick(&mut self, index: Option<usize>, queue: &[QueuedJob]) {
        self.select(index.and_then(|index| Some((queue.get(index)?.id, index))));
    }

    fn select(&mut self, selection: Option<(QueuedJobId, usize)>) {
        if self.selected.map(|(id, _)| id) != selection.map(|(id, _)| id) {
            self.detail = ScrollHandle::new();
        }
        self.selected = selection;
    }

    fn after_removal(
        &mut self,
        previous: &[QueuedJobId],
        selected: usize,
        remaining: impl Iterator<Item = QueuedJobId>,
    ) {
        let positions: HashMap<_, _> = remaining.enumerate().map(|(i, id)| (id, i)).collect();
        let neighbor = previous[selected..]
            .iter()
            .chain(previous[..selected].iter().rev())
            .find_map(|id| positions.get(id).map(|&index| (*id, index)));
        self.select(neighbor);
    }
}

enum Load<'a> {
    Shown(&'a Path),
    Ahead(&'a Path),
    Queued(&'a QueuedJob),
}

struct Inspection {
    script: PathBuf,
    entry: Option<QueuedJobId>,
    _cancel: tokio::sync::oneshot::Sender<()>,
    recheck: Rc<Cell<bool>>,
    _task: Task<()>,
}

struct SkuaOptions {
    entry: PathBuf,
    root: SkuaRoot,
    described: scripting::SkuaDescribed,
    sources: scripting::SkuaSources,
}

#[derive(PartialEq, Eq)]
struct SkuaRoot {
    path: PathBuf,
    directory: Option<(u64, u64)>,
}

impl SkuaRoot {
    fn locate(entry: &Path, skua: &Path) -> Self {
        let (path, _) = scripting::locate_skua(entry, skua);
        Self {
            path: path.to_owned(),
            directory: fs::metadata(path).ok().map(|dir| (dir.dev(), dir.ino())),
        }
    }
}

impl SkuaOptions {
    fn unchanged<'a>(&'a self, skua: &Path, scan: &mut scripting::SkuaSourceScan<'a>) -> bool {
        self.root == SkuaRoot::locate(&self.entry, skua) && self.sources.unchanged(scan)
    }
}

impl TabTool for ScriptsWindow {
    fn binding(&mut self) -> TabBinding<'_> {
        TabBinding {
            client: &mut self.client,
            target: &mut self.tab,
            shown: &mut self.shown,
        }
    }

    fn show(&mut self, cx: &mut Context<Self>) {
        let switched = shown_tab::refresh(self, |_, _| Vec::new(), cx);
        if switched {
            self.switched(cx);
        }
    }

    fn on_activation(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if window.is_window_active() && self.scanning.is_none() {
            self.rescan(cx);
        }
    }
}

impl ScriptsWindow {
    fn new(
        client: Entity<Client>,
        folder: PathBuf,
        types: PathBuf,
        tab: ToolTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let search = cx.new(|cx| {
            Input::new("Search scripts", cx)
                .placeholder("Search")
                .search()
        });
        let room = cx.new(|cx| Input::new("Room", cx).placeholder("Random"));
        let minutes = WatchdogRule::ALL.map(|rule| cx.new(|cx| rule.minutes_input(cx)));
        let toasts = Toaster::new(window, cx);
        let package_dialogs = cx.new(|cx| PackageDialogs::new(toasts.clone(), cx));
        let skua = packages::packages(cx).read(cx).skua_scripts();
        let core_bots = cx.new(|cx| CoreBotsPage::new(skua.clone(), window, cx));
        let dotnet = super::dotnet::Setup::current(cx);
        if let Some(setup) = &dotnet {
            cx.observe(setup, |_, _, cx| cx.notify()).detach();
        }
        let mut subscriptions = vec![
            cx.observe(&packages::packages(cx), |_, _, cx| cx.notify()),
            cx.subscribe(&package_dialogs, |this, _, event: &PackageEvent, cx| {
                if let PackageEvent::Installed(root) = event
                    && matches!(this.page, Page::Library(_))
                {
                    this.set_page(Page::Library(Some(root.clone())), cx);
                }
                this.rescan(cx);
            }),
            cx.subscribe_in(
                &search,
                window,
                |this, _, event: &InputEvent, window, cx| match event {
                    InputEvent::Changed => {
                        this.search_view = LibraryNavigation::default();
                        this.forget_selection();
                        cx.notify();
                    }
                    InputEvent::Submitted => {
                        if !matches!(this.shown_page(cx), Page::Library(_))
                            || this.chosen_file(cx).is_some()
                        {
                            return;
                        }
                        let (rows, selected) = this.listed(cx);
                        if let Some(index) = selected
                            && let Row::Script(entry) = &rows[index]
                            && let Some(navigation) = this.library_navigation(cx)
                        {
                            navigation.list.reveal(index);
                            this.pick(entry.path.clone());
                            window.focus(&this.results_focus, cx);
                            cx.notify();
                        }
                    }
                },
            ),
            cx.subscribe_in(&room, window, |this, room, event, window, cx| {
                let text = room.read(cx).text().trim().to_owned();
                let parsed = PrivateRoom::parse(&text);
                let valid = text.is_empty() || parsed.is_some();
                let private = matches!(
                    this.options(cx).map(|options| options.rooms),
                    Some(Rooms::Private { .. })
                );
                match event {
                    InputEvent::Changed if valid && private => {
                        this.change_options(cx, |options| {
                            options.rooms = Rooms::Private { room: parsed };
                        });
                    }
                    InputEvent::Changed => {}
                    InputEvent::Submitted if valid => window.blur(cx),
                    InputEvent::Submitted => {}
                }
                room.update(cx, |input, cx| {
                    input.set_invalid(matches!(event, InputEvent::Submitted) && !valid, cx);
                });
            }),
            cx.on_blur(&room.focus_handle(cx), window, |this, _, cx| {
                this.show_saved_room(cx);
            }),
            cx.observe_window_activation(window, Self::on_activation),
            cx.observe_global::<ScriptCatalog>(|this, cx| {
                if this.scanning.is_none() {
                    this.sync_library(None, cx);
                }
                cx.notify();
            }),
            cx.observe_global::<crate::script_inputs::ScriptInputStore>(|_, cx| cx.notify()),
        ];
        for rule in WatchdogRule::ALL {
            let input = &minutes[rule as usize];
            subscriptions.push(cx.subscribe_in(
                input,
                window,
                move |this, _, event, window, cx| {
                    if let InputEvent::Submitted = event {
                        this.commit_minutes(rule, cx);
                        window.blur(cx);
                    }
                },
            ));
            subscriptions.push(
                cx.on_blur(&input.focus_handle(cx), window, move |this, _, cx| {
                    this.commit_minutes(rule, cx);
                }),
            );
        }
        let mut scripts = Self {
            client: Followed::new(client, cx),
            focus: cx.focus_handle(),
            results_focus: cx.focus_handle(),
            #[cfg(test)]
            launches: None,
            tab,
            shown: None,
            skua,
            folder,
            types,
            library: None,
            listing: Cell::new(None),
            scanning: None,
            search,
            room,
            shown_rooms: None,
            minutes,
            shown_minutes: None,
            picks: HashMap::new(),
            pick_order: 0,
            page: Page::Library(None),
            library_views: HashMap::new(),
            search_view: LibraryNavigation::default(),
            queues: HashMap::new(),
            chosen: None,
            forms: HashMap::new(),
            generation: 0,
            loading: HashMap::new(),
            declarations: HashMap::new(),
            skua_options: HashMap::new(),
            unfinished: HashMap::new(),
            retry_button: None,
            inspecting: None,
            visible: 0..0,
            waiting: None,
            folder_scroll: ScrollHandle::new(),
            package_scroll: ScrollHandle::new(),
            package_dialogs,
            core_bots,
            log: cx.new(LogPage::new),
            toasts,
            dotnet,
            _view_changes: None,
            _subscriptions: subscriptions,
        };
        scripts.show(cx);
        scripts.rescan(cx);
        scripts
    }

    fn switched(&mut self, cx: &mut Context<Self>) {
        if let Some(load) = &self.inspecting
            && load.entry.is_some()
        {
            self.inspecting = None;
            self.retry_button = None;
        }
        self._view_changes = self.view().map(|view| {
            vec![
                cx.subscribe(&view, |this, _, change: &TabSummaryChanged, cx| {
                    if matches!(change, TabSummaryChanged::State) {
                        this.follow_saved_room(cx);
                        this.follow_saved_minutes(cx);
                        this.refresh_core_bots(cx);
                    }
                    cx.notify();
                }),
                cx.subscribe(&view, |this, _, _: &PresenceChanged, cx| {
                    this.refresh_core_bots(cx)
                }),
            ]
        });
        let log = self.view().map(|view| view.read(cx).script_log.clone());
        self.log.update(cx, |page, cx| page.show(log, cx));
        self.show_saved_room(cx);
        self.show_saved_minutes(cx);
        if self.page == Page::CoreBots {
            self.show_core_bots(cx);
        }
    }

    fn refresh_core_bots(&mut self, cx: &mut Context<Self>) {
        if self.page == Page::CoreBots {
            let account = self.account(cx);
            let view = self.shown.as_ref().and_then(ShownTab::player);
            self.core_bots
                .update(cx, |page, cx| page.refresh(account, view, cx));
        }
    }

    fn show_core_bots(&mut self, cx: &mut Context<Self>) {
        let account = self.account(cx);
        let view = self.shown.as_ref().and_then(ShownTab::player);
        self.core_bots
            .update(cx, |page, cx| page.show(account, view, cx));
    }

    fn account(&self, cx: &App) -> Option<AccountId> {
        self.view()?.read(cx).settings_account.clone()
    }

    fn view(&self) -> Option<Entity<PlayerView>> {
        self.shown.as_ref()?.view.upgrade()
    }

    fn available(&self) -> bool {
        self.shown.as_ref().is_some_and(ShownTab::available)
    }

    fn can_run(&self, cx: &App) -> bool {
        self.view()
            .is_none_or(|view| view.read(cx).script.status().can_run)
    }

    fn run_status(&self, cx: &App) -> Option<(u64, RunStatus)> {
        let tab = self.view()?;
        let view = tab.read(cx);
        let status = status_of(view, cx)?;
        let shown = view.script.status().shown.as_ref()?;
        // The queue may advance to a different job with the same name or path.
        let queued = view.script.status().queued;
        let id =
            self.picks
                .hasher()
                .hash_one((tab.entity_id(), &shown.entry, shown.time(), queued));
        Some((id, status))
    }

    fn set_private_rooms(&mut self, on: bool, cx: &mut Context<Self>) {
        let rooms = if on {
            Rooms::Private {
                room: PrivateRoom::parse(self.room.read(cx).text()),
            }
        } else {
            Rooms::Public
        };
        self.change_options(cx, |options| options.rooms = rooms);
    }

    fn follow_saved_room(&mut self, cx: &mut Context<Self>) {
        let rooms = self.options(cx).map(|options| options.rooms);
        if mem::replace(&mut self.shown_rooms, rooms) == rooms {
            return;
        }
        if let Some(Rooms::Private { room }) = rooms
            && PrivateRoom::parse(self.room.read(cx).text()) != room
        {
            self.room.update(cx, |input, cx| {
                input.set_text(room_text(Rooms::Private { room }), cx);
                input.set_invalid(false, cx);
            });
        }
    }

    fn show_saved_room(&mut self, cx: &mut Context<Self>) {
        self.shown_rooms = self.options(cx).map(|options| options.rooms);
        let text = room_text(self.shown_rooms.unwrap_or_default());
        self.room.update(cx, |input, cx| {
            input.set_text(text, cx);
            input.set_invalid(false, cx);
        });
        cx.notify();
    }

    fn saved_minutes(&self, cx: &App) -> Option<[u32; 2]> {
        let options = self.options(cx)?;
        Some(WatchdogRule::ALL.map(|rule| rule.saved(options).minutes))
    }

    fn follow_saved_minutes(&mut self, cx: &mut Context<Self>) {
        if self.saved_minutes(cx) != self.shown_minutes {
            self.show_saved_minutes(cx);
        }
    }

    fn show_saved_minutes(&mut self, cx: &mut Context<Self>) {
        self.shown_minutes = self.saved_minutes(cx);
        let defaults = ScriptOptions::default();
        for rule in WatchdogRule::ALL {
            let minutes = self
                .shown_minutes
                .map_or(rule.saved(defaults).minutes, |shown| shown[rule as usize]);
            self.minutes[rule as usize].update(cx, |input, cx| {
                input.set_text(minutes.to_string(), cx);
            });
        }
        cx.notify();
    }

    fn commit_minutes(&mut self, rule: WatchdogRule, cx: &mut Context<Self>) {
        if let Ok(minutes) = self.minutes[rule as usize].read(cx).text().trim().parse() {
            self.change_options(cx, |options| rule.rule(options).minutes = minutes);
        }
        self.show_saved_minutes(cx);
    }

    fn options(&self, cx: &App) -> Option<ScriptOptions> {
        let view = self.view()?;
        let view = view.read(cx);
        view.settings_account
            .is_some()
            .then(|| view.automation.scripts())
    }

    fn change_options(&mut self, cx: &mut Context<Self>, edit: impl FnOnce(&mut ScriptOptions)) {
        if let Some(view) = self.view() {
            view.read(cx).change_script_options(edit);
        }
        cx.notify();
    }

    fn rescan(&mut self, cx: &mut Context<Self>) {
        let scan = ScriptCatalog::refresh(cx);
        self.refresh_forms(Some(scan), cx);
    }

    fn refresh_forms(&mut self, scan: Option<script_catalog::Scan>, cx: &mut Context<Self>) {
        if let Some(load) = &self.inspecting {
            load.recheck.set(true);
        }
        let inputs = crate::script_inputs::changed_paths(cx);
        let options: Vec<_> = self.skua_options.values().cloned().collect();
        let skua = self.skua.clone();
        let links = scan.map(|scan| (scan, self.types.clone(), scripting::begin_package_link()));
        self.scanning = Some(cx.spawn(async move |this, cx| {
            let (checked, changed) = cx
                .background_spawn(async move {
                    let checked = if let Some((scan, types, revision)) = links {
                        let library = scan.await;
                        scripting::link_types(library.type_folders(), &types);
                        scripting::link_importable(&types, &library.importable, revision);
                        Some(library)
                    } else {
                        None
                    };
                    let mut stamps = scripting::SkuaSourceScan::default();
                    let mut changed = Vec::new();
                    for options in &options {
                        if !options.unchanged(&skua, &mut stamps) {
                            changed.push(options.clone());
                        }
                    }
                    (checked, changed)
                })
                .await;
            let retargeted = inputs.await;
            let _ = this.update(cx, |this, cx| {
                this.scanning = None;
                this.generation += 1;
                this.loading.clear();
                this.declarations.clear();
                crate::script_inputs::refresh_paths(retargeted, cx);
                if !changed.is_empty() {
                    for previous in changed {
                        if this
                            .skua_options
                            .get(&previous.entry)
                            .is_some_and(|current| Arc::ptr_eq(current, &previous))
                        {
                            this.skua_options.remove(&previous.entry);
                        }
                    }
                    this.forms.retain(|key, form| {
                        if let FormSource::Skua(options) = &form.source
                            && !this.skua_options.contains_key(&options.entry)
                        {
                            if let Some(draft) = form.inputs.update(cx, |inputs, _| inputs.detach())
                            {
                                this.unfinished.insert(key.clone(), draft);
                            }
                            return false;
                        }
                        true
                    });
                }
                this.sync_library(checked.as_ref(), cx);
                cx.notify();
            });
        }));
    }

    fn sync_library(&mut self, checked: Option<&Arc<LibrarySnapshot>>, cx: &mut Context<Self>) {
        let Some(scanned) = ScriptCatalog::latest(cx) else {
            return;
        };
        if self
            .library
            .as_ref()
            .is_some_and(|old| Arc::ptr_eq(old, &scanned))
        {
            return;
        }
        let present = |path: &Path| scanned.entry(path).is_some();
        if let Some(old) = &self.library {
            for (source, navigation) in &mut self.library_views {
                let Some(scope) = scope(old, source.as_deref(), &self.folder) else {
                    continue;
                };
                let previous = scope
                    .entries(&old.entries)
                    .iter()
                    .map(|entry| entry.path.as_path());
                remember_neighbor(navigation, previous, &self.picks, present);
            }
            if self.searching(cx) {
                let previous = self.rows(cx);
                let query = self.search.read(cx).text().trim().to_lowercase();
                let current = library_rows(&scanned.entries, &scanned.sources, &query, Scope::All);
                let matches: HashSet<_> = script_paths(&current).collect();
                remember_neighbor(
                    &mut self.search_view,
                    script_paths(&previous),
                    &self.picks,
                    |path| matches.contains(path),
                );
            }
            self.picks.retain(|path, _| present(path));
        }
        let missing = match &self.page {
            Page::Library(root) => scope(&scanned, root.as_deref(), &self.folder).is_none(),
            Page::CoreBots => !scanned
                .sources
                .iter()
                .any(|source| matches!(source.kind, SourceKind::Skua { .. })),
            Page::Queue | Page::Log => false,
        };
        if missing {
            self.page = Page::Library(None);
        }
        if self.library.is_none()
            && let Some(path) = self
                .view()
                .and_then(|view| view.read(cx).script.entry().cloned())
                .filter(|path| present(path))
        {
            self.picks.insert(path, 0);
        }
        if checked.is_none_or(|library| !Arc::ptr_eq(library, &scanned)) {
            self.refresh_forms(None, cx);
        }
        self.listing.take();
        self.library = Some(scanned);
    }

    fn selection(&self, rows: &[Row], cx: &App) -> Option<usize> {
        let fallback = self
            .library_navigation(cx)
            .and_then(|view| view.fallback.as_ref());
        rows.iter()
            .enumerate()
            .filter_map(|(index, row)| match row {
                Row::Script(entry) => Some((index, pick_rank(&entry.path, &self.picks, fallback))),
                Row::Source(_) => None,
            })
            .max_by_key(|(index, order)| (*order, std::cmp::Reverse(*index)))
            .map(|(index, _)| index)
    }

    fn forget_selection(&mut self) {
        if let Some(listing) = self.listing.get_mut() {
            listing.selected.take();
        }
    }

    fn pick(&mut self, path: PathBuf) {
        self.forget_selection();
        self.pick_order += 1;
        self.picks.insert(path, self.pick_order);
        self.chosen = None;
    }

    fn rows(&self, cx: &App) -> Rc<[Row]> {
        self.listed(cx).0
    }

    fn listed(&self, cx: &App) -> (Rc<[Row]>, Option<usize>) {
        let Some(library) = &self.library else {
            return Default::default();
        };
        let page = self.shown_page(cx);
        let root = match &page {
            Page::Library(root) => root.as_deref(),
            _ => None,
        };
        let Some(scope) = scope(library, root, &self.folder) else {
            return Default::default();
        };
        let query = self.search.read(cx).text().trim().to_lowercase();
        let listing = self
            .listing
            .take()
            .filter(|listing| listing.scope == scope && listing.query == query)
            .unwrap_or_else(|| Listing {
                rows: library_rows(&library.entries, &library.sources, &query, scope).into(),
                selected: OnceCell::new(),
                scope,
                query,
            });
        let selected = *listing
            .selected
            .get_or_init(|| self.selection(&listing.rows, cx));
        let rows = listing.rows.clone();
        self.listing.set(Some(listing));
        (rows, selected)
    }

    fn searching(&self, cx: &App) -> bool {
        !self.search.read(cx).text().trim().is_empty()
    }

    fn shown_page(&self, cx: &App) -> Page {
        if self.searching(cx) {
            Page::Library(None)
        } else {
            self.page.clone()
        }
    }

    fn source_root(&self, cx: &App) -> Option<PathBuf> {
        match self.shown_page(cx) {
            Page::Library(root) => root,
            Page::CoreBots => Some(self.skua.clone()),
            Page::Queue | Page::Log => None,
        }
    }

    fn set_page(&mut self, page: Page, cx: &mut Context<Self>) {
        let searching = self.searching(cx);
        if page == self.page && !searching {
            return;
        }
        if searching {
            self.search.update(cx, |search, cx| search.set_text("", cx));
        }
        self.listing.take();
        self.page = page;
        if self.page == Page::CoreBots {
            self.show_core_bots(cx);
        }
        cx.notify();
    }

    fn run_selected(&mut self, cx: &mut Context<Self>) {
        if !self.can_run(cx) || !matches!(self.shown_page(cx), Page::Library(_)) {
            return;
        }
        let (Some(view), Some((entry, values))) = (self.view(), self.launch(cx)) else {
            return;
        };
        #[cfg(test)]
        if let Some(launches) = &mut self.launches {
            launches.push((view.entity_id(), entry));
            return;
        }
        let launch = Launch {
            entry,
            inputs: Supplied::Values(values),
        };
        view.update(cx, |view, cx| view.start_script(launch, cx));
    }

    pub(super) fn stop(&mut self, cx: &mut Context<Self>) {
        if let Some(view) = self.view() {
            view.update(cx, |view, cx| view.stop_script(cx));
        }
    }

    fn step(&mut self, by: isize, cx: &mut Context<Self>) {
        if !matches!(self.shown_page(cx), Page::Library(_)) {
            return;
        }
        let (rows, selected) = self.listed(cx);
        let Some(mut index) = selected else {
            return;
        };
        while let Some(next) = index
            .checked_add_signed(by)
            .filter(|next| *next < rows.len())
        {
            index = next;
            if let Row::Script(entry) = &rows[index] {
                self.pick(entry.path.clone());
                cx.notify();
                return;
            }
        }
    }

    fn open_panel(
        &mut self,
        pick: Pick,
        prompt: &'static str,
        window: &Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, PathBuf, &mut Context<Self>) + 'static,
    ) {
        let chosen = file_panel::open(pick, prompt, window, cx);
        cx.spawn(async move |this, cx| {
            let Some(path) = chosen.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| then(this, path, cx));
        })
        .detach();
    }

    fn choose_file(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.open_panel(Pick::File, "Choose", window, cx, |this, path, cx| {
            let source = match &this.page {
                Page::Library(source) => source.clone(),
                _ => None,
            };
            this.set_page(Page::Library(source.clone()), cx);
            this.chosen = Some((source, path));
            cx.notify();
        });
    }

    fn show_folder(&mut self, folder: &Path, cx: &mut Context<Self>) {
        if folder == self.folder
            && let Err(error) = fs::create_dir_all(folder)
        {
            tracing::warn!(%error, path = %folder.display(), "couldn't create the scripts folder");
            return;
        }
        cx.open_with_system(folder);
    }

    fn add_folder(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.open_panel(Pick::Folder, "Add", window, cx, |this, folder, cx| {
            if folder != this.folder {
                settings::add_script_folder(folder, cx);
                this.rescan(cx);
            }
        });
    }

    fn remove_folder(&mut self, folder: &Path, cx: &mut Context<Self>) {
        settings::remove_script_folder(folder, cx);
        self.rescan(cx);
    }

    fn locate_folder(&mut self, old: PathBuf, window: &Window, cx: &mut Context<Self>) {
        self.open_panel(
            Pick::Folder,
            "Choose",
            window,
            cx,
            move |this, folder, cx| {
                if folder != this.folder {
                    settings::replace_script_folder(&old, folder, cx);
                    this.rescan(cx);
                }
            },
        );
    }

    fn source_rows(&self, cx: &App) -> (Vec<SourceRow>, Vec<SourceRow>) {
        let library = self.library.as_ref();
        let built_in = SourceRow {
            root: self.folder.clone(),
            name: file_name(&self.folder).into(),
            qualifier: None,
            description: None,
            path: home_relative(&self.folder),
            release: None,
            state: None,
        };
        let packages = packages::packages(cx).read(cx);
        let (folders, installed): (Vec<&ScriptSource>, Vec<&ScriptSource>) = library
            .map_or(&[][..], |library| library.sources.as_slice())
            .iter()
            .partition(|source| source.kind == SourceKind::Folder);
        let row = |source: &ScriptSource| {
            let status = match source.kind {
                SourceKind::Folder => None,
                SourceKind::Package { .. } | SourceKind::Skua { .. } => {
                    packages.status(&source.root)
                }
            };
            let state = match (&source.problem, status) {
                (Some(problem), _) => Some(SourceState::Problem(problem.into())),
                (None, Some(PackageStatus::Current)) => Some(SourceState::UpToDate),
                (None, Some(PackageStatus::Available(_))) => Some(SourceState::UpdateAvailable),
                (None, Some(PackageStatus::Failed(message))) => {
                    Some(SourceState::UpdateFailed(message.clone().into()))
                }
                (None, None) => None,
            };
            SourceRow {
                root: source.root.clone(),
                name: SharedString::from(&source.name),
                qualifier: None,
                description: match &source.kind {
                    SourceKind::Package { description, .. } => description.as_ref().map(Into::into),
                    SourceKind::Folder | SourceKind::Skua { .. } => None,
                },
                path: home_relative(&source.root),
                release: release(&source.kind),
                state,
            }
        };
        let qualify = |mut rows: Vec<SourceRow>, segments: fn(&Path) -> Vec<String>| {
            let keys: Vec<(SharedString, Vec<String>)> = rows
                .iter()
                .map(|row| (row.name.clone(), segments(&row.root)))
                .collect();
            for (row, qualifier) in rows.iter_mut().zip(qualifiers(&keys)) {
                row.qualifier = qualifier;
            }
            rows
        };
        (
            qualify(
                iter::once(built_in)
                    .chain(folders.into_iter().map(row))
                    .collect(),
                parent_segments,
            ),
            qualify(installed.into_iter().map(row).collect(), |root| {
                vec![file_name(root)]
            }),
        )
    }

    fn source_actions(&self, root: &Path, this: &WeakEntity<Self>, cx: &App) -> Vec<MenuItem> {
        let source = self
            .library
            .as_ref()
            .and_then(|library| library.sources.iter().find(|source| source.root == root));
        let readable = source
            .is_none_or(|source| source.problem.is_none() || source.kind != SourceKind::Folder);
        let mut items = Vec::new();
        if readable {
            let (this, root) = (this.clone(), root.to_owned());
            items.push(MenuItem::action("Show in Finder", move |_, cx| {
                let _ = this.update(cx, |this, cx| this.show_folder(&root, cx));
            }));
        }
        let Some(source) = source else {
            return items;
        };
        if source.kind == SourceKind::Folder {
            let this = this.clone();
            let root = root.to_owned();
            items.push(MenuItem::action("Remove from library", move |_, cx| {
                let _ = this.update(cx, |this, cx| this.remove_folder(&root, cx));
            }));
            return items;
        }
        if let Some(origin) = source.kind.origin() {
            let url = origin.url.clone();
            items.push(MenuItem::action("Open on GitHub", move |_, cx| {
                cx.open_url(&url);
            }));
        }
        let dialogs = self.package_dialogs.clone();
        let (root, name) = (source.root.clone(), SharedString::from(&source.name));
        items.push(
            MenuItem::action("Uninstall…", move |_, cx| {
                dialogs.update(cx, |dialogs, cx| {
                    dialogs.open_uninstall(root.clone(), name.clone(), cx)
                });
            })
            .disabled(packages::packages(cx).read(cx).activity().is_some()),
        );
        items
    }

    fn open_file(&self, theme: &Theme, cx: &mut Context<Self>) -> Button {
        let label = "Choose a file…";
        Button::new("open-file", label)
            .variant(Variant::Ghost)
            .w_full()
            .disabled(self.shown.is_none() || !self.can_run(cx))
            .child(
                h_flex().flex_1().justify_between().child(label).children(
                    shortcuts::keys_for(&LoadScript, cx)
                        .map(|keys| div().text_color(theme.muted_foreground).child(keys)),
                ),
            )
            .on_click(cx.listener(|this, _, window, cx| this.choose_file(window, cx)))
    }

    fn pending_updates(&self, cx: &App) -> Vec<Pending> {
        let state = packages::packages(cx).read(cx);
        self.library
            .iter()
            .flat_map(|library| &library.sources)
            .filter_map(|source| {
                let origin = source.kind.origin()?;
                let Some(PackageStatus::Available(to)) = state.status(&source.root) else {
                    return None;
                };
                Some(Pending {
                    root: source.root.clone(),
                    name: SharedString::from(&source.name),
                    from: origin.commit.clone().into(),
                    to: to.short().to_owned().into(),
                })
            })
            .collect()
    }

    fn package_updates(&self, cx: &App) -> Option<AnyElement> {
        let state = packages::packages(cx).read(cx);
        let working = matches!(
            state.activity(),
            Some(packages::Activity::Checking | packages::Activity::Updating(_))
        );
        let pending = self.pending_updates(cx);
        if pending.is_empty() {
            let checkable = self
                .library
                .iter()
                .flat_map(|library| &library.sources)
                .any(|source| source.kind.origin().is_some());
            return checkable.then(|| {
                Button::icon(
                    "check-package-updates",
                    Icon::RefreshCw,
                    "Check for updates",
                )
                .size(Size::Small)
                .busy(working)
                .disabled(state.activity().is_some())
                .on_click(|_, _, cx| {
                    packages::packages(cx)
                        .update(cx, |packages, cx| packages.check_when_idle(false, cx))
                })
                .into_any_element()
            });
        }
        let title = format!(
            "{} available",
            super::manager::plural(pending.len(), "update")
        );
        let card = pending.iter().fold(
            HoverCard::new("updates-card", title)
                .placement(Placement::new(Side::Bottom, Align::Start)),
            |card, pending| {
                card.row(
                    pending.name.clone(),
                    format!("{} → {}", pending.from, pending.to),
                    Tone::Neutral,
                )
            },
        );
        let dialogs = self.package_dialogs.clone();
        Some(
            card.child(
                Button::icon("review-updates", Icon::Download, "Review updates")
                    .size(Size::Small)
                    .hide_tooltip()
                    .busy(working)
                    .disabled(state.activity().is_some())
                    .on_click(move |_, _, cx| {
                        dialogs.update(cx, |dialogs, cx| {
                            dialogs.review_updates(pending.clone(), cx)
                        })
                    }),
            )
            .into_any_element(),
        )
    }

    fn sidebar(
        &self,
        theme: &Theme,
        (folders, installed): (Vec<SourceRow>, Vec<SourceRow>),
        unfinished: usize,
        skua: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let layout = theme.layout;
        let current = (!self.searching(cx)).then_some(&self.page);
        let this = cx.weak_entity();
        let pages = Tabs::new("pages", "Views", PAGES.len(), move |index| {
            let (label, count) = match PAGES[index] {
                Page::Library(_) | Page::CoreBots => ("Library", None),
                Page::Queue => ("Queue", (unfinished > 0).then_some(unfinished)),
                Page::Log => ("Log", None),
            };
            match count {
                Some(count) => Tab::new(label).end_slot(SharedString::from(count.to_string())),
                None => Tab::new(label),
            }
        })
        .page_sidebar()
        .small()
        .selected(
            current
                .and_then(|page| PAGES.iter().position(|shown| shown == page))
                .unwrap_or(usize::MAX),
        )
        .on_select(move |index, _, cx| {
            let _ = this.update(cx, |this, cx| this.set_page(PAGES[index].clone(), cx));
        });
        let collapsed = settings::collapsed_sources(cx);
        let toggles = cx.weak_entity();
        let caption = |id: &'static str,
                       label: &'static str,
                       collapsed: bool,
                       set: fn(&mut CollapsedSources, bool)| {
            let this = toggles.clone();
            h_flex()
                .flex_none()
                .h(layout.control)
                .justify_between()
                .pl(layout.space(4.0))
                .pr(layout.space(2.0))
                .child(Disclosure::new(id, label, !collapsed).caption().on_toggle(
                    move |open, _, cx| {
                        let _ = this.update(cx, |_, cx| {
                            settings::collapse_sources(cx, |sources| set(sources, !open));
                            cx.notify();
                        });
                    },
                ))
        };
        let section = |caption: Div, list: Option<Tabs>, scroll: &ScrollHandle| {
            let faded = scroll.max_offset().y + scroll.offset().y > px(0.5);
            let fade = theme.typography.body_line;
            v_flex().min_h_0().child(caption).children(list.map(|list| {
                div()
                    .relative()
                    .flex()
                    .flex_col()
                    .min_h_0()
                    .child(mira_ui::nav::pane_start_above(
                        scroll.clone(),
                        if faded { fade } else { px(0.0) },
                    ))
                    .child(list.track_scroll(scroll))
                    .child(mira_ui::nav::pane_end())
                    .when(faded, |list| {
                        list.child(
                            div()
                                .absolute()
                                .left_0()
                                .right(Scrollbar::GUTTER)
                                .bottom_0()
                                .h(fade)
                                .bg(linear_gradient(
                                    180.0,
                                    linear_color_stop(theme.frame.opacity(0.0), 0.0),
                                    linear_color_stop(theme.frame, 0.7),
                                )),
                        )
                    })
            }))
        };
        let folders = (!collapsed.folders)
            .then(|| self.source_list("folders", "Folders", folders, theme, cx));
        let installed = (!collapsed.packages && !installed.is_empty())
            .then(|| self.source_list("packages", "Packages", installed, theme, cx));
        let busy = packages::packages(cx).read(cx).activity().is_some();
        let installing = matches!(
            packages::packages(cx).read(cx).activity(),
            Some(packages::Activity::Installing)
        );
        let dialogs = self.package_dialogs.clone();
        let folders = section(
            caption(
                "folders-toggle",
                "Folders",
                collapsed.folders,
                |sources, collapsed| sources.folders = collapsed,
            )
            .child(
                Button::icon("add-folder", Icon::Plus, "Add folder…")
                    .size(Size::Small)
                    .on_click(cx.listener(|this, _, window, cx| this.add_folder(window, cx))),
            ),
            folders,
            &self.folder_scroll,
        );
        let installed = section(
            caption(
                "packages-toggle",
                "Packages",
                collapsed.packages,
                |sources, collapsed| sources.packages = collapsed,
            )
            .child(
                h_flex()
                    .gap(layout.space(1.0))
                    .children(self.package_updates(cx))
                    .child(
                        Button::icon("install-package", Icon::Plus, "Install package…")
                            .size(Size::Small)
                            .busy(installing)
                            .disabled(busy)
                            .on_click(move |_, window, cx| {
                                dialogs.update(cx, |dialogs, cx| dialogs.open_install(window, cx))
                            }),
                    ),
            ),
            installed,
            &self.package_scroll,
        );
        theme
            .sidebar_pane()
            .h_full()
            .child(
                div()
                    .flex_none()
                    .p(layout.space(2.0))
                    .capture_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                        let by = match event.keystroke.key.as_str() {
                            "up" => -1,
                            "down" => 1,
                            _ => return,
                        };
                        this.step(by, cx);
                        cx.stop_propagation();
                    }))
                    .child(self.search.clone()),
            )
            .child(pages)
            .child(
                div()
                    .grid()
                    .grid_cols(1)
                    .grid_rows_max_content(2)
                    .min_h_0()
                    .child(folders)
                    .child(installed),
            )
            .child(div().flex_1())
            .child(
                v_flex()
                    .flex_none()
                    .p(layout.space(2.0))
                    .child(self.options_popover(theme, skua, cx))
                    .child(self.open_file(theme, cx)),
            )
    }

    fn source_header(
        &self,
        theme: &Theme,
        (folders, installed): (&[SourceRow], &[SourceRow]),
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let layout = theme.layout;
        let typography = theme.typography;
        let root = self.source_root(cx)?;
        let row = folders
            .iter()
            .chain(installed)
            .find(|row| row.root == root)?;
        let state = packages::packages(cx).read(cx);
        let target = row.root.clone();
        let updating = matches!(state.activity(), Some(packages::Activity::Updating(updating)) if *updating == target);
        let busy = state.activity().is_some();
        let status = match &row.state {
            Some(SourceState::UpdateAvailable | SourceState::UpdateFailed(_)) => {
                let dialogs = self.package_dialogs.clone();
                let name = row.name.clone();
                Some(
                    Button::new("source-update", "Update")
                        .size(Size::Small)
                        .busy(updating)
                        .disabled(busy)
                        .on_click(move |_, _, cx| {
                            dialogs.update(cx, |dialogs, cx| {
                                dialogs.update(target.clone(), name.clone(), false, cx)
                            })
                        })
                        .into_any_element(),
                )
            }
            Some(SourceState::UpToDate) => Some(
                div()
                    .flex_none()
                    .text_caption(typography)
                    .text_color(theme.muted_foreground)
                    .child("Up to date")
                    .into_any_element(),
            ),
            _ => None,
        };
        let this = cx.weak_entity();
        let menu_root = row.root.clone();
        let menu = DropdownMenu::new("source-actions")
            .trigger(
                Button::icon(
                    "source-actions-trigger",
                    Icon::Ellipsis,
                    format!("More {} actions", row.name),
                )
                .variant(Variant::Ghost)
                .size(Size::Small)
                .hide_tooltip(),
            )
            .align(Align::End)
            .items(move |_, cx| {
                this.upgrade()
                    .map(|scripts| scripts.read(cx).source_actions(&menu_root, &this, cx))
                    .unwrap_or_default()
            });
        let facts = match &row.release {
            Some((label, value)) => h_flex().child(format!("{label} {value}")),
            None => h_flex()
                .when(row.root == self.folder, |facts| {
                    facts.child(div().flex_none().child("Default folder · "))
                })
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_ellipsis_start()
                        .child(row.path.clone()),
                ),
        };
        let failure = match &row.state {
            Some(SourceState::UpdateFailed(message)) => Some(message.clone()),
            _ => None,
        };
        let skua = row.root == self.skua
            && self.library.as_ref().is_some_and(|library| {
                library.sources.iter().any(|source| {
                    source.root == row.root && matches!(source.kind, SourceKind::Skua { .. })
                })
            });
        let pages = skua.then(|| {
            let this = cx.weak_entity();
            let root = row.root.clone();
            Tabs::new("skua-pages", "Skua pages", SKUA_PAGES.len(), |index| {
                Tab::new(SKUA_PAGES[index])
            })
            .line()
            .selected(usize::from(self.page == Page::CoreBots))
            .on_select(move |index, _, cx| {
                let page = match index {
                    0 => Page::Library(Some(root.clone())),
                    _ => Page::CoreBots,
                };
                let _ = this.update(cx, |this, cx| this.set_page(page, cx));
            })
        });
        Some(
            v_flex()
                .flex_none()
                .pl(layout.space(5.0))
                .pr(layout.space(3.0))
                .pt(layout.space(3.0))
                .pb(layout.space(1.0))
                .child(
                    h_flex()
                        .h(typography.body_line)
                        .gap(layout.space(2.0))
                        .child(
                            div()
                                .id("source-title")
                                .role(gpui::Role::Heading)
                                .aria_level(1)
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_title(typography)
                                .child(row.name.clone()),
                        )
                        .children(status)
                        .child(menu),
                )
                .child(
                    v_flex()
                        .text_caption(typography)
                        .text_color(theme.muted_foreground)
                        .children(
                            row.description
                                .clone()
                                .map(|description| div().child(description)),
                        )
                        .child(facts)
                        .children(
                            failure
                                .map(|message| div().text_color(theme.foreground).child(message)),
                        ),
                )
                .children(pages.map(|pages| div().pt(layout.space(2.0)).child(pages))),
        )
    }

    fn source_list(
        &self,
        id: &'static str,
        label: &'static str,
        rows: Vec<SourceRow>,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Tabs {
        let rows: Rc<[SourceRow]> = rows.into();
        let selected = self
            .source_root(cx)
            .and_then(|root| rows.iter().position(|row| row.root == root));
        let marks = theme.clone();
        let choices = rows.clone();
        let this = cx.weak_entity();
        Tabs::new(id, label, rows.len(), move |index| {
            let row = &rows[index];
            let label = match &row.qualifier {
                Some(qualifier) => SharedString::from(format!("{}, {qualifier}", row.name)),
                None => row.name.clone(),
            };
            let mut tab = Tab::new(label).child(
                h_flex()
                    .min_w_0()
                    .gap(marks.space(1.5))
                    .child(div().min_w_0().truncate().child(row.name.clone()))
                    .children(row.qualifier.clone().map(|qualifier| {
                        div()
                            .min_w_0()
                            .flex_shrink(QUALIFIER_SHRINK)
                            .truncate()
                            .text_ellipsis_start()
                            .text_caption(marks.typography)
                            .text_color(marks.muted_foreground)
                            .child(qualifier)
                    }))
                    .children(
                        row.state
                            .as_ref()
                            .and_then(|state| source_mark(&marks, state)),
                    ),
            );
            if let Some(state) = &row.state {
                tab = tab.description(state.description());
            }
            tab
        })
        .page_sidebar()
        .small()
        .selected(selected.unwrap_or(usize::MAX))
        .on_select(move |index, _, cx| {
            let root = choices[index].root.clone();
            let _ = this.update(cx, |this, cx| this.set_page(Page::Library(Some(root)), cx));
        })
    }

    fn target(&self, cx: &App) -> Option<Entry> {
        let (rows, selected) = self.listed(cx);
        self.target_in(&rows, selected, cx)
    }

    fn chosen_file(&self, cx: &App) -> Option<&Path> {
        let (source, path) = self.chosen.as_ref()?;
        match &self.page {
            Page::Library(current) if current == source && !self.searching(cx) => Some(path),
            _ => None,
        }
    }

    fn target_in(&self, rows: &[Row], selected: Option<usize>, cx: &App) -> Option<Entry> {
        if let Some(path) = self.chosen_file(cx) {
            return Some(Entry {
                source: None,
                path: path.to_owned(),
                name: file_name(path).into(),
                folder: None,
            });
        }
        match &rows[selected?] {
            Row::Script(entry) => Some(entry.clone()),
            _ => None,
        }
    }

    fn preload(&mut self, rows: &[Row], cx: &mut Context<Self>) {
        let end = self.visible.end.min(rows.len());
        let start = self.visible.start.min(end);
        for path in script_paths(&rows[start..end]) {
            if !packages::is_skua_script(path) {
                self.load_form(Load::Ahead(path), cx);
            }
        }
    }

    fn evict(&mut self, rows: &[Row], target: Option<&Path>, cx: &App) {
        let span = self.visible.len();
        let end = (self.visible.end + span).min(rows.len());
        let start = self.visible.start.saturating_sub(span).min(end);
        let displayed = self
            .library_views
            .values()
            .chain([&self.search_view])
            .filter_map(|navigation| navigation.displayed.as_ref());
        let kept: HashSet<&Path> = script_paths(&rows[start..end])
            .chain(target)
            .chain(displayed.map(|entry| entry.path.as_path()))
            .collect();
        self.forms.retain(|key, form| match key {
            FormKey::Script(path) => {
                kept.contains(path.as_path()) || form.inputs.read(cx).holds_edits()
            }
            FormKey::Entry(_) => true,
        });
    }

    fn load_form(&mut self, load: Load<'_>, cx: &mut Context<Self>) {
        if let Load::Queued(entry) = load
            && !entry.waiting()
            && packages::is_skua_script(&entry.script)
        {
            self.forms.remove(&FormKey::Entry(entry.id));
            return;
        }
        let (key, path, queued) = match load {
            Load::Shown(path) | Load::Ahead(path) => (FormKey::Script(path.to_owned()), path, None),
            Load::Queued(entry) => (
                FormKey::Entry(entry.id),
                entry.script.as_path(),
                Some(entry),
            ),
        };
        let current = self.forms.get(&key).is_some_and(|form| match &form.source {
            FormSource::Static(generation) => *generation == self.generation,
            FormSource::Skua(loaded) => self
                .skua_options
                .get(path)
                .is_some_and(|options| Arc::ptr_eq(options, loaded)),
            FormSource::Failed(generation) => {
                *generation == self.generation && !self.skua_options.contains_key(path)
            }
        });
        if current || self.loading.contains_key(path) {
            return;
        }
        if packages::is_skua_script(path) {
            if let Some(options) = self.skua_options.get(path) {
                let unfinished = matches!(options.described, scripting::SkuaDescribed::Inputs(_))
                    .then(|| self.unfinished.remove(&key))
                    .flatten();
                let (read, unread) = inspector::skua_read(Ok(options.described.clone()));
                self.loaded(
                    key.clone(),
                    FormSource::Skua(options.clone()),
                    read,
                    unread,
                    queued,
                    cx,
                );
                if let Some(draft) = unfinished {
                    self.forms[&key]
                        .inputs
                        .update(cx, |form, cx| form.restore(draft, cx));
                }
            } else {
                self.forms.remove(&key);
            }
            return;
        }
        let declared = match queued {
            Some(_) => self.declarations.get(path).cloned(),
            None => self.declarations.remove(path),
        };
        if let Some(read) = declared {
            self.loaded(
                key,
                FormSource::Static(self.generation),
                read,
                None,
                queued,
                cx,
            );
            return;
        }
        let read = inspector::read_static(path.to_owned(), cx);
        let task = cx.spawn({
            let path = path.to_owned();
            async move |this, cx| {
                let read = read.await;
                let _ = this.update(cx, |this, cx| {
                    this.loading.remove(&path);
                    this.declarations.insert(path, read);
                    cx.notify();
                });
            }
        });
        if let Load::Shown(path) = load
            && !self.forms.contains_key(&key)
        {
            let wake = cx.spawn(async move |this, cx| {
                cx.background_executor().timer(PATIENCE).await;
                let _ = this.update(cx, |_, cx| cx.notify());
            });
            self.waiting = Some((path.to_owned(), Instant::now(), wake));
        }
        self.loading.insert(path.to_owned(), task);
    }

    fn load_options(&mut self, key: FormKey, script: PathBuf, cx: &mut Context<Self>) {
        let entry = match key {
            FormKey::Script(_) => None,
            FormKey::Entry(id) => Some(id),
        };
        let exit = entry.and_then(|_| self.shown.as_ref().map(|tab| tab.exit.clone()));
        let (cancel, cancelled) = tokio::sync::oneshot::channel();
        let retry = self.forms.remove(&key).is_some();
        let read = cx.background_spawn({
            let script = script.clone();
            let skua = self.skua.clone();
            let delay = (!retry).then(|| cx.background_executor().timer(SKUA_OPTIONS_DELAY));
            async move {
                if let Some(delay) = delay {
                    delay.await;
                }
                let root = SkuaRoot::locate(&script, &skua);
                let (described, sources) =
                    scripting::describe_skua(&script, SkuaDiscovery::Automatic, async {
                        if let Some(exit) = exit {
                            tokio::select! {
                                () = exit.wait() => (),
                                _ = cancelled => (),
                            }
                        } else {
                            let _ = cancelled.await;
                        }
                    })?;
                if root != SkuaRoot::locate(&script, &skua) {
                    return Err(scripting::SkuaHalt::changed());
                }
                Ok(Arc::new(SkuaOptions {
                    entry: script,
                    root,
                    described,
                    sources,
                }))
            }
        });
        self.skua_options.remove(&script);
        let recheck = Rc::new(Cell::new(false));
        let task = cx.spawn({
            let script = script.clone();
            let skua = self.skua.clone();
            let recheck = recheck.clone();
            async move |this, cx| {
                let mut result = read.await;
                while recheck.replace(false)
                    && let Ok(options) = &result
                {
                    let options = options.clone();
                    let skua = skua.clone();
                    result = cx
                        .background_spawn(async move {
                            options
                                .unchanged(&skua, &mut scripting::SkuaSourceScan::default())
                                .then_some(options)
                                .ok_or_else(scripting::SkuaHalt::changed)
                        })
                        .await;
                }
                let _ = this.update(cx, |this, cx| {
                    use scripting::{RuntimeFailure, SkuaHalt};
                    this.inspecting = None;
                    cx.notify();
                    match result {
                        Ok(options) => {
                            this.skua_options.insert(script, options);
                        }
                        Err(error) => {
                            let message = match error {
                                SkuaHalt::Stopped => return,
                                SkuaHalt::Runtime(RuntimeFailure::Setup(_)) => return,
                                SkuaHalt::Runtime(RuntimeFailure::Runner(message))
                                | SkuaHalt::Failed(message) => message,
                            };
                            let (read, unread) = inspector::skua_read(Err(message));
                            let queued = entry.and_then(|id| {
                                this.queue(cx).into_iter().find(|item| item.id == id)
                            });
                            this.loaded(
                                key,
                                FormSource::Failed(this.generation),
                                read,
                                unread,
                                queued.as_ref(),
                                cx,
                            );
                        }
                    }
                });
            }
        });
        self.inspecting = Some(Inspection {
            script,
            entry,
            _cancel: cancel,
            recheck,
            _task: task,
        });
        cx.notify();
    }

    fn library_navigation(&self, cx: &App) -> Option<&LibraryNavigation> {
        if self.searching(cx) {
            Some(&self.search_view)
        } else if let Page::Library(source) = &self.page {
            self.library_views.get(source)
        } else {
            None
        }
    }

    fn detail_entry(&mut self, source: &Option<PathBuf>, searching: bool, target: Entry) -> Entry {
        let loaded = packages::is_skua_script(&target.path)
            || self
                .forms
                .contains_key(&FormKey::Script(target.path.clone()));
        let waiting = self
            .waiting
            .as_ref()
            .is_some_and(|(path, since, _)| *path == target.path && since.elapsed() < PATIENCE);
        let navigation = if searching {
            &mut self.search_view
        } else {
            self.library_views.entry(source.clone()).or_default()
        };
        if loaded && navigation.displayed.as_ref().map(|shown| &shown.path) != Some(&target.path) {
            navigation.detail = ScrollHandle::new();
            navigation.error_cursor.set(None);
            navigation.displayed = Some(target.clone());
        } else if !loaded
            && waiting
            && let Some(previous) = &navigation.displayed
        {
            return previous.clone();
        }
        target
    }

    fn loaded(
        &mut self,
        key: FormKey,
        source: FormSource,
        read: InputRead,
        unread: Option<SharedString>,
        queued: Option<&QueuedJob>,
        cx: &mut Context<Self>,
    ) {
        if let Some(form) = self.forms.get_mut(&key)
            && let Ok(Declared {
                meta,
                inputs: Ok(Some(definition)),
            }) = &read
            && form.inputs.read(cx).definition() == Some(definition)
            && form.inputs.read(cx).current()
        {
            form.source = source;
            let meta = meta.clone();
            form.inputs.update(cx, |inputs, _| inputs.meta = meta);
            return;
        }
        let selected = match &source {
            FormSource::Skua(options) => Some(options.sources.selected.as_path()),
            _ => None,
        };
        let inputs = match &key {
            FormKey::Script(path) => {
                let file = inputs_form::ScriptFile::new(path, selected);
                cx.new(|cx| InputsForm::saved(file, read, unread, cx))
            }
            FormKey::Entry(_) => {
                let empty = Values::new();
                let values = queued
                    .and_then(|entry| entry.values.as_deref())
                    .unwrap_or(&empty);
                let file =
                    queued.map(|entry| inputs_form::ScriptFile::new(&entry.script, selected));
                cx.new(|cx| InputsForm::queued(file, values, read, unread, cx))
            }
        };
        let mut watch = vec![cx.observe(&inputs, |_, _, cx| cx.notify())];
        if let FormKey::Entry(id) = key {
            watch.push(cx.subscribe(&inputs, move |this, _, Edited(values), cx| {
                let values = values.clone();
                this.edit_queue(cx, |queue| queue.set_values(id, values));
            }));
            if let Some(entry) = queued
                && entry.waiting()
                && let Some(saved) = entry.values.as_deref()
                && !packages::is_skua_script(&entry.script)
                && inputs.read(cx).definition().is_some()
            {
                let values = inputs.read(cx).edited();
                if values.as_ref() != Some(saved) {
                    self.edit_queue(cx, |queue| queue.set_values(id, values));
                }
            }
        }
        self.forms.insert(
            key,
            Form {
                source,
                inputs,
                _watch: watch,
            },
        );
    }

    fn inputs_form(&self, key: &FormKey) -> Option<&Entity<InputsForm>> {
        self.forms.get(key).map(|form| &form.inputs)
    }

    fn draft_blocks_launch(&self, key: &FormKey, cx: &App) -> bool {
        self.unfinished.contains_key(key)
            && !matches!(
                self.inputs_form(key).map(|form| &form.read(cx).state),
                Some(FormState::Plain { unread: Some(_) })
            )
    }

    fn launch(&self, cx: &App) -> Option<(PathBuf, Values)> {
        let entry = self.target(cx)?;
        let key = FormKey::Script(entry.path.clone());
        if self.draft_blocks_launch(&key, cx) {
            return None;
        }
        let values = match self.inputs_form(&key) {
            Some(form) => form.read(cx).current_values(cx)?,
            None if packages::is_skua_script(&entry.path) => {
                crate::script_inputs::values(&entry.path, cx).ok()?
            }
            None => return None,
        };
        Some((entry.path, values))
    }

    fn ready(&self, key: &FormKey, script: &Path, saved: bool, cx: &App) -> bool {
        if self.draft_blocks_launch(key, cx) || (matches!(key, FormKey::Entry(_)) && !saved) {
            return false;
        }
        match self.inputs_form(key) {
            Some(form) => form.read(cx).ready_values(cx).is_some(),
            None => packages::is_skua_script(script) && saved,
        }
    }

    fn queue_navigation(
        &mut self,
        view: &Entity<PlayerView>,
        cx: &Context<Self>,
    ) -> &mut QueueNavigation {
        let id = view.entity_id();
        self.queues.entry(id).or_insert_with(|| QueueNavigation {
            _release: Some(cx.observe_release(view, move |this, _, _| {
                this.queues.remove(&id);
            })),
            ..Default::default()
        })
    }

    fn queue(&self, cx: &App) -> Vec<QueuedJob> {
        self.view()
            .map_or_else(Vec::new, |view| view.read(cx).script.entries())
    }

    fn edit_queue(&mut self, cx: &mut Context<Self>, edit: impl FnOnce(&mut Queue)) {
        if let Some(view) = self.view() {
            view.update(cx, |view, cx| view.edit_queue(cx, edit));
        }
        cx.notify();
    }

    fn remove_queue_entries(&mut self, cx: &mut Context<Self>, remove: impl FnOnce(&mut Queue)) {
        let Some(view) = self.view() else {
            return;
        };
        let previous: Vec<_> = view.read(cx).script.entry_ids().collect();
        let navigation = self.queue_navigation(&view, cx);
        let selected = navigation.locate(|i| previous.get(i).copied());
        view.update(cx, |view, cx| view.edit_queue(cx, remove));
        if let Some((_, index)) = selected {
            navigation.after_removal(&previous, index, view.read(cx).script.entry_ids());
        }
        cx.notify();
    }

    fn add_to_queue(&mut self, cx: &mut Context<Self>) {
        let Some((script, values)) = self.launch(cx) else {
            return;
        };
        self.edit_queue(cx, |queue| {
            queue.add(script, values);
        });
    }

    fn queue_ready(&self, queue: &[QueuedJob], cx: &App) -> bool {
        let mut waiting = queue.iter().filter(|entry| entry.waiting()).peekable();
        waiting.peek().is_some()
            && waiting.all(|entry| {
                self.ready(
                    &FormKey::Entry(entry.id),
                    &entry.script,
                    entry.values.is_some(),
                    cx,
                )
            })
    }

    fn start_queue(&mut self, cx: &mut Context<Self>) {
        for entry in self.queue(cx).iter().filter(|entry| entry.waiting()) {
            if entry.values.is_none()
                || self
                    .inputs_form(&FormKey::Entry(entry.id))
                    .is_some_and(|form| !form.read(cx).current())
            {
                return;
            }
        }
        self.edit_queue(cx, Queue::play);
    }

    fn use_defaults(&mut self, id: QueuedJobId, cx: &mut Context<Self>) {
        let key = FormKey::Entry(id);
        let Some(values) = self
            .inputs_form(&key)
            .and_then(|form| form.read(cx).current_values(cx))
        else {
            return;
        };
        self.unfinished.remove(&key);
        self.edit_queue(cx, |queue| queue.set_values(id, Some(values)));
    }

    fn move_queued(&mut self, from: usize, to: usize, cx: &mut Context<Self>) {
        let Some(view) = self.view() else {
            return;
        };
        let jobs = &view.read(cx).script.jobs;
        let (Some(id), Some(target)) = (jobs.id_at(from), jobs.id_at(to)) else {
            return;
        };
        self.edit_queue(cx, |queue| queue.move_entry(id, target));
        let index = view
            .read(cx)
            .script
            .entry_ids()
            .position(|entry| entry == id);
        self.queue_navigation(&view, cx)
            .select(index.map(|i| (id, i)));
    }

    fn act_on_tab(
        &mut self,
        cx: &mut Context<Self>,
        act: fn(&mut PlayerView, &mut Context<PlayerView>),
    ) {
        if let Some(view) = self.view() {
            view.update(cx, act);
        }
        cx.notify();
    }

    fn options_popover(&self, theme: &Theme, skua: bool, cx: &mut Context<Self>) -> Popover {
        let this = cx.entity().downgrade();
        let id = (
            "options",
            self.shown.as_ref().map_or(0, |shown| shown.id.as_u64()),
        );
        Popover::new(id)
            .trigger(
                Button::new(id, "Options")
                    .variant(Variant::Ghost)
                    .w_full()
                    .child(div().flex_1().child("Options"))
                    .end_slot(small_icon(Icon::ChevronRight, theme.muted_foreground)),
            )
            .content(move |_, _, cx| {
                let Some(scripts) = this.upgrade() else {
                    return div().into_any_element();
                };
                let scripts = scripts.read(cx);
                options_panel(
                    this.clone(),
                    scripts.options(cx),
                    scripts.room.clone(),
                    scripts.minutes.clone(),
                    skua,
                    cx,
                )
            })
            .placement(Placement {
                side_offset: theme.space(3.0) + px(1.0),
                ..Placement::new(Side::Right, Align::End)
            })
            .width(px(376.0))
    }

    fn inputs(
        &mut self,
        theme: &Theme,
        key: &FormKey,
        script: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let skua = packages::is_skua_script(script);
        let button = self.retry_button.take().filter(|(target, _)| target == key);
        let form = self.inputs_form(key);
        let mut body = form.map_or_else(Vec::new, |form| inputs_form::elements(form, theme, cx));
        if skua
            && matches!(key, FormKey::Script(_))
            && inputs_form::needs_script_recovery(script, cx)
            && form.is_none_or(|form| form.read(cx).definition().is_none())
        {
            body.insert(
                0,
                inputs_form::unreadable_alert(script.to_owned(), script, cx).into_any_element(),
            );
        }
        if let Some(form) = form {
            if !skua
                || !matches!(
                    form.read(cx).state,
                    FormState::Broken { .. } | FormState::Plain { unread: Some(_) }
                )
            {
                if let Some((_, focus)) = button
                    && focus.is_focused(window)
                {
                    match form.read(cx).focus_handle(0, cx) {
                        Some(first) => window.focus(&first, cx),
                        None => window.focus_prev(cx),
                    }
                }
                return body;
            }
        } else if !skua {
            return vec![muted(theme, "Loading inputs…").into_any_element()];
        }
        if form.is_none() && (button.is_none() || self.inspecting.is_none()) {
            if self
                .dotnet
                .as_ref()
                .is_some_and(|setup| setup.read(cx).failed())
            {
                return body;
            }
            if self.inspecting.is_none() {
                self.load_options(key.clone(), script.to_owned(), cx);
            }
            body.push(
                inputs_form::status_text("loading-options", "Loading inputs…").into_any_element(),
            );
            return body;
        }
        let (target, focus) = button.unwrap_or_else(|| (key.clone(), cx.focus_handle()));
        self.retry_button = Some((target, focus.clone()));
        let key = key.clone();
        let script = script.to_owned();
        let retry = Button::new("retry-options", "Try again")
            .focus(focus)
            .busy(self.inspecting.is_some())
            .on_click(cx.listener(move |this, _, _, cx| {
                this.load_options(key.clone(), script.clone(), cx)
            }));
        body.push(h_flex().child(retry).into_any_element());
        body
    }

    fn input_errors(&self, path: &Path, cx: &App) -> usize {
        self.inputs_form(&FormKey::Script(path.to_owned()))
            .map_or(0, |form| form.read(cx).errored(cx).len())
    }

    fn jump_to_error(&mut self, by: isize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(navigation) = self.library_navigation(cx) else {
            return;
        };
        let Some(path) = navigation
            .displayed
            .as_ref()
            .map(|entry| entry.path.clone())
        else {
            return;
        };
        let Some(form) = self.inputs_form(&FormKey::Script(path)) else {
            return;
        };
        let form = form.read(cx);
        let Some(field) = form.step(navigation.error_cursor.get(), by, cx) else {
            return;
        };
        let item = form.item_of(field, cx);
        let focus = form.focus_handle(field, cx);
        let theme = cx.theme();
        reveal_item(
            &navigation.detail,
            item,
            theme.space(6.0),
            error_bar_clearance(theme),
        );
        navigation.error_cursor.set(Some(field));
        if let Some(focus) = focus {
            window.focus(&focus, cx);
        }
        cx.notify();
    }

    fn error_bar(&self, theme: &Theme, errors: usize, cx: &mut Context<Self>) -> AnyElement {
        let step = cx.listener(|this, by: &isize, window, cx| this.jump_to_error(*by, window, cx));
        theme
            .floating_bar()
            .id("error-bar")
            .role(gpui::Role::Toolbar)
            .aria_label("Input errors")
            .children(inputs_form::error_steps(errors, theme, step))
            .into_any_element()
    }

    fn about(&self, path: &Path, key: &FormKey, cx: &App) -> About<'_> {
        let meta = self.inputs_form(key).map(|form| &form.read(cx).meta);
        let listed = self
            .library
            .as_ref()
            .and_then(|library| library.entry(path));
        About {
            name: meta
                .and_then(|meta| meta.name.clone())
                .map(SharedString::from)
                .or_else(|| listed.map(|entry| entry.name.clone()))
                .unwrap_or_else(|| script_catalog::name(path, cx)),
            description: meta
                .and_then(|meta| meta.description.clone())
                .map(SharedString::from)
                .or_else(|| listed.and_then(|entry| entry.description.clone())),
            tags: listed
                .map(|entry| entry.tags.as_slice())
                .unwrap_or_default(),
        }
    }

    fn script_detail(
        &mut self,
        theme: &Theme,
        entry: Option<&Entry>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Detail> {
        let entry = entry?;
        let errors = self.input_errors(&entry.path, cx);
        let bar = (errors > 0).then(|| self.error_bar(theme, errors, cx));
        let key = FormKey::Script(entry.path.clone());
        let about = self.about(&entry.path, &key, cx);
        Some(Detail {
            heading: heading(
                theme,
                &about,
                home_relative(&entry.path),
                self.inputs_form(&key)
                    .and_then(|form| inputs_form::presets::control(form, true, cx)),
            )
            .into_any_element(),
            body: self.inputs(theme, &key, &entry.path, window, cx),
            bar,
        })
    }

    fn queued_detail(
        &mut self,
        theme: &Theme,
        queue: &[QueuedJob],
        selected: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Detail> {
        let layout = theme.layout;
        let queued = queue.get(selected?)?;
        let id = queued.id;
        let failed = match &queued.state {
            QueueState::Ended { outcome, .. } => failure(outcome),
            _ => None,
        };
        let key = FormKey::Entry(id);
        let form = self.inputs_form(&key).map(|form| form.read(cx));
        let available = self.available();
        let value_row = |(index, (label, value)): (usize, (SharedString, SharedString))| {
            row(
                layout,
                label.clone(),
                true,
                div().truncate().child(value.clone()),
            )
            .id(("queued-value", index))
            .role(gpui::Role::Label)
            .aria_label(label)
            .aria_value(value)
            .into_any_element()
        };
        let skua = packages::is_skua_script(&queued.script);
        let captured = |values: &Values| {
            let definition = form.and_then(InputsForm::definition);
            if values.is_empty() {
                if !skua && definition.is_none() {
                    return vec![inputs_form::no_inputs(theme, None)];
                }
                return vec![
                    inputs_form::status_text("queue-defaults", "Defaults").into_any_element(),
                ];
            }
            rows(definition, values)
                .into_iter()
                .enumerate()
                .map(value_row)
                .collect()
        };
        let body = if queued.waiting() && available {
            let mut body = Vec::new();
            if skua
                && form.is_none_or(|form| form.definition().is_none())
                && let Some(values) = &queued.values
                && (form.is_none() || !values.is_empty())
            {
                body = captured(values);
            }
            if queued.values.is_none()
                && !self.draft_blocks_launch(&key, cx)
                && form.is_some_and(|form| form.ready_values(cx).is_some())
            {
                let id = queued.id;
                body.push(
                    Alert::new("queue-defaults", Tone::Warning, "No inputs set")
                        .body("Fill in the inputs below or use defaults.")
                        .action(
                            Button::new("use-defaults", "Use defaults")
                                .size(Size::Small)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.use_defaults(id, cx);
                                })),
                        )
                        .into_any_element(),
                );
            }
            body.extend(self.inputs(theme, &key, &queued.script, window, cx));
            body
        } else {
            match &queued.values {
                Some(values) => captured(values),
                None => vec![muted(theme, "Inputs unavailable").into_any_element()],
            }
        };
        let about = self.about(&queued.script, &key, cx);
        Some(Detail {
            heading: heading(
                theme,
                &about,
                home_relative(&queued.script),
                Some(
                    Button::new("queued-remove", "Remove")
                        .size(Size::Small)
                        .variant(Variant::Ghost)
                        .disabled(queued.underway() || !available)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.remove_queue_entries(cx, |queue| queue.remove(id));
                        }))
                        .into_any_element(),
                ),
            )
            .into_any_element(),
            body: failed
                .map(|message| {
                    Alert::new("queued-failed", Tone::Danger, "Failed")
                        .body(if super::redacted::on(cx) {
                            "Details are hidden while Redact is on.".into()
                        } else {
                            message
                        })
                        .into_any_element()
                })
                .into_iter()
                .chain(body)
                .collect(),
            bar: None,
        })
    }

    fn queue_list(
        &self,
        theme: &Theme,
        queue: &[QueuedJob],
        navigation: &QueueNavigation,
        width: Pixels,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let layout = theme.layout;
        let number_width = layout.space(4.0);
        let text_width = width - layout.space(3.0) * 2.0 - layout.space(2.0) * 3.0 - number_width;
        let rows: Rc<[QueueRow]> = queue
            .iter()
            .map(|queued| {
                let key = FormKey::Entry(queued.id);
                let name = self.about(&queued.script, &key, cx).name;
                let form = self.inputs_form(&key).map(|form| form.read(cx));
                let meta: Option<(SharedString, Hsla)> = match &queued.state {
                    QueueState::Waiting => match form {
                        Some(form)
                            if matches!(form.state, FormState::Broken { .. })
                                && packages::is_skua_script(&queued.script) =>
                        {
                            Some("Couldn't read inputs".into())
                        }
                        Some(form) if matches!(form.state, FormState::Broken { .. }) => {
                            Some("Can't start".into())
                        }
                        _ if queued.values.is_none()
                            || form.is_some_and(|form| form.ready_values(cx).is_none()) =>
                        {
                            Some("Needs inputs".into())
                        }
                        _ => None,
                    }
                    .map(|meta| (meta, theme.muted_foreground)),
                    QueueState::Underway(_) => {
                        progress(&queued.state).map(|progress| (progress, theme.foreground))
                    }
                    QueueState::Ended { .. } => {
                        progress(&queued.state).map(|progress| (progress, theme.muted_foreground))
                    }
                };
                let folder = queued
                    .script
                    .parent()
                    .map(home_relative)
                    .unwrap_or_default();
                let room = match &meta {
                    Some((meta, _)) => {
                        text_width - layout.space(2.0) - caption_width(meta, window, theme)
                    }
                    None => text_width,
                };
                QueueRow {
                    name,
                    folder: fit_path_to(&folder, room, window, theme),
                    meta,
                }
            })
            .collect();
        let pinned = queue.iter().filter(|entry| !entry.waiting()).count();
        let quiet = theme.muted_foreground;
        let this = cx.entity().downgrade();
        let that = this.clone();
        List::new("queue", "Queue", rows.len(), move |index| {
            let QueueRow { name, folder, meta } = &rows[index];
            let item = ListItem::new(name.clone())
                .start_slot(
                    div()
                        .min_w(number_width)
                        .text_right()
                        .font_features(mira_ui::theme::tabular())
                        .text_color(quiet)
                        .child((index + 1).to_string()),
                )
                .description(folder.clone());
            match meta {
                Some((meta, color)) => item.end_slot(div().text_color(*color).child(meta.clone())),
                None => item,
            }
        })
        .selected(navigation.index(queue))
        .track_scroll(&navigation.list)
        .fill()
        .flush()
        .on_select(move |index, _, cx| {
            let _ = this.update(cx, |this, cx| {
                if let Some(view) = this.view() {
                    let id = view.read(cx).script.jobs.id_at(index);
                    this.queue_navigation(&view, cx)
                        .select(id.map(|id| (id, index)));
                    cx.notify();
                }
            });
        })
        .when(self.available(), |list| {
            list.on_reorder(move |from, to, _, cx| {
                let _ = that.update(cx, |this, cx| this.move_queued(from, to, cx));
            })
        })
        .pin_first(pinned)
        .into_any_element()
    }

    fn no_scripts(&self, cx: &mut Context<Self>) -> Empty {
        let folder = self.folder.clone();
        Empty::new(
            "No scripts yet",
            format!(
                "Put .ts or .js files in {}, or add a folder you already have.",
                home_relative(&self.folder)
            ),
        )
        .action(
            Button::new("empty-show", "Show in Finder")
                .size(Size::Small)
                .on_click(cx.listener(move |this, _, _, cx| this.show_folder(&folder, cx))),
        )
        .action(
            Button::new("empty-add", "Add folder…")
                .variant(Variant::Primary)
                .size(Size::Small)
                .on_click(cx.listener(|this, _, window, cx| this.add_folder(window, cx))),
        )
    }

    fn library_empty(&self, no_scripts: bool, cx: &mut Context<Self>) -> Option<Empty> {
        if self.library.is_none() {
            return Some(Empty::new("Loading scripts…", ""));
        }
        if self.searching(cx) {
            return Some(Empty::new("No scripts match", "Try a different search."));
        }
        if no_scripts || self.page == Page::Library(None) {
            return Some(self.no_scripts(cx));
        }
        let Page::Library(Some(root)) = &self.page else {
            return None;
        };
        let folder_empty = |root: PathBuf, cx: &mut Context<Self>| {
            Empty::new(
                "No scripts here",
                format!("Add .ts or .js files to {}.", home_relative(&root)),
            )
            .action(
                Button::new("empty-source-show", "Show in Finder")
                    .size(Size::Small)
                    .on_click(cx.listener(move |this, _, _, cx| this.show_folder(&root, cx))),
            )
        };
        if *root == self.folder {
            return Some(folder_empty(root.clone(), cx));
        }
        let source = self
            .library
            .as_ref()?
            .sources
            .iter()
            .find(|source| source.root == *root)?;
        Some(match (&source.problem, &source.kind) {
            (Some(problem), SourceKind::Folder) => {
                let root = root.clone();
                Empty::new(format!("Couldn't load {}", source.name), problem).action(
                    Button::new("empty-source-locate", "Locate folder…")
                        .size(Size::Small)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.locate_folder(root.clone(), window, cx)
                        })),
                )
            }
            (Some(problem), SourceKind::Package { .. } | SourceKind::Skua { .. }) => {
                Empty::new(format!("Couldn't load {}", source.name), problem)
            }
            (None, SourceKind::Package { .. } | SourceKind::Skua { .. }) => {
                Empty::new("No scripts here", "This package has no scripts.")
            }
            (None, SourceKind::Folder) => folder_empty(root.clone(), cx),
        })
    }

    fn library(
        &self,
        headings: Rc<[(SharedString, Option<SharedString>)]>,
        (rows, selected): (Rc<[Row]>, Option<usize>),
        folder_width: Pixels,
        list: &VirtualListState,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let count = rows.len();
        let selected = selected.filter(|_| self.chosen_file(cx).is_none());
        let picks = rows.clone();
        let opens = rows.clone();
        let this = cx.entity().downgrade();
        let that = this.clone();
        let watcher = this.clone();
        let accessible = window.is_a11y_active();
        let keys = self.picks.hasher().clone();
        VirtualList::new("scripts", "Scripts", count, move |index| {
            match &rows[index] {
                Row::Source(source) => {
                    let (name, qualifier) = &headings[*source];
                    match qualifier {
                        Some(qualifier) => {
                            ListItem::header(name.clone()).end_slot(qualifier.clone())
                        }
                        None => ListItem::header(name.clone()),
                    }
                }
                Row::Script(entry) => {
                    let mut label = entry.name.clone();
                    if accessible && let Some(folder) = &entry.folder {
                        label = format!("{label}, {folder}").into();
                    }
                    if accessible && let Some(source) = entry.source {
                        let (name, qualifier) = &headings[source];
                        label = match qualifier {
                            Some(qualifier) => format!("{label}, {name}, {qualifier}").into(),
                            None => format!("{label}, {name}").into(),
                        };
                    }
                    let row = ListItem::new(entry.name.clone())
                        .id(("script", keys.hash_one((entry.source, &entry.path))))
                        .accessible_label(label)
                        .selection_check();
                    match &entry.folder {
                        Some(folder) => row.end_slot(
                            div()
                                .max_w(folder_width)
                                .truncate()
                                .text_ellipsis_start()
                                .text_right()
                                .child(folder.clone()),
                        ),
                        None => row,
                    }
                }
            }
        })
        .selected(selected)
        .focus(self.results_focus.clone())
        .state(list)
        .on_visible(move |range, _, cx| {
            let _ = watcher.update(cx, |this, cx| {
                if this.visible != range {
                    this.visible = range;
                    cx.notify();
                }
            });
        })
        .fill()
        .flush()
        .on_select(move |index, _, cx| {
            if let Row::Script(entry) = &picks[index] {
                let _ = this.update(cx, |this, cx| {
                    this.pick(entry.path.clone());
                    cx.notify();
                });
            }
        })
        .on_activate(move |index, _, cx| {
            if let Row::Script(entry) = &opens[index] {
                let _ = that.update(cx, |this, cx| {
                    this.pick(entry.path.clone());
                    this.run_selected(cx);
                    cx.notify();
                });
            }
        })
        .into_any_element()
    }
}

fn fit_path(path: &str, fits: impl Fn(&str) -> bool) -> SharedString {
    if fits(path) {
        return path.to_owned().into();
    }
    let segments: Vec<&str> = path.split('/').collect();
    let head = match segments.as_slice() {
        ["~" | "", _, ..] => 2,
        _ => 1,
    };
    if segments.len() <= head + 1 {
        return path.to_owned().into();
    }
    let start = segments[..head].join("/");
    let last = segments.len() - 1;
    let cut = |kept: usize| format!("{start}/…/{}", segments[segments.len() - kept..].join("/"));
    if !fits(&cut(1)) {
        return format!("…/{}", segments[last]).into();
    }
    let mut kept = 1;
    while kept + 1 < segments.len() - head && fits(&cut(kept + 1)) {
        kept += 1;
    }
    cut(kept).into()
}

pub(super) fn fit_path_to(
    path: &str,
    width: Pixels,
    window: &Window,
    theme: &Theme,
) -> SharedString {
    fit_path(path, |text| caption_width(text, window, theme) <= width)
}

fn caption_width(text: &str, window: &Window, theme: &Theme) -> Pixels {
    let size = theme.typography.secondary;
    text_width(text, size, FontWeight::NORMAL, window, theme)
}

impl Render for ScriptsWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let layout = theme.layout;
        let has_tab = self.shown.is_some();
        let available = self.available();
        let page = self.shown_page(cx);
        let (rows, picked, chosen, target) = if let Page::Library(source) = &page {
            let (rows, picked) = self.listed(cx);
            let target = self.target_in(&rows, picked, cx);
            let path = target.as_ref().map(|target| target.path.clone());
            let chosen = target.map(|target| {
                self.load_form(Load::Shown(&target.path), cx);
                self.detail_entry(source, self.searching(cx), target)
            });
            (rows, picked, chosen, path)
        } else {
            Default::default()
        };
        let open_file = self.chosen_file(cx).is_some();
        let view = self.view();
        let script = view.as_ref().map(|view| &view.read(cx).script);
        let selected = view.as_ref().and_then(|view| {
            let jobs = &view.read(cx).script.jobs;
            let navigation = match self.queues.get_mut(&view.entity_id()) {
                Some(navigation) => navigation,
                None => {
                    jobs.id_at(0)?;
                    self.queue_navigation(view, cx)
                }
            };
            let selection = navigation.locate(|i| jobs.id_at(i));
            navigation.select(selection);
            selection.map(|(_, index)| index)
        });
        let queue = match script {
            Some(script) if page == Page::Queue => script.entries(),
            _ => Vec::new(),
        };
        let (unfinished, can_skip, can_stop_queue) = script.map_or((0, false, false), |script| {
            let status = script.status();
            (
                script.jobs.unfinished_count(),
                status.can_skip,
                status.can_stop_queue,
            )
        });
        let queued = LazyCell::new(|| {
            self.client
                .read(cx)
                .views()
                .iter()
                .flat_map(|view| view.read(cx).script.entry_ids())
                .collect::<HashSet<_>>()
        });
        let kept = |key: &FormKey| match key {
            FormKey::Script(_) => true,
            FormKey::Entry(id) => queued.contains(id),
        };
        self.forms.retain(|key, _| kept(key));
        self.unfinished.retain(|key, _| kept(key));
        if page == Page::Queue && available {
            for entry in &queue {
                self.load_form(Load::Queued(entry), cx);
            }
        }
        if matches!(page, Page::Library(_)) {
            self.preload(&rows, cx);
            self.evict(&rows, target.as_deref(), cx);
        }
        // Discard completed reads only after every visible form has had a chance to use them.
        self.declarations.clear();
        if let Some(load) = &self.inspecting {
            let keep = match load.entry {
                None => chosen
                    .as_ref()
                    .is_some_and(|entry| entry.path == load.script),
                Some(id) => {
                    page == Page::Queue
                        && available
                        && selected.is_some_and(|i| {
                            let entry = &queue[i];
                            entry.id == id && entry.waiting()
                        })
                }
            };
            if !keep {
                self.inspecting = None;
                self.retry_button = None;
            }
        }
        let valid = chosen.as_ref().is_some_and(|entry| {
            self.ready(
                &FormKey::Script(entry.path.clone()),
                &entry.path,
                !crate::script_inputs::unreadable(&entry.path, cx),
                cx,
            )
        });
        let can_run = self.can_run(cx);
        let tab_id = self.shown.as_ref().map_or(0, |shown| shown.id.as_u64());
        let status = self.run_status(cx);
        let private = matches!(
            self.options(cx).map(|options| options.rooms),
            Some(Rooms::Private { .. })
        );
        let skua = match &page {
            Page::Library(_) => target.as_deref(),
            Page::Queue => selected.map(|index| queue[index].script.as_path()),
            Page::CoreBots | Page::Log => None,
        }
        .is_some_and(packages::is_skua_script);
        self.room
            .update(cx, |room, cx| room.set_disabled(!private || skua, cx));
        let options = self.options(cx);
        for rule in WatchdogRule::ALL {
            let off = options.is_none_or(|options| rule.saved(options).action.is_none());
            self.minutes[rule as usize].update(cx, |input, cx| input.set_disabled(off, cx));
        }
        let header = self
            .header("Scripts", window, cx)
            .map(|header| match status {
                Some((status_id, status)) => {
                    let this = cx.weak_entity();
                    header.child(
                        run_status(
                            status,
                            cx.listener(|this, _, _, cx| this.stop(cx)),
                            move |_, cx| {
                                let _ = this.update(cx, |this, cx| this.set_page(Page::Log, cx));
                            },
                            &theme,
                        )
                        .id(("status", status_id)),
                    )
                }
                None if !has_tab => header.child(
                    inputs_form::status_text("script-status", "No tabs open")
                        .pr(theme.space(3.0))
                        .text_color(theme.muted_foreground),
                ),
                None => header,
            });
        let no_scripts = matches!(
            &self.library,
            Some(library) if library.entries.is_empty() && library.sources.is_empty()
        );
        let inspector_width = layout.inspector;
        let list_width = window.viewport_size().width - layout.sidebar - inspector_width - px(1.0);
        let inspected = |detail: Option<Detail>, scroll: &ScrollHandle| {
            let inline = |pane: Div| {
                pane.pl(theme.space(4.0) + RING_ROOM)
                    .pr(theme.space(4.0) + Scrollbar::GUTTER)
            };
            let scrolled = scroll.offset().y < px(0.0);
            v_flex().flex_none().w(inspector_width).h_full().when_some(
                detail,
                |pane, Detail { heading, body, bar }| {
                    let (reserve, covered) = if bar.is_some() {
                        let clearance = error_bar_clearance(&theme);
                        (clearance, clearance)
                    } else {
                        (theme.space(4.0), Pixels::ZERO)
                    };
                    pane.child(inline(
                        div().flex_none().pt(theme.space(3.0)).child(heading),
                    ))
                    .child(
                        div()
                            .relative()
                            .flex_1()
                            .min_h_0()
                            .child(mira_ui::nav::pane_start_above(scroll.clone(), covered))
                            .child(
                                inline(div())
                                    .id("detail")
                                    .size_full()
                                    .overflow_y_scroll()
                                    .track_scroll(scroll)
                                    .flex()
                                    .flex_col()
                                    .gap(theme.space(2.0))
                                    .pt(theme.space(4.0))
                                    .pb(reserve)
                                    .children(body),
                            )
                            .child(mira_ui::nav::pane_end())
                            .when_some(bar, |inputs, bar| {
                                inputs.child(
                                    h_flex()
                                        .absolute()
                                        .left_0()
                                        .right_0()
                                        .bottom_0()
                                        .justify_center()
                                        .px(theme.space(3.0))
                                        .pt(theme.space(6.0))
                                        .pb(theme.space(3.0))
                                        .bg(linear_gradient(
                                            180.0,
                                            linear_color_stop(theme.background.opacity(0.0), 0.0),
                                            linear_color_stop(theme.background, 0.45),
                                        ))
                                        .child(bar),
                                )
                            })
                            .when(scrolled, |inputs| inputs.child(scroll_fade(&theme)))
                            .child(Scrollbar::new("detail-scrollbar", scroll.clone()).persistent()),
                    )
                },
            )
        };
        let body = h_flex().flex_1().min_h_0().items_stretch();
        let (folders, installed) = self.source_rows(cx);
        let source_header = self.source_header(&theme, (&folders, &installed), cx);
        let body = match &page {
            Page::Library(_) if !open_file && (no_scripts || rows.is_empty()) => body
                .justify_center()
                .items_center()
                .children(self.library_empty(no_scripts, cx)),
            Page::Library(_) => {
                let detail = self.script_detail(&theme, chosen.as_ref(), window, cx);
                let navigation = self.library_navigation(cx);
                let list = if rows.is_empty() {
                    self.library_empty(no_scripts, cx)
                        .map(|empty| empty.compact().into_any_element())
                } else {
                    self.library
                        .as_ref()
                        .zip(navigation)
                        .map(|(library, navigation)| {
                            self.library(
                                source_headings(library, (&folders, &installed)),
                                (rows, picked),
                                list_width * 0.45,
                                &navigation.list,
                                window,
                                cx,
                            )
                        })
                };
                body.child(v_flex().flex_1().min_w_0().children(list))
                    .child(theme.column_rule())
                    .children(navigation.map(|navigation| inspected(detail, &navigation.detail)))
            }
            Page::Queue if !has_tab => body
                .justify_center()
                .items_center()
                .child(Empty::new("No tabs open", "Open a tab to queue scripts.")),
            Page::Queue if queue.is_empty() => body.justify_center().items_center().child(
                Empty::new("Nothing queued", "Pick a script and choose Add to queue."),
            ),
            Page::Queue => {
                let id = self.shown.as_ref().unwrap().id;
                let detail = self.queued_detail(&theme, &queue, selected, window, cx);
                let navigation = &self.queues[&id];
                let list = self.queue_list(&theme, &queue, navigation, list_width, window, cx);
                body.child(v_flex().flex_1().min_w_0().child(list))
                    .child(theme.column_rule())
                    .child(inspected(detail, &navigation.detail))
            }
            Page::CoreBots if !has_tab => body.justify_center().items_center().child(Empty::new(
                "No tabs open",
                "Open a tab to change CoreBots options.",
            )),
            Page::CoreBots => body.child(div().flex_1().min_w_0().child(self.core_bots.clone())),
            Page::Log => body.child(self.log.clone()),
        }
        .id((
            "page",
            if matches!(page, Page::Library(_)) {
                0
            } else {
                tab_id
            },
        ))
        .relative()
        .child(Toaster::layer(&self.toasts, window, cx));
        let launch_id = self.picks.hasher().hash_one(&target);
        let footer = theme.footer().id(("target", tab_id)).flex_wrap();
        let footer = match page {
            Page::Library(_) => Some(
                footer
                    .child(div().flex_1())
                    .child(
                        Button::new(("queue", launch_id), "Add to queue")
                            .when(!has_tab, |button| {
                                button.description("Open a tab to queue scripts.")
                            })
                            .end_slot(mira_ui::primitives::Kbd::hint("⌘⏎"))
                            .disabled(!available || !valid)
                            .on_click(cx.listener(|this, _, _, cx| this.add_to_queue(cx))),
                    )
                    .child(
                        Button::new(("run", launch_id), "Run")
                            .when(!has_tab, |button| {
                                button.description("Open a tab to run scripts.")
                            })
                            .when(
                                !self.search.read(cx).focus_handle(cx).is_focused(window),
                                |button| button.end_slot(mira_ui::primitives::Kbd::hint("⏎")),
                            )
                            .variant(Variant::Primary)
                            .disabled(!available || !valid || !can_run)
                            .on_click(cx.listener(|this, _, _, cx| this.run_selected(cx))),
                    ),
            ),
            Page::Queue => Some(
                footer
                    .child(
                        Button::new("queue-clear-finished", "Clear finished")
                            .variant(Variant::Ghost)
                            .disabled(!available || queue.len() == unfinished)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.remove_queue_entries(cx, Queue::clear_finished);
                            })),
                    )
                    .child(
                        Button::new("queue-clear", "Clear queue")
                            .variant(Variant::Ghost)
                            .disabled(!available || queue.iter().all(QueuedJob::underway))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.remove_queue_entries(cx, Queue::clear);
                            })),
                    )
                    .child(div().flex_1())
                    .when(can_skip, |footer| {
                        footer.child(Button::new("queue-skip", "Skip").on_click(cx.listener(
                            |this, _, _, cx| this.act_on_tab(cx, PlayerView::skip_script),
                        )))
                    })
                    .child(
                        div()
                            .flex_none()
                            .w(QUEUE_RUN_WIDTH)
                            .child(if can_stop_queue {
                                Button::new("queue-stop", "Stop queue").on_click(cx.listener(
                                    |this, _, _, cx| this.act_on_tab(cx, PlayerView::stop_script),
                                ))
                            } else {
                                Button::new("queue-start", "Start queue")
                                    .variant(Variant::Primary)
                                    .disabled(!available || !self.queue_ready(&queue, cx))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.start_queue(cx);
                                    }))
                            }),
                    ),
            ),
            Page::CoreBots | Page::Log => None,
        };
        let sidebar = self.sidebar(&theme, (folders, installed), unfinished, skua, cx);
        v_flex()
            .size_full()
            .window_surface(&theme)
            .key_context(format!("{FOCUS_SCOPE} {CONTEXT}").as_str())
            .id("scripts")
            .track_focus(&self.focus)
            .on_action(cx.listener(|_, _: &CloseSession, window, _| window.remove_window()))
            .on_action(cx.listener(Self::toggle_tab_menu))
            .on_action(cx.listener(|this, _: &AddToQueue, _, cx| {
                if matches!(this.shown_page(cx), Page::Library(_)) {
                    this.add_to_queue(cx);
                }
            }))
            .on_action(if page == Page::Log {
                Find::in_search(self.log.read(cx).search())
            } else {
                Find::in_search(&self.search)
            })
            .child(mira_ui::nav::pointer_probe())
            .child(crate::windows::quit::Overlay)
            .child(header)
            .children(super::settings::save_warning(cx))
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .items_stretch()
                    .child(sidebar)
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .children(self.dotnet.clone())
                            .children(inputs_form::global_alert(cx).map(|alert| {
                                div()
                                    .flex_none()
                                    .px(layout.space(3.0))
                                    .pt(layout.space(3.0))
                                    .child(alert)
                            }))
                            .children(source_header)
                            .child(body)
                            .children(footer),
                    ),
            )
            .child(self.package_dialogs.clone())
    }
}

pub(super) struct RunStatus {
    pub(super) text: SharedString,
    message: Option<SharedString>,
    activity: Activity,
    pub(super) stop: Option<SharedString>,
    failure: Option<Failure>,
}

pub(super) fn status_of(view: &PlayerView, cx: &App) -> Option<RunStatus> {
    let status = view.script.status();
    let shown = status.shown.as_ref()?;
    let name = script_catalog::name(&shown.entry, cx);
    let redact = super::redacted::on(cx);
    let (text, activity) = match &shown.phase {
        ScriptPhase::Loaded => return None,
        ScriptPhase::Queued => (format!("Queued {name}"), Activity::Waiting),
        ScriptPhase::Held => (
            format!("{name} restarts after reconnecting"),
            Activity::Waiting,
        ),
        ScriptPhase::NeedsInput => (format!("{name} is waiting for you"), Activity::NeedsYou),
        ScriptPhase::Running => (format!("Running {name}"), Activity::Running),
        ScriptPhase::Stopping => (format!("Stopping {name}"), Activity::Waiting),
        ScriptPhase::Finished => (format!("{name} finished"), Activity::Idle),
        ScriptPhase::Stopped => (format!("{name} stopped"), Activity::Stopped),
        ScriptPhase::Failed(_) => (format!("{name} failed"), Activity::Failed),
    };
    let failure = shown.phase.failure().map(|message| Failure {
        title: format!("{name} failed").into(),
        script: home_relative(&shown.entry),
        message: if redact {
            "Details are hidden while Redact is on.".into()
        } else {
            message.to_owned().into()
        },
    });
    Some(RunStatus {
        text: text.into(),
        message: (!redact).then(|| view.script_activity()).flatten(),
        activity,
        failure,
        stop: status.can_stop.then_some(name),
    })
}

pub(super) fn progress(state: &QueueState) -> Option<SharedString> {
    match state {
        QueueState::Waiting => None,
        QueueState::Underway(phase) => match phase {
            ScriptPhase::Running => Some("Running".into()),
            ScriptPhase::NeedsInput => Some("Waiting for you".into()),
            ScriptPhase::Stopping => Some("Stopping".into()),
            ScriptPhase::Held => Some("Waiting to reconnect".into()),
            ScriptPhase::Loaded
            | ScriptPhase::Queued
            | ScriptPhase::Finished
            | ScriptPhase::Stopped
            | ScriptPhase::Failed(_) => None,
        },
        QueueState::Ended { outcome, took } => {
            Some(format!("{} · {}", ended(outcome), duration(*took)).into())
        }
    }
}

struct Failure {
    title: SharedString,
    script: SharedString,
    message: SharedString,
}

fn run_status(
    status: RunStatus,
    stop: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static,
    show_log: impl Fn(&mut Window, &mut App) + 'static,
    theme: &Theme,
) -> Div {
    let text = match &status.message {
        Some(message) => format!("{} · {message}", status.text).into(),
        None => status.text.clone(),
    };
    h_flex()
        .min_w_0()
        .max_w(px(360.0))
        .gap(theme.space(2.0))
        .pr(theme.space(3.0))
        .child(
            StatusLabel::new("script-status", status.activity, text)
                .single_line()
                .when_some(status.message, |label, message| {
                    label.details(
                        HoverCard::new("script-activity", status.text)
                            .placement(Placement::new(Side::Bottom, Align::End))
                            .body(message),
                    )
                })
                .when_some(status.failure, |label, failure| {
                    label.details(
                        HoverCard::new("script-failure", failure.title)
                            .placement(Placement::new(Side::Bottom, Align::End))
                            .path_row("Script", failure.script)
                            .body(failure.message)
                            .action("Show log", show_log),
                    )
                }),
        )
        .children(status.stop.map(|name| {
            Button::new("script-stop", format!("Stop {name}"))
                .variant(Variant::Outline)
                .size(Size::Small)
                .flex_none()
                .child("Stop")
                .on_click(stop)
        }))
}

struct Detail {
    heading: AnyElement,
    body: Vec<AnyElement>,
    bar: Option<AnyElement>,
}

fn error_bar_clearance(theme: &Theme) -> Pixels {
    theme.space(17.0)
}

fn heading(
    theme: &Theme,
    about: &About<'_>,
    detail: SharedString,
    action: Option<AnyElement>,
) -> impl IntoElement {
    let layout = theme.layout;
    let typography = theme.typography;
    let description = about.description.clone().map(|description| {
        div()
            .mt(layout.space(1.0))
            .line_clamp(3)
            .text_ellipsis()
            .child(description)
    });
    let tags = (!about.tags.is_empty()).then(|| {
        let count = super::manager::plural(about.tags.len(), "tag");
        let listed: Vec<&str> = about.tags.iter().map(AsRef::as_ref).collect();
        h_flex().mt(layout.space(1.0)).child(
            div().flex_none().child(
                HoverCard::new("script-tags", "Tags")
                    .fit()
                    .body(listed.join(", "))
                    .child(div().child(count)),
            ),
        )
    });
    v_flex()
        .min_w_0()
        .child(
            h_flex()
                .min_h(typography.body_line)
                .flex_wrap()
                .gap(layout.space(2.0))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(106.0))
                        .font_weight(FontWeight::MEDIUM)
                        .child(
                            HoverCard::new("full-script-name", about.name.clone())
                                .fit()
                                .child(
                                    div()
                                        .w_full()
                                        .line_clamp(2)
                                        .text_ellipsis()
                                        .child(about.name.clone()),
                                ),
                        ),
                )
                .children(action),
        )
        .child(
            v_flex()
                .text_size(typography.secondary)
                .line_height(typography.secondary_line)
                .text_color(theme.muted_foreground)
                .child(Marquee::new(detail.clone(), detail))
                .children(description)
                .children(tags),
        )
}

struct QueueRow {
    name: SharedString,
    folder: SharedString,
    meta: Option<(SharedString, Hsla)>,
}

fn ended(outcome: &Outcome) -> &'static str {
    match outcome {
        Outcome::Completed => "Finished",
        Outcome::Failed { .. } | Outcome::Killed(_) => "Failed",
        Outcome::Stopped => "Stopped",
        Outcome::Exited { .. } => "Exited",
    }
}

#[derive(Clone, Copy)]
enum WatchdogRule {
    Stalled,
    Every,
}

impl WatchdogRule {
    const ALL: [Self; 2] = [Self::Stalled, Self::Every];
    const ACTIONS: [Option<WatchdogAction>; 3] = [
        None,
        Some(WatchdogAction::Restart),
        Some(WatchdogAction::Relogin),
    ];

    fn rule(self, options: &mut ScriptOptions) -> &mut Rule {
        match self {
            Self::Stalled => &mut options.stalled,
            Self::Every => &mut options.every,
        }
    }

    fn saved(self, mut options: ScriptOptions) -> Rule {
        *self.rule(&mut options)
    }

    fn id(self) -> &'static str {
        match self {
            Self::Stalled => "stalled",
            Self::Every => "every",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Stalled => "When stalled",
            Self::Every => "On a timer",
        }
    }

    fn description(self) -> &'static str {
        match self {
            Self::Stalled => "No kills, drops, quests or map changes for this long.",
            Self::Every => "After the script has run this long.",
        }
    }

    fn minutes_input(self, cx: &mut Context<Input>) -> Input {
        let label = match self {
            Self::Stalled => "Minutes without progress",
            Self::Every => "Minutes before a restart",
        };
        Input::new(label, cx)
            .small()
            .numeric(Numeric {
                min: 1,
                max: Rule::MAX_MINUTES.into(),
                step: 1,
            })
            .suffix("min")
    }
}

fn watchdog_row(
    this: WeakEntity<ScriptsWindow>,
    rule: WatchdogRule,
    saved: Rule,
    minutes: Entity<Input>,
    editable: bool,
    theme: &Theme,
) -> impl IntoElement {
    let layout = theme.layout;
    let selected = WatchdogRule::ACTIONS
        .iter()
        .position(|action| *action == saved.action)
        .unwrap_or_default();
    let actions = ToggleGroup::new(
        rule.id(),
        rule.label(),
        ["Off", "Restart", "Relog"],
        selected,
    )
    .small()
    .disabled(!editable)
    .on_select(move |index, _, cx| {
        let action = WatchdogRule::ACTIONS[index];
        let _ = this.update(cx, |this, cx| {
            this.change_options(cx, |options| rule.rule(options).action = action);
        });
    });
    v_flex()
        .gap(layout.space(1.0))
        .child(
            h_flex()
                .justify_between()
                .gap(layout.space(3.0))
                .min_h(layout.control)
                .child(row_label(rule.label(), editable))
                .child(
                    h_flex()
                        .flex_none()
                        .gap(layout.space(2.0))
                        .child(actions)
                        .child(div().flex_none().w(px(84.0)).child(minutes)),
                ),
        )
        .child(note(rule.description(), editable, theme))
}

fn options_panel(
    this: WeakEntity<ScriptsWindow>,
    options: Option<ScriptOptions>,
    room_input: Entity<Input>,
    minutes: [Entity<Input>; 2],
    skua: bool,
    cx: &App,
) -> AnyElement {
    let layout = cx.theme().layout;
    let editable = options.is_some();
    let rooms_editable = editable && !skua;
    let options = options.unwrap_or_default();
    let private = matches!(options.rooms, Rooms::Private { .. });
    let set_private = {
        let this = this.clone();
        move |on, _: &mut Window, cx: &mut App| {
            let _ = this.update(cx, |this, cx| this.set_private_rooms(on, cx));
        }
    };
    let toggle = |set: fn(&mut ScriptOptions, bool)| {
        let this = this.clone();
        move |on, _: &mut Window, cx: &mut App| {
            let _ = this.update(cx, |this, cx| {
                this.change_options(cx, |options| set(options, on));
            });
        }
    };
    let theme = cx.theme().clone();
    v_flex()
        .gap(layout.space(2.0))
        .when(!editable, |options| {
            options.child(note("Log in to change options.", true, &theme))
        })
        .child(
            Switch::new("safe-start", "Safe start and stop", options.safe_start_stop)
                .trailing()
                .description("Try to move to your house before starting or stopping the script.")
                .disabled(!editable)
                .on_toggle(toggle(|options, on| options.safe_start_stop = on)),
        )
        .child(
            Switch::new(
                "restart",
                "Restart after reconnecting",
                options.restart_after_reconnect,
            )
            .trailing()
            .description("Restart the script when the same account reconnects.")
            .disabled(!editable)
            .on_toggle(toggle(|options, on| options.restart_after_reconnect = on)),
        )
        .children(
            WatchdogRule::ALL
                .into_iter()
                .zip(minutes)
                .map(|(rule, minutes)| {
                    watchdog_row(
                        this.clone(),
                        rule,
                        rule.saved(options),
                        minutes,
                        editable,
                        &theme,
                    )
                }),
        )
        .child(div().h(px(1.0)).my(layout.space(1.0)).bg(theme.border))
        .child(
            Switch::new("private-rooms", "Private rooms", private)
                .trailing()
                .description("Scripts join private rooms instead of public ones.")
                .disabled(!rooms_editable)
                .on_toggle(set_private),
        )
        .child(
            v_flex()
                .gap(layout.space(1.0))
                .child(
                    h_flex()
                        .justify_between()
                        .gap(layout.space(3.0))
                        .min_h(layout.control)
                        .child(row_label("Room", rooms_editable && private))
                        .child(div().flex_none().w(px(96.0)).child(room_input)),
                )
                .child(note(ROOM_NOTE, rooms_editable && private, &theme)),
        )
        .when(skua, |panel| panel.child(note(SKUA_ROOMS, true, &theme)))
        .into_any_element()
}

#[cfg(test)]
mod tests;
