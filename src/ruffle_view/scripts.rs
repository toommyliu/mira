use mira_ui::StyledExt as _;
use std::{
    cell::Cell,
    collections::{HashMap, HashSet},
    fs, io, iter, mem,
    ops::Range,
    os::unix::fs::MetadataExt as _,
    path::{Path, PathBuf},
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use gpui::{
    AnyElement, App, AppContext as _, Context, Div, Entity, EntityId, FocusHandle, Focusable as _,
    FontWeight, Hsla, InteractiveElement as _, IntoElement, KeyDownEvent, ParentElement as _,
    Pixels, Render, ScrollHandle, SharedString, StatefulInteractiveElement as _, Styled as _,
    Subscription, Task, TextRun, WeakEntity, Window, actions, div, linear_color_stop,
    linear_gradient, prelude::FluentBuilder as _, px, size,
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
    theme::RING_ROOM,
    v_flex,
};
use sha2::{Digest as _, Sha256};

use crate::{
    file_panel::{self, Pick},
    single_window::{self, Spec},
};

use super::{
    Changed, Client, RuffleView, ScriptPhase, Updated,
    account::file_name,
    client::{CloseSession, drag_area},
    core_bots::CoreBotsPage,
    form::{muted, note, row, row_label},
    inputs_form::{self, Edited, FormState, InputsForm, Read, reveal_item},
    jobs::Queue,
    log_page::LogPage,
    package_dialogs::{PackageDialogs, PackageEvent, Pending},
    queue::{self, EntryId},
    script::failure,
    script_form::{ROOM_NOTE, room_text, rows},
    script_log::duration,
    script_names,
    shown_tab::{self, ShownTab, Target},
};
use crate::{
    accounts::AccountId,
    automation::{
        scripts::Settings as ScriptOptions,
        watchdog::{Action, Rule},
    },
    domain::rooms::{PrivateRoom, Rooms},
    packages::{self, Manifest, ManifestError, Origin, Status},
    scripting::{self, Declared, Launch, Limit, Outcome, SkuaDiscovery, Supplied, Values},
    settings::{self, CollapsedSources},
    shortcuts,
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
    path: PathBuf,
    name: SharedString,
    description: Option<SharedString>,
    tags: Arc<[SharedString]>,
    folder: Option<SharedString>,
    source: Option<usize>,
    discovery: SkuaDiscovery,
    searched: SharedString,
}

impl Entry {
    fn new(
        path: PathBuf,
        name: SharedString,
        folder: Option<SharedString>,
        description: Option<SharedString>,
        tags: Arc<[SharedString]>,
    ) -> Self {
        let file = file_name(&path);
        let searched = [name.as_ref(), file.as_str()]
            .into_iter()
            .chain(folder.as_deref())
            .chain(description.as_deref())
            .chain(tags.iter().map(AsRef::as_ref))
            .collect::<Vec<_>>()
            .join("\n")
            .to_lowercase()
            .into();
        Self {
            path,
            name,
            description,
            tags,
            folder,
            source: None,
            discovery: SkuaDiscovery::Explicit,
            searched,
        }
    }

    fn matches(&self, query: &str) -> bool {
        self.searched.contains(query)
    }
}

struct About {
    discovery: SkuaDiscovery,
    name: SharedString,
    description: Option<SharedString>,
    tags: Arc<[SharedString]>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum SourceKind {
    Folder,
    Package {
        version: Option<SharedString>,
        description: Option<SharedString>,
        origin: Option<Origin>,
    },
    Skua {
        origin: Option<Origin>,
    },
}

impl SourceKind {
    fn origin(&self) -> Option<&Origin> {
        match self {
            SourceKind::Folder => None,
            SourceKind::Package { origin, .. } | SourceKind::Skua { origin } => origin.as_ref(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Source {
    root: PathBuf,
    name: SharedString,
    kind: SourceKind,
    problem: Option<SharedString>,
}

#[derive(Debug, Default, PartialEq, Eq)]
struct Library {
    entries: Vec<Entry>,
    sources: Vec<Source>,
}

impl Library {
    fn scope(&self, root: Option<&Path>, built_in: &Path) -> Option<Scope> {
        match root {
            None => Some(Scope::All),
            Some(root) if root == built_in => Some(Scope::BuiltIn),
            Some(root) => self
                .sources
                .iter()
                .position(|source| source.root == root)
                .map(Scope::Source),
        }
    }

    fn add(&mut self, mut source: Source, scanned: io::Result<Vec<Entry>>) {
        let index = Some(self.sources.len());
        match scanned {
            Ok(entries) => {
                self.entries.extend(entries.into_iter().map(|entry| Entry {
                    source: index,
                    ..entry
                }));
            }
            Err(error) => {
                tracing::warn!(%error, path = %source.root.display(), "couldn't read a script source");
                source.problem.get_or_insert("Can't read".into());
            }
        }
        self.sources.push(source);
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Row {
    Source(usize),
    Script(Entry),
}

fn script_paths(rows: &[Row]) -> impl Iterator<Item = &Path> {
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

fn library_rows(library: &Library, query: &str, scope: Scope) -> Vec<Row> {
    let scripts = |source: Option<usize>| {
        library
            .entries
            .iter()
            .filter(move |entry| entry.source == source && entry.matches(query))
            .cloned()
            .map(Row::Script)
    };
    match scope {
        Scope::BuiltIn => return scripts(None).collect(),
        Scope::Source(index) => return scripts(Some(index)).collect(),
        Scope::All => {}
    }
    let mut rows: Vec<Row> = scripts(None).collect();
    for (index, source) in library.sources.iter().enumerate() {
        let named = source.name.to_lowercase().contains(query);
        let scripts: Vec<Row> = library
            .entries
            .iter()
            .filter(|entry| entry.source == Some(index) && (named || entry.matches(query)))
            .cloned()
            .map(Row::Script)
            .collect();
        if !scripts.is_empty() {
            rows.push(Row::Source(index));
            rows.extend(scripts);
        }
    }
    rows
}

pub(crate) struct Listed {
    pub(crate) path: PathBuf,
    pub(crate) name: SharedString,
    pub(crate) folder: Option<SharedString>,
    pub(crate) source: Option<SharedString>,
}

pub(crate) fn runnable_scripts(
    built_in: &Path,
    added: &[PathBuf],
    packages: &Path,
    skua: &Path,
) -> impl Iterator<Item = Listed> {
    let Library { entries, sources } = scan_all(built_in, added, packages, skua);
    entries.into_iter().map(move |entry| Listed {
        source: entry.source.map(|index| sources[index].name.clone()),
        path: entry.path,
        name: entry.name,
        folder: entry.folder,
    })
}

fn scan_all(built_in: &Path, added: &[PathBuf], packages: &Path, skua: &Path) -> Library {
    let mut library = Library::default();
    match scan(built_in) {
        Ok(entries) => library.entries = entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => {
            tracing::warn!(%error, path = %built_in.display(), "couldn't read the scripts folder");
        }
    }
    for root in added {
        if let Some((source, scripts)) = package(root.clone()) {
            library.add(
                Source {
                    kind: SourceKind::Folder,
                    ..source
                },
                scripts,
            );
            continue;
        }
        let name = root.file_name().map_or_else(
            || root.display().to_string(),
            |name| name.to_string_lossy().into_owned(),
        );
        let source = Source {
            root: root.clone(),
            name: name.into(),
            kind: SourceKind::Folder,
            problem: None,
        };
        library.add(source, scan(root));
    }
    for (source, scripts) in package_roots(packages).into_iter().filter_map(package) {
        library.add(source, scripts);
    }
    if let Some((source, scripts)) = skua_package(skua.to_owned()) {
        library.add(source, scripts);
    }
    library
}

fn skua_package(root: PathBuf) -> Option<(Source, io::Result<Vec<Entry>>)> {
    let (receipt, problem) = match packages::Receipt::read_with_bytes(&root) {
        Ok(None) => return None,
        Ok(receipt) => (receipt, None),
        Err(problem) => (None, Some(SharedString::from(problem))),
    };
    let origin = receipt.as_ref().map(|(receipt, _)| receipt.origin());
    let package = receipt
        .filter(|(receipt, _)| receipt.installed_skua(&root))
        .map(|(receipt, bytes)| {
            (
                receipt,
                SkuaDiscovery::Installed(Sha256::digest(bytes).into()),
            )
        });
    let scripts = skua_entries(&root, package.as_ref());
    let source = Source {
        root,
        name: packages::SKUA_NAME.into(),
        kind: SourceKind::Skua { origin },
        problem,
    };
    Some((source, scripts))
}

fn skua_entries(
    root: &Path,
    package: Option<&(packages::Receipt, SkuaDiscovery)>,
) -> io::Result<Vec<Entry>> {
    let mut entries: Vec<Entry> = packages::skua_listed(root)?
        .into_iter()
        .filter_map(|listed| {
            let (folder, _) = listed.path.split_last()?;
            let mut entry = Entry::new(
                root.join(listed.path.as_str()),
                listed.name.into(),
                (!folder.is_root()).then(|| folder.to_string().into()),
                listed.description.map(Into::into),
                listed.tags.into_iter().map(SharedString::from).collect(),
            );
            if let Some((receipt, discovery)) = package
                && receipt.files.contains_key(&listed.path)
            {
                entry.discovery = *discovery;
            }
            Some(entry)
        })
        .collect();
    entries.sort_by_cached_key(|entry| {
        (
            entry.folder.as_deref().unwrap_or_default().to_lowercase(),
            entry.name.to_lowercase(),
        )
    });
    Ok(entries)
}

fn package_roots(packages: &Path) -> Vec<PathBuf> {
    let Ok(items) = fs::read_dir(packages) else {
        return Vec::new();
    };
    let mut roots: Vec<PathBuf> = items
        .filter_map(Result::ok)
        .map(|item| item.path())
        .filter(|path| {
            path.join("package.json").is_file() || path.join(packages::RECEIPT).is_file()
        })
        .collect();
    roots.sort();
    roots
}

fn package(root: PathBuf) -> Option<(Source, io::Result<Vec<Entry>>)> {
    let (origin, problem) = match packages::Receipt::read(&root) {
        Ok(receipt) => (receipt.map(|receipt| receipt.origin()), None),
        Err(problem) => (None, Some(SharedString::from(problem))),
    };
    let installed = origin.is_some() || problem.is_some();
    let mut source = Source {
        name: root
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default()
            .into(),
        root,
        kind: SourceKind::Package {
            version: None,
            description: None,
            origin: origin.clone(),
        },
        problem,
    };
    let bytes = match fs::read(source.root.join("package.json")) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound && !installed => return None,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            source.problem = Some("Its package.json is missing.".into());
            return Some((source, Ok(Vec::new())));
        }
        Err(error) => return Some((source, Err(error))),
    };
    let manifest = match Manifest::parse(&bytes) {
        Ok(manifest) => manifest,
        Err(ManifestError::NotAPackage) if !installed => return None,
        Err(error) => {
            source.problem = Some(error.to_string().into());
            return Some((source, Ok(Vec::new())));
        }
    };
    let scripts = match scan(&source.root.join("scripts")) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        scanned => scanned,
    };
    source.name = manifest.name.into();
    source.kind = SourceKind::Package {
        version: manifest.version.map(Into::into),
        description: manifest.description.map(Into::into),
        origin,
    };
    Some((source, scripts))
}

fn scan(root: &Path) -> io::Result<Vec<Entry>> {
    let mut entries = Vec::new();
    visit(root, root, &mut entries)?;
    entries.sort_by_cached_key(|entry| {
        (
            entry.folder.as_deref().unwrap_or_default().to_lowercase(),
            entry.name.to_lowercase(),
        )
    });
    Ok(entries)
}

fn visit(root: &Path, dir: &Path, entries: &mut Vec<Entry>) -> io::Result<()> {
    for item in fs::read_dir(dir)? {
        let item = item?;
        let name = item.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        if name.starts_with('.') || name == "node_modules" {
            continue;
        }
        let path = item.path();
        if item.file_type()?.is_dir() {
            if let Err(error) = visit(root, &path, entries) {
                tracing::warn!(%error, path = %path.display(), "couldn't read a script folder");
            }
        } else if scripting::runnable(name) || scripting::is_skua(&path) {
            let text = fs::read_to_string(&path).ok();
            let skua = scripting::is_skua(&path);
            if skua
                && !text
                    .as_deref()
                    .is_some_and(|text| text.contains("ScriptMain("))
            {
                continue;
            }
            let folder = dir
                .strip_prefix(root)
                .ok()
                .filter(|folder| !folder.as_os_str().is_empty())
                .map(|folder| folder.display().to_string().into());
            let meta = text
                .filter(|_| !skua)
                .and_then(|text| scripting::read_meta(&path, &text))
                .unwrap_or_default();
            entries.push(Entry::new(
                path,
                meta.name.unwrap_or_else(|| name.to_owned()).into(),
                folder,
                meta.description.map(Into::into),
                Arc::default(),
            ));
        }
    }
    Ok(())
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
const SKUA_ROOMS: &str = "Skua scripts take their rooms from CoreBots options.";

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
        } => Some(("Version", version.clone())),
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

fn dir_name(root: &Path) -> String {
    root.file_name()
        .map(|dir| dir.to_string_lossy().into_owned())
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

pub(super) fn close(client: gpui::EntityId, cx: &mut App) {
    shown_tab::close(client, |scripts: &ScriptsWindow| &scripts.client, cx);
}

pub(crate) fn open(
    client: Entity<Client>,
    folder: PathBuf,
    types: PathBuf,
    target: Target,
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
        |scripts| &scripts.client,
        move |scripts, window, cx| {
            scripts.retarget(target, cx);
            if window.is_window_active() && scripts.scanning.is_none() {
                scripts.rescan(cx);
            }
        },
        move |client, window, cx| {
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
    client: Entity<Client>,
    focus: FocusHandle,
    tab: Target,
    shown: Option<ShownTab>,
    folder: PathBuf,
    packages: PathBuf,
    skua: PathBuf,
    types: PathBuf,
    library: Option<Library>,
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
    loading: HashMap<FormKey, Task<()>>,
    skua_options: HashMap<PathBuf, Arc<SkuaOptions>>,
    unfinished: HashMap<FormKey, inputs_form::Unfinished>,
    load_button: Option<(FormKey, FocusHandle)>,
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
    _subscriptions: [Subscription; 13],
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum FormKey {
    Script(PathBuf),
    Entry(EntryId),
}

struct Form {
    source: FormSource,
    inputs: Entity<InputsForm>,
    _watch: Vec<Subscription>,
}

enum FormSource {
    Static(u64),
    Skua(Arc<SkuaOptions>),
    Unverified(SkuaDiscovery),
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
    previous: impl Iterator<Item = &'a Path>,
    picks: &HashMap<PathBuf, u64>,
    present: &HashSet<&Path>,
) {
    let previous: Vec<_> = previous.collect();
    let Some((index, order)) = previous
        .iter()
        .enumerate()
        .map(|(index, path)| (index, pick_rank(path, picks, navigation.fallback.as_ref())))
        .max_by_key(|(index, order)| (*order, std::cmp::Reverse(*index)))
    else {
        return;
    };
    if !present.contains(previous[index]) {
        navigation.fallback = previous[index + 1..]
            .iter()
            .chain(previous[..index].iter().rev())
            .find(|path| present.contains(*path))
            .map(|path| (path.to_path_buf(), order.unwrap_or(0)));
    }
}

#[derive(Default)]
struct QueueNavigation {
    selected: Option<(EntryId, usize)>,
    list: ScrollHandle,
    detail: ScrollHandle,
}

impl QueueNavigation {
    fn index(&self, queue: &[queue::Entry]) -> Option<usize> {
        if queue.is_empty() {
            return None;
        }
        Some(self.selected.map_or(0, |(id, previous)| {
            if queue.get(previous).is_some_and(|entry| entry.id == id) {
                previous
            } else {
                queue
                    .iter()
                    .position(|entry| entry.id == id)
                    .unwrap_or(previous.min(queue.len() - 1))
            }
        }))
    }

    fn pick(&mut self, index: Option<usize>, queue: &[queue::Entry]) {
        let selection = index.and_then(|index| Some((queue.get(index)?.id, index)));
        if self.selected.map(|(id, _)| id) != selection.map(|(id, _)| id) {
            self.detail = ScrollHandle::new();
        }
        self.selected = selection;
    }

    fn after_removal(&mut self, previous: &[EntryId], selected: usize, queue: &[queue::Entry]) {
        let index = queue
            .iter()
            .position(|entry| entry.id == previous[selected])
            .or_else(|| {
                let remaining: HashMap<_, _> = queue
                    .iter()
                    .enumerate()
                    .map(|(index, entry)| (entry.id, index))
                    .collect();
                previous[selected + 1..]
                    .iter()
                    .chain(previous[..selected].iter().rev())
                    .find_map(|id| remaining.get(id).copied())
            });
        self.pick(index, queue);
    }
}

enum Load<'a> {
    Shown(&'a Path),
    Ahead(&'a Path),
    Queued(&'a queue::Entry),
}

struct Inspection {
    discovery: SkuaDiscovery,
    script: PathBuf,
    entry: Option<EntryId>,
    cancelled: Arc<AtomicBool>,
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

impl Drop for Inspection {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::SeqCst);
    }
}

impl ScriptsWindow {
    fn new(
        client: Entity<Client>,
        folder: PathBuf,
        types: PathBuf,
        tab: Target,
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
        let subscriptions = [
            cx.observe(&packages::packages(cx), |_, _, cx| cx.notify()),
            cx.subscribe(&package_dialogs, |this, _, event: &PackageEvent, cx| {
                if let PackageEvent::Installed(root) = event
                    && matches!(this.page, Page::Library(_))
                {
                    this.set_page(Page::Library(Some(root.clone())), cx);
                }
                this.rescan(cx);
            }),
            cx.observe(&client, |this, _, cx| this.show(cx)),
            cx.subscribe(&search, |this, _, event: &InputEvent, cx| match event {
                InputEvent::Changed => {
                    this.search_view = LibraryNavigation::default();
                    cx.notify();
                }
                InputEvent::Submitted => this.run_selected(cx),
            }),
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
            cx.subscribe_in(&minutes[0], window, |this, _, event, window, cx| {
                if let InputEvent::Submitted = event {
                    this.commit_minutes(WatchdogRule::Stalled, cx);
                    window.blur(cx);
                }
            }),
            cx.on_blur(&minutes[0].focus_handle(cx), window, |this, _, cx| {
                this.commit_minutes(WatchdogRule::Stalled, cx);
            }),
            cx.subscribe_in(&minutes[1], window, |this, _, event, window, cx| {
                if let InputEvent::Submitted = event {
                    this.commit_minutes(WatchdogRule::Every, cx);
                    window.blur(cx);
                }
            }),
            cx.on_blur(&minutes[1].focus_handle(cx), window, |this, _, cx| {
                this.commit_minutes(WatchdogRule::Every, cx);
            }),
            cx.observe_window_activation(window, |this, window, cx| {
                if window.is_window_active() && this.scanning.is_none() {
                    this.rescan(cx);
                }
            }),
            cx.observe_global::<script_names::Names>(|_, cx| cx.notify()),
            cx.observe_global::<crate::script_inputs::Store>(|_, cx| cx.notify()),
        ];
        let mut scripts = Self {
            client,
            focus: cx.focus_handle(),
            tab,
            shown: None,
            packages: folder.with_file_name("packages"),
            skua,
            folder,
            types,
            library: None,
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
            skua_options: HashMap::new(),
            unfinished: HashMap::new(),
            load_button: None,
            inspecting: None,
            visible: 0..0,
            waiting: None,
            folder_scroll: ScrollHandle::new(),
            package_scroll: ScrollHandle::new(),
            package_dialogs,
            core_bots,
            log: cx.new(LogPage::new),
            toasts,
            dotnet: super::dotnet::Setup::current(cx),
            _view_changes: None,
            _subscriptions: subscriptions,
        };
        scripts.show(cx);
        scripts.rescan(cx);
        scripts
    }

    fn retarget(&mut self, tab: Target, cx: &mut Context<Self>) {
        self.tab = tab;
        self.show(cx);
    }

    fn show(&mut self, cx: &mut Context<Self>) {
        let switched = shown_tab::show(
            &mut self.shown,
            &mut self.tab,
            &self.client,
            |this: &mut Self, cx| this.show(cx),
            |_, _| Vec::new(),
            cx,
        );
        if switched {
            self.switched(cx);
        }
    }

    fn switched(&mut self, cx: &mut Context<Self>) {
        self._view_changes = self.view().map(|view| {
            vec![
                cx.subscribe(&view, |this, _, change: &Changed, cx| {
                    if matches!(change, Changed::State) {
                        this.follow_saved_room(cx);
                        this.follow_saved_minutes(cx);
                        this.refresh_core_bots(cx);
                    }
                    cx.notify();
                }),
                cx.subscribe(&view, |this, _, _: &Updated, cx| this.refresh_core_bots(cx)),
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

    fn view(&self) -> Option<Entity<RuffleView>> {
        self.shown.as_ref()?.view.upgrade()
    }

    fn available(&self) -> bool {
        self.shown.as_ref().is_some_and(ShownTab::available)
    }

    fn can_run(&self, cx: &App) -> bool {
        self.view()
            .is_none_or(|view| view.read(cx).script.status().can_run)
    }

    fn run_status(&self, cx: &App) -> Option<RunStatus> {
        status_of(self.view()?.read(cx), cx)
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
        if let Some(load) = &self.inspecting {
            load.recheck.set(true);
        }
        let inputs = crate::script_inputs::changed_paths(cx);
        let options: Vec<_> = self.skua_options.values().cloned().collect();
        let built_in = self.folder.clone();
        let added = settings::script_folders(cx).to_vec();
        let packages = self.packages.clone();
        let skua = self.skua.clone();
        let types = self.types.clone();
        let scanned = cx.background_spawn(async move {
            let library = scan_all(&built_in, &added, &packages, &skua);
            let roots = library
                .sources
                .iter()
                .filter(|source| matches!(source.kind, SourceKind::Package { .. }))
                .map(|source| &source.root);
            let folders = iter::once(&built_in).chain(&added).chain(roots);
            scripting::link_types(folders.map(PathBuf::as_path), &types);
            scripting::link_packages(&types, &packages);
            let mut stamps = scripting::SkuaSourceScan::default();
            let mut changed = Vec::new();
            for options in &options {
                if !options.unchanged(&skua, &mut stamps) {
                    changed.push(options.clone());
                }
            }
            (library, changed)
        });
        self.scanning = Some(cx.spawn(async move |this, cx| {
            let (scanned, changed) = scanned.await;
            let retargeted = inputs.await;
            let _ = this.update(cx, |this, cx| {
                this.scanning = None;
                this.generation += 1;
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
                script_names::learn(
                    scanned
                        .entries
                        .iter()
                        .map(|entry| (entry.path.clone(), entry.name.clone())),
                    cx,
                );
                if let Some(old) = &this.library {
                    let present: HashSet<_> = scanned
                        .entries
                        .iter()
                        .map(|entry| entry.path.as_path())
                        .collect();
                    for (source, navigation) in &mut this.library_views {
                        let Some(scope) = old.scope(source.as_deref(), &this.folder) else {
                            continue;
                        };
                        let previous = old.entries.iter().filter(|entry| match scope {
                            Scope::All => true,
                            Scope::BuiltIn => entry.source.is_none(),
                            Scope::Source(index) => entry.source == Some(index),
                        });
                        remember_neighbor(
                            navigation,
                            previous.map(|entry| entry.path.as_path()),
                            &this.picks,
                            &present,
                        );
                    }
                    if this.searching(cx) {
                        let previous = this.rows(cx);
                        let query = this.search.read(cx).text().trim().to_lowercase();
                        let current = library_rows(&scanned, &query, Scope::All);
                        remember_neighbor(
                            &mut this.search_view,
                            script_paths(&previous),
                            &this.picks,
                            &script_paths(&current).collect(),
                        );
                    }
                    this.picks
                        .retain(|path, _| present.contains(path.as_path()));
                }
                if let Page::Library(root) = &this.page
                    && scanned.scope(root.as_deref(), &this.folder).is_none()
                {
                    this.page = Page::Library(None);
                }
                if this.library.is_none()
                    && let Some(path) = this
                        .view()
                        .and_then(|view| view.read(cx).script.entry().cloned())
                        .filter(|path| scanned.entries.iter().any(|entry| &entry.path == path))
                {
                    this.picks.insert(path, 0);
                }
                this.library = Some(scanned);
                cx.notify();
            });
        }));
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

    fn pick(&mut self, path: PathBuf) {
        self.pick_order += 1;
        self.picks.insert(path, self.pick_order);
        self.chosen = None;
    }

    fn rows(&self, cx: &App) -> Rc<[Row]> {
        let Some(library) = &self.library else {
            return Rc::new([]);
        };
        let page = self.shown_page(cx);
        let root = match &page {
            Page::Library(root) => root.as_deref(),
            _ => None,
        };
        let Some(scope) = library.scope(root, &self.folder) else {
            return Rc::new([]);
        };
        let query = self.search.read(cx).text().trim().to_lowercase();
        library_rows(library, &query, scope).into()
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
        self.page = page;
        if self.page == Page::CoreBots {
            self.show_core_bots(cx);
        }
        cx.notify();
    }

    fn skua_selected(&self, queue: &[queue::Entry], cx: &App) -> bool {
        let script = match self.shown_page(cx) {
            Page::Library(_) => self.target(cx).map(|entry| entry.path),
            Page::Queue => self.shown.as_ref().and_then(|shown| {
                let index = self.queues.get(&shown.id)?.index(queue)?;
                Some(queue[index].script.clone())
            }),
            Page::CoreBots | Page::Log => None,
        };
        script.is_some_and(|script| scripting::is_skua(&script))
    }

    fn run_selected(&mut self, cx: &mut Context<Self>) {
        if !self.can_run(cx) || !matches!(self.shown_page(cx), Page::Library(_)) {
            return;
        }
        let (Some(view), Some((entry, values))) = (self.view(), self.launch(cx)) else {
            return;
        };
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
        let rows = self.rows(cx);
        let Some(mut index) = self.selection(&rows, cx) else {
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

    fn choose_file(&mut self, window: &Window, cx: &mut Context<Self>) {
        let chosen = file_panel::open(Pick::File, "Choose", window, cx);
        cx.spawn(async move |this, cx| {
            let Some(path) = chosen.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                let source = match &this.page {
                    Page::Library(source) => source.clone(),
                    _ => None,
                };
                this.set_page(Page::Library(source.clone()), cx);
                this.chosen = Some((source, path));
                cx.notify();
            });
        })
        .detach();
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
        let chosen = file_panel::open(Pick::Folder, "Add", window, cx);
        cx.spawn(async move |this, cx| {
            let Some(folder) = chosen.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                if folder != this.folder {
                    settings::add_script_folder(folder, cx);
                    this.rescan(cx);
                }
            });
        })
        .detach();
    }

    fn remove_folder(&mut self, folder: &Path, cx: &mut Context<Self>) {
        settings::remove_script_folder(folder, cx);
        self.rescan(cx);
    }

    fn locate_folder(&mut self, old: PathBuf, window: &Window, cx: &mut Context<Self>) {
        let chosen = file_panel::open(Pick::Folder, "Choose", window, cx);
        cx.spawn(async move |this, cx| {
            let Some(folder) = chosen.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                if folder != this.folder {
                    settings::replace_script_folder(&old, folder, cx);
                    this.rescan(cx);
                }
            });
        })
        .detach();
    }

    fn source_rows(&self, cx: &App) -> (Vec<SourceRow>, Vec<SourceRow>) {
        let library = self.library.as_ref();
        let built_in = SourceRow {
            root: self.folder.clone(),
            name: dir_name(&self.folder).into(),
            qualifier: None,
            description: None,
            path: home_relative(&self.folder),
            release: None,
            state: None,
        };
        let packages = packages::packages(cx).read(cx);
        let (folders, installed): (Vec<&Source>, Vec<&Source>) = library
            .map_or(&[][..], |library| library.sources.as_slice())
            .iter()
            .partition(|source| source.kind == SourceKind::Folder);
        let row = |source: &Source| {
            let status = match source.kind {
                SourceKind::Folder => None,
                SourceKind::Package { .. } | SourceKind::Skua { .. } => {
                    packages.status(&source.root)
                }
            };
            let state = match (&source.problem, status) {
                (Some(problem), _) => Some(SourceState::Problem(problem.clone())),
                (None, Some(Status::Current)) => Some(SourceState::UpToDate),
                (None, Some(Status::Available(_))) => Some(SourceState::UpdateAvailable),
                (None, Some(Status::Failed(message))) => {
                    Some(SourceState::UpdateFailed(message.clone().into()))
                }
                (None, None) => None,
            };
            SourceRow {
                root: source.root.clone(),
                name: source.name.clone(),
                qualifier: None,
                description: match &source.kind {
                    SourceKind::Package { description, .. } => description.clone(),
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
                vec![dir_name(root)]
            }),
        )
    }

    fn source_actions(&self, root: &Path, this: &WeakEntity<Self>, cx: &App) -> Vec<MenuItem> {
        let source = self
            .library
            .as_ref()
            .and_then(|library| library.sources.iter().find(|source| source.root == root));
        let readable = source.is_none_or(|source| {
            source.problem.is_none()
                || matches!(
                    source.kind,
                    SourceKind::Package { .. } | SourceKind::Skua { .. }
                )
        });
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
        let (root, name) = (source.root.clone(), source.name.clone());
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
        let label = "Open file…";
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
                let Some(Status::Available(to)) = state.status(&source.root) else {
                    return None;
                };
                Some(Pending {
                    root: source.root.clone(),
                    name: source.name.clone(),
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
                .any(|source| {
                    matches!(
                        source.kind,
                        SourceKind::Package {
                            origin: Some(_),
                            ..
                        }
                    )
                });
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
        let title = match pending.len() {
            1 => SharedString::from("1 update available"),
            count => format!("{count} updates available").into(),
        };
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

    fn sidebar(&self, theme: &Theme, unfinished: usize, skua: bool, cx: &mut Context<Self>) -> Div {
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
        let (folders, installed) = self.source_rows(cx);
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
                Button::icon("add-folder", Icon::Plus, "Add folder")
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
                        Button::icon("install-package", Icon::Plus, "Install package")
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
            .child(drag_area().flex_1())
            .child(
                v_flex()
                    .flex_none()
                    .p(layout.space(2.0))
                    .child(self.options_popover(theme, skua, cx))
                    .child(self.open_file(theme, cx)),
            )
    }

    fn source_header(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<Div> {
        let layout = theme.layout;
        let typography = theme.typography;
        let root = self.source_root(cx)?;
        let (folders, installed) = self.source_rows(cx);
        let row = folders
            .into_iter()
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
        let skua = self.library.as_ref().is_some_and(|library| {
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
            .small()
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
        self.target_in(&self.rows(cx), cx)
    }

    fn chosen_file(&self, cx: &App) -> Option<&Path> {
        let (source, path) = self.chosen.as_ref()?;
        match &self.page {
            Page::Library(current) if current == source && !self.searching(cx) => Some(path),
            _ => None,
        }
    }

    fn target_in(&self, rows: &[Row], cx: &App) -> Option<Entry> {
        if let Some(path) = self.chosen_file(cx) {
            return Some(Entry::new(
                path.to_owned(),
                file_name(path).into(),
                None,
                None,
                Arc::default(),
            ));
        }
        match &rows[self.selection(rows, cx)?] {
            Row::Script(entry) => Some(entry.clone()),
            _ => None,
        }
    }

    fn preload(&mut self, rows: &[Row], cx: &mut Context<Self>) {
        let end = self.visible.end.min(rows.len());
        let start = self.visible.start.min(end);
        for path in script_paths(&rows[start..end]) {
            if !scripting::is_skua(path) {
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
            && (!entry.waiting() || entry.frozen)
            && scripting::is_skua(&entry.script)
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
            FormSource::Unverified(_) => !self.skua_options.contains_key(path),
        });
        if current || self.loading.contains_key(&key) {
            return;
        }
        if scripting::is_skua(path) {
            if let Some(options) = self.skua_options.get(path) {
                let unfinished = matches!(options.described, scripting::SkuaDescribed::Inputs(_))
                    .then(|| self.unfinished.remove(&key))
                    .flatten();
                let (read, unread) = inputs_form::skua_read(Ok(options.described.clone()));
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
        let read = inputs_form::read_static(path.to_owned(), cx);
        let generation = self.generation;
        let task = cx.spawn({
            let key = key.clone();
            async move |this, cx| {
                let read = read.await;
                let _ = this.update(cx, |this, cx| {
                    this.loading.remove(&key);
                    let entry = match key {
                        FormKey::Entry(id) => {
                            this.queue(cx).into_iter().find(|entry| entry.id == id)
                        }
                        FormKey::Script(_) => None,
                    };
                    this.loaded(
                        key,
                        FormSource::Static(generation),
                        read,
                        None,
                        entry.as_ref(),
                        cx,
                    );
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
        self.loading.insert(key, task);
    }

    fn load_options(
        &mut self,
        key: FormKey,
        script: PathBuf,
        discovery: SkuaDiscovery,
        cx: &mut Context<Self>,
    ) {
        let entry = match key {
            FormKey::Script(_) => None,
            FormKey::Entry(id) => Some(id),
        };
        let exit = entry.and_then(|_| self.shown.as_ref().map(|tab| tab.exit.clone()));
        let cancelled = Arc::new(AtomicBool::new(false));
        let read = cx.background_spawn({
            let script = script.clone();
            let cancelled = cancelled.clone();
            let skua = self.skua.clone();
            let delay = (discovery != SkuaDiscovery::Explicit)
                .then(|| cx.background_executor().timer(SKUA_OPTIONS_DELAY));
            async move {
                if let Some(delay) = delay {
                    delay.await;
                }
                let root = SkuaRoot::locate(&script, &skua);
                let (described, sources) = scripting::describe_skua(&script, discovery, &|| {
                    cancelled.load(Ordering::SeqCst)
                        || exit.as_ref().is_some_and(|exit| exit.stopped())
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
        self.forms.remove(&key);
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
                                SkuaHalt::Runtime(RuntimeFailure::Setup(_)) => {
                                    "Load options again to review this script’s inputs.".into()
                                }
                                SkuaHalt::Runtime(RuntimeFailure::Runner(message))
                                | SkuaHalt::Failed(message) => message,
                            };
                            let (read, unread) = inputs_form::skua_read(match discovery {
                                SkuaDiscovery::Installed(_) => {
                                    Ok(scripting::SkuaDescribed::Unread(message))
                                }
                                SkuaDiscovery::Explicit => Err(message),
                            });
                            let queued = entry.and_then(|id| {
                                this.queue(cx).into_iter().find(|item| item.id == id)
                            });
                            this.loaded(
                                key,
                                FormSource::Unverified(discovery),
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
            discovery,
            script,
            entry,
            cancelled,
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
        let loaded = scripting::is_skua(&target.path)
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
        read: Read,
        unread: Option<SharedString>,
        queued: Option<&queue::Entry>,
        cx: &mut Context<Self>,
    ) {
        if let FormKey::Script(path) = &key
            && unread.is_none()
            && match &source {
                FormSource::Static(generation) => *generation == self.generation,
                FormSource::Skua(_) => true,
                FormSource::Unverified(_) => false,
            }
        {
            super::SetupRuns::refresh_script(path, &read, cx);
        }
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
                    .and_then(|entry| entry.values.as_ref())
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
            if queued.is_some_and(|entry| {
                entry.waiting() && !entry.frozen && !scripting::is_skua(&entry.script)
            }) && inputs.read(cx).definition().is_some()
            {
                let values = inputs.read(cx).edited();
                self.edit_queue(cx, |queue| queue.set_values(id, values));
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
            None if scripting::is_skua(&entry.path) => {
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
            None => scripting::is_skua(script) && saved,
        }
    }

    fn queue(&self, cx: &App) -> Vec<queue::Entry> {
        self.view()
            .map_or_else(Vec::new, |view| view.read(cx).script.entries())
    }

    fn offers(&self, cx: &App) -> (bool, bool) {
        self.view().map_or((false, false), |view| {
            let status = view.read(cx).script.status();
            (status.can_skip, status.can_stop_queue)
        })
    }

    fn edit_queue(&mut self, cx: &mut Context<Self>, edit: impl FnOnce(&mut Queue)) {
        if let Some(view) = self.view() {
            view.update(cx, |view, cx| view.edit_queue(cx, edit));
        }
        cx.notify();
    }

    fn remove_queue_entries(&mut self, cx: &mut Context<Self>, remove: impl FnOnce(&mut Queue)) {
        let Some(shown) = &self.shown else {
            return;
        };
        let Some(view) = shown.view.upgrade() else {
            return;
        };
        let queue = view.read(cx).script.entries();
        let navigation = self.queues.entry(shown.id).or_default();
        let selected = navigation.index(&queue);
        let previous: Vec<_> = queue.iter().map(|entry| entry.id).collect();
        view.update(cx, |view, cx| view.edit_queue(cx, remove));
        if let Some(selected) = selected {
            navigation.after_removal(&previous, selected, &view.read(cx).script.entries());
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

    fn use_defaults(&mut self, id: EntryId, cx: &mut Context<Self>) {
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
        let queue = self.queue(cx);
        let (Some(moved), Some(target)) = (queue.get(from), queue.get(to)) else {
            return;
        };
        let (id, to) = (moved.id, target.id);
        self.edit_queue(cx, |queue| queue.move_entry(id, to));
        let queue = self.queue(cx);
        if let Some(shown) = &self.shown {
            let index = queue.iter().position(|entry| entry.id == id);
            self.queues.entry(shown.id).or_default().pick(index, &queue);
        }
    }

    fn remove_queued(&mut self, cx: &mut Context<Self>) {
        let Some(shown) = &self.shown else {
            return;
        };
        let Some(view) = shown.view.upgrade() else {
            return;
        };
        let queue = view.read(cx).script.entries();
        if let Some(id) = self
            .queues
            .get(&shown.id)
            .and_then(|navigation| navigation.index(&queue))
            .map(|index| queue[index].id)
        {
            self.remove_queue_entries(cx, |queue| queue.remove(id));
        }
    }

    fn act_on_tab(
        &mut self,
        cx: &mut Context<Self>,
        act: fn(&mut RuffleView, &mut Context<RuffleView>),
    ) {
        if let Some(view) = self.view() {
            view.update(cx, act);
        }
        cx.notify();
    }

    fn options_popover(&self, theme: &Theme, skua: bool, cx: &mut Context<Self>) -> Popover {
        let this = cx.entity().downgrade();
        Popover::new("options")
            .trigger(
                Button::new("options", "Options")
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
        discovery: SkuaDiscovery,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let skua = scripting::is_skua(script);
        let button = self.load_button.take().filter(|(target, _)| target == key);
        if let Some(FormSource::Unverified(previous @ SkuaDiscovery::Installed(_))) =
            self.forms.get(key).map(|form| &form.source)
            && *previous != discovery
        {
            self.forms.remove(key);
        }
        let form = self.inputs_form(key);
        let mut body = form.map_or_else(Vec::new, |form| inputs_form::elements(form, theme, cx));
        if skua
            && matches!(key, FormKey::Script(_))
            && crate::script_inputs::unreadable(script, cx)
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
            return vec![muted(theme, "Reading inputs…").into_any_element()];
        }
        let busy = self
            .inspecting
            .as_ref()
            .is_some_and(|load| load.script == script && load.discovery == SkuaDiscovery::Explicit);
        if discovery != SkuaDiscovery::Explicit && form.is_none() && !busy {
            if self.inspecting.is_none() {
                self.load_options(key.clone(), script.to_owned(), discovery, cx);
            }
            body.push(muted(theme, "Loading options…").into_any_element());
            return body;
        }
        let (target, focus) = button.unwrap_or_else(|| (key.clone(), cx.focus_handle()));
        self.load_button = Some((target, focus.clone()));
        let pending = self.draft_blocks_launch(key, cx);
        let key = key.clone();
        let script = script.to_owned();
        const WARNING: &str = "Loading options runs C#.";
        let load = Button::new("load-options", "Load options")
            .tooltip(WARNING)
            .focus(focus)
            .busy(busy)
            .on_click(cx.listener(move |this, _, _, cx| {
                this.load_options(key.clone(), script.clone(), SkuaDiscovery::Explicit, cx)
            }));
        let mut controls = Vec::new();
        if pending {
            controls.push(
                note("Load options to review unfinished inputs.", true, theme).into_any_element(),
            );
        }
        controls.push(note(WARNING, true, theme).into_any_element());
        controls.push(h_flex().child(load).into_any_element());
        controls.extend(body);
        controls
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
        let Some((next, field)) = form.step(navigation.error_cursor.get(), by, cx) else {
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
        navigation.error_cursor.set(Some(next));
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

    fn about(&self, path: &Path, key: &FormKey, cx: &App) -> About {
        let meta = self.inputs_form(key).map(|form| &form.read(cx).meta);
        let listed = self
            .library
            .iter()
            .flat_map(|library| &library.entries)
            .find(|entry| entry.path == path);
        About {
            discovery: listed.map_or(SkuaDiscovery::Explicit, |entry| entry.discovery),
            name: meta
                .and_then(|meta| meta.name.clone())
                .map(SharedString::from)
                .or_else(|| listed.map(|entry| entry.name.clone()))
                .unwrap_or_else(|| script_names::name(path, cx)),
            description: meta
                .and_then(|meta| meta.description.clone())
                .map(SharedString::from)
                .or_else(|| listed.and_then(|entry| entry.description.clone())),
            tags: listed.map(|entry| entry.tags.clone()).unwrap_or_default(),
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
            body: self.inputs(theme, &key, &entry.path, entry.discovery, window, cx),
            bar,
        })
    }

    fn queued_detail(
        &mut self,
        theme: &Theme,
        queue: &[queue::Entry],
        selected: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Detail> {
        let layout = theme.layout;
        let queued = queue.get(selected?)?;
        let failed = match &queued.state {
            queue::State::Ended { outcome, .. } => failure(outcome),
            _ => None,
        };
        let key = FormKey::Entry(queued.id);
        let about = self.about(&queued.script, &key, cx);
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
        let skua = scripting::is_skua(&queued.script);
        let captured = |values: &Values| {
            let definition = form.and_then(InputsForm::definition);
            if values.is_empty() {
                if !skua && definition.is_none() {
                    return vec![inputs_form::no_inputs(None)];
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
        let body = if queued.waiting() && !queued.frozen && available {
            let mut body = Vec::new();
            if skua
                && form.is_none_or(|form| form.definition().is_none())
                && let Some(values) = &queued.values
                && (form.is_none() || !values.is_empty())
            {
                body = captured(values);
            }
            if skua
                && queued.values.is_none()
                && !self.draft_blocks_launch(&key, cx)
                && form.is_some_and(|form| form.ready_values(cx).is_some())
            {
                let id = queued.id;
                body.push(
                    Alert::new("queue-defaults", Tone::Warning, "Queued inputs are missing")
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
            body.extend(self.inputs(theme, &key, &queued.script, about.discovery, window, cx));
            body
        } else {
            match &queued.values {
                Some(values) => captured(values),
                None => vec![muted(theme, "Inputs unavailable").into_any_element()],
            }
        };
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
                        .on_click(cx.listener(|this, _, _, cx| this.remove_queued(cx)))
                        .into_any_element(),
                ),
            )
            .into_any_element(),
            body: failed
                .map(|message| {
                    Alert::new("queued-failed", Tone::Danger, "Failed")
                        .body(message)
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
        queue: &[queue::Entry],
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
                    queue::State::Waiting => match form {
                        Some(form)
                            if matches!(form.state, FormState::Broken { .. })
                                && scripting::is_skua(&queued.script) =>
                        {
                            Some("Options unavailable".into())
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
                    queue::State::Underway(_) => {
                        progress(&queued.state).map(|progress| (progress, theme.foreground))
                    }
                    queue::State::Ended { .. } => {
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
                if let Some(shown) = &this.shown
                    && let Some(view) = shown.view.upgrade()
                {
                    this.queues
                        .entry(shown.id)
                        .or_default()
                        .pick(Some(index), &view.read(cx).script.entries());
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
                .size(Size::Small)
                .on_click(cx.listener(|this, _, window, cx| this.add_folder(window, cx))),
        )
    }

    fn library_empty(&self, no_scripts: bool, cx: &mut Context<Self>) -> Option<Empty> {
        if self.searching(cx) {
            return Some(Empty::new("No scripts match", "Try a different search."));
        }
        if no_scripts {
            return Some(self.no_scripts(cx));
        }
        let Page::Library(Some(root)) = &self.page else {
            return None;
        };
        let folder_empty = |root: PathBuf, cx: &mut Context<Self>| {
            Empty::new(
                "No scripts here",
                format!("Put .ts or .js files in {}.", home_relative(&root)),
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
                Empty::new(format!("Can't load {}", source.name), problem.clone()).action(
                    Button::new("empty-source-locate", "Locate…")
                        .size(Size::Small)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.locate_folder(root.clone(), window, cx)
                        })),
                )
            }
            (Some(problem), SourceKind::Package { .. } | SourceKind::Skua { .. }) => {
                Empty::new(format!("Can't load {}", source.name), problem.clone())
            }
            (None, SourceKind::Package { .. } | SourceKind::Skua { .. }) => {
                Empty::new("No scripts here", "This package has no scripts.")
            }
            (None, SourceKind::Folder) => folder_empty(root.clone(), cx),
        })
    }

    fn library(
        &self,
        library: &Library,
        rows: Rc<[Row]>,
        folder_width: Pixels,
        list: &VirtualListState,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (folders, installed) = self.source_rows(cx);
        let qualified: HashMap<PathBuf, SharedString> = folders
            .into_iter()
            .chain(installed)
            .filter_map(|row| Some((row.root, row.qualifier?)))
            .collect();
        let headings: Rc<[(SharedString, Option<SharedString>)]> = library
            .sources
            .iter()
            .map(|source| (source.name.clone(), qualified.get(&source.root).cloned()))
            .collect();
        let count = rows.len();
        let selected = if self.chosen_file(cx).is_some() {
            None
        } else {
            self.selection(&rows, cx)
        };
        let picks = rows.clone();
        let opens = rows.clone();
        let this = cx.entity().downgrade();
        let that = this.clone();
        let watcher = this.clone();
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
                Row::Script(entry) => match &entry.folder {
                    Some(folder) => ListItem::new(entry.name.clone())
                        .selection_check()
                        .end_slot(
                            div()
                                .max_w(folder_width)
                                .truncate()
                                .text_ellipsis_start()
                                .text_right()
                                .child(folder.clone()),
                        ),
                    None => ListItem::new(entry.name.clone()).selection_check(),
                },
            }
        })
        .selected(selected)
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
    let run = TextRun {
        len: text.len(),
        font: gpui::font(theme.font_family.clone()),
        color: Hsla::default(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    window
        .text_system()
        .shape_line(
            text.to_owned().into(),
            theme.typography.secondary,
            &[run],
            None,
        )
        .width
}

impl Render for ScriptsWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let layout = theme.layout;
        let has_tab = self.shown.is_some();
        let available = self.available();
        let page = self.shown_page(cx);
        let (rows, chosen, target) = if let Page::Library(source) = &page {
            let rows = self.rows(cx);
            let target = self.target_in(&rows, cx);
            let path = target.as_ref().map(|target| target.path.clone());
            let chosen = target.map(|target| {
                self.load_form(Load::Shown(&target.path), cx);
                self.detail_entry(source, self.searching(cx), target)
            });
            (rows, chosen, path)
        } else {
            (Rc::new([]) as Rc<[Row]>, None, None)
        };
        let open_file = self.chosen_file(cx).is_some();
        let queue = self.queue(cx);
        let (can_skip, can_stop_queue) = self.offers(cx);
        let queued: HashSet<EntryId> = self
            .client
            .read(cx)
            .views()
            .iter()
            .flat_map(|view| view.read(cx).script.entry_ids())
            .collect();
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
        let selected = self.shown.as_ref().and_then(|shown| {
            let navigation = self.queues.entry(shown.id).or_default();
            let index = navigation.index(&queue);
            navigation.pick(index, &queue);
            index
        });
        if let Some(load) = &self.inspecting {
            let keep = match (load.discovery, load.entry) {
                (SkuaDiscovery::Explicit, id) => id.is_none_or(|id| queued.contains(&id)),
                (SkuaDiscovery::Installed(_), None) => chosen.as_ref().is_some_and(|entry| {
                    entry.discovery == load.discovery && entry.path == load.script
                }),
                (SkuaDiscovery::Installed(_), Some(id)) => {
                    page == Page::Queue
                        && available
                        && selected.is_some_and(|i| {
                            let entry = &queue[i];
                            entry.id == id && entry.waiting() && !entry.frozen
                        })
                }
            };
            if !keep {
                self.inspecting = None;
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
        let unfinished = queue
            .iter()
            .filter(|entry| !matches!(entry.state, queue::State::Ended { .. }))
            .count();
        let waiting = queue.iter().any(queue::Entry::waiting);
        let startable = queue.iter().filter(|entry| entry.waiting()).all(|entry| {
            self.ready(
                &FormKey::Entry(entry.id),
                &entry.script,
                entry.values.is_some(),
                cx,
            )
        });
        let finished = queue.len() > unfinished;
        let underway = queue.iter().any(queue::Entry::underway);
        let status = self.run_status(cx);
        let private = matches!(
            self.options(cx).map(|options| options.rooms),
            Some(Rooms::Private { .. })
        );
        let skua = self.skua_selected(&queue, cx);
        self.room
            .update(cx, |room, cx| room.set_disabled(!private || skua, cx));
        let options = self.options(cx);
        for rule in WatchdogRule::ALL {
            let off = options.is_none_or(|options| rule.saved(options).action.is_none());
            self.minutes[rule as usize].update(cx, |input, cx| input.set_disabled(off, cx));
        }
        let header = shown_tab::header(
            "Scripts",
            &self.client,
            self.shown.as_ref(),
            self.tab,
            Self::retarget,
            window,
            cx,
        )
        .map(|header| match status {
            Some(status) => {
                let this = cx.weak_entity();
                header.child(run_status(
                    status,
                    cx.listener(|this, _, _, cx| this.stop(cx)),
                    move |_, cx| {
                        let _ = this.update(cx, |this, cx| this.set_page(Page::Log, cx));
                    },
                    &theme,
                ))
            }
            None if !has_tab => header.child(
                div()
                    .id("script-status")
                    .role(gpui::Role::Status)
                    .aria_label("No tabs open")
                    .pr(theme.space(3.0))
                    .text_color(theme.muted_foreground)
                    .child("No tabs open"),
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
                            .when(scrolled, |inputs| {
                                inputs.child(
                                    div()
                                        .absolute()
                                        .top_0()
                                        .left_0()
                                        .right_0()
                                        .h(theme.space(6.0))
                                        .bg(linear_gradient(
                                            180.0,
                                            linear_color_stop(theme.background, 0.0),
                                            linear_color_stop(theme.background.opacity(0.0), 1.0),
                                        )),
                                )
                            })
                            .child(Scrollbar::new("detail-scrollbar", scroll.clone()).persistent()),
                    )
                },
            )
        };
        let body = h_flex().flex_1().min_h_0().items_stretch();
        let source_header = self.source_header(&theme, cx);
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
                            self.library(library, rows, list_width * 0.45, &navigation.list, cx)
                        })
                };
                body.child(v_flex().flex_1().min_w_0().children(list))
                    .child(theme.column_rule())
                    .children(navigation.map(|navigation| inspected(detail, &navigation.detail)))
            }
            Page::Queue if !has_tab => body.justify_center().items_center().child(Empty::new(
                "No tabs open",
                "Open a tab to queue scripts on it.",
            )),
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
                "Open a tab to change its CoreBots options.",
            )),
            Page::CoreBots => body.child(div().flex_1().min_w_0().child(self.core_bots.clone())),
            Page::Log => body.child(self.log.clone()),
        }
        .relative()
        .child(Toaster::layer(&self.toasts, window, cx));
        let footer = theme.footer().flex_wrap();
        let footer = match page {
            Page::Library(_) => Some(
                footer
                    .child(div().flex_1())
                    .child(
                        Button::new("queue", "Add to queue")
                            .end_slot(mira_ui::primitives::Kbd::hint("⌘⏎"))
                            .disabled(!available || !valid)
                            .on_click(cx.listener(|this, _, _, cx| this.add_to_queue(cx))),
                    )
                    .child(
                        Button::new("run", "Run")
                            .end_slot(mira_ui::primitives::Kbd::hint("⏎"))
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
                            .disabled(!available || !finished)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.remove_queue_entries(cx, Queue::clear_finished);
                            })),
                    )
                    .child(
                        Button::new("queue-clear", "Clear queue")
                            .variant(Variant::Ghost)
                            .disabled(!available || queue.len() == usize::from(underway))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.remove_queue_entries(cx, Queue::clear);
                            })),
                    )
                    .child(div().flex_1())
                    .when(can_skip, |footer| {
                        footer.child(Button::new("queue-skip", "Skip").on_click(cx.listener(
                            |this, _, _, cx| this.act_on_tab(cx, RuffleView::skip_script),
                        )))
                    })
                    .child(
                        div()
                            .flex_none()
                            .w(QUEUE_RUN_WIDTH)
                            .child(if can_stop_queue {
                                Button::new("queue-stop", "Stop queue").on_click(cx.listener(
                                    |this, _, _, cx| this.act_on_tab(cx, RuffleView::stop_script),
                                ))
                            } else {
                                Button::new("queue-start", "Start queue")
                                    .variant(Variant::Primary)
                                    .disabled(!available || !waiting || !startable)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.start_queue(cx);
                                    }))
                            }),
                    ),
            ),
            Page::CoreBots | Page::Log => None,
        };
        let sidebar = self.sidebar(&theme, unfinished, skua, cx);
        v_flex()
            .size_full()
            .window_surface(&theme)
            .key_context(format!("{FOCUS_SCOPE} {CONTEXT}").as_str())
            .id("scripts")
            .track_focus(&self.focus)
            .on_action(cx.listener(|_, _: &CloseSession, window, _| window.remove_window()))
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
            .child(crate::quit::Overlay)
            .child(header)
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

pub(super) fn status_of(view: &RuffleView, cx: &App) -> Option<RunStatus> {
    let status = view.script.status();
    let shown = status.shown.as_ref()?;
    let name = script_names::name(&shown.entry, cx);
    let (text, activity) = match &shown.phase {
        ScriptPhase::Loaded => return None,
        ScriptPhase::Queued => (format!("Queued {name}"), Activity::Waiting),
        ScriptPhase::Held => (
            format!("{name} restarts after reconnecting"),
            Activity::Waiting,
        ),
        ScriptPhase::Asking | ScriptPhase::NeedsInput => {
            (format!("{name} is waiting for you"), Activity::NeedsYou)
        }
        ScriptPhase::Starting => (format!("Starting {name}"), Activity::Running),
        ScriptPhase::Running => (format!("Running {name}"), Activity::Running),
        ScriptPhase::Stopping => (format!("Stopping {name}"), Activity::Waiting),
        ScriptPhase::Finished => (format!("{name} finished"), Activity::Idle),
        ScriptPhase::Exited => (format!("{name} exited"), Activity::Idle),
        ScriptPhase::Stopped => (format!("{name} stopped"), Activity::Stopped),
        ScriptPhase::Failed(message) => (format!("{name} failed: {message}"), Activity::Failed),
        ScriptPhase::Killed(Limit::Turn) => (
            format!("{name} was stopped for running too long without waiting"),
            Activity::Failed,
        ),
        ScriptPhase::Killed(Limit::Memory) => (
            format!("{name} was stopped for using too much memory"),
            Activity::Failed,
        ),
    };
    let failure = shown.phase.failure().map(|message| Failure {
        title: format!("{name} failed").into(),
        script: home_relative(&shown.entry),
        message,
    });
    Some(RunStatus {
        text: text.into(),
        message: view.script_activity(),
        activity,
        failure,
        stop: status.can_stop.then_some(name),
    })
}

pub(super) fn progress(state: &queue::State) -> Option<SharedString> {
    match state {
        queue::State::Waiting => None,
        queue::State::Underway(phase) => match phase {
            ScriptPhase::Starting | ScriptPhase::Running => Some("Running".into()),
            ScriptPhase::Asking | ScriptPhase::NeedsInput => Some("Needs input".into()),
            ScriptPhase::Stopping => Some("Stopping".into()),
            ScriptPhase::Held => Some("Waiting to restart".into()),
            ScriptPhase::Loaded
            | ScriptPhase::Queued
            | ScriptPhase::Finished
            | ScriptPhase::Exited
            | ScriptPhase::Stopped
            | ScriptPhase::Failed(_)
            | ScriptPhase::Killed(_) => None,
        },
        queue::State::Ended { outcome, took } => {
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
    about: &About,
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
        let count = match about.tags.len() {
            1 => "1 tag".to_owned(),
            count => format!("{count} tags"),
        };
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
    const ACTIONS: [Option<Action>; 3] = [None, Some(Action::Restart), Some(Action::Relogin)];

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
                .description("Best effort attempt to start or stop the script at your house.")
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

#[cfg(any(test, feature = "storyboard"))]
pub(crate) fn board() -> crate::storyboard::Board {
    use crate::storyboard::{Board, Story};
    Board {
        name: "Scripts",
        size: size(px(WIDTH), px(HEIGHT)),
        min_size: size(px(MIN_WIDTH), px(MIN_HEIGHT)),
        stories: vec![
            Story {
                name: ".NET setup",
                build: |window, cx| {
                    sources_story("dotnet-setup", 0, 0, Sources::Dotnet, EXPANDED, window, cx)
                },
            },
            Story {
                name: ".NET setup failed",
                build: |window, cx| {
                    sources_story(
                        "dotnet-failed",
                        0,
                        0,
                        Sources::DotnetFailed,
                        EXPANDED,
                        window,
                        cx,
                    )
                },
            },
            Story {
                name: "A few sources",
                build: |window, cx| {
                    sources_story(
                        "A few sources",
                        2,
                        2,
                        Sources::Healthy,
                        EXPANDED,
                        window,
                        cx,
                    )
                },
            },
            Story {
                name: "Update waiting",
                build: |window, cx| {
                    sources_story(
                        "Update waiting",
                        2,
                        2,
                        Sources::UpdateWaiting,
                        EXPANDED,
                        window,
                        cx,
                    )
                },
            },
            Story {
                name: "Broken sources",
                build: |window, cx| {
                    sources_story(
                        "Broken sources",
                        2,
                        2,
                        Sources::Broken,
                        EXPANDED,
                        window,
                        cx,
                    )
                },
            },
            Story {
                name: "No packages",
                build: |window, cx| {
                    sources_story("No packages", 2, 0, Sources::Healthy, EXPANDED, window, cx)
                },
            },
            Story {
                name: "Many folders",
                build: |window, cx| {
                    sources_story(
                        "Many folders",
                        12,
                        3,
                        Sources::Healthy,
                        EXPANDED,
                        window,
                        cx,
                    )
                },
            },
            Story {
                name: "Many of both",
                build: |window, cx| {
                    sources_story(
                        "Many of both",
                        12,
                        10,
                        Sources::Healthy,
                        EXPANDED,
                        window,
                        cx,
                    )
                },
            },
            Story {
                name: "Folders collapsed",
                build: |window, cx| {
                    let collapsed = CollapsedSources {
                        folders: true,
                        packages: false,
                    };
                    sources_story(
                        "Folders collapsed",
                        12,
                        3,
                        Sources::Healthy,
                        collapsed,
                        window,
                        cx,
                    )
                },
            },
        ],
    }
}

#[cfg(any(test, feature = "storyboard"))]
const EXPANDED: CollapsedSources = CollapsedSources {
    folders: false,
    packages: false,
};

#[cfg(any(test, feature = "storyboard"))]
#[derive(Clone, Copy, PartialEq, Eq)]
enum Sources {
    Dotnet,
    DotnetFailed,
    Healthy,
    UpdateWaiting,
    Broken,
}

#[cfg(any(test, feature = "storyboard"))]
fn sources_story(
    name: &str,
    folders: usize,
    installed: usize,
    sources: Sources,
    collapsed: CollapsedSources,
    window: &mut Window,
    cx: &mut App,
) -> gpui::AnyView {
    const FOLDERS: [&str; 12] = [
        "community",
        "bosses",
        "dailies",
        "merge",
        "rep",
        "classes",
        "quests",
        "events",
        "story",
        "weekly",
        "ultras",
        "legion",
    ];
    const PACKAGES: [&str; 10] = [
        "Daily quests",
        "Farming",
        "Legion",
        "Nulgath",
        "Ultras",
        "Void",
        "Armies",
        "Drops",
        "Gold",
        "Faction",
    ];
    let folder = crate::storyboard::scratch(name);
    let script = |dir: &Path| {
        fs::create_dir_all(dir).expect("create a story folder");
        fs::write(dir.join("hunt.ts"), "").expect("write a story script");
    };
    let package = |name: &str, manifest: &str| {
        let root = folder
            .join("packages")
            .join(name.to_lowercase().replace(' ', "-"));
        script(&root.join("scripts"));
        fs::write(root.join("package.json"), manifest).expect("write a story manifest");
        root
    };
    let theme = cx.theme().clone();
    let dotnet = matches!(sources, Sources::Dotnet | Sources::DotnetFailed);
    if dotnet {
        fs::create_dir_all(folder.join("scripts")).unwrap();
        fs::write(folder.join("scripts/Daily.cs"), "// ScriptMain(").unwrap();
    } else {
        script(&folder.join("scripts"));
    }
    for added in settings::script_folders(cx).to_vec() {
        settings::remove_script_folder(&added, cx);
    }
    settings::collapse_sources(cx, |sources| *sources = collapsed);
    for name in &FOLDERS[..folders] {
        let added = folder.join("aqw").join(name);
        script(&added);
        settings::add_script_folder(added, cx);
    }
    for name in &PACKAGES[..installed] {
        let root = package(name, &format!(r#"{{"name":"{name}","mira":{{}}}}"#));
        if sources == Sources::UpdateWaiting && *name == "Daily quests" {
            let commit = format!("4e1c2f0{}", "0".repeat(33));
            fs::write(
                root.join(packages::RECEIPT),
                format!(
                    r#"{{"repository":1,"owner":"o","repo":"r","path":"","branch":"main","commit":"{commit}","tree":"{commit}","files":{{}}}}"#
                ),
            )
            .expect("write a story receipt");
        }
    }
    if sources == Sources::Broken {
        settings::add_script_folder(folder.join("aqw").join("unplugged"), cx);
        package(
            "future",
            r#"{"name":"future","mira":{"requires":"999.0.0"}}"#,
        );
    }
    crate::packages::init(
        folder.join("packages"),
        folder.join("skua"),
        folder.join("github-token"),
        cx,
    );
    if sources == Sources::UpdateWaiting {
        let newer =
            packages::Sha::parse(&format!("9a8b7c6{}", "0".repeat(33))).expect("a story commit");
        crate::packages::packages(cx).update(cx, |packages, _| {
            packages.mark(
                folder.join("packages/daily-quests"),
                Status::Available(newer),
            )
        });
    }
    cx.set_global(theme);
    let client = Client::empty_for_tests(&folder, cx);
    cx.new(|cx| {
        let mut scripts = ScriptsWindow::new(
            client,
            folder.join("scripts"),
            folder.join("types"),
            Target::Selected,
            window,
            cx,
        );
        if dotnet {
            scripts.dotnet = Some(super::dotnet::Setup::demo(
                sources == Sources::DotnetFailed,
                cx,
            ));
        }
        scripts
    })
    .into()
}

#[cfg(test)]
mod tests {
    use super::super::script_log::ScriptLog;
    use super::*;
    use crate::{
        ruffle_view::script_form::Draft,
        script_inputs,
        scripting::{Definition, Kind},
    };

    fn form_of(
        scripts: &Entity<ScriptsWindow>,
        script: &Path,
        cx: &mut gpui::VisualTestContext,
    ) -> Entity<InputsForm> {
        scripts.read_with(cx, |scripts, _| {
            scripts
                .inputs_form(&FormKey::Script(script.to_owned()))
                .cloned()
                .expect("the inputs are loaded")
        })
    }

    const RECEIPT: &str = r#"{"repository":1,"owner":"o","repo":"r","path":"","branch":"main","commit":"1111111111111111111111111111111111111111","tree":"2222222222222222222222222222222222222222","files":{}}"#;

    #[test]
    fn the_library_lists_runnable_scripts_grouped_by_source() {
        let mut random = [0; 8];
        getrandom::getrandom(&mut random).unwrap();
        let temp =
            std::env::temp_dir().join(format!("mira-scripts-{:x}", u64::from_ne_bytes(random)));
        let built_in = temp.join("scripts");
        let community = temp.join("community");
        let missing = temp.join("unplugged");
        let authoring = temp.join("authoring");
        let packages = temp.join("packages");
        let skua = temp.join("skua/Scripts");
        assert_eq!(
            scan_all(&built_in, &[], &packages, &skua),
            Library::default()
        );
        for (file, contents) in [
            (
                "scripts/zeta.ts",
                "export const meta = { name: \"Alchemy\", description: \"Brews potions.\" } satisfies Meta;",
            ),
            ("scripts/Alpha.js", ""),
            ("scripts/notes.txt", ""),
            ("scripts/types.d.ts", ""),
            ("scripts/farming/daily.mts", ""),
            ("scripts/farming/hunt.ts", ""),
            ("scripts/node_modules/lib/index.js", ""),
            ("scripts/.git/hook.js", ""),
            ("community/daily.ts", "export const meta = { name: 5 };"),
            ("community/bosses/dage.ts", ""),
            (
                "community/bosses/Gold.cs",
                "public class Gold { public void ScriptMain(IScriptInterface bot) { } }",
            ),
            (
                "community/bosses/Helper.cs",
                "public static class Helper { }",
            ),
            (
                "authoring/package.json",
                r#"{"name":"Work in progress","mira":{}}"#,
            ),
            ("authoring/scripts/draft.ts", ""),
            ("authoring/lib/helper.ts", ""),
            (
                "packages/dailies/package.json",
                r#"{"name":"@lucent/dailies","version":"0.0.3","description":"Daily runs.","mira":{}}"#,
            ),
            ("packages/dailies/scripts/spin.ts", ""),
            ("packages/dailies/lib/wheel.ts", ""),
            ("packages/broken/package.json", "{"),
            ("packages/broken/.mira-install.json", RECEIPT),
            ("packages/deleted/.mira-install.json", RECEIPT),
            ("packages/deleted/scripts/spin.ts", ""),
            ("packages/stripped/package.json", r#"{"name":"left-pad"}"#),
            ("packages/stripped/.mira-install.json", RECEIPT),
            (
                "packages/future/package.json",
                r#"{"name":"Future","mira":{"requires":"999.0.0"}}"#,
            ),
            ("packages/future/scripts/later.ts", ""),
            ("packages/npm/package.json", r#"{"name":"left-pad"}"#),
            ("packages/npm/scripts/pad.ts", ""),
            ("packages/not-a-package/loose.ts", ""),
            ("skua/Scripts/.mira-install.json", RECEIPT),
            (
                "skua/Scripts/scripts.json",
                r#"[{"name":"null","path":"CoreBots.cs"},{"name":"Free Daily Boost","description":"Claims the free daily boost.","tags":["daily","boost","null","","Daily"],"path":"Dailies/FreeDailyBoost.cs"},{"name":"No details","description":"null","tags":["null"],"path":"Other/NoDetails.cs"},{"name":"Gone","path":"Gone.cs"},{"name":"Escape","path":"../outside.cs"}]"#,
            ),
            ("skua/Scripts/CoreBots.cs", ""),
            ("skua/Scripts/Other/NoDetails.cs", ""),
            ("skua/Scripts/Dailies/FreeDailyBoost.cs", ""),
            ("skua/outside.cs", ""),
        ] {
            let path = temp.join(file);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, contents).unwrap();
        }
        let library = scan_all(
            &built_in,
            &[community.clone(), missing.clone(), authoring.clone()],
            &packages,
            &skua,
        );
        let listed: Vec<(Option<usize>, Option<&str>, &str)> = library
            .entries
            .iter()
            .map(|entry| (entry.source, entry.folder.as_deref(), entry.name.as_ref()))
            .collect();
        assert_eq!(
            listed,
            [
                (None, None, "Alchemy"),
                (None, None, "Alpha.js"),
                (None, Some("farming"), "daily.mts"),
                (None, Some("farming"), "hunt.ts"),
                (Some(0), None, "daily.ts"),
                (Some(0), Some("bosses"), "dage.ts"),
                (Some(0), Some("bosses"), "Gold.cs"),
                (Some(2), None, "draft.ts"),
                (Some(4), None, "spin.ts"),
                (Some(8), Some("Dailies"), "Free Daily Boost"),
                (Some(8), Some("Other"), "No details"),
            ]
        );
        assert_eq!(
            library.entries[0].description.as_deref(),
            Some("Brews potions.")
        );
        let skua_details: Vec<(Option<&str>, Vec<&str>)> = library
            .entries
            .iter()
            .filter(|entry| entry.source == Some(8))
            .map(|entry| {
                (
                    entry.description.as_deref(),
                    entry.tags.iter().map(|tag| tag.as_ref()).collect(),
                )
            })
            .collect();
        assert_eq!(
            skua_details,
            [
                (Some("Claims the free daily boost."), vec!["daily", "boost"]),
                (None, vec![]),
            ]
        );
        let sources: Vec<(&Path, &str, Option<&str>)> = library
            .sources
            .iter()
            .map(|source| {
                (
                    source.root.as_path(),
                    source.name.as_ref(),
                    source.problem.as_deref(),
                )
            })
            .collect();
        let invalid = sources[3].2.unwrap();
        assert!(
            invalid.starts_with("Its package.json isn't valid: "),
            "{invalid}"
        );
        assert_eq!(
            sources,
            [
                (community.as_path(), "community", None),
                (missing.as_path(), "unplugged", Some("Can't read")),
                (authoring.as_path(), "Work in progress", None),
                (packages.join("broken").as_path(), "broken", Some(invalid)),
                (packages.join("dailies").as_path(), "@lucent/dailies", None),
                (
                    packages.join("deleted").as_path(),
                    "deleted",
                    Some("Its package.json is missing.")
                ),
                (
                    packages.join("future").as_path(),
                    "future",
                    Some("Needs Mira 999.0.0 or newer.")
                ),
                (
                    packages.join("stripped").as_path(),
                    "stripped",
                    Some("This isn't a Mira script package.")
                ),
                (skua.as_path(), "Skua", None),
            ]
        );
        for index in [3, 5, 7] {
            assert!(matches!(
                &library.sources[index].kind,
                SourceKind::Package { origin: Some(origin), .. }
                    if origin.url == "https://github.com/o/r"
            ));
        }
        assert_eq!(library.sources[2].kind, SourceKind::Folder);
        assert_eq!(
            library.sources[4].kind,
            SourceKind::Package {
                version: Some("0.0.3".into()),
                description: Some("Daily runs.".into()),
                origin: None,
            }
        );
        fs::remove_dir_all(temp).unwrap();
    }

    #[test]
    fn search_and_the_chosen_source_narrow_the_list() {
        let entry = |name: &str, folder: Option<&str>, source: Option<usize>| Entry {
            source,
            ..Entry::new(
                PathBuf::from(name),
                name.to_owned().into(),
                folder.map(|folder| folder.to_owned().into()),
                None,
                Arc::default(),
            )
        };
        let source = |name: &str| Source {
            root: PathBuf::from(name),
            name: name.to_owned().into(),
            kind: SourceKind::Folder,
            problem: None,
        };
        let library = Library {
            entries: vec![
                entry("daily.ts", None, None),
                Entry::new(
                    PathBuf::from("hunt.ts"),
                    "Frogzard hunt".into(),
                    None,
                    None,
                    Arc::default(),
                ),
                entry("daily.ts", Some("weekly"), Some(0)),
                Entry {
                    source: Some(0),
                    ..Entry::new(
                        PathBuf::from("dage.ts"),
                        "dage.ts".into(),
                        None,
                        Some("Fights Dage the Evil.".into()),
                        Arc::from(["Legion".into(), "boss".into()]),
                    )
                },
                entry("spin.ts", None, Some(1)),
            ],
            sources: vec![source("community"), source("dailies"), source("unplugged")],
        };
        let names_in = |query: &str, scope: Scope| -> Vec<String> {
            library_rows(&library, query, scope)
                .iter()
                .map(|row| match row {
                    Row::Source(index) => format!("[{}]", library.sources[*index].name),
                    Row::Script(entry) => entry.name.to_string(),
                })
                .collect()
        };
        let names = |query: &str| names_in(query, Scope::All);
        assert_eq!(
            names(""),
            [
                "daily.ts",
                "Frogzard hunt",
                "[community]",
                "daily.ts",
                "dage.ts",
                "[dailies]",
                "spin.ts"
            ]
        );
        assert_eq!(names("daily"), ["daily.ts", "[community]", "daily.ts"]);
        assert_eq!(names("dailies"), ["[dailies]", "spin.ts"]);
        assert_eq!(names("weekly"), ["[community]", "daily.ts"]);
        assert_eq!(names("frogzard"), ["Frogzard hunt"]);
        assert_eq!(names("hunt.ts"), ["Frogzard hunt"]);
        assert_eq!(names("the evil"), ["[community]", "dage.ts"]);
        assert_eq!(names("legion"), ["[community]", "dage.ts"]);
        assert!(names("zzz").is_empty());
        assert_eq!(names_in("", Scope::BuiltIn), ["daily.ts", "Frogzard hunt"]);
        assert_eq!(names_in("", Scope::Source(0)), ["daily.ts", "dage.ts"]);
        assert_eq!(names_in("", Scope::Source(1)), ["spin.ts"]);
    }

    type Interaction = Box<dyn Fn(&mut gpui::HeadlessAppContext, gpui::AnyWindowHandle)>;

    fn update_scripts(
        cx: &mut gpui::HeadlessAppContext,
        window: gpui::AnyWindowHandle,
        f: impl Fn(&mut ScriptsWindow, &mut Context<ScriptsWindow>),
    ) {
        cx.update_window(window, |root, _, cx| {
            let scripts = root
                .downcast::<ScriptsWindow>()
                .expect("the window shows Scripts");
            scripts.update(cx, f);
        })
        .expect("update Scripts");
        cx.run_until_parked();
    }

    fn pointer(
        position: gpui::Point<Pixels>,
        button: Option<gpui::MouseButton>,
    ) -> impl Fn(&mut gpui::HeadlessAppContext, gpui::AnyWindowHandle) {
        move |cx, window| {
            let mut events: Vec<gpui::PlatformInput> = [px(0.0), px(1.0)]
                .map(|nudge| {
                    gpui::PlatformInput::MouseMove(gpui::MouseMoveEvent {
                        position: position + gpui::point(nudge, px(0.0)),
                        pressed_button: None,
                        modifiers: Default::default(),
                    })
                })
                .into();
            if let Some(button) = button {
                events.push(gpui::PlatformInput::MouseDown(gpui::MouseDownEvent {
                    position,
                    button,
                    click_count: 1,
                    first_mouse: false,
                    modifiers: Default::default(),
                }));
                events.push(gpui::PlatformInput::MouseUp(gpui::MouseUpEvent {
                    position,
                    button,
                    click_count: 1,
                    modifiers: Default::default(),
                }));
            }
            for event in events {
                cx.update_window(window, |_, window, cx| {
                    window.dispatch_event(event, cx);
                    window.refresh();
                })
                .expect("send the pointer event");
                cx.run_until_parked();
            }
            cx.advance_clock(Duration::from_secs(1));
        }
    }

    #[test]
    fn a_collapsed_source_header_keeps_its_whole_focus_ring() {
        let mut random = [0; 8];
        getrandom::getrandom(&mut random).unwrap();
        let temp =
            std::env::temp_dir().join(format!("mira-sources-{:x}", u64::from_ne_bytes(random)));
        let commit = "4e1c2f0".to_owned() + &"0".repeat(33);
        let receipt = format!(
            r#"{{"repository":1,"owner":"toommyliu","repo":"mira","path":"script-packages/dailies","branch":"main","commit":"{commit}","tree":"{commit}","files":{{}}}}"#
        );
        let farming = receipt.replace("script-packages/dailies", "script-packages/farming");
        let skua_receipt = format!(
            r#"{{"repository":2,"owner":"auqw","repo":"Scripts","path":"","branch":"Skua","commit":"{commit}","tree":"{commit}","files":{{}}}}"#
        );
        for (file, contents) in [
            ("scripts/hunt.ts", ""),
            ("scripts/bosses/dage.ts", ""),
            ("community/daily.ts", ""),
            ("backup/scripts/old-hunt.ts", ""),
            (
                "packages/toommyliu-mira-dailies/package.json",
                r#"{"name":"Daily quests","mira":{}}"#,
            ),
            ("packages/toommyliu-mira-dailies/scripts/spin.ts", ""),
            (
                "packages/toommyliu-mira-dailies/.mira-install.json",
                receipt.as_str(),
            ),
            (
                "packages/farming/package.json",
                r#"{"name":"Farming","version":"1.2.0","description":"Gold, XP and class point farms.","mira":{}}"#,
            ),
            ("packages/farming/.mira-install.json", farming.as_str()),
            ("packages/farming/scripts/hunt.ts", ""),
            ("packages/farming/scripts/merge/yulgar.ts", ""),
            (
                "packages/future/package.json",
                r#"{"name":"Future","mira":{"requires":"9.0.0"}}"#,
            ),
            ("skua/Scripts/.mira-install.json", skua_receipt.as_str()),
            (
                "skua/Scripts/scripts.json",
                r#"[{"name":"Free Daily Boost","description":"Claims the daily boost reward you pick.","tags":["daily","boost","free"],"path":"Dailies/FreeDailyBoost.cs"}]"#,
            ),
            ("skua/Scripts/Dailies/FreeDailyBoost.cs", ""),
        ] {
            let path = temp.join(file);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, contents).unwrap();
        }
        let size = gpui::size(px(WIDTH), px(HEIGHT));
        let build = |window: &mut Window, cx: &mut App| {
            crate::settings::init(temp.join("settings.json"), |_| {}, cx);
            crate::settings::collapse_sources(cx, |sources| *sources = Default::default());
            crate::settings::add_script_folder(temp.join("community"), cx);
            crate::settings::add_script_folder(temp.join("unplugged"), cx);
            crate::settings::add_script_folder(temp.join("backup/scripts"), cx);
            crate::packages::init(
                temp.join("packages"),
                temp.join("skua"),
                temp.join("github-token"),
                cx,
            );
            crate::packages::packages(cx).update(cx, |packages, _| {
                packages.mark(
                    temp.join("packages/toommyliu-mira-dailies"),
                    Status::Available(
                        crate::packages::Sha::parse(&("9a8b7c6".to_owned() + &"0".repeat(33)))
                            .unwrap(),
                    ),
                );
                packages.mark(temp.join("packages/farming"), Status::Current);
            });
            crate::script_inputs::init(temp.join("inputs.json"), cx);
            crate::shortcuts::apply(cx);
            cx.new(|cx| {
                let client = Client::empty_for_tests(&temp, cx);
                let mut scripts = ScriptsWindow::new(
                    client,
                    temp.join("scripts"),
                    temp.join("types"),
                    Target::Selected,
                    window,
                    cx,
                );
                scripts.shown = Some(ShownTab::fake(
                    "Alt 1",
                    crate::automation::settings::Automation::default(),
                ));
                scripts
            })
        };
        let select = |root: PathBuf| -> Interaction {
            Box::new(move |cx, window| {
                let page = Page::Library(Some(root.clone()));
                update_scripts(cx, window, move |scripts, cx| {
                    scripts.set_page(page.clone(), cx)
                });
            })
        };
        let all_current = || -> Interaction {
            let pick = select(temp.join("packages/farming"));
            let dailies = temp.join("packages/toommyliu-mira-dailies");
            Box::new(move |cx, window| {
                cx.update(|cx| {
                    crate::packages::packages(cx).update(cx, |packages, _| {
                        packages.mark(dailies.clone(), Status::Current)
                    })
                });
                pick(cx, window);
            })
        };
        let shots: [(&str, Interaction); 12] = [
            (
                "scripts-sources-collapsed",
                Box::new(|cx, window| {
                    cx.update(|cx| {
                        crate::settings::collapse_sources(cx, |sources| sources.folders = true)
                    });
                    update_scripts(cx, window, |_, cx| cx.notify())
                }),
            ),
            (
                "scripts-sources-packages-focused",
                Box::new({
                    let middle = 218;
                    let collapse = pointer(
                        gpui::point(px(40.0), px(middle as f32)),
                        Some(gpui::MouseButton::Left),
                    );
                    move |cx, window| {
                        cx.update(|cx| {
                            crate::settings::collapse_sources(cx, |sources| sources.folders = true)
                        });
                        update_scripts(cx, window, |_, cx| cx.notify());
                        collapse(cx, window);
                        assert!(
                            cx.update(|cx| crate::settings::collapsed_sources(cx).packages),
                            "the click collapses Packages"
                        );
                        for key in ["shift-tab", "tab"] {
                            cx.update_window(window, |_, window, cx| {
                                window.dispatch_keystroke(gpui::Keystroke::parse(key).unwrap(), cx);
                            })
                            .unwrap();
                            cx.run_until_parked();
                        }
                        let image = cx.capture_screenshot(window).unwrap();
                        let scale = image.width() / WIDTH as u32;
                        let middle = middle * scale;
                        let row: Vec<_> = (0..image.width())
                            .map(|x| *image.get_pixel(x, middle))
                            .collect();
                        let background = row[0];
                        let edge = row
                            .iter()
                            .position(|pixel| *pixel != background)
                            .expect("the focus ring around Packages");
                        let ring = row[edge + scale as usize];
                        let inside = edge
                            + row[edge..]
                                .iter()
                                .position(|pixel| *pixel == background)
                                .unwrap();
                        let gap = row[inside..]
                            .iter()
                            .position(|pixel| *pixel != background)
                            .unwrap();
                        assert!(
                            gap >= 3 * scale as usize,
                            "the focus ring touches the Packages label"
                        );
                        let column = edge as u32 + 30 * scale;
                        let stroke = |rows: std::ops::Range<u32>| {
                            rows.filter(|&y| *image.get_pixel(column, y) == ring)
                                .count()
                        };
                        let above = stroke(middle - 16 * scale..middle);
                        let below = stroke(middle..middle + 16 * scale);
                        assert!(above > 0, "the focus ring has no top edge");
                        assert_eq!(above, below, "the sidebar clips the focus ring");
                    }
                }),
            ),
            ("scripts-sources", Box::new(|_, _| {})),
            (
                "scripts-source-actions",
                Box::new({
                    let pick = select(temp.join("packages/toommyliu-mira-dailies"));
                    let open = pointer(
                        gpui::point(px(WIDTH - 24.0), px(62.0)),
                        Some(gpui::MouseButton::Left),
                    );
                    move |cx, window| {
                        pick(cx, window);
                        open(cx, window);
                    }
                }),
            ),
            (
                "scripts-source-problem",
                select(temp.join("packages/future")),
            ),
            ("scripts-source-package", all_current()),
            (
                "scripts-source-update",
                select(temp.join("packages/toommyliu-mira-dailies")),
            ),
            ("scripts-source-folder", select(temp.join("community"))),
            ("scripts-source-default", select(temp.join("scripts"))),
            ("scripts-source-skua", select(temp.join("skua/Scripts"))),
            (
                "scripts-source-default-actions",
                Box::new({
                    let pick = select(temp.join("scripts"));
                    let open = pointer(
                        gpui::point(px(WIDTH - 24.0), px(62.0)),
                        Some(gpui::MouseButton::Left),
                    );
                    move |cx, window| {
                        pick(cx, window);
                        open(cx, window);
                    }
                }),
            ),
            (
                "scripts-updates-card",
                Box::new(pointer(gpui::point(px(159.0), px(341.0)), None)),
            ),
        ];
        for (name, interact) in shots {
            for written in mira_ui::snapshot_with(name, size, build, interact) {
                assert!(written.exists(), "{} was not written", written.display());
            }
        }
        let smallest = gpui::size(px(MIN_WIDTH), px(MIN_HEIGHT));
        let shots: [(&str, Interaction); 4] = [
            (
                "scripts-skua-update-min",
                Box::new({
                    let skua = temp.join("skua/Scripts");
                    let pick = select(skua.clone());
                    move |cx, window| {
                        cx.update(|cx| {
                            let commit = packages::Sha::parse(&"c".repeat(40)).unwrap();
                            packages::packages(cx).update(cx, |p, _| {
                                p.mark(skua.clone(), Status::Available(commit));
                            });
                        });
                        pick(cx, window);
                    }
                }),
            ),
            ("scripts-sources-min", Box::new(|_, _| {})),
            ("scripts-source-package-min", all_current()),
            (
                "scripts-source-update-min",
                select(temp.join("packages/toommyliu-mira-dailies")),
            ),
        ];
        for (name, interact) in shots {
            for written in mira_ui::snapshot_with(name, smallest, build, interact) {
                assert!(written.exists(), "{} was not written", written.display());
            }
        }
        fs::remove_dir_all(temp).unwrap();
    }

    struct SkuaInputs(Entity<ScriptsWindow>, PathBuf);

    impl Render for SkuaInputs {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let theme = cx.theme().clone();
            let script = &self.1;
            let key = FormKey::Script(script.clone());
            let inputs = self.0.update(cx, |scripts, cx| {
                scripts.inputs(&theme, &key, script, SkuaDiscovery::Explicit, window, cx)
            });
            div()
                .size_full()
                .window_surface(&theme)
                .p(theme.space(4.0))
                .child(
                    v_flex()
                        .w(theme.layout.inspector)
                        .gap(theme.space(2.0))
                        .children(inputs),
                )
        }
    }

    #[test]
    fn snapshot_skua_inputs() {
        let mut random = [0; 8];
        getrandom::getrandom(&mut random).unwrap();
        let temp =
            std::env::temp_dir().join(format!("mira-skua-inputs-{:x}", u64::from_ne_bytes(random)));
        let field = |key: &str, group: Option<&str>, label: &str, kind: Kind| scripting::Field {
            key: key.into(),
            group: group.map(Into::into),
            label: label.into(),
            description: None,
            kind,
        };
        let definition = Definition::new(vec![
            field(
                "BoostReward",
                None,
                "Choose Your Daily Boost Reward",
                Kind::Select {
                    options: vec!["LowestQuantOwned".into(), "EXP".into(), "Gold".into()],
                    default: Some("LowestQuantOwned".into()),
                },
            ),
            field(
                "Generic:mode",
                Some("Generic"),
                "Mode",
                Kind::Select {
                    options: vec!["Farm".into(), "Buy".into()],
                    default: Some("Farm".into()),
                },
            ),
            field(
                "Select:Sword",
                Some("Select"),
                "Abyssal Sword",
                Kind::Boolean { default: true },
            ),
            field(
                "Select:Helm",
                Some("Select"),
                "Abyssal Helm",
                Kind::Boolean { default: false },
            ),
        ]);
        let size = gpui::size(px(372.0), px(360.0));
        let unread = "Object reference not set to an instance of an object. (at CoreBots.CheckInventory(String item, Int32 quant, Boolean toInv) in CoreBots.cs:line 938)";
        let scenes = [
            (
                "scripts-skua-inputs",
                Ok(scripting::SkuaDescribed::Inputs(Some(definition))),
            ),
            (
                "scripts-skua-unread",
                Ok(scripting::SkuaDescribed::Unread(unread.to_string())),
            ),
            (
                "scripts-skua-error",
                Err("The Skua runner is missing.".into()),
            ),
        ];
        for (name, described) in scenes {
            let temp = temp.clone();
            for written in mira_ui::snapshot(name, size, move |window, cx| {
                let temp = temp.clone();
                crate::settings::init(temp.join("settings.json"), |_| {}, cx);
                crate::script_inputs::init(temp.join("script-inputs.json"), cx);
                crate::packages::init(
                    temp.join("packages"),
                    temp.join("skua"),
                    temp.join("github-token"),
                    cx,
                );
                let script = temp.join("skua/Scripts/Dailies/FreeDailyBoost.cs");
                let scripts = cx.new(|cx| {
                    let client = Client::empty_for_tests(&temp, cx);
                    ScriptsWindow::new(
                        client,
                        temp.join("scripts"),
                        temp.join("types"),
                        Target::Selected,
                        window,
                        cx,
                    )
                });
                let shown = FormKey::Script(script.clone());
                let (read, unread) = inputs_form::skua_read(described.clone());
                scripts.update(cx, |scripts, cx| {
                    scripts.loaded(
                        shown,
                        FormSource::Unverified(SkuaDiscovery::Explicit),
                        read,
                        unread,
                        None,
                        cx,
                    )
                });
                cx.new(|_| SkuaInputs(scripts, script))
            }) {
                assert!(written.exists(), "{} was not written", written.display());
            }
        }
    }

    struct OptionsPanels {
        scripts: Entity<ScriptsWindow>,
        rooms: [Entity<Input>; 5],
        minutes: [[Entity<Input>; 2]; 5],
        options: [(Option<ScriptOptions>, bool); 5],
    }

    fn watching() -> ScriptOptions {
        ScriptOptions {
            rooms: Rooms::Private {
                room: PrivateRoom::parse("4242"),
            },
            stalled: Rule {
                action: Some(Action::Relogin),
                minutes: 20,
            },
            every: Rule {
                action: Some(Action::Restart),
                minutes: 1440,
            },
            ..ScriptOptions::default()
        }
    }

    impl Render for OptionsPanels {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let layout = cx.theme().layout;
            let this = self.scripts.downgrade();
            let panels = (0..self.options.len()).map(|at| {
                let (options, skua) = self.options[at];
                div()
                    .w(px(376.0))
                    .p(layout.space(3.0))
                    .rounded(px(8.0))
                    .border_1()
                    .border_color(cx.theme().border)
                    .bg(cx.theme().popover)
                    .child(options_panel(
                        this.clone(),
                        options,
                        self.rooms[at].clone(),
                        self.minutes[at].clone(),
                        skua,
                        cx,
                    ))
            });
            h_flex()
                .size_full()
                .items_start()
                .gap(layout.space(4.0))
                .p(layout.space(4.0))
                .window_surface(cx.theme())
                .children(panels)
        }
    }

    #[test]
    fn snapshot_options() {
        let mut random = [0; 8];
        getrandom::getrandom(&mut random).unwrap();
        let temp =
            std::env::temp_dir().join(format!("mira-options-{:x}", u64::from_ne_bytes(random)));
        let size = gpui::size(px(2008.0), px(540.0));
        for written in mira_ui::snapshot("scripts-options", size, move |window, cx| {
            let temp = temp.clone();
            crate::settings::init(temp.join("settings.json"), |_| {}, cx);
            crate::packages::init(
                temp.join("packages"),
                temp.join("skua"),
                temp.join("github-token"),
                cx,
            );
            let scripts = cx.new(|cx| {
                let client = Client::empty_for_tests(&temp, cx);
                ScriptsWindow::new(
                    client,
                    temp.join("scripts"),
                    temp.join("types"),
                    Target::Selected,
                    window,
                    cx,
                )
            });
            let pinned = ScriptOptions {
                rooms: Rooms::Private {
                    room: PrivateRoom::parse("4242"),
                },
                ..ScriptOptions::default()
            };
            let public = ScriptOptions {
                rooms: Rooms::Public,
                ..ScriptOptions::default()
            };
            let options = [
                (Some(pinned), false),
                (Some(public), false),
                (None, false),
                (Some(pinned), true),
                (Some(watching()), false),
            ];
            let rooms = [
                ("4242", false),
                ("", true),
                ("", true),
                ("4242", true),
                ("4242", false),
            ]
            .map(|(text, disabled)| {
                cx.new(|cx| {
                    let mut room = Input::new("Room", cx).placeholder("Random");
                    room.set_text(text, cx);
                    room.set_disabled(disabled, cx);
                    room
                })
            });
            let minutes = options.map(|(options, _)| {
                WatchdogRule::ALL.map(|rule| {
                    let saved = rule.saved(options.unwrap_or_default());
                    cx.new(|cx| {
                        let mut input = rule.minutes_input(cx);
                        input.set_text(saved.minutes.to_string(), cx);
                        input.set_disabled(options.is_none() || saved.action.is_none(), cx);
                        input
                    })
                })
            });
            cx.new(|_| OptionsPanels {
                scripts,
                rooms,
                minutes,
                options,
            })
        }) {
            assert!(written.exists(), "{} was not written", written.display());
        }
    }

    fn snapshot_window(
        name: &str,
        size: (f32, f32),
        tab: &'static str,
        files: &[(&str, &str)],
        setup: fn(&mut ScriptsWindow),
    ) {
        snapshot_window_with(name, size, tab, files, setup, |_, _| {});
    }

    fn snapshot_window_with(
        name: &str,
        size: (f32, f32),
        tab: &'static str,
        files: &[(&str, &str)],
        setup: fn(&mut ScriptsWindow),
        interact: impl Fn(&mut gpui::HeadlessAppContext, gpui::AnyWindowHandle),
    ) {
        let mut random = [0; 8];
        getrandom::getrandom(&mut random).unwrap();
        let temp =
            std::env::temp_dir().join(format!("mira-scripts-{:x}", u64::from_ne_bytes(random)));
        for (file, contents) in files {
            let path = temp.join(file);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, contents).unwrap();
        }
        let size = gpui::size(px(size.0), px(size.1));
        let build = |window: &mut Window, cx: &mut App| {
            crate::settings::init(temp.join("settings.json"), |_| {}, cx);
            crate::packages::init(
                temp.join("packages"),
                temp.join("skua"),
                temp.join("github-token"),
                cx,
            );
            crate::script_inputs::init(temp.join("inputs.json"), cx);
            cx.new(|cx| {
                let client = Client::empty_for_tests(&temp, cx);
                let mut scripts = ScriptsWindow::new(
                    client,
                    temp.join("scripts"),
                    temp.join("types"),
                    Target::Selected,
                    window,
                    cx,
                );
                scripts.shown = Some(ShownTab::fake(
                    tab,
                    crate::automation::settings::Automation::default(),
                ));
                setup(&mut scripts);
                scripts
            })
        };
        for written in mira_ui::snapshot_with(name, size, build, interact) {
            assert!(written.exists(), "{} was not written", written.display());
        }
    }

    #[test]
    fn the_script_selection_survives_a_visit_to_the_log() {
        snapshot_window_with(
            "scripts-selection-after-log",
            (WIDTH, HEIGHT),
            "Alt 1",
            &[
                ("scripts/dailies.ts", ""),
                (
                    "scripts/farm/hunt.ts",
                    r#"export const meta = { name: "Frogzard hunt" };"#,
                ),
                ("scripts/wheel.ts", ""),
            ],
            |_| {},
            |cx, window| {
                pointer(
                    gpui::point(px(320.0), px(118.0)),
                    Some(gpui::MouseButton::Left),
                )(cx, window);
                update_scripts(cx, window, |scripts, cx| {
                    assert_eq!(
                        scripts.target(cx).map(|entry| entry.path),
                        Some(scripts.folder.join("farm/hunt.ts"))
                    );
                });
                pointer(
                    gpui::point(px(60.0), px(158.0)),
                    Some(gpui::MouseButton::Left),
                )(cx, window);
                update_scripts(cx, window, |scripts, cx| {
                    assert_eq!(scripts.shown_page(cx), Page::Log);
                });
                pointer(
                    gpui::point(px(60.0), px(100.0)),
                    Some(gpui::MouseButton::Left),
                )(cx, window);
                update_scripts(cx, window, |scripts, cx| {
                    assert_eq!(scripts.shown_page(cx), Page::Library(None));
                    assert_eq!(
                        scripts.target(cx).map(|entry| entry.path),
                        Some(scripts.folder.join("farm/hunt.ts"))
                    );
                });
            },
        );
    }

    const STRESS: &[(&str, &str)] = &[
        (
            "scripts/legion/daily-quests-and-weekly-bosses/ultra-bosses-with-a-very-long-folder-name/legion-revenant-fealty-and-exalted-crown-farm-with-fallbacks.ts",
            r#"export const meta = { name: "Legion Revenant fealty and Exalted Crown farm with every fallback room", description: "Farms all three Legion Fealty quests in order, banks the rewards between runs, swaps to the fallback room when the first one is full, and stops when the Exalted Crown drops or the bank has no free slot left. Needs Legion Revenant unlocked and at least 50 free inventory slots before it starts." };
export const inputs = {
  target: { type: "string", label: "The monster or the comma separated list of monsters this script should hunt first", description: "Use the exact in-game names, separated by commas, in the order the script should try them. Names with apostrophes are fine.", required: true },
  kills: { type: "number", label: "How many kills before banking the drops", description: "A whole number from 1 to 100000.", integer: true, min: 1, max: 100000, default: 100000 },
  loot: { type: "boolean", label: "Pick up every drop including the ones nobody wants", description: "Turn this off if the inventory fills up before the run ends, which it will." },
  mode: { type: "select", label: "Mode", options: ["Farm the quest items only and skip everything else", "Quest", "Merge"], default: "Farm the quest items only and skip everything else" },
  buy: { type: "select", label: "Buy", options: ["Exalted Crown of the Undead Legion Champion", "Helm of the Eternal Void Highlord", "Cape", "Sword", "Shield", "Pet"], multiple: true, default: ["Exalted Crown of the Undead Legion Champion", "Helm of the Eternal Void Highlord", "Cape"] },
} as const;
export default function* () {}"#,
        ),
        (
            "scripts/Wwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwww.ts",
            "",
        ),
        ("scripts/a.ts", ""),
        (
            "packages/long/package.json",
            r#"{"name":"The Complete Legion Revenant And Void Highlord Farming Collection","version":"12.345.6789-beta.12","description":"Every farm the community has written for Legion Revenant, Void Highlord, Archmage and the seasonal events, kept up to date weekly by volunteers.","mira":{}}"#,
        ),
        ("packages/long/scripts/daily.ts", ""),
    ];

    #[test]
    fn snapshot_stress() {
        let select: fn(&mut ScriptsWindow) = |_| {};
        for (name, size) in [
            ("stress-scripts", (WIDTH, HEIGHT)),
            ("stress-scripts-min", (MIN_WIDTH, MIN_HEIGHT)),
        ] {
            snapshot_window(
                name,
                size,
                "Sepulchure farm alt with a long name",
                STRESS,
                select,
            );
        }
        for (name, size) in [
            ("stress-scripts-long", (WIDTH, 900.0)),
            ("stress-scripts-long-min", (MIN_WIDTH, MIN_HEIGHT)),
        ] {
            snapshot_window(name, size, "Alt 1", STRESS, |scripts| {
                scripts.pick(scripts.folder.join(
                    "legion/daily-quests-and-weekly-bosses/ultra-bosses-with-a-very-long-folder-name/legion-revenant-fealty-and-exalted-crown-farm-with-fallbacks.ts",
                ));
            });
        }
        snapshot_window_with(
            "stress-scripts-package-min",
            (MIN_WIDTH, MIN_HEIGHT),
            "Alt 1",
            STRESS,
            |_| {},
            |cx, window| {
                update_scripts(cx, window, |scripts, cx| {
                    let root = scripts.library.as_ref().and_then(|library| {
                        library
                            .sources
                            .iter()
                            .find(|source| source.root.ends_with("long"))
                            .map(|source| source.root.clone())
                    });
                    if let Some(root) = root {
                        scripts.set_page(Page::Library(Some(root)), cx);
                    }
                });
            },
        );
    }

    const NESTED: &[(&str, &str)] = &[
        ("scripts/hunt.ts", ""),
        ("scripts/bosses/dage.ts", ""),
        ("scripts/legion/daily-quests/ultras/temple.ts", ""),
        (
            "scripts/legion/daily-quests/ultras/void-highlord-farm.ts",
            r#"export const meta = { name: "Void Highlord farm" };"#,
        ),
        (
            "packages/community/package.json",
            r#"{"name":"Community","version":"1.4.0","mira":{}}"#,
        ),
        ("packages/community/scripts/daily.ts", ""),
        ("packages/community/scripts/bosses/nulgath.ts", ""),
    ];

    const INPUTS: &[(&str, &str)] = &[(
        "scripts/inputs.ts",
        include_str!("../../examples/inputs.ts"),
    )];

    #[test]
    fn snapshot_library() {
        for (name, size, tab) in [
            ("scripts-nested", (WIDTH, HEIGHT), "Alt 1"),
            ("scripts-nested-min", (MIN_WIDTH, MIN_HEIGHT), "Alt 1"),
            (
                "scripts-long-tab-min",
                (MIN_WIDTH, MIN_HEIGHT),
                "Sepulchure farm alt with a long name",
            ),
        ] {
            snapshot_window(name, size, tab, NESTED, |_| {});
        }
        snapshot_window_with(
            "scripts-search-min",
            (MIN_WIDTH, MIN_HEIGHT),
            "Alt 1",
            NESTED,
            |scripts| scripts.page = Page::Queue,
            |cx, window| {
                update_scripts(cx, window, |scripts, cx| {
                    scripts
                        .search
                        .update(cx, |search, cx| search.set_text("daily", cx))
                })
            },
        );
        snapshot_window(
            "scripts-filtered-min",
            (MIN_WIDTH, MIN_HEIGHT),
            "Alt 1",
            NESTED,
            |scripts| scripts.page = Page::Library(Some(scripts.packages.join("community"))),
        );
    }

    #[test]
    fn snapshot_toasts_in_the_pane() {
        use mira_ui::primitives::Toast;

        for (name, toast) in [
            (
                "scripts-toast-installing-min",
                Toast::new("Installing package…")
                    .loading()
                    .action("Cancel", |_, _| {}),
            ),
            (
                "scripts-toast-installed-min",
                Toast::new("Installed Dailies").tone(Tone::Success),
            ),
            (
                "scripts-toast-failed-min",
                Toast::new("Couldn't install package")
                    .body(
                        "Couldn't find o/missing. If it's private, add a GitHub token in Settings.",
                    )
                    .tone(Tone::Danger)
                    .action("Retry", |_, _| {}),
            ),
        ] {
            snapshot_window_with(
                name,
                (MIN_WIDTH, MIN_HEIGHT),
                "Alt 1",
                NESTED,
                |_| {},
                move |cx, window| {
                    update_scripts(cx, window, |scripts, cx| {
                        Toaster::push(&scripts.toasts, toast.clone(), cx);
                    })
                },
            );
        }
    }

    #[test]
    fn snapshot_preset_menu() {
        snapshot_window_with(
            "scripts-save-preset",
            (MIN_WIDTH, MIN_HEIGHT),
            "Alt 1",
            &[("scripts/hunt.ts", include_str!("../../examples/hunt.ts"))],
            |_| {},
            |cx, window| {
                pointer(
                    gpui::point(px(703.0), px(62.0)),
                    Some(gpui::MouseButton::Left),
                )(cx, window);
                cx.update_window(window, |_, window, cx| {
                    cx.write_to_clipboard(gpui::ClipboardItem::new_string("W".repeat(40)));
                    window.dispatch_keystroke(gpui::Keystroke::parse("cmd-v").unwrap(), cx);
                })
                .unwrap();
            },
        );
        for (name, long, label) in [
            ("scripts-presets", false, "Daily restock"),
            (
                "scripts-presets-long",
                true,
                "Weekly restock for daily quests",
            ),
            ("scripts-presets-wide", true, &"M".repeat(32)),
        ] {
            let mut source = include_str!("../../examples/farm.ts").to_owned();
            if long {
                source = source.replace(
                    "name: \"Farm\"",
                    "name: \"Farm every reagent for the ArchMage quest and replenish all daily crafting materials\"",
                );
            }
            snapshot_window_with(
                name,
                (MIN_WIDTH, MIN_HEIGHT),
                "Alt 1",
                &[("scripts/farm.ts", &source)],
                |_| {},
                move |cx, window| {
                    update_scripts(cx, window, |scripts, cx| {
                        let path = scripts.folder.join("farm.ts");
                        crate::script_inputs::edit(&path, cx, |i| {
                            if !i.presets.is_empty() {
                                return;
                            }
                            let values = |quantity: u32| {
                                serde_json::json!({
                                    "monster": "Skeleton Warrior",
                                    "item": "Bone Dust",
                                    "quantity": quantity
                                })
                                .as_object()
                                .unwrap()
                                .clone()
                            };
                            i.create(&"W".repeat(32), values(1000));
                            i.create(label, values(500));
                            i.current = values(750);
                        });
                        cx.notify();
                    });
                    if !long {
                        pointer(
                            gpui::point(px(663.0), px(62.0)),
                            Some(gpui::MouseButton::Left),
                        )(cx, window);
                        pointer(gpui::point(px(644.0), px(99.0)), None)(cx, window);
                    }
                },
            );
        }
    }

    #[test]
    fn snapshot_inputs_in_the_inspector() {
        for (name, size) in [
            ("scripts-inputs", (WIDTH, 760.0)),
            ("scripts-inputs-min", (MIN_WIDTH, MIN_HEIGHT)),
        ] {
            snapshot_window(name, size, "Alt 1", INPUTS, |_| {});
        }
        snapshot_window(
            "scripts-inputs-ready-min",
            (MIN_WIDTH, MIN_HEIGHT),
            "Alt 1",
            &[("scripts/hunt.ts", include_str!("../../examples/hunt.ts"))],
            |_| {},
        );
        snapshot_window(
            "scripts-no-inputs-min",
            (MIN_WIDTH, MIN_HEIGHT),
            "Alt 1",
            &[(
                "scripts/daily.ts",
                r#"export const meta = { name: "Daily", description: "Run daily" };"#,
            )],
            |_| {},
        );
    }

    #[test]
    fn inputs_scroll_under_a_pinned_heading() {
        let mut files = INPUTS.to_vec();
        files.extend([
            ("packages/alt/package.json", r#"{"name":"Alt","mira":{}}"#),
            ("packages/alt/scripts/other.ts", ""),
        ]);
        snapshot_window_with(
            "scripts-inputs-scrolled-min",
            (MIN_WIDTH, MIN_HEIGHT),
            "Alt 1",
            &files,
            |_| {},
            |cx, window| {
                update_scripts(cx, window, |scripts, cx| {
                    scripts
                        .library_navigation(cx)
                        .unwrap()
                        .detail
                        .set_offset(gpui::point(px(0.0), px(-120.0)));
                    cx.notify();
                });
                update_scripts(cx, window, |scripts, cx| {
                    scripts.set_page(Page::Library(Some(scripts.packages.join("alt"))), cx);
                });
                update_scripts(cx, window, |scripts, cx| {
                    assert_eq!(
                        scripts.library_navigation(cx).unwrap().detail.offset().y,
                        px(0.0)
                    );
                    scripts.set_page(Page::Library(None), cx);
                });
                update_scripts(cx, window, |scripts, cx| {
                    assert_eq!(
                        scripts.library_navigation(cx).unwrap().detail.offset().y,
                        px(-120.0)
                    );
                });
            },
        );
    }

    const SKUA_RECEIPT: &str = r#"{"repository":42,"owner":"auqw","repo":"Scripts","path":"","branch":"Skua","commit":"1111111111111111111111111111111111111111","tree":"2222222222222222222222222222222222222222","files":{"CoreBots.cs":"a","scripts.json":"b","Dailies/FreeDailyBoost.cs":"c","s39.cs":"d","s38.cs":"e"}}"#;

    const SKUA: &[(&str, &str)] = &[
        ("skua/Scripts/.mira-install.json", RECEIPT),
        (
            "skua/Scripts/scripts.json",
            r#"[{"name":"Free Daily Boost","description":"Claims the daily boost reward you pick.","tags":["daily"],"path":"Dailies/FreeDailyBoost.cs"}]"#,
        ),
        ("skua/Scripts/CoreBots.cs", ""),
        ("skua/Scripts/Dailies/FreeDailyBoost.cs", ""),
    ];

    fn skua_field(path: &Path, name: &str, kind: Kind) -> Arc<SkuaOptions> {
        let described =
            scripting::SkuaDescribed::Inputs(Some(Definition::new(vec![scripting::Field {
                key: name.into(),
                group: None,
                label: name.into(),
                description: None,
                kind,
            }])));
        Arc::new(SkuaOptions {
            entry: path.to_owned(),
            root: SkuaRoot::locate(
                path,
                &path
                    .parent()
                    .unwrap()
                    .parent()
                    .unwrap()
                    .join("skua/Scripts"),
            ),
            described,
            sources: scripting::SkuaSources::single(path),
        })
    }

    fn count_options(path: &Path) -> Arc<SkuaOptions> {
        skua_field(
            path,
            "Count",
            Kind::Number {
                integer: true,
                min: None,
                max: None,
                default: Some(1.0),
            },
        )
    }

    fn unread_options(path: &Path) -> Arc<SkuaOptions> {
        let mut options = count_options(path);
        Arc::get_mut(&mut options).unwrap().described = scripting::SkuaDescribed::Unread(
            "Inventory unavailable while checking the daily boost reward.".into(),
        );
        options
    }

    #[test]
    fn snapshot_skua_preset_and_unfinished_inputs() {
        for name in ["scripts-skua-preset", "scripts-skua-unfinished"] {
            snapshot_window_with(
                name,
                (MIN_WIDTH, MIN_HEIGHT),
                "Alt 1",
                SKUA,
                |scripts| {
                    scripts.page = Page::Library(Some(scripts.skua.clone()));
                    let path = scripts.skua.join("Dailies/FreeDailyBoost.cs");
                    scripts
                        .skua_options
                        .insert(path.clone(), count_options(&path));
                },
                move |cx, window| {
                    update_scripts(cx, window, |scripts, cx| {
                        let path = scripts.skua.join("Dailies/FreeDailyBoost.cs");
                        script_inputs::edit(&path, cx, |inputs| {
                            if inputs.presets.is_empty() {
                                inputs.create(
                                    "Daily restock",
                                    [("Count".into(), 7.into())].into_iter().collect(),
                                );
                            }
                        });
                    });
                    if name == "scripts-skua-unfinished" {
                        update_scripts(cx, window, |scripts, cx| {
                            let path = scripts.skua.join("Dailies/FreeDailyBoost.cs");
                            scripts
                                .inputs_form(&FormKey::Script(path.clone()))
                                .unwrap()
                                .update(cx, |form, cx| {
                                    form.set_draft(0, Draft::Text("".into()), cx)
                                });
                            fs::write(path, "// changed").unwrap();
                            scripts.rescan(cx);
                        });
                    }
                },
            );
        }
    }

    #[test]
    fn snapshot_skua_input_recovery() {
        snapshot_window(
            "scripts-skua-retry",
            (MIN_WIDTH, MIN_HEIGHT),
            "Alt 1",
            SKUA,
            |scripts| {
                scripts.page = Page::Library(Some(scripts.skua.clone()));
                let path = scripts.skua.join("Dailies/FreeDailyBoost.cs");
                scripts
                    .skua_options
                    .insert(path.clone(), unread_options(&path));
            },
        );
        let mut files = SKUA.to_vec();
        files.push(("inputs.json", "{"));
        for (name, size) in [
            ("scripts-skua-store", (MIN_WIDTH, MIN_HEIGHT)),
            ("scripts-skua-store-full", (WIDTH, HEIGHT)),
        ] {
            snapshot_window(name, size, "Alt 1", &files, |scripts| {
                scripts.page = Page::Library(Some(scripts.skua.clone()))
            });
        }
        for (name, unread) in [
            ("scripts-skua-queue-recovery", false),
            ("scripts-skua-queue-unread", true),
        ] {
            snapshot_window_with(
                name,
                (MIN_WIDTH, MIN_HEIGHT),
                "Alt 1",
                SKUA,
                |_| {},
                move |cx, window| {
                    cx.update_window(window, |root, window, cx| {
                        let scripts = root.downcast::<ScriptsWindow>().unwrap();
                        let client = scripts.read(cx).client.clone();
                        let tab = cx.new(|cx| RuffleView::detached(window, cx));
                        client.update(cx, |client, cx| client.hold(tab, window, cx));
                        scripts.update(cx, |scripts, cx| {
                            scripts.show(cx);
                            let path = scripts.skua.join("Dailies/FreeDailyBoost.cs");
                            scripts.skua_options.insert(
                                path.clone(),
                                if unread {
                                    unread_options(&path)
                                } else {
                                    count_options(&path)
                                },
                            );
                            scripts.edit_queue(cx, |queue| {
                                let id = queue.add(path, Values::new());
                                queue.set_values(id, None);
                            });
                            scripts.set_page(Page::Queue, cx);
                        });
                    })
                    .unwrap();
                    cx.run_until_parked();
                },
            );
        }
    }

    #[test]
    fn snapshot_skua_library() {
        let mut installed = SKUA.to_vec();
        installed[0].1 = SKUA_RECEIPT;
        snapshot_window(
            "scripts-skua-loading",
            (MIN_WIDTH, MIN_HEIGHT),
            "Alt 1",
            &installed,
            |scripts| scripts.page = Page::Library(Some(scripts.skua.clone())),
        );
        snapshot_window(
            "scripts-skua-library",
            (MIN_WIDTH, MIN_HEIGHT),
            "Alt 1",
            SKUA,
            |scripts| scripts.page = Page::Library(Some(scripts.skua.clone())),
        );
    }

    #[test]
    fn snapshot_core_bots() {
        use super::super::core_bots::Wardrobe;
        use crate::core_bots::Gear;
        for (name, size) in [
            ("scripts-core-bots", (WIDTH, HEIGHT)),
            ("scripts-core-bots-min", (MIN_WIDTH, MIN_HEIGHT)),
            ("scripts-core-bots-tall", (WIDTH, 2400.0)),
        ] {
            snapshot_window_with(
                name,
                size,
                "Alt 1",
                SKUA,
                |scripts| scripts.page = Page::CoreBots,
                |cx, window| {
                    cx.update_window(window, |root, _, cx| {
                        let scripts = root.downcast::<ScriptsWindow>().unwrap();
                        let page = scripts.read(cx).core_bots.clone();
                        page.update(cx, |page, cx| {
                            page.fake(
                                "hero",
                                "PrivateRooms: True\nPrivateRoomNr: 4242\nSoloClassSelect: Legion Revenant\nSoloModeSelect: Solo\nFarmClassSelect: Lich\nFarmEquipCheck: False\nHelm1Select: Hollowborn Reaper's Hood\nWeapon1Select: Necrotic Sword of Doom\nAntiLag: False\n",
                                Some(Wardrobe::fake(
                                    &["ArchPaladin", "Legion Revenant", "Lich"],
                                    &[
                                        (Gear::Helm, &["Hollowborn Reaper's Hood"]),
                                        (Gear::Weapon, &["Necrotic Sword of Doom"]),
                                    ],
                                )),
                                [
                                    ("Legion Revenant".to_owned(), vec!["Base", "Solo", "Farm"]),
                                    ("Lich".to_owned(), vec!["Base"]),
                                ]
                                .into_iter()
                                .collect(),
                                cx,
                            )
                        });
                    })
                    .unwrap();
                    cx.run_until_parked();
                },
            );
        }
    }

    #[test]
    fn snapshot_inputs_scrolled_to_the_end() {
        snapshot_window_with(
            "scripts-inputs-end-min",
            (MIN_WIDTH, MIN_HEIGHT),
            "Alt 1",
            INPUTS,
            |_| {},
            |cx, window| {
                update_scripts(cx, window, |scripts, cx| {
                    let end = scripts
                        .library_navigation(cx)
                        .unwrap()
                        .detail
                        .max_offset()
                        .y;
                    scripts
                        .library_navigation(cx)
                        .unwrap()
                        .detail
                        .set_offset(gpui::point(px(0.0), -end));
                    cx.notify();
                });
            },
        );
    }

    #[test]
    fn snapshot_options_open_from_the_sidebar() {
        let pages: [(&str, fn(&mut ScriptsWindow)); 3] = [
            ("scripts-options-open-min", |_| {}),
            ("scripts-options-open-queue-min", |scripts| {
                scripts.page = Page::Queue
            }),
            ("scripts-options-open-log-min", |scripts| {
                scripts.page = Page::Log
            }),
        ];
        for (name, setup) in pages {
            snapshot_window_with(
                name,
                (MIN_WIDTH, MIN_HEIGHT),
                "Alt 1",
                NESTED,
                setup,
                open_options,
            );
        }
    }

    fn open_options(cx: &mut gpui::HeadlessAppContext, window: gpui::AnyWindowHandle) {
        let position = gpui::point(px(100.0), px(MIN_HEIGHT - 50.0));
        for event in [
            gpui::PlatformInput::MouseDown(gpui::MouseDownEvent {
                position,
                button: gpui::MouseButton::Left,
                click_count: 1,
                first_mouse: false,
                modifiers: Default::default(),
            }),
            gpui::PlatformInput::MouseUp(gpui::MouseUpEvent {
                position,
                button: gpui::MouseButton::Left,
                click_count: 1,
                modifiers: Default::default(),
            }),
        ] {
            cx.update_window(window, |_, window, cx| {
                window.dispatch_event(event, cx);
            })
            .expect("click Options");
            cx.run_until_parked();
        }
    }

    fn fill_log(log: &mut ScriptLog, cx: &mut Context<ScriptLog>) {
        use super::super::script_log::Event;
        use crate::scripting::{Level, Limit};
        let sink = log.sink();
        fn ended(outcome: Outcome) -> Event {
            Event::Ended {
                outcome,
                took: Duration::from_secs(192),
            }
        }
        log.run(
            "Hunt".into(),
            Event::Started {
                place: Some((1, 2)),
            },
            cx,
        );
        sink.push(Level::Info, "hunting Frogzard (#3) in Enter");
        sink.push(Level::Info, "killed 1/5");
        for _ in 0..14 {
            sink.push(
                Level::Info,
                "no live Frogzard in the map, waiting for a respawn",
            );
        }
        sink.push(Level::Info, "hunting Frogzard (#2) in Enter");
        sink.push(
            Level::Debug,
            r#"target {"monMapId":2,"name":"Frogzard","cell":"Enter","hp":1250,"maxHp":1250,"state":"alive"}"#,
        );
        sink.push(Level::Info, "killed 2/5");
        sink.push(
            Level::Warn,
            "A subscription fell behind and dropped what it was holding.",
        );
        for kill in 3..=5 {
            sink.push(Level::Info, &format!("killed {kill}/5"));
        }
        log.run("Hunt".into(), ended(Outcome::Completed), cx);
        log.run(
            "Daily quests".into(),
            Event::Started {
                place: Some((2, 2)),
            },
            cx,
        );
        sink.push(Level::Info, "accepting Bounty Hunter's Drone Parts");
        log.run("Daily quests".into(), Event::Interrupted, cx);
        log.run(
            "Daily quests".into(),
            Event::Started {
                place: Some((2, 2)),
            },
            cx,
        );
        sink.push(Level::Info, "accepting Bounty Hunter's Drone Parts");
        log.run(
            "Daily quests".into(),
            ended(Outcome::Failed {
                message:
                    "Couldn't find Ultra Avatar Tyndarius in r4 of ultratyndarius after 30 seconds."
                        .into(),
                stack: Some("    at hunt (daily.ts:42:11)\n    at default (daily.ts:88:5)".into()),
            }),
            cx,
        );
        log.run("Farm".into(), Event::Started { place: None }, cx);
        sink.push(
            Level::Error,
            "Error: no quest 9999\n    at accept (farm.ts:12:3)",
        );
        log.run("Farm".into(), ended(Outcome::Killed(Limit::Turn)), cx);
    }

    fn show_log(
        fill: fn(&mut ScriptLog, &mut Context<ScriptLog>),
    ) -> impl Fn(&mut gpui::HeadlessAppContext, gpui::AnyWindowHandle) {
        move |cx, window| {
            cx.update_window(window, |root, _, cx| {
                let scripts = root.downcast::<ScriptsWindow>().unwrap();
                let log = cx.new(|cx| {
                    let mut log = ScriptLog::new(cx);
                    fill(&mut log, cx);
                    log
                });
                scripts.update(cx, |scripts, cx| {
                    scripts.page = Page::Log;
                    scripts.log.update(cx, |page, cx| page.show(Some(log), cx));
                });
            })
            .unwrap();
            cx.run_until_parked();
        }
    }

    fn pointer_at(
        cx: &mut gpui::HeadlessAppContext,
        window: gpui::AnyWindowHandle,
        events: Vec<gpui::PlatformInput>,
    ) {
        for event in events {
            cx.update_window(window, |_, window, cx| {
                window.dispatch_event(event, cx);
            })
            .unwrap();
            cx.run_until_parked();
        }
    }

    fn click(x: f32, y: f32, shift: bool) -> Vec<gpui::PlatformInput> {
        let position = gpui::point(px(x), px(y));
        let modifiers = gpui::Modifiers {
            shift,
            ..Default::default()
        };
        vec![
            gpui::PlatformInput::MouseDown(gpui::MouseDownEvent {
                position,
                button: gpui::MouseButton::Left,
                click_count: 1,
                first_mouse: false,
                modifiers,
            }),
            gpui::PlatformInput::MouseUp(gpui::MouseUpEvent {
                position,
                button: gpui::MouseButton::Left,
                click_count: 1,
                modifiers,
            }),
        ]
    }

    #[test]
    fn snapshot_log_scrolled_back() {
        let show = show_log(fill_log);
        snapshot_window_with(
            "scripts-log-scrolled-back",
            (WIDTH, HEIGHT),
            "Alt 1",
            NESTED,
            |_| {},
            move |cx, window| {
                show(cx, window);
                let scroll = gpui::PlatformInput::Scroll(gpui::ScrollEvent {
                    position: gpui::point(px(500.0), px(300.0)),
                    delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.0), px(118.0))),
                    ..Default::default()
                });
                pointer_at(cx, window, vec![scroll]);
                pointer_at(cx, window, click(500.0, 150.0, false));
                pointer_at(cx, window, click(500.0, 190.0, true));
            },
        );
    }

    fn fill_midnight(log: &mut ScriptLog, after: u32, cx: &mut Context<ScriptLog>) {
        use crate::scripting::Level;
        use chrono::TimeZone as _;
        let at = |day, hour, minute, second| {
            chrono::Local
                .with_ymd_and_hms(2026, 11, day, hour, minute, second)
                .unwrap()
        };
        for (second, kill) in [(31, 37), (38, 38), (44, 39), (52, 40), (58, 41)] {
            log.record(
                at(23, 23, 59, second),
                Level::Info,
                &format!("killed {kill}/50"),
                cx,
            );
        }
        log.record(
            at(24, 0, 0, 1),
            Level::Warn,
            "low on potions after 41 kills",
            cx,
        );
        for step in 0..after {
            let seconds = 4 + step * 7;
            log.record(
                at(24, 0, seconds / 60, seconds % 60),
                Level::Info,
                &format!("hunting Frogzard (#{}) in Enter", step % 4 + 1),
                cx,
            );
        }
    }

    #[test]
    fn snapshot_log_across_midnight() {
        let few: fn(&mut ScriptLog, &mut Context<ScriptLog>) = |log, cx| fill_midnight(log, 4, cx);
        let many: fn(&mut ScriptLog, &mut Context<ScriptLog>) =
            |log, cx| fill_midnight(log, 40, cx);
        for (name, fill) in [
            ("scripts-log-midnight", few),
            ("scripts-log-midnight-pinned", many),
        ] {
            snapshot_window_with(
                name,
                (MIN_WIDTH, MIN_HEIGHT),
                "Alt 1",
                NESTED,
                |_| {},
                show_log(fill),
            );
        }
    }

    #[test]
    fn snapshot_log() {
        for (name, size) in [
            ("scripts-log", (WIDTH, HEIGHT)),
            ("scripts-log-min", (MIN_WIDTH, MIN_HEIGHT)),
        ] {
            snapshot_window_with(name, size, "Alt 1", NESTED, |_| {}, show_log(fill_log));
        }
    }

    #[test]
    fn snapshot_empty_pages() {
        let pages: [(&str, &[(&str, &str)], fn(&mut ScriptsWindow)); 3] = [
            ("scripts-empty-min", &[], |_| {}),
            ("scripts-queue-min", NESTED, |scripts| {
                scripts.page = Page::Queue
            }),
            ("scripts-log-no-tab-min", NESTED, |scripts| {
                scripts.page = Page::Log
            }),
        ];
        for (name, files, setup) in pages {
            snapshot_window(name, (MIN_WIDTH, MIN_HEIGHT), "Alt 1", files, setup);
        }
    }

    const LONG_ERROR: &str = "Couldn't find Ultra Avatar Tyndarius in r4 of ultratyndarius after 30 seconds. Check that the cell matches the map and that the monster spawns while you're in the room.
Cells visited: Enter, r1, r2, r3, r4.";

    struct Headers {
        client: Entity<Client>,
        shown: ShownTab,
        statuses: Vec<(String, Activity, bool)>,
    }

    impl Render for Headers {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let theme = cx.theme().clone();
            v_flex()
                .size_full()
                .window_surface(&theme)
                .children(self.statuses.iter().map(|(text, activity, stoppable)| {
                    let failure = text.strip_prefix("hunt failed: ").map(|message| Failure {
                        title: "hunt failed".into(),
                        script: "~/Mira/scripts/hunt.ts".into(),
                        message: message.to_owned().into(),
                    });
                    shown_tab::header(
                        "Scripts",
                        &self.client,
                        Some(&self.shown),
                        Target::Selected,
                        |_, _, _| {},
                        window,
                        cx,
                    )
                    .child(run_status(
                        RunStatus {
                            text: text.clone().into(),
                            activity: *activity,
                            message: matches!(activity, Activity::Running)
                                .then(|| "18/50 Bone Dust".into()),
                            stop: stoppable.then_some("hunt".into()),
                            failure,
                        },
                        |_, _, _| {},
                        |_, _| {},
                        &theme,
                    ))
                }))
        }
    }

    fn snapshot_headers(
        name: &str,
        height: f32,
        statuses: Vec<(String, Activity, bool)>,
        interact: impl Fn(&mut gpui::HeadlessAppContext, gpui::AnyWindowHandle),
    ) {
        let mut random = [0; 8];
        getrandom::getrandom(&mut random).unwrap();
        let temp =
            std::env::temp_dir().join(format!("mira-headers-{:x}", u64::from_ne_bytes(random)));
        let size = gpui::size(px(MIN_WIDTH), px(height));
        let build = |_: &mut Window, cx: &mut App| {
            crate::settings::init(temp.join("settings.json"), |_| {}, cx);
            cx.new(|cx| Headers {
                client: Client::empty_for_tests(&temp, cx),
                shown: ShownTab::fake("Alt 1", crate::automation::settings::Automation::default()),
                statuses: statuses.clone(),
            })
        };
        for written in mira_ui::snapshot_with(name, size, build, interact) {
            assert!(written.exists(), "{} was not written", written.display());
        }
    }

    #[test]
    fn snapshot_run_status_in_the_header() {
        let statuses = [
            ("Running hunt".to_owned(), Activity::Running, true),
            (
                "hunt is waiting for you".to_owned(),
                Activity::NeedsYou,
                true,
            ),
            ("Stopping hunt".to_owned(), Activity::Waiting, false),
            ("hunt stopped".to_owned(), Activity::Stopped, false),
            (
                "hunt failed: Bank is full".to_owned(),
                Activity::Failed,
                false,
            ),
            (
                format!("hunt failed: {LONG_ERROR}"),
                Activity::Failed,
                false,
            ),
            (
                "Running void-highlord-farm-with-a-very-long-script-name".to_owned(),
                Activity::Running,
                true,
            ),
        ];
        snapshot_headers(
            "scripts-run-status",
            statuses.len() as f32 * 38.0,
            statuses.into(),
            |_, _| {},
        );
        snapshot_headers(
            "scripts-run-status-failure",
            320.0,
            vec![(
                format!("hunt failed: {LONG_ERROR}"),
                Activity::Failed,
                false,
            )],
            pointer(gpui::point(px(MIN_WIDTH - 200.0), px(19.0)), None),
        );
    }

    struct QueuePage {
        scripts: Entity<ScriptsWindow>,
        entries: Vec<queue::Entry>,
        navigation: QueueNavigation,
    }

    impl Render for QueuePage {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let theme = cx.theme().clone();
            let width = window.viewport_size().width - theme.layout.inspector;
            let entries = self.entries.clone();
            let (list, detail) = self.scripts.update(cx, |scripts, cx| {
                for entry in &entries {
                    scripts.load_form(Load::Queued(entry), cx);
                }
                (
                    scripts.queue_list(&theme, &entries, &self.navigation, width, window, cx),
                    scripts.queued_detail(
                        &theme,
                        &entries,
                        self.navigation.index(&entries),
                        window,
                        cx,
                    ),
                )
            });
            h_flex()
                .size_full()
                .items_stretch()
                .window_surface(&theme)
                .child(v_flex().flex_1().min_w_0().child(list))
                .child(
                    theme
                        .inspector_pane()
                        .p(theme.space(4.0))
                        .children(detail.map(|Detail { heading, body, .. }| {
                            v_flex()
                                .gap(theme.space(4.0))
                                .child(heading)
                                .child(v_flex().gap(theme.space(2.0)).children(body))
                        })),
                )
        }
    }

    #[test]
    fn queue_selection_follows_the_entry_and_moves_to_its_neighbor_on_removal() {
        let waiting = |script: &str| queue::Entry {
            frozen: false,
            id: EntryId::next(),
            script: script.into(),
            values: Some(Values::new()),
            state: queue::State::Waiting,
        };
        let mut queue = ["first.ts", "picked.ts", "last.ts"].map(waiting).to_vec();
        let (picked, last) = (queue[1].id, queue[2].id);
        let mut navigation = QueueNavigation::default();
        navigation.pick(Some(1), &queue);
        let selected = |navigation: &QueueNavigation, queue: &[queue::Entry]| {
            navigation.index(queue).map(|index| queue[index].id)
        };

        queue.rotate_left(1);
        assert_eq!(selected(&navigation, &queue), Some(picked));
        navigation.pick(navigation.index(&queue), &queue);
        queue.retain(|entry| entry.id != picked);
        assert_eq!(selected(&navigation, &queue), Some(last));

        let mut queue = ["a.ts", "b.ts", "c.ts", "d.ts"].map(waiting).to_vec();
        let previous: Vec<_> = queue.iter().map(|entry| entry.id).collect();
        navigation.pick(Some(1), &queue);
        queue.drain(..2);
        navigation.after_removal(&previous, 1, &queue);
        assert_eq!(selected(&navigation, &queue), Some(previous[2]));
    }

    #[test]
    fn snapshot_queue() {
        let mut random = [0; 8];
        getrandom::getrandom(&mut random).unwrap();
        let temp =
            std::env::temp_dir().join(format!("mira-queue-{:x}", u64::from_ne_bytes(random)));
        let scripts = [
            ("scripts/hunt.ts", include_str!("../../examples/hunt.ts")),
            ("scripts/legion/daily-quests/ultras/temple.ts", ""),
            ("packages/community/scripts/daily.ts", ""),
            (
                "scripts/hunt-copy/hunt.ts",
                include_str!("../../examples/hunt.ts"),
            ),
        ];
        let states = [
            queue::State::Ended {
                outcome: Outcome::Completed,
                took: Duration::from_secs(150),
            },
            queue::State::Underway(ScriptPhase::Running),
            queue::State::Waiting,
            queue::State::Waiting,
        ];
        let mut entries = Vec::new();
        for ((file, contents), state) in scripts.into_iter().zip(states) {
            let path = temp.join(file);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, contents).unwrap();
            entries.push(queue::Entry {
                frozen: false,
                id: EntryId::next(),
                script: path,
                values: Some(Values::new()),
                state,
            });
        }
        for (name, width, height, held) in [
            ("scripts-queue", WIDTH - 208.0, HEIGHT - 78.0, false),
            (
                "scripts-queue-no-inputs",
                MIN_WIDTH - 208.0,
                MIN_HEIGHT - 78.0,
                false,
            ),
            (
                "scripts-queue-skua-waiting-defaults",
                MIN_WIDTH - 208.0,
                MIN_HEIGHT - 78.0,
                false,
            ),
            (
                "scripts-queue-narrow",
                MIN_WIDTH - 208.0,
                MIN_HEIGHT - 78.0,
                false,
            ),
            ("scripts-queue-held", WIDTH - 208.0, HEIGHT - 78.0, true),
            (
                "scripts-queue-skua",
                MIN_WIDTH - 208.0,
                MIN_HEIGHT - 78.0,
                false,
            ),
            (
                "scripts-queue-skua-running",
                MIN_WIDTH - 208.0,
                MIN_HEIGHT - 78.0,
                false,
            ),
            (
                "scripts-queue-skua-finished",
                MIN_WIDTH - 208.0,
                MIN_HEIGHT - 78.0,
                false,
            ),
            (
                "scripts-queue-skua-defaults",
                MIN_WIDTH - 208.0,
                MIN_HEIGHT - 78.0,
                false,
            ),
        ] {
            let mut entries = entries.clone();
            let skua = name.starts_with("scripts-queue-skua");
            let selected = match name {
                "scripts-queue-skua-running" | "scripts-queue-no-inputs" => 1,
                "scripts-queue-skua-finished" | "scripts-queue-skua-defaults" => 0,
                _ => 2,
            };
            if skua {
                entries[selected].script = temp.join("skua/Scripts/Dailies/FreeDailyBoost.cs");
                entries[selected].values = Some(
                    serde_json::from_value(serde_json::json!({
                        "Count": 7, "BoostReward": "Gold", "Collect": true
                    }))
                    .unwrap(),
                );
            }
            if held {
                entries[1].state = queue::State::Underway(ScriptPhase::Held);
            }
            if name.ends_with("-defaults") {
                entries[selected].values = Some(Values::new());
            }
            let size = gpui::size(px(width), px(height));
            for written in mira_ui::snapshot(name, size, |window, cx| {
                crate::settings::init(temp.join("settings.json"), |_| {}, cx);
                crate::packages::init(
                    temp.join("packages"),
                    temp.join("skua"),
                    temp.join("github-token"),
                    cx,
                );
                crate::script_inputs::init(temp.join("inputs.json"), cx);
                let scripts = cx.new(|cx| {
                    let client = Client::empty_for_tests(&temp, cx);
                    ScriptsWindow::new(
                        client,
                        temp.join("scripts"),
                        temp.join("types"),
                        Target::Selected,
                        window,
                        cx,
                    )
                });
                if skua {
                    scripts.update(cx, |scripts, _| {
                        scripts.shown = Some(ShownTab::fake("Alt 1", Default::default()));
                        if !entries[selected].waiting() {
                            let script = &entries[selected].script;
                            scripts.skua_options.insert(
                                script.clone(),
                                skua_field(script, "Items", Kind::Boolean { default: true }),
                            );
                        }
                    });
                }
                let entries = entries.clone();
                let mut navigation = QueueNavigation::default();
                navigation.pick(Some(selected), &entries);
                cx.new(|_| QueuePage {
                    scripts,
                    entries,
                    navigation,
                })
            }) {
                assert!(written.exists(), "{} was not written", written.display());
            }
        }
    }

    #[gpui::test]
    fn a_package_appearing_above_the_selection_keeps_it(cx: &mut gpui::TestAppContext) {
        let mut random = [0; 8];
        getrandom::getrandom(&mut random).unwrap();
        let temp =
            std::env::temp_dir().join(format!("mira-rescan-{:x}", u64::from_ne_bytes(random)));
        let write = |file: &str, contents: &str| {
            let path = temp.join(file);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, contents).unwrap();
        };
        write("scripts/hunt.ts", "");
        write("packages/zeta/package.json", r#"{"name":"Zeta","mira":{}}"#);
        write(
            "packages/zeta/scripts/earlier.ts",
            r#"export const meta = { name: "Rotation earlier" };"#,
        );
        write(
            "packages/zeta/scripts/spin.ts",
            r#"export const meta = { name: "Rotation spin" };"#,
        );
        write(
            "packages/zeta/scripts/weekly.ts",
            r#"export const meta = { name: "Rotation weekly" };"#,
        );
        write(
            "packages/zeta/scripts/zen.ts",
            r#"export const meta = { name: "Rotation zen" };"#,
        );
        cx.update(mira_ui::init);
        let (scripts, cx) = cx.add_window_view(|window, cx| {
            crate::settings::init(temp.join("settings.json"), |_| {}, cx);
            crate::packages::init(
                temp.join("packages"),
                temp.join("skua"),
                temp.join("github-token"),
                cx,
            );
            crate::script_inputs::init(temp.join("inputs.json"), cx);
            let client = Client::empty_for_tests(&temp, cx);
            ScriptsWindow::new(
                client,
                temp.join("scripts"),
                temp.join("types"),
                Target::Selected,
                window,
                cx,
            )
        });
        cx.run_until_parked();
        let spin = temp.join("packages/zeta/scripts/spin.ts");
        scripts.update(cx, |scripts, cx| {
            scripts.pick(spin.clone());
            cx.notify();
        });
        scripts.update(cx, |scripts, cx| {
            scripts.set_page(Page::Log, cx);
            scripts.set_page(Page::Library(None), cx);
        });
        scripts.read_with(cx, |scripts, cx| {
            assert_eq!(
                scripts.target(cx).map(|entry| entry.path),
                Some(spin.clone())
            );
        });
        let search = scripts.read_with(cx, |scripts, _| scripts.search.clone());
        search.update(cx, |search, cx| search.set_text("hunt", cx));
        scripts.read_with(cx, |scripts, cx| {
            assert_eq!(
                scripts.target(cx).map(|entry| entry.path),
                Some(temp.join("scripts/hunt.ts"))
            );
        });
        search.update(cx, |search, cx| search.set_text("", cx));
        scripts.read_with(cx, |scripts, cx| {
            assert_eq!(
                scripts.target(cx).map(|entry| entry.path),
                Some(spin.clone())
            );
        });

        write(
            "packages/alpha/package.json",
            r#"{"name":"Alpha","mira":{}}"#,
        );
        write("packages/alpha/scripts/daily.ts", "");
        let dialogs = scripts.read_with(cx, |scripts, _| scripts.package_dialogs.clone());
        dialogs.update(cx, |_, cx| cx.emit(PackageEvent::Changed));
        cx.run_until_parked();
        let daily = temp.join("packages/alpha/scripts/daily.ts");
        scripts.read_with(cx, |scripts, cx| {
            assert!(
                scripts
                    .rows(cx)
                    .iter()
                    .any(|row| matches!(row, Row::Script(entry) if entry.path == daily))
            );
            assert_eq!(
                scripts.target(cx).map(|entry| entry.path),
                Some(spin.clone())
            );
        });
        let zeta = temp.join("packages/zeta");
        for source in [&zeta, &temp.join("scripts")] {
            scripts.update(cx, |scripts, cx| {
                scripts.set_page(Page::Library(Some(source.clone())), cx)
            });
            cx.run_until_parked();
        }
        search.update(cx, |search, cx| search.set_text("rotation", cx));
        cx.run_until_parked();
        fs::remove_file(spin).unwrap();
        write(
            "packages/zeta/scripts/weekly.ts",
            r#"export const meta = { name: "Weekly" };"#,
        );
        dialogs.update(cx, |_, cx| cx.emit(PackageEvent::Changed));
        cx.run_until_parked();
        scripts.read_with(cx, |scripts, cx| {
            assert_eq!(
                scripts.target(cx).map(|entry| entry.path),
                Some(zeta.join("scripts/zen.ts"))
            );
        });
        scripts.update(cx, |scripts, cx| {
            scripts.set_page(Page::Library(Some(zeta.clone())), cx)
        });
        cx.run_until_parked();
        scripts.read_with(cx, |scripts, cx| {
            assert_eq!(
                scripts.target(cx).map(|entry| entry.path),
                Some(zeta.join("scripts/weekly.ts"))
            );
        });
        fs::remove_dir_all(temp).unwrap();
    }

    #[gpui::test]
    fn returning_to_the_window_picks_up_script_changes(cx: &mut gpui::TestAppContext) {
        use std::os::unix::fs::symlink;

        let mut random = [0; 8];
        getrandom::getrandom(&mut random).unwrap();
        let temp =
            std::env::temp_dir().join(format!("mira-refocus-{:x}", u64::from_ne_bytes(random)));
        let write = |file: &str, contents: &str| {
            let path = temp.join(file);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, contents).unwrap();
        };
        let hunt = temp.join("scripts/hunt.ts");
        let source = include_str!("../../examples/hunt.ts");
        write("first.ts", source);
        write(
            "second.ts",
            &source.replace("name: \"Hunt\"", "name: \"Hunt Ultra\""),
        );
        fs::create_dir(temp.join("scripts")).unwrap();
        symlink(temp.join("first.ts"), &hunt).unwrap();
        cx.update(mira_ui::init);
        let (scripts, cx) = cx.add_window_view(|window, cx| {
            crate::settings::init(temp.join("settings.json"), |_| {}, cx);
            crate::packages::init(
                temp.join("packages"),
                temp.join("skua"),
                temp.join("github-token"),
                cx,
            );
            crate::script_inputs::init(temp.join("inputs.json"), cx);
            crate::script_inputs::save(
                &hunt,
                [("kills".into(), 10.into())].into_iter().collect(),
                cx,
            );
            window.activate_window();
            let client = Client::empty_for_tests(&temp, cx);
            ScriptsWindow::new(
                client,
                temp.join("scripts"),
                temp.join("types"),
                Target::Selected,
                window,
                cx,
            )
        });
        cx.run_until_parked();
        let names = |cx: &mut gpui::VisualTestContext| {
            scripts.read_with(cx, |scripts, cx| {
                scripts
                    .rows(cx)
                    .iter()
                    .filter_map(|row| match row {
                        Row::Script(entry) => Some(entry.name.to_string()),
                        Row::Source(_) => None,
                    })
                    .collect::<Vec<_>>()
            })
        };
        assert_eq!(names(cx), ["Hunt"]);
        let kills = |cx: &mut gpui::VisualTestContext| {
            scripts.read_with(cx, |scripts, cx| {
                scripts.launch(cx).unwrap().1["kills"].clone()
            })
        };
        assert_eq!(kills(cx), 10);

        cx.deactivate_window();
        fs::remove_file(&hunt).unwrap();
        symlink(temp.join("second.ts"), &hunt).unwrap();
        cx.update(|window, _| window.activate_window());
        cx.run_until_parked();
        assert_eq!(kills(cx), 5);
        cx.deactivate_window();
        write("scripts/daily.ts", "");
        cx.update(|window, _| window.activate_window());
        cx.run_until_parked();
        assert_eq!(names(cx), ["daily.ts", "Hunt Ultra"]);
        fs::remove_dir_all(temp).unwrap();
    }

    #[gpui::test]
    fn installing_a_package_selects_its_first_script_in_the_library(cx: &mut gpui::TestAppContext) {
        let mut random = [0; 8];
        getrandom::getrandom(&mut random).unwrap();
        let temp =
            std::env::temp_dir().join(format!("mira-install-{:x}", u64::from_ne_bytes(random)));
        let write = |file: &str, contents: &str| {
            let path = temp.join(file);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, contents).unwrap();
        };
        write("scripts/hunt.ts", "");
        cx.update(mira_ui::init);
        let (scripts, cx) = cx.add_window_view(|window, cx| {
            crate::settings::init(temp.join("settings.json"), |_| {}, cx);
            crate::packages::init(
                temp.join("packages"),
                temp.join("skua"),
                temp.join("github-token"),
                cx,
            );
            crate::script_inputs::init(temp.join("inputs.json"), cx);
            let client = Client::empty_for_tests(&temp, cx);
            ScriptsWindow::new(
                client,
                temp.join("scripts"),
                temp.join("types"),
                Target::Selected,
                window,
                cx,
            )
        });
        cx.run_until_parked();
        let selected = |cx: &mut gpui::VisualTestContext| {
            scripts.read_with(cx, |scripts, cx| scripts.target(cx).map(|entry| entry.path))
        };
        assert_eq!(selected(cx), Some(temp.join("scripts/hunt.ts")));

        write(
            "packages/dailies/package.json",
            r#"{"name":"Dailies","mira":{}}"#,
        );
        write("packages/dailies/scripts/spin.ts", "");
        write("packages/dailies/scripts/wheel.ts", "");
        let dialogs = scripts.read_with(cx, |scripts, _| scripts.package_dialogs.clone());
        dialogs.update(cx, |_, cx| {
            cx.emit(PackageEvent::Installed(temp.join("packages/dailies")))
        });
        cx.run_until_parked();
        assert_eq!(
            selected(cx),
            Some(temp.join("packages/dailies/scripts/spin.ts"))
        );

        scripts.update(cx, |scripts, cx| scripts.set_page(Page::Log, cx));
        dialogs.update(cx, |_, cx| {
            cx.emit(PackageEvent::Installed(temp.join("packages/dailies")))
        });
        cx.run_until_parked();
        assert!(scripts.read_with(cx, |scripts, _| scripts.page == Page::Log));
        fs::remove_dir_all(temp).unwrap();
    }

    #[gpui::test]
    fn the_library_loads_the_scripts_in_view_and_lets_go_of_far_ones(
        cx: &mut gpui::TestAppContext,
    ) {
        let mut random = [0; 8];
        getrandom::getrandom(&mut random).unwrap();
        let temp =
            std::env::temp_dir().join(format!("mira-preload-{:x}", u64::from_ne_bytes(random)));
        let folder = temp.join("scripts");
        fs::create_dir_all(&folder).unwrap();
        for index in 0..150 {
            fs::write(
                folder.join(format!("s{index:03}.ts")),
                "export const inputs = { kills: { type: \"number\", label: \"Kills\" } };\nexport default function* () {}",
            )
            .unwrap();
        }
        cx.update(mira_ui::init);
        let (scripts, cx) = cx.add_window_view(|window, cx| {
            crate::settings::init(temp.join("settings.json"), |_| {}, cx);
            crate::packages::init(
                temp.join("packages"),
                temp.join("skua"),
                temp.join("github-token"),
                cx,
            );
            crate::script_inputs::init(temp.join("inputs.json"), cx);
            let client = Client::empty_for_tests(&temp, cx);
            ScriptsWindow::new(
                client,
                folder.clone(),
                temp.join("types"),
                Target::Selected,
                window,
                cx,
            )
        });
        cx.simulate_resize(gpui::size(px(MIN_WIDTH), px(MIN_HEIGHT)));
        let settle = |cx: &mut gpui::VisualTestContext| {
            for _ in 0..3 {
                cx.run_until_parked();
                cx.update(|window, cx| window.simulate_next_frame(cx));
            }
            cx.run_until_parked();
        };
        settle(cx);
        let loaded = |name: &str, cx: &mut gpui::VisualTestContext| {
            let key = FormKey::Script(folder.join(name));
            scripts.read_with(cx, |scripts, _| scripts.forms.contains_key(&key))
        };
        assert!(
            loaded("s005.ts", cx),
            "a row in view loads before it's chosen"
        );
        assert!(!loaded("s100.ts", cx), "a row far out of view waits");

        for (name, text) in [("s003.ts", "many"), ("s004.ts", "7")] {
            let form = form_of(&scripts, &folder.join(name), cx);
            form.update(cx, |form, cx| {
                form.set_draft(0, Draft::Text(text.into()), cx)
            });
        }
        scripts.update(cx, |scripts, cx| {
            scripts.pick(folder.join("s120.ts"));
            cx.notify();
        });
        settle(cx);
        assert!(loaded("s118.ts", cx), "rows around the new position load");
        assert!(!loaded("s000.ts", cx), "rows left far behind let go");
        assert!(
            loaded("s003.ts", cx),
            "a form with edits that can't be saved stays"
        );
        assert!(
            !loaded("s004.ts", cx),
            "a form whose edits were saved lets go"
        );
        fs::remove_dir_all(temp).unwrap();
    }

    fn open_skua<'a>(
        temp: &Path,
        script: &Path,
        cx: &'a mut gpui::TestAppContext,
    ) -> (Entity<ScriptsWindow>, &'a mut gpui::VisualTestContext) {
        cx.update(mira_ui::init);
        let (scripts, cx) = cx.add_window_view(|window, cx| {
            crate::settings::init(temp.join("settings.json"), |_| {}, cx);
            crate::packages::init(
                temp.join("packages"),
                temp.join("skua"),
                temp.join("github-token"),
                cx,
            );
            crate::script_inputs::init(temp.join("inputs.json"), cx);
            let client = Client::empty_for_tests(temp, cx);
            let tab = cx.new(|cx| RuffleView::detached(window, cx));
            tab.update(cx, |tab, cx| tab.load_script(script.to_owned(), false, cx));
            client.update(cx, |client, cx| client.hold(tab, window, cx));
            window.activate_window();
            ScriptsWindow::new(
                client,
                temp.join("scripts"),
                temp.join("types"),
                Target::Selected,
                window,
                cx,
            )
        });
        cx.simulate_resize(gpui::size(px(MIN_WIDTH), px(MIN_HEIGHT)));
        cx.simulate_accessibility_activation();
        cx.run_until_parked();
        (scripts, cx)
    }

    fn skua_fixture<'a>(
        cx: &'a mut gpui::TestAppContext,
        saved: &str,
    ) -> (
        PathBuf,
        PathBuf,
        Entity<ScriptsWindow>,
        &'a mut gpui::VisualTestContext,
    ) {
        let mut random = [0; 8];
        getrandom::getrandom(&mut random).unwrap();
        let temp =
            std::env::temp_dir().join(format!("mira-options-{:x}", u64::from_ne_bytes(random)));
        let script = temp.join("scripts/daily.cs");
        fs::create_dir_all(temp.join("scripts")).unwrap();
        fs::write(&script, "// ScriptMain(").unwrap();
        fs::write(temp.join("inputs.json"), saved).unwrap();
        let (scripts, cx) = open_skua(&temp, &script, cx);
        (temp, script, scripts, cx)
    }

    fn tree(cx: &mut gpui::VisualTestContext) -> serde_json::Value {
        let tree = cx
            .update(|window, _| window.debug_a11y_tree_json())
            .unwrap();
        serde_json::from_str(&tree).unwrap()
    }

    fn enabled(label: &str, cx: &mut gpui::VisualTestContext) -> bool {
        tree(cx)["nodes"]
            .as_object()
            .unwrap()
            .values()
            .find(|node| node["aria"]["label"] == label)
            .unwrap_or_else(|| panic!("{label} was missing"))["aria"]["on_action"]
            .is_array()
    }

    fn focused_label(cx: &mut gpui::VisualTestContext) -> Option<String> {
        let tree = tree(cx);
        tree["nodes"][tree["gpui_focus"].as_str()?]["aria"]["label"]
            .as_str()
            .map(str::to_owned)
    }

    fn tab_to(scripts: &Entity<ScriptsWindow>, label: &str, cx: &mut gpui::VisualTestContext) {
        let search = scripts.read_with(cx, |scripts, cx| scripts.search.focus_handle(cx));
        cx.update(|window, cx| window.focus(&search, cx));
        for _ in 0..32 {
            cx.simulate_keystrokes("tab");
            cx.run_until_parked();
            if focused_label(cx).as_deref() == Some(label) {
                return;
            }
        }
        panic!("{label} was unreachable by keyboard");
    }

    fn press_enter(cx: &mut gpui::VisualTestContext) {
        cx.simulate_keystrokes("enter");
        cx.simulate_event(gpui::KeyUpEvent {
            keystroke: gpui::Keystroke::parse("enter").unwrap(),
        });
        cx.run_until_parked();
    }

    #[gpui::test]
    fn dotnet_retry_restores_setup_without_loading_or_running_c_sharp(
        cx: &mut gpui::TestAppContext,
    ) {
        use crate::ruffle_view::dotnet::{Runtime, Setup};
        cx.update(|cx| {
            let setup = Setup::demo(true, cx);
            cx.set_global(Runtime(setup));
        });
        let (temp, _, scripts, cx) = skua_fixture(cx, "{}");
        assert!(enabled("Retry", cx));
        tab_to(&scripts, "Retry", cx);
        press_enter(cx);
        assert!(tree(cx).to_string().contains("11.0 of 33.0 MB · 33%"));
        cx.executor().advance_clock(Duration::from_millis(4500));
        assert!(tree(cx).to_string().contains("Verifying .NET"));
        cx.executor().advance_clock(Duration::from_secs(3));
        let screen = tree(cx).to_string();
        assert!(!screen.contains(".NET"));
        assert!(screen.contains("Setup complete"));
        assert!(enabled("Load options", cx));
        assert!(enabled("Run", cx));
        assert!(!screen.contains("Couldn't load Skua options"));
        tab_to(&scripts, "Replay", cx);
        press_enter(cx);
        assert!(enabled("Retry", cx));
        fs::remove_dir_all(temp).unwrap();
    }

    #[gpui::test]
    fn skua_load_options_warns_keyboard_users_in_library_and_queue(cx: &mut gpui::TestAppContext) {
        let (temp, _, scripts, cx) = skua_fixture(cx, "{}");
        for page in [Page::Library(None), Page::Queue] {
            scripts.update(cx, |scripts, cx| {
                if page == Page::Queue {
                    scripts.add_to_queue(cx);
                }
                scripts.set_page(page, cx);
            });
            cx.run_until_parked();
            tab_to(&scripts, "Load options", cx);
            let tree = tree(cx);
            let focused = &tree["nodes"][tree["gpui_focus"].as_str().unwrap()];
            assert_eq!(focused["aria"]["description"], "Loading options runs C#.");
        }
        fs::remove_dir_all(temp).unwrap();
    }

    fn skua_alias() -> (PathBuf, PathBuf, PathBuf, PathBuf) {
        let temp = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        fs::create_dir_all(temp.join("scripts")).unwrap();
        let a = temp.join("a.cs");
        let b = temp.join("b.cs");
        let alias = temp.join("scripts/daily.cs");
        for script in [&a, &b] {
            fs::write(script, "// ScriptMain(").unwrap();
        }
        std::os::unix::fs::symlink(&a, &alias).unwrap();
        (temp, alias, a, b)
    }

    fn retarget(alias: &Path, target: &Path) {
        let replacement = alias.with_extension("new");
        std::os::unix::fs::symlink(target, &replacement).unwrap();
        fs::rename(replacement, alias).unwrap();
    }

    fn damage_inputs(temp: &Path, script: &Path) -> PathBuf {
        let legacy = temp.join("inputs.json");
        fs::write(
            &legacy,
            serde_json::json!({(script.to_str().unwrap()): {"Count": 42}}).to_string(),
        )
        .unwrap();
        let folder = temp.join("inputs.d");
        drop(script_inputs::Store::open(legacy, folder.clone()));
        let file = fs::read_dir(folder)
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        fs::write(&file, "{").unwrap();
        file
    }

    #[gpui::test]
    fn skua_rescan_refreshes_damaged_aliases_even_when_selected_later(
        cx: &mut gpui::TestAppContext,
    ) {
        let (temp, alias, a, b) = skua_alias();
        let other = temp.join("scripts/other.cs");
        std::os::unix::fs::symlink(&a, &other).unwrap();
        let file = damage_inputs(&temp, &a);
        let (scripts, cx) = open_skua(&temp, &alias, cx);
        let select = |path: &Path, cx: &mut gpui::VisualTestContext| {
            scripts.update(cx, |scripts, cx| {
                scripts.pick(path.to_owned());
                cx.notify();
            });
            cx.run_until_parked();
        };
        for path in [&other, &alias] {
            select(path, cx);
            assert!(tree(cx).to_string().contains("Start fresh"));
            assert!(!enabled("Run", cx));
        }
        cx.deactivate_window();
        for path in [&alias, &other] {
            retarget(path, &b);
        }
        cx.update(|window, _| window.activate_window());
        cx.run_until_parked();
        for path in [&alias, &other] {
            select(path, cx);
            assert!(!tree(cx).to_string().contains("Start fresh"));
            assert!(enabled("Run", cx));
            scripts.read_with(cx, |scripts, cx| {
                assert_eq!(scripts.launch(cx), Some((path.clone(), Values::new())))
            });
        }
        assert_eq!(fs::read_to_string(file).unwrap(), "{");
        fs::remove_dir_all(temp).unwrap();
    }

    #[gpui::test]
    fn skua_start_fresh_rechecks_the_alias_before_moving_inputs(cx: &mut gpui::TestAppContext) {
        let (temp, alias, a, b) = skua_alias();
        let file = damage_inputs(&temp, &a);
        let (scripts, cx) = open_skua(&temp, &alias, cx);
        tab_to(&scripts, "Start fresh", cx);
        retarget(&alias, &b);
        press_enter(cx);
        assert_eq!(fs::read_to_string(file).unwrap(), "{");
        assert!(!tree(cx).to_string().contains("Start fresh"));
        fs::remove_dir_all(temp).unwrap();
    }

    #[gpui::test]
    fn skua_reactivation_cannot_launch_queue_or_save_a_retargeted_form(
        cx: &mut gpui::TestAppContext,
    ) {
        let (temp, alias, a, b) = skua_alias();
        cx.update(bind_keys);
        let (scripts, cx) = open_skua(&temp, &alias, cx);
        scripts.update(cx, |scripts, cx| {
            scripts
                .skua_options
                .insert(alias.clone(), count_options(&alias));
            cx.notify();
        });
        cx.run_until_parked();
        let count = form_of(&scripts, &alias, cx).read_with(cx, |form, _| form.text(0).unwrap());
        cx.update(|window, cx| window.focus(&count.focus_handle(cx), cx));
        count.update(cx, |input, cx| input.set_text("17", cx));
        cx.run_until_parked();
        scripts.read_with(cx, |scripts, cx| {
            assert_eq!(scripts.launch(cx).unwrap().1["Count"], 17)
        });
        cx.deactivate_window();
        retarget(&alias, &b);
        count.update(cx, |input, cx| input.set_text("23", cx));
        cx.run_until_parked();
        cx.update(|window, _| window.activate_window());
        while !scripts.read_with(cx, |scripts, _| scripts.scanning.is_some()) {
            assert!(cx.executor().tick());
        }
        assert_eq!(focused_label(cx).as_deref(), Some("Count"));
        let launch = scripts.read_with(cx, |scripts, cx| scripts.launch(cx));
        cx.simulate_keystrokes("cmd-enter");
        cx.run_until_parked();
        scripts.read_with(cx, |scripts, cx| {
            let queue = scripts.queue(cx);
            assert!(queue.is_empty(), "queued {:?}", queue[0].values);
            assert!(launch.is_none());
            assert_eq!(scripts.launch(cx), Some((alias.clone(), Values::new())));
            assert_eq!(script_inputs::values(&a, cx).unwrap()["Count"], 17);
            assert!(script_inputs::values(&b, cx).unwrap().is_empty());
        });
        fs::remove_dir_all(temp).unwrap();
    }

    #[gpui::test]
    fn preset_names_stop_at_32_characters(cx: &mut gpui::TestAppContext) {
        let (temp, path, scripts, cx) = skua_fixture(cx, "{}");
        scripts.update(cx, |scripts, cx| {
            scripts
                .skua_options
                .insert(path.clone(), count_options(&path));
            cx.notify();
        });
        cx.run_until_parked();
        tab_to(&scripts, "Save as preset", cx);
        press_enter(cx);
        cx.simulate_input(&"雪".repeat(40));
        cx.simulate_keystrokes("backspace");
        cx.simulate_input("!");
        press_enter(cx);
        let name = format!("{}!", "雪".repeat(31));
        tab_to(&scripts, &name, cx);
        press_enter(cx);
        cx.simulate_keystrokes("r");
        press_enter(cx);
        cx.simulate_input(&"é".repeat(40));
        press_enter(cx);
        cx.update(|_, cx| {
            let inputs = script_inputs::inputs(&path, cx).unwrap();
            assert_eq!(inputs.presets.len(), 1);
            assert_eq!(inputs.selected().unwrap().name, "é".repeat(32));
        });
        fs::remove_dir_all(temp).unwrap();
    }

    #[gpui::test]
    fn skua_retargeting_while_naming_a_preset_does_not_save_it(cx: &mut gpui::TestAppContext) {
        let (temp, alias, a, b) = skua_alias();
        let (scripts, cx) = open_skua(&temp, &alias, cx);
        scripts.update(cx, |scripts, cx| {
            scripts
                .skua_options
                .insert(alias.clone(), count_options(&alias));
            cx.notify();
        });
        cx.run_until_parked();
        tab_to(&scripts, "Save as preset", cx);
        press_enter(cx);
        cx.simulate_input("Daily");
        cx.run_until_parked();
        assert!(enabled("Save", cx));
        retarget(&alias, &b);
        press_enter(cx);
        cx.update(|_, cx| {
            for path in [&a, &b] {
                assert!(script_inputs::inputs(path, cx).unwrap().presets.is_empty());
            }
        });
        fs::remove_dir_all(temp).unwrap();
    }

    #[gpui::test]
    fn skua_queue_rejects_defaults_and_edits_from_a_retargeted_form(cx: &mut gpui::TestAppContext) {
        let (temp, alias, _, b) = skua_alias();
        let (scripts, cx) = open_skua(&temp, &alias, cx);
        scripts.update(cx, |scripts, cx| {
            scripts
                .skua_options
                .insert(alias.clone(), count_options(&alias));
            scripts.edit_queue(cx, |queue| {
                let id = queue.add(alias.clone(), Values::new());
                queue.set_values(id, None);
            });
            scripts.set_page(Page::Queue, cx);
        });
        cx.run_until_parked();
        tab_to(&scripts, "Use defaults", cx);
        retarget(&alias, &b);
        press_enter(cx);
        let count = scripts.read_with(cx, |scripts, cx| {
            let queued = &scripts.queue(cx)[0];
            assert!(queued.values.is_none());
            scripts
                .inputs_form(&FormKey::Entry(queued.id))
                .unwrap()
                .read(cx)
                .text(0)
                .unwrap()
        });
        count.update(cx, |input, cx| input.set_text("23", cx));
        cx.run_until_parked();
        scripts.read_with(cx, |scripts, cx| {
            assert!(scripts.queue(cx)[0].values.is_none())
        });
        fs::remove_dir_all(temp).unwrap();
    }

    #[gpui::test]
    fn unreadable_skua_inputs_can_be_recovered_before_loading_options(
        cx: &mut gpui::TestAppContext,
    ) {
        let (temp, path, scripts, cx) = skua_fixture(cx, "{");
        assert!(tree(cx).to_string().contains("Damaged inputs"));
        scripts.read_with(cx, |scripts, cx| assert!(scripts.launch(cx).is_none()));
        tab_to(&scripts, "Start fresh", cx);
        press_enter(cx);
        assert!(!tree(cx).to_string().contains("Start fresh"));
        scripts.read_with(cx, |scripts, cx| {
            assert_eq!(scripts.launch(cx), Some((path, Values::new())));
            assert!(scripts.skua_options.is_empty());
        });
        fs::remove_dir_all(temp).unwrap();
    }

    #[gpui::test]
    fn skua_drafts_survive_store_recovery_unless_newer_values_are_saved(
        cx: &mut gpui::TestAppContext,
    ) {
        let Some(temp) = fake_skua_runner() else {
            return;
        };
        for (draft, repaired, newer, expected) in [
            ("12", false, None, Some(12)),
            ("-", false, None, None),
            ("12", false, Some(7), Some(7)),
            ("12", true, None, Some(1)),
        ] {
            let dir = temp.join(uuid::Uuid::new_v4().to_string());
            let path = dir.join("scripts/daily.cs");
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, "// ScriptMain(").unwrap();
            fs::write(dir.join("inputs.json"), "{").unwrap();
            let (scripts, cx) = open_skua(&dir, &path, cx);
            tab_to(&scripts, "Load options", cx);
            press_enter(cx);
            let field = form_of(&scripts, &path, cx).read_with(cx, |form, _| form.text(0).unwrap());
            field.update(cx, |input, cx| input.set_text(draft, cx));
            cx.run_until_parked();
            assert!(scripts.read_with(cx, |scripts, cx| scripts.launch(cx).is_none()));
            cx.deactivate_window();
            fs::write(&path, "// ScriptMain( edited").unwrap();
            cx.update(|window, _| window.activate_window());
            cx.run_until_parked();
            if repaired {
                // Another copy repaired the file while the options were detached.
                fs::write(dir.join("inputs.json"), "{}").unwrap();
            }
            tab_to(&scripts, "Start fresh", cx);
            press_enter(cx);
            if let Some(value) = newer {
                cx.update(|_, cx| {
                    script_inputs::save(
                        &path,
                        [("Count".into(), value.into())].into_iter().collect(),
                        cx,
                    )
                });
            }
            tab_to(&scripts, "Load options", cx);
            press_enter(cx);
            scripts.read_with(cx, |scripts, cx| {
                let launched = scripts
                    .launch(cx)
                    .map(|(_, values)| values["Count"].clone());
                assert_eq!(launched, expected.map(Into::into));
                let saved = script_inputs::values(&path, cx).unwrap();
                if repaired {
                    assert!(saved.is_empty());
                } else {
                    assert_eq!(saved.get("Count").cloned(), launched);
                }
            });
            let field = form_of(&scripts, &path, cx).read_with(cx, |form, _| form.text(0).unwrap());
            assert_eq!(
                field.read_with(cx, |input, _| input.text().to_owned()),
                expected.map_or_else(|| draft.to_owned(), |value| value.to_string())
            );
        }
    }

    #[gpui::test]
    fn skua_unread_queue_options_keep_the_draft_until_defaults_are_accepted(
        cx: &mut gpui::TestAppContext,
    ) {
        let (temp, path, scripts, cx) = skua_fixture(cx, "{}");
        scripts.update(cx, |scripts, cx| {
            scripts.edit_queue(cx, |queue| {
                queue.add(path.clone(), Values::new());
            });
            scripts.set_page(Page::Queue, cx);
        });
        let load = |unread, cx: &mut gpui::VisualTestContext| {
            let options = if unread {
                unread_options(&path)
            } else {
                count_options(&path)
            };
            scripts.update(cx, |scripts, cx| {
                scripts.skua_options.insert(path.clone(), options);
                cx.notify();
            });
            cx.run_until_parked();
        };
        let count = |cx: &mut gpui::VisualTestContext| {
            scripts.read_with(cx, |scripts, cx| {
                let key = FormKey::Entry(scripts.queue(cx)[0].id);
                scripts.inputs_form(&key).unwrap().read(cx).text(0).unwrap()
            })
        };
        load(false, cx);
        for accept in [false, true] {
            count(cx).update(cx, |input, cx| input.set_text("-", cx));
            cx.run_until_parked();
            fs::write(&path, format!("// ScriptMain( changed {accept}")).unwrap();
            scripts.update(cx, |scripts, cx| scripts.rescan(cx));
            cx.run_until_parked();
            load(true, cx);
            assert!(!enabled("Start queue", cx));
            assert!(enabled("Use defaults", cx));
            if accept {
                tab_to(&scripts, "Use defaults", cx);
                press_enter(cx);
                assert!(enabled("Start queue", cx));
                scripts.read_with(cx, |scripts, cx| {
                    assert_eq!(scripts.queue(cx)[0].values, Some(Values::new()))
                });
            }
            load(false, cx);
            let text = count(cx).read_with(cx, |field, _| field.text().to_owned());
            assert_eq!(text, if accept { "1" } else { "-" });
            assert_eq!(enabled("Start queue", cx), accept);
        }
        fs::remove_dir_all(temp).unwrap();
    }

    #[gpui::test]
    fn reopening_the_queue_requires_accepting_defaults_for_an_incomplete_entry(
        cx: &mut gpui::TestAppContext,
    ) {
        let (temp, path, scripts, cx) = skua_fixture(cx, "{}");
        let saved =
            serde_json::from_value::<Values>(serde_json::json!({"Count":7,"Other":true})).unwrap();
        scripts.update(cx, |scripts, cx| {
            scripts
                .skua_options
                .insert(path.clone(), count_options(&path));
            scripts.edit_queue(cx, |queue| {
                queue.add(path.clone(), Values::new());
                queue.add(path.clone(), saved.clone());
            });
            scripts.set_page(Page::Queue, cx);
        });
        cx.run_until_parked();
        let count = scripts.read_with(cx, |scripts, cx| {
            let key = FormKey::Entry(scripts.queue(cx)[0].id);
            scripts.inputs_form(&key).unwrap().read(cx).text(0).unwrap()
        });
        count.update(cx, |input, cx| input.set_text("", cx));
        cx.run_until_parked();
        cx.update(|window, cx| {
            scripts.update(cx, |scripts, cx| {
                assert!(scripts.queue(cx)[0].values.is_none());
                *scripts = ScriptsWindow::new(
                    scripts.client.clone(),
                    temp.join("scripts"),
                    temp.join("types"),
                    Target::Selected,
                    window,
                    cx,
                );
                scripts.set_page(Page::Queue, cx);
            })
        });
        cx.run_until_parked();
        scripts.update(cx, |scripts, cx| {
            scripts
                .skua_options
                .insert(path.clone(), count_options(&path));
            cx.notify();
        });
        cx.run_until_parked();
        assert!(!enabled("Start queue", cx));
        tab_to(&scripts, "Use defaults", cx);
        press_enter(cx);
        assert!(enabled("Start queue", cx));
        scripts.read_with(cx, |scripts, cx| {
            let queue = scripts.queue(cx);
            assert_eq!(queue[0].values.as_ref().unwrap()["Count"], 1);
            assert_eq!(queue[1].values, Some(saved));
        });
        fs::remove_dir_all(temp).unwrap();
    }

    #[gpui::test]
    fn skua_drafts_survive_matching_options_but_follow_changed_includes(
        cx: &mut gpui::TestAppContext,
    ) {
        let (temp, path, scripts, cx) = skua_fixture(cx, "{}");
        let include = temp.join("scripts/common.cs");
        fs::write(&include, "").unwrap();
        let load = |mut options: Arc<SkuaOptions>, cx: &mut gpui::VisualTestContext| {
            let loaded = Arc::get_mut(&mut options).unwrap();
            loaded.entry = path.clone();
            loaded.sources.selected = fs::canonicalize(&path).unwrap();
            scripts.update(cx, |scripts, cx| {
                scripts.skua_options.insert(path.clone(), options);
                cx.notify();
            });
            cx.run_until_parked();
        };
        load(count_options(&include), cx);
        let count = form_of(&scripts, &path, cx).read_with(cx, |form, _| form.text(0).unwrap());
        count.update(cx, |input, cx| input.set_text("", cx));
        cx.run_until_parked();
        scripts.update(cx, |scripts, cx| {
            scripts.edit_queue(cx, |queue| {
                queue.add(path.clone(), Values::new());
            });
        });
        for changed in [false, true] {
            fs::write(&include, if changed { "new fields" } else { "same fields" }).unwrap();
            cx.deactivate_window();
            cx.update(|window, _| window.activate_window());
            cx.run_until_parked();
            tab_to(&scripts, "Load options", cx);
            assert!(!tree(cx).to_string().contains("\"Count\""));
            count.update(cx, |input, cx| input.set_text("9", cx));
            cx.run_until_parked();
            scripts.read_with(cx, |scripts, cx| {
                assert!(scripts.launch(cx).is_none());
                assert!(script_inputs::values(&path, cx).unwrap().is_empty());
            });
            scripts.update(cx, |scripts, cx| scripts.set_page(Page::Queue, cx));
            cx.run_until_parked();
            tab_to(&scripts, "Load options", cx);
            let options = if changed {
                skua_field(&include, "Items", Kind::Boolean { default: true })
            } else {
                count_options(&include)
            };
            load(options, cx);
            scripts.update(cx, |scripts, cx| scripts.set_page(Page::Library(None), cx));
            cx.run_until_parked();
            if !changed {
                let form = form_of(&scripts, &path, cx);
                form.read_with(cx, |form, cx| {
                    assert_eq!(form.text(0).unwrap().read(cx).text(), "");
                    assert!(form.ready_values(cx).is_none());
                });
            }
        }
        scripts.read_with(cx, |scripts, cx| {
            assert_eq!(scripts.launch(cx).unwrap().1["Items"], true);
            assert_eq!(scripts.queue(cx)[0].values, Some(Values::new()));
        });
        fs::remove_dir_all(temp).unwrap();
    }

    #[gpui::test]
    fn empty_queue_values_distinguish_skua_defaults_from_scripts_with_no_inputs(
        cx: &mut gpui::TestAppContext,
    ) {
        let (temp, path, scripts, cx) = skua_fixture(cx, "{}");
        let plain = path.with_extension("ts");
        fs::write(&plain, "export default function* () {}").unwrap();
        let entries = scripts.update(cx, |scripts, cx| {
            scripts.edit_queue(cx, |queue| {
                queue.add(path, Values::new());
                queue.add(plain, Values::new());
            });
            scripts.queue(cx)
        });
        let (page, cx) = cx.add_window_view(|_, _| QueuePage {
            scripts: scripts.clone(),
            entries,
            navigation: QueueNavigation::default(),
        });
        cx.simulate_accessibility_activation();
        cx.run_until_parked();
        let shown = tree(cx).to_string();
        assert!(shown.contains("Load options") && shown.contains("\"Defaults\""));
        for state in [
            queue::State::Underway(ScriptPhase::Running),
            queue::State::Ended {
                outcome: Outcome::Completed,
                took: Duration::from_secs(1),
            },
        ] {
            page.update(cx, |page, cx| {
                page.navigation.pick(Some(1), &page.entries);
                page.entries[1].state = state;
                cx.notify();
            });
            cx.run_until_parked();
            let shown = tree(cx).to_string();
            assert!(shown.contains("No inputs") && !shown.contains("\"Defaults\""));
        }
        fs::remove_dir_all(temp).unwrap();
    }

    #[gpui::test]
    fn skua_queue_history_keeps_captured_values_after_a_declaration_changes(
        cx: &mut gpui::TestAppContext,
    ) {
        let (temp, path, scripts, cx) = skua_fixture(cx, "{}");
        let (page, cx) = cx.add_window_view(|_, _| QueuePage {
            scripts: scripts.clone(),
            entries: vec![queue::Entry {
                frozen: false,
                id: EntryId::next(),
                script: path.clone(),
                values: Some(serde_json::from_value(serde_json::json!({"Count":7})).unwrap()),
                state: queue::State::Waiting,
            }],
            navigation: QueueNavigation::default(),
        });
        cx.simulate_accessibility_activation();
        cx.run_until_parked();
        let shows_count = |cx: &mut gpui::VisualTestContext| {
            let tree = tree(cx);
            let mut labels = tree["nodes"]
                .as_object()
                .unwrap()
                .values()
                .map(|node| &node["aria"]);
            assert!(!labels.clone().any(|row| row["label"] == "Items"));
            assert!(labels.any(|row| row["label"] == "Count" && row["value"] == "7"));
        };
        assert!(tree(cx).to_string().contains("Load options"));
        shows_count(cx);
        scripts.update(cx, |scripts, _| {
            scripts.skua_options.insert(
                path.clone(),
                skua_field(&path, "Items", Kind::Boolean { default: true }),
            );
        });
        for state in [
            queue::State::Waiting,
            queue::State::Underway(ScriptPhase::Running),
            queue::State::Ended {
                outcome: Outcome::Completed,
                took: Duration::from_secs(1),
            },
        ] {
            page.update(cx, |page, cx| {
                page.entries[0].state = state;
                page.entries[0].frozen = true;
                cx.notify();
            });
            cx.run_until_parked();
            assert!(!tree(cx).to_string().contains("Load options"));
            shows_count(cx);
        }
        page.update(cx, |page, cx| {
            page.entries[0].values = Some(Values::new());
            cx.notify();
        });
        cx.run_until_parked();
        assert!(tree(cx).to_string().contains("\"Defaults\""));
        fs::remove_dir_all(temp).unwrap();
    }

    #[gpui::test]
    fn skua_options_do_not_take_focus_from_another_control_or_selection(
        cx: &mut gpui::TestAppContext,
    ) {
        let (temp, path, scripts, cx) = skua_fixture(cx, "{}");
        tab_to(&scripts, "Load options", cx);
        let search = scripts.read_with(cx, |scripts, cx| scripts.search.focus_handle(cx));
        cx.update(|window, cx| window.focus(&search, cx));
        scripts.update(cx, |scripts, cx| {
            scripts
                .skua_options
                .insert(path.clone(), count_options(&path));
            cx.notify();
        });
        cx.run_until_parked();
        assert!(cx.update(|window, _| search.is_focused(window)));
        scripts.update(cx, |scripts, cx| {
            scripts.add_to_queue(cx);
            scripts.skua_options.clear();
            scripts.set_page(Page::Queue, cx);
        });
        cx.run_until_parked();
        tab_to(&scripts, "Load options", cx);
        scripts.update(cx, |scripts, cx| {
            scripts
                .skua_options
                .insert(path.clone(), count_options(&path));
            scripts.set_page(Page::Library(None), cx);
        });
        cx.run_until_parked();
        assert_ne!(focused_label(cx).as_deref(), Some("Count"));
        fs::remove_dir_all(temp).unwrap();
    }

    fn fake_skua_runner() -> Option<PathBuf> {
        use std::{env, process::Command, thread};

        const CHILD: &str = "MIRA_SKUA_INSPECT_TEST";
        let Some(temp) = env::var_os(CHILD) else {
            let mut random = [0; 8];
            getrandom::getrandom(&mut random).unwrap();
            let temp = env::temp_dir().join(format!(
                "mira-skua-inspect-{:x}",
                u64::from_ne_bytes(random)
            ));
            fs::create_dir(&temp).unwrap();
            fs::create_dir(temp.join("skua")).unwrap();
            scripting::fake_skua_runner(
                &temp.join("Resources"),
                r#"#!/bin/sh
echo "$*" >> "$MIRA_SKUA_INSPECT_TEST/calls"
[ "$1" = compile ] || [ "$1" = compile-installed ] || exit 1
command=$1
if [ "$command" = compile-installed ]; then shift 2; fi
if [ "$command" = compile-installed ] && [ -f "$MIRA_SKUA_INSPECT_TEST/edited" ]; then
    echo '{"error":{"message":"The helper differs from the installed Skua package."}}'
elif [ "$7" = "empty.cs" ]; then
    echo '{"ok":{"assembly":"Daily.dll","class":"Daily","options":{"fields":[]}}}'
elif [ "$7" = "unreadable.cs" ] && [ ! -f "$MIRA_SKUA_INSPECT_TEST/recovered" ]; then
    echo '{"ok":{"assembly":"Daily.dll","class":"Daily","options":{"fields":[],"unread":"Inventory unavailable"}}}'
elif [ "${7##*/}" = "local.cs" ]; then
    helper=$(/bin/realpath "$3/Settings.cs")
    read -r count < "$helper"
    if [ -L "$3/replacement" ]; then
        /bin/mv -f "$3/replacement" "$3/Settings.cs"
    fi
    if [ -d "$MIRA_SKUA_INSPECT_TEST/staged" ]; then
        /bin/mv "$3" "$MIRA_SKUA_INSPECT_TEST/old"
        /bin/mv "$MIRA_SKUA_INSPECT_TEST/staged" "$3"
    fi
    printf '{"ok":{"assembly":"Daily.dll","class":"Daily","sources":{"%s/Settings.cs":"%s"},"options":{"fields":[{"key":"Count","label":"Count","kind":"integer","default":%s}]}}}\n' "$3" "$helper" "$count"
elif [ "$7" = "quest.cs" ]; then
    count=1
    farms=null
    if [ -f "$3/CoreFarms.cs" ]; then
        count=9
        farms=\"$(/bin/realpath "$3/CoreFarms.cs")\"
    fi
    if [ -L "$3/replacement" ]; then
        /bin/mv -f "$3/replacement" "$3/quest.cs"
    fi
    printf '{"ok":{"assembly":"Quest.dll","class":"Quest","sources":{"%s/CoreFarms.cs":%s},"options":{"fields":[{"key":"Count","label":"Count","kind":"integer","default":%s}]}}}\n' "$3" "$farms" "$count"
else
    echo '{"ok":{"assembly":"Daily.dll","class":"Daily","options":{"fields":[{"key":"Count","label":"Count","kind":"integer","default":1}]}}}'
fi"#,
            );
            let status = Command::new(env::current_exe().unwrap())
                .args(["--exact", thread::current().name().unwrap()])
                .env(CHILD, &temp)
                .env("PATH", &temp)
                .status()
                .unwrap();
            fs::remove_dir_all(temp).unwrap();
            assert!(status.success());
            return None;
        };
        let temp = PathBuf::from(temp);
        scripting::init_skua_runner(
            Some(temp.join("Resources")),
            temp.join("skua"),
            temp.join("packages"),
            temp.join("cache"),
            temp.join("private"),
            Default::default(),
        );
        Some(temp)
    }

    #[gpui::test]
    fn unreadable_skua_options_keep_keyboard_focus_for_an_explicit_retry(
        cx: &mut gpui::TestAppContext,
    ) {
        let Some(temp) = fake_skua_runner() else {
            return;
        };
        let folder = temp.join("scripts");
        let script = folder.join("unreadable.cs");
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("CoreBots.cs"), "").unwrap();
        fs::write(&script, "// ScriptMain(").unwrap();
        let (scripts, cx) = open_skua(&temp, &script, cx);
        tab_to(&scripts, "Load options", cx);
        press_enter(cx);
        assert!(tree(cx).to_string().contains("Inventory unavailable"));
        assert_eq!(focused_label(cx).as_deref(), Some("Load options"));
        cx.simulate_keystrokes("tab");
        cx.run_until_parked();
        assert_eq!(focused_label(cx).as_deref(), Some("Add to queue"));
        cx.simulate_keystrokes("shift-tab");
        cx.run_until_parked();
        assert_eq!(focused_label(cx).as_deref(), Some("Load options"));
        fs::write(temp.join("recovered"), "").unwrap();
        cx.deactivate_window();
        cx.update(|window, _| window.activate_window());
        cx.run_until_parked();
        let calls = || {
            fs::read_to_string(temp.join("calls"))
                .unwrap()
                .lines()
                .count()
        };
        assert_eq!(calls(), 1);
        press_enter(cx);
        assert_eq!(calls(), 2);
        assert_eq!(focused_label(cx).as_deref(), Some("Count"));
    }

    #[gpui::test]
    fn unreadable_skua_options_run_with_saved_values_until_a_retry_restores_the_draft(
        cx: &mut gpui::TestAppContext,
    ) {
        let Some(temp) = fake_skua_runner() else {
            return;
        };
        let folder = temp.join("scripts");
        let script = folder.join("unreadable.cs");
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("CoreBots.cs"), "").unwrap();
        fs::write(&script, "// ScriptMain(").unwrap();
        let recovered = temp.join("recovered");
        fs::write(&recovered, "").unwrap();
        let (scripts, cx) = open_skua(&temp, &script, cx);
        tab_to(&scripts, "Load options", cx);
        press_enter(cx);
        let count = form_of(&scripts, &script, cx).read_with(cx, |form, _| form.text(0).unwrap());
        for text in ["7", ""] {
            count.update(cx, |input, cx| input.set_text(text, cx));
            cx.run_until_parked();
        }
        cx.deactivate_window();
        fs::remove_file(&recovered).unwrap();
        fs::write(&script, "// ScriptMain( edited").unwrap();
        cx.update(|window, _| window.activate_window());
        cx.run_until_parked();
        assert!(!enabled("Run", cx));
        tab_to(&scripts, "Load options", cx);
        for _ in 0..2 {
            press_enter(cx);
            assert!(tree(cx).to_string().contains("Inventory unavailable"));
            assert!(enabled("Run", cx));
            scripts.read_with(cx, |scripts, cx| {
                assert_eq!(scripts.launch(cx).unwrap().1["Count"], 7)
            });
        }
        fs::write(recovered, "").unwrap();
        press_enter(cx);
        assert_eq!(focused_label(cx).as_deref(), Some("Count"));
        assert!(!enabled("Run", cx));
        form_of(&scripts, &script, cx).read_with(cx, |form, cx| {
            assert_eq!(form.text(0).unwrap().read(cx).text(), "");
        });
    }

    #[gpui::test]
    fn skua_empty_options_return_focus_to_the_scripts_list(cx: &mut gpui::TestAppContext) {
        let Some(temp) = fake_skua_runner() else {
            return;
        };
        let folder = temp.join("scripts");
        let script = folder.join("empty.cs");
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("CoreBots.cs"), "").unwrap();
        fs::write(&script, "// ScriptMain(").unwrap();
        let (scripts, cx) = open_skua(&temp, &script, cx);
        tab_to(&scripts, "Load options", cx);
        press_enter(cx);
        assert!(tree(cx).to_string().contains("No inputs"));
        assert_eq!(focused_label(cx).as_deref(), Some("Scripts"));
        cx.simulate_keystrokes("tab");
        cx.run_until_parked();
        assert_eq!(focused_label(cx).as_deref(), Some("Add to queue"));
    }

    #[gpui::test]
    fn skua_rejects_an_entry_or_helper_retargeted_during_discovery(cx: &mut gpui::TestAppContext) {
        use std::os::unix::fs::symlink;

        let Some(temp) = fake_skua_runner() else {
            return;
        };
        let folder = temp.join("scripts");
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("CoreBots.cs"), "").unwrap();
        let entry = folder.join("quest.cs");
        let local = folder.join("local.cs");
        fs::write(&local, "// ScriptMain(").unwrap();
        for (link, first, second) in [
            (&entry, "// ScriptMain(", "// ScriptMain( changed"),
            (&folder.join("Settings.cs"), "1\n", "9\n"),
        ] {
            let old = temp.join(link.file_name().unwrap());
            let new = old.with_extension("new");
            fs::write(&old, first).unwrap();
            fs::write(&new, second).unwrap();
            symlink(old, link).unwrap();
            symlink(&new, folder.join("replacement")).unwrap();
            let script = if link == &entry { &entry } else { &local };
            let (scripts, cx) = open_skua(&temp, script, cx);
            tab_to(&scripts, "Load options", cx);
            press_enter(cx);
            assert_eq!(focused_label(cx).as_deref(), Some("Load options"));
            assert!(tree(cx).to_string().contains("The script changed"));
            scripts.read_with(cx, |scripts, cx| {
                assert!(scripts.launch(cx).is_none());
                assert!(script_inputs::values(&new, cx).unwrap().is_empty());
            });
            press_enter(cx);
            assert_eq!(focused_label(cx).as_deref(), Some("Count"));
            if script == &local {
                scripts.read_with(cx, |scripts, cx| {
                    assert_eq!(scripts.launch(cx).unwrap().1["Count"], 9)
                });
            }
        }
    }

    #[gpui::test]
    fn skua_rechecks_missing_core_helpers_without_running_discovery(cx: &mut gpui::TestAppContext) {
        let Some(temp) = fake_skua_runner() else {
            return;
        };
        let folder = temp.join("scripts");
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("CoreBots.cs"), "").unwrap();
        let script = folder.join("quest.cs");
        fs::write(&script, "// ScriptMain(").unwrap();
        let (scripts, cx) = open_skua(&temp, &script, cx);
        let load = |count, cx: &mut gpui::VisualTestContext| {
            tab_to(&scripts, "Load options", cx);
            press_enter(cx);
            scripts.read_with(cx, |scripts, cx| {
                assert_eq!(scripts.launch(cx).unwrap().1["Count"], count)
            });
        };
        load(1, cx);
        let calls = temp.join("calls");
        let before = fs::read(&calls).unwrap();
        cx.deactivate_window();
        fs::write(folder.join("CoreFarms.cs"), "").unwrap();
        cx.update(|window, _| window.activate_window());
        cx.run_until_parked();
        assert_eq!(fs::read(&calls).unwrap(), before);
        scripts.read_with(cx, |scripts, cx| {
            assert!(scripts.launch(cx).unwrap().1.is_empty())
        });
        load(9, cx);
    }

    #[gpui::test]
    fn skua_package_replacements_discard_stale_discovery(cx: &mut gpui::TestAppContext) {
        let Some(temp) = fake_skua_runner() else {
            return;
        };
        let package = temp.join("skua/Scripts");
        let staged = temp.join("staged");
        let local = temp.join("scripts");
        for (folder, value) in [(&package, "5\n"), (&staged, "9\n")] {
            fs::create_dir_all(folder).unwrap();
            fs::write(folder.join("Settings.cs"), value).unwrap();
        }
        fs::create_dir_all(&local).unwrap();
        let script = local.join("local.cs");
        fs::write(&script, "// ScriptMain(").unwrap();
        let (scripts, cx) = open_skua(&temp, &script, cx);
        tab_to(&scripts, "Load options", cx);
        press_enter(cx);
        assert_eq!(focused_label(cx).as_deref(), Some("Load options"));
        let result = tree(cx).to_string();
        assert!(result.contains("The script changed. Load its options again."));
        assert!(!result.contains("This Skua script can't start"));
        press_enter(cx);
        scripts.read_with(cx, |scripts, cx| {
            assert_eq!(scripts.launch(cx).unwrap().1["Count"], 9)
        });
        let calls = temp.join("calls");
        let previous = fs::read(&calls).unwrap();
        fs::rename(&package, &staged).unwrap();
        fs::rename(temp.join("old"), &package).unwrap();
        let dialogs = scripts.read_with(cx, |scripts, _| scripts.package_dialogs.clone());
        dialogs.update(cx, |_, cx| cx.emit(PackageEvent::Changed));
        cx.run_until_parked();
        tab_to(&scripts, "Load options", cx);
        assert_eq!(fs::read(&calls).unwrap(), previous);
    }

    #[gpui::test]
    fn skua_options_follow_the_nearest_core_bots_after_reactivation(cx: &mut gpui::TestAppContext) {
        let Some(temp) = fake_skua_runner() else {
            return;
        };
        let package = temp.join("skua/Scripts");
        let local = temp.join("scripts");
        fs::create_dir_all(&package).unwrap();
        fs::create_dir_all(&local).unwrap();
        fs::write(package.join("Settings.cs"), "5\n").unwrap();
        let script = local.join("local.cs");
        fs::write(&script, "// ScriptMain(\n//cs_include Scripts/Settings.cs").unwrap();
        let (scripts, cx) = open_skua(&temp, &script, cx);
        let load = |count, cx: &mut gpui::VisualTestContext| {
            tab_to(&scripts, "Load options", cx);
            press_enter(cx);
            scripts.read_with(cx, |scripts, cx| {
                assert_eq!(scripts.launch(cx).unwrap().1["Count"], count);
            });
        };
        load(5, cx);
        let calls = temp.join("calls");
        let first = fs::read(&calls).unwrap();
        cx.deactivate_window();
        fs::write(local.join("CoreBots.cs"), "").unwrap();
        fs::write(local.join("Settings.cs"), "9\n").unwrap();
        cx.update(|window, _| window.activate_window());
        cx.run_until_parked();
        assert_eq!(fs::read(&calls).unwrap(), first);
        scripts.read_with(cx, |scripts, cx| {
            assert!(scripts.launch(cx).unwrap().1.is_empty())
        });
        load(9, cx);
        let previous = fs::read(&calls).unwrap();
        cx.deactivate_window();
        fs::remove_file(local.join("Settings.cs")).unwrap();
        std::os::unix::fs::symlink(package.join("Settings.cs"), local.join("Settings.cs")).unwrap();
        cx.update(|window, _| window.activate_window());
        cx.run_until_parked();
        assert_eq!(fs::read(&calls).unwrap(), previous);
        load(5, cx);
    }

    #[gpui::test]
    async fn game_menu_reports_each_skua_discovery_once(cx: &mut gpui::TestAppContext) {
        let Some(temp) = fake_skua_runner() else {
            return;
        };
        let skua = temp.join("skua/Scripts");
        fs::create_dir_all(&skua).unwrap();
        cx.executor().allow_parking();
        cx.update(|cx| {
            mira_ui::init(cx);
            crate::settings::init(temp.join("settings.json"), |_| {}, cx);
            crate::packages::init(
                temp.join("packages"),
                temp.join("skua"),
                temp.join("github-token"),
                cx,
            );
            script_inputs::init(temp.join("inputs.json"), cx);
        });
        let app = cx.clone();
        let (tab, cx) = cx.add_window_view(RuffleView::detached);
        cx.simulate_accessibility_activation();
        for (file, message) in [
            ("empty.cs", "No inputs"),
            ("unreadable.cs", "Inventory unavailable"),
        ] {
            let path = skua.join(file);
            fs::write(&path, "").unwrap();
            tab.update(cx, |tab, cx| {
                tab.selected = true;
                tab.load_script(path, false, cx);
                tab.edit_inputs(cx);
                assert!(tab.script.loading_options);
                tab.edit_inputs(cx);
            });
            while tab.read_with(cx, |tab, _| tab.script.loading_options) {
                tab.next_notification(Duration::ZERO, &app).await;
            }
            cx.run_until_parked();
            let result = tree(cx).to_string();
            assert_eq!(result.matches(message).count(), 1);
            let dialog = tab.read_with(cx, |tab, _| tab.script.inputs().unwrap());
            dialog.update(cx, |dialog, cx| dialog.close(cx));
            cx.run_until_parked();
        }
        let calls = fs::read_to_string(temp.join("calls")).unwrap();
        assert_eq!(calls.lines().count(), 2);
    }

    #[gpui::test]
    fn only_selected_installed_skua_scripts_load_automatically(cx: &mut gpui::TestAppContext) {
        let Some(temp) = fake_skua_runner() else {
            return;
        };
        let calls = temp.join("calls");
        let skua = temp.join("skua/Scripts");
        let listed: Vec<String> = (0..40)
            .map(|index| format!(r#"{{"name":"Script {index:02}","path":"s{index:02}.cs"}}"#))
            .collect();
        fs::create_dir_all(&skua).unwrap();
        fs::write(skua.join(".mira-install.json"), RECEIPT).unwrap();
        fs::write(skua.join("scripts.json"), format!("[{}]", listed.join(","))).unwrap();
        for index in 0..40 {
            fs::write(skua.join(format!("s{index:02}.cs")), "").unwrap();
        }
        let (scripts, cx) = open_skua(&temp, &skua.join("s00.cs"), cx);
        let dialogs = scripts.read_with(cx, |scripts, _| scripts.package_dialogs.clone());
        let settle = |cx: &mut gpui::VisualTestContext| {
            cx.run_until_parked();
            cx.executor().advance_clock(Duration::from_secs(1));
            cx.run_until_parked();
        };
        settle(cx);
        assert!(tree(cx).to_string().contains("Load options"));
        fs::write(skua.join(packages::RECEIPT), SKUA_RECEIPT).unwrap();
        fs::write(skua.join("CoreBots.cs"), "").unwrap();
        dialogs.update(cx, |_, cx| cx.emit(PackageEvent::Installed(skua.clone())));
        settle(cx);
        assert!(tree(cx).to_string().contains("Load options"));
        assert!(!calls.exists());

        scripts.update(cx, |scripts, cx| {
            scripts.pick(skua.join("s38.cs"));
            cx.notify();
        });
        cx.run_until_parked();
        assert!(!tree(cx).to_string().contains("Load options"));
        cx.executor().advance_clock(Duration::from_millis(250));
        cx.run_until_parked();
        let script = skua.join("s39.cs");
        let values = |count| {
            serde_json::json!({"Count":count})
                .as_object()
                .unwrap()
                .clone()
        };
        scripts.update(cx, |scripts, cx| {
            script_inputs::save(&script, values(7), cx);
            scripts.pick(script.clone());
            cx.notify();
        });
        cx.run_until_parked();
        scripts.update(cx, |scripts, cx| {
            scripts
                .search
                .update(cx, |input, cx| input.set_text("s39", cx));
        });
        cx.run_until_parked();
        scripts.update(cx, |scripts, cx| {
            scripts.add_to_queue(cx);
            scripts.set_page(Page::Queue, cx);
        });
        cx.run_until_parked();
        assert!(!calls.exists(), "browsing or queuing invoked the runner");
        let entry = scripts.read_with(cx, |scripts, cx| {
            let entries = scripts.queue(cx);
            assert_eq!(entries[0].script, script);
            assert_eq!(entries[0].values, Some(values(7)));
            entries[0].id
        });

        let assert_compiles = |expected: &[&str]| {
            let log = fs::read_to_string(&calls).unwrap();
            let entries: Vec<_> = log
                .lines()
                .map(|line| line.split_once(" --entry ").unwrap().1)
                .collect();
            assert_eq!(entries, expected);
            log
        };
        settle(cx);
        let inspected = assert_compiles(&["s39.cs"]);
        assert!(inspected.starts_with(&format!(
            "compile-installed --receipt {} ",
            hex::encode(Sha256::digest(SKUA_RECEIPT))
        )));
        tab_to(&scripts, "Count", cx);
        cx.deactivate_window();
        cx.update(|window, _| window.activate_window());
        cx.run_until_parked();
        assert_eq!(focused_label(cx).as_deref(), Some("Count"));
        assert_eq!(fs::read_to_string(&calls).unwrap(), inspected);
        let form = scripts.read_with(cx, |scripts, _| {
            scripts
                .inputs_form(&FormKey::Entry(entry))
                .expect("the queue shows the loaded options")
                .clone()
        });
        assert_eq!(
            form.read_with(cx, |form, cx| form.ready_values(cx)),
            Some(values(7))
        );
        form.update(cx, |form, cx| {
            form.set_draft(0, Draft::Text("9".into()), cx)
        });
        cx.run_until_parked();
        scripts.update(cx, |scripts, cx| {
            assert_eq!(scripts.queue(cx)[0].values, Some(values(9)));
            scripts.set_page(Page::Library(Some(skua.clone())), cx);
        });
        cx.run_until_parked();
        let form = form_of(&scripts, &script, cx);
        assert_eq!(
            form.read_with(cx, |form, cx| form.ready_values(cx)),
            Some(values(7))
        );
        scripts.update(cx, |scripts, cx| scripts.step(-1, cx));
        cx.run_until_parked();
        assert_eq!(fs::read_to_string(&calls).unwrap(), inspected);
        fs::write(temp.join("edited"), "").unwrap();
        settle(cx);
        assert!(enabled("Run", cx));
        dialogs.update(cx, |_, cx| cx.emit(PackageEvent::Changed));
        settle(cx);
        assert_compiles(&["s39.cs", "s38.cs"]);
        fs::write(
            skua.join(packages::RECEIPT),
            SKUA_RECEIPT.replace("11111111", "33333333"),
        )
        .unwrap();
        dialogs.update(cx, |_, cx| cx.emit(PackageEvent::Changed));
        settle(cx);
        assert_compiles(&["s39.cs", "s38.cs", "s38.cs"]);
        tab_to(&scripts, "Load options", cx);
        press_enter(cx);
        assert_eq!(focused_label(cx).as_deref(), Some("Count"));
        let inspected = assert_compiles(&["s39.cs", "s38.cs", "s38.cs", "s38.cs"]);
        scripts.update(cx, |scripts, cx| {
            scripts.rescan(cx);
            scripts.set_page(Page::Queue, cx);
        });
        cx.run_until_parked();
        assert_eq!(fs::read_to_string(&calls).unwrap(), inspected);
        scripts.read_with(cx, |scripts, cx| {
            assert_eq!(scripts.queue(cx)[0].values, Some(values(9)));
        });
        scripts.update(cx, |scripts, cx| {
            scripts.set_page(Page::Library(Some(skua.clone())), cx);
            let other = skua.join("s37.cs");
            scripts.pick(other.clone());
            scripts.load_options(
                FormKey::Script(other.clone()),
                other,
                SkuaDiscovery::Explicit,
                cx,
            );
            scripts
                .package_dialogs
                .update(cx, |_, cx| cx.emit(PackageEvent::Changed));
        });
        cx.run_until_parked();
        let other = skua.join("s37.cs");
        form_of(&scripts, &other, cx);
        let inspected = assert_compiles(&["s39.cs", "s38.cs", "s38.cs", "s38.cs", "s37.cs"]);
        fs::write(&other, "// changed").unwrap();
        cx.deactivate_window();
        cx.update(|window, _| window.activate_window());
        cx.run_until_parked();
        scripts.read_with(cx, |scripts, _| {
            assert!(scripts.inputs_form(&FormKey::Script(other)).is_none());
            assert!(scripts.skua_options.contains_key(&script));
        });
        let package = temp.join("packages/typescript");
        fs::create_dir_all(&package).unwrap();
        fs::write(package.join("package.json"), r#"{"name":"TS","mira":{}}"#).unwrap();
        dialogs.update(cx, |_, cx| cx.emit(PackageEvent::Changed));
        cx.run_until_parked();
        scripts.read_with(cx, |scripts, cx| {
            assert!(scripts.skua_options.contains_key(&script));
            assert_eq!(scripts.queue(cx)[0].values, Some(values(9)));
        });
        assert_eq!(fs::read_to_string(&calls).unwrap(), inspected);

        fs::write(&script, "// edited").unwrap();
        scripts.update(cx, |scripts, cx| {
            scripts.rescan(cx);
            scripts.set_page(Page::Queue, cx);
        });
        settle(cx);
        assert!(tree(cx).to_string().contains("Load options"));
        assert!(enabled("Start queue", cx));
        tab_to(&scripts, "Start queue", cx);
        press_enter(cx);
        assert!(tree(cx).to_string().contains("Stop queue"));
    }

    #[gpui::test]
    fn search_covers_every_source_until_a_source_is_chosen(cx: &mut gpui::TestAppContext) {
        let mut random = [0; 8];
        getrandom::getrandom(&mut random).unwrap();
        let temp =
            std::env::temp_dir().join(format!("mira-search-{:x}", u64::from_ne_bytes(random)));
        let write = |file: &str, contents: &str| {
            let path = temp.join(file);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, contents).unwrap();
        };
        write("scripts/hunt.ts", "");
        write(
            "packages/dailies/package.json",
            r#"{"name":"Dailies","mira":{}}"#,
        );
        write("packages/dailies/scripts/spin.ts", "");
        cx.update(mira_ui::init);
        let (scripts, cx) = cx.add_window_view(|window, cx| {
            crate::settings::init(temp.join("settings.json"), |_| {}, cx);
            crate::packages::init(
                temp.join("packages"),
                temp.join("skua"),
                temp.join("github-token"),
                cx,
            );
            crate::script_inputs::init(temp.join("inputs.json"), cx);
            let client = Client::empty_for_tests(&temp, cx);
            let scripts = ScriptsWindow::new(
                client,
                temp.join("scripts"),
                temp.join("types"),
                Target::Selected,
                window,
                cx,
            );
            window.focus(&scripts.focus, cx);
            scripts
        });
        cx.run_until_parked();
        let selected = |cx: &mut gpui::VisualTestContext| {
            scripts.read_with(cx, |scripts, cx| scripts.target(cx).map(|entry| entry.path))
        };
        let dailies = temp.join("packages/dailies");
        let choose_dailies = |cx: &mut gpui::VisualTestContext| {
            scripts.update(cx, |scripts, cx| {
                scripts.set_page(Page::Library(Some(dailies.clone())), cx)
            });
            cx.run_until_parked();
        };
        choose_dailies(cx);
        assert_eq!(selected(cx), Some(dailies.join("scripts/spin.ts")));

        let search = scripts.read_with(cx, |scripts, _| scripts.search.clone());
        cx.simulate_keystrokes("cmd-f");
        cx.simulate_input("hunt");
        cx.run_until_parked();
        assert_eq!(selected(cx), Some(temp.join("scripts/hunt.ts")));

        choose_dailies(cx);
        assert_eq!(
            search.read_with(cx, |search, _| search.text().to_owned()),
            ""
        );
        assert_eq!(selected(cx), Some(dailies.join("scripts/spin.ts")));

        fs::remove_dir_all(&dailies).unwrap();
        let dialogs = scripts.read_with(cx, |scripts, _| scripts.package_dialogs.clone());
        dialogs.update(cx, |_, cx| cx.emit(PackageEvent::Changed));
        cx.run_until_parked();
        assert_eq!(
            scripts.read_with(cx, |scripts, _| scripts.page.clone()),
            Page::Library(None)
        );
        assert_eq!(selected(cx), Some(temp.join("scripts/hunt.ts")));

        let output = scripts.update(cx, |scripts, cx| {
            scripts.set_page(Page::Log, cx);
            scripts.log.read(cx).search().clone()
        });
        cx.run_until_parked();
        cx.simulate_keystrokes("cmd-f");
        cx.simulate_input("error");
        assert_eq!(
            output.read_with(cx, |input, _| input.text().to_owned()),
            "error"
        );
        assert!(search.read_with(cx, |input, _| input.text().is_empty()));
        fs::remove_dir_all(temp).unwrap();
    }

    #[gpui::test]
    fn the_window_and_saved_inputs_stay_in_step(cx: &mut gpui::TestAppContext) {
        let mut random = [0; 8];
        getrandom::getrandom(&mut random).unwrap();
        let temp =
            std::env::temp_dir().join(format!("mira-edits-{:x}", u64::from_ne_bytes(random)));
        let script = temp.join("scripts/wheel.ts");
        fs::create_dir_all(script.parent().unwrap()).unwrap();
        fs::write(
            &script,
            r#"export const inputs = {
                bankRewards: { type: "boolean", label: "Bank rewards", default: true },
                spins: { type: "number", label: "Spins", integer: true, min: 1, default: 1 },
            };"#,
        )
        .unwrap();
        fs::write(
            temp.join("inputs.json"),
            serde_json::to_vec(&serde_json::json!({
                fs::canonicalize(&script).unwrap().to_str().unwrap(): { "bankRewards": true, "spins": 1 }
            }))
            .unwrap(),
        )
        .unwrap();
        cx.update(mira_ui::init);
        let (scripts, cx) = cx.add_window_view(|window, cx| {
            crate::settings::init(temp.join("settings.json"), |_| {}, cx);
            crate::packages::init(
                temp.join("packages"),
                temp.join("skua"),
                temp.join("github-token"),
                cx,
            );
            crate::script_inputs::init(temp.join("inputs.json"), cx);
            let client = Client::empty_for_tests(&temp, cx);
            ScriptsWindow::new(
                client,
                temp.join("scripts"),
                temp.join("types"),
                Target::Selected,
                window,
                cx,
            )
        });
        cx.run_until_parked();
        let form = form_of(&scripts, &script, cx);
        let spins = form.read_with(cx, |form, _| form.text(1).expect("a text field"));
        let run_values = |cx: &mut gpui::VisualTestContext| {
            cx.update(|_, cx| script_inputs::values(&script, cx).unwrap())
        };
        let expected = |banks: bool, spins: u64| {
            serde_json::json!({ "bankRewards": banks, "spins": spins })
                .as_object()
                .unwrap()
                .clone()
        };

        assert_eq!(run_values(cx), expected(true, 1));

        form.update(cx, |form, cx| form.set_draft(0, Draft::Toggle(false), cx));
        cx.run_until_parked();
        assert_eq!(run_values(cx), expected(false, 1));

        spins.update(cx, |input, cx| input.set_text("", cx));
        cx.run_until_parked();
        assert_eq!(
            run_values(cx),
            expected(false, 1),
            "an input shown as invalid is never handed to a run"
        );

        spins.update(cx, |input, cx| input.set_text("3", cx));
        cx.run_until_parked();
        assert_eq!(run_values(cx), expected(false, 3));

        cx.update(|_, cx| script_inputs::save(&script, expected(true, 7), cx));
        cx.run_until_parked();
        let shown = |cx: &mut gpui::VisualTestContext| {
            let spins = spins.read_with(cx, |input, _| input.text().to_owned());
            let banks = form.read_with(cx, |form, _| match &form.state {
                FormState::Fields { drafts, .. } => drafts[0].draft.clone(),
                _ => panic!("the inputs are loaded"),
            });
            (banks, spins)
        };
        assert_eq!(
            shown(cx),
            (Draft::Toggle(true), "7".to_owned()),
            "inputs saved from elsewhere show in the window"
        );
        assert_eq!(run_values(cx), expected(true, 7));

        spins.update(cx, |input, cx| input.set_text("", cx));
        cx.run_until_parked();
        cx.update(|_, cx| {
            script_inputs::save(&temp.join("scripts/other.ts"), expected(false, 1), cx)
        });
        cx.run_until_parked();
        assert_eq!(
            shown(cx),
            (Draft::Toggle(true), String::new()),
            "saving another script leaves a half-typed value alone"
        );
        fs::remove_dir_all(temp).unwrap();
    }

    #[gpui::test]
    fn starting_fresh_saves_inputs_edited_while_they_were_unreadable(
        cx: &mut gpui::TestAppContext,
    ) {
        let mut random = [0; 8];
        getrandom::getrandom(&mut random).unwrap();
        let temp =
            std::env::temp_dir().join(format!("mira-fresh-{:x}", u64::from_ne_bytes(random)));
        let wheel = temp.join("scripts/wheel.ts");
        fs::create_dir_all(wheel.parent().unwrap()).unwrap();
        fs::write(
            &wheel,
            r#"export const inputs = {
                bankRewards: { type: "boolean", label: "Bank rewards", default: true },
            };"#,
        )
        .unwrap();
        let hunt = temp.join("scripts/hunt.ts");
        fs::write(
            &hunt,
            r#"export const inputs = { kills: { type: "number", label: "Kills", default: 5 } };"#,
        )
        .unwrap();
        fs::write(temp.join("inputs.json"), "{ \"oops\": ").unwrap();
        cx.update(mira_ui::init);
        let (scripts, cx) = cx.add_window_view(|window, cx| {
            crate::settings::init(temp.join("settings.json"), |_| {}, cx);
            crate::packages::init(
                temp.join("packages"),
                temp.join("skua"),
                temp.join("github-token"),
                cx,
            );
            crate::script_inputs::init(temp.join("inputs.json"), cx);
            let client = Client::empty_for_tests(&temp, cx);
            ScriptsWindow::new(
                client,
                temp.join("scripts"),
                temp.join("types"),
                Target::Selected,
                window,
                cx,
            )
        });
        cx.run_until_parked();
        let select = |script: &Path, cx: &mut gpui::VisualTestContext| {
            scripts.update(cx, |scripts, cx| {
                scripts.pick(script.to_owned());
                cx.notify();
            });
            cx.run_until_parked();
        };
        select(&wheel, cx);
        form_of(&scripts, &wheel, cx)
            .update(cx, |form, cx| form.set_draft(0, Draft::Toggle(false), cx));
        select(&hunt, cx);

        cx.update(|_, cx| script_inputs::Recovery::shown(&hunt, cx).run(&hunt, cx));
        cx.run_until_parked();
        let saved = |script: &Path, cx: &mut gpui::VisualTestContext| {
            cx.update(|_, cx| script_inputs::values(script, cx).unwrap())
        };
        assert_eq!(
            saved(&wheel, cx),
            serde_json::json!({ "bankRewards": false })
                .as_object()
                .unwrap()
                .clone()
        );
        assert_eq!(
            saved(&hunt, cx),
            serde_json::json!({ "kills": 5 })
                .as_object()
                .unwrap()
                .clone()
        );
        fs::remove_dir_all(temp).unwrap();
    }

    #[gpui::test]
    fn the_inputs_bar_counts_inputs_to_fix_and_steps_through_them(cx: &mut gpui::TestAppContext) {
        let mut random = [0; 8];
        getrandom::getrandom(&mut random).unwrap();
        let temp = std::env::temp_dir().join(format!("mira-fix-{:x}", u64::from_ne_bytes(random)));
        let script = temp.join("scripts/inputs.ts");
        fs::create_dir_all(script.parent().unwrap()).unwrap();
        fs::write(
            &script,
            format!(
                "{}\nexport const meta = {{ description: \"Every kind of input.\" }};\n",
                include_str!("../../examples/inputs.ts")
            ),
        )
        .unwrap();
        cx.update(mira_ui::init);
        let (scripts, cx) = cx.add_window_view(|window, cx| {
            crate::settings::init(temp.join("settings.json"), |_| {}, cx);
            crate::packages::init(
                temp.join("packages"),
                temp.join("skua"),
                temp.join("github-token"),
                cx,
            );
            crate::script_inputs::init(temp.join("inputs.json"), cx);
            let client = Client::empty_for_tests(&temp, cx);
            ScriptsWindow::new(
                client,
                temp.join("scripts"),
                temp.join("types"),
                Target::Selected,
                window,
                cx,
            )
        });
        cx.simulate_resize(gpui::size(px(MIN_WIDTH), px(MIN_HEIGHT)));
        cx.run_until_parked();
        let errors = |cx: &mut gpui::VisualTestContext| {
            scripts.read_with(cx, |scripts, cx| scripts.input_errors(&script, cx))
        };
        assert_eq!(errors(cx), 2);

        let text = |field: usize, cx: &mut gpui::VisualTestContext| {
            form_of(&scripts, &script, cx)
                .read_with(cx, |form, _| form.text(field).expect("a text field"))
        };
        let offset = text(4, cx);
        let focused = |input: &Entity<Input>, cx: &mut gpui::VisualTestContext| {
            cx.update(|window, cx| input.focus_handle(cx).is_focused(window))
        };
        let jump = |by: isize, cx: &mut gpui::VisualTestContext| {
            cx.update(|window, cx| {
                scripts.update(cx, |scripts, cx| scripts.jump_to_error(by, window, cx))
            });
            cx.run_until_parked();
        };
        jump(1, cx);
        assert!(focused(&offset, cx), "the first input to fix is Offset");
        jump(1, cx);
        let (viewport, room, scrolled, clearance) = scripts.read_with(cx, |scripts, cx| {
            let scroll = &scripts.library_navigation(cx).unwrap().detail;
            (
                scroll.bounds(),
                scroll.bounds_for_item(8).unwrap(),
                scroll.offset().y,
                error_bar_clearance(cx.theme()),
            )
        });
        assert!(
            room.top() + scrolled >= viewport.top()
                && room.bottom() + scrolled <= viewport.bottom() - clearance,
            "stepping to Room scrolls it into view: {room:?} in {viewport:?} at {scrolled:?}"
        );
        let room = form_of(&scripts, &script, cx)
            .read_with(cx, |form, cx| form.focus_handle(8, cx))
            .unwrap();
        assert!(cx.update(|window, _| room.is_focused(window)));
        jump(1, cx);
        assert!(
            focused(&offset, cx),
            "stepping past the last input wraps to the first"
        );

        offset.update(cx, |input, cx| input.set_text("3", cx));
        cx.run_until_parked();
        assert_eq!(errors(cx), 1);

        scripts.update(cx, |scripts, cx| {
            let end = scripts
                .library_navigation(cx)
                .unwrap()
                .detail
                .max_offset()
                .y;
            scripts
                .library_navigation(cx)
                .unwrap()
                .detail
                .set_offset(gpui::point(px(0.0), -end));
            cx.notify();
        });
        cx.run_until_parked();
        let (viewport, buy, scrolled, clearance) = scripts.read_with(cx, |scripts, cx| {
            let scroll = &scripts.library_navigation(cx).unwrap().detail;
            (
                scroll.bounds(),
                scroll.bounds_for_item(9).unwrap(),
                scroll.offset().y,
                error_bar_clearance(cx.theme()),
            )
        });
        assert!(
            buy.bottom() + scrolled <= viewport.bottom() - clearance,
            "scrolled to the end, Buy clears the bar and its fade: {buy:?} in {viewport:?} at {scrolled:?}"
        );
        fs::remove_dir_all(temp).unwrap();
    }

    #[gpui::test]
    fn tabbing_through_inputs_keeps_the_focused_field_in_view(cx: &mut gpui::TestAppContext) {
        let mut random = [0; 8];
        getrandom::getrandom(&mut random).unwrap();
        let temp = std::env::temp_dir().join(format!("mira-tab-{:x}", u64::from_ne_bytes(random)));
        let script = temp.join("scripts/inputs.ts");
        fs::create_dir_all(script.parent().unwrap()).unwrap();
        fs::write(&script, include_str!("../../examples/inputs.ts")).unwrap();
        cx.update(mira_ui::init);
        let (scripts, cx) = cx.add_window_view(|window, cx| {
            crate::settings::init(temp.join("settings.json"), |_| {}, cx);
            crate::packages::init(
                temp.join("packages"),
                temp.join("skua"),
                temp.join("github-token"),
                cx,
            );
            crate::script_inputs::init(temp.join("inputs.json"), cx);
            window.activate_window();
            let client = Client::empty_for_tests(&temp, cx);
            ScriptsWindow::new(
                client,
                temp.join("scripts"),
                temp.join("types"),
                Target::Selected,
                window,
                cx,
            )
        });
        cx.simulate_resize(gpui::size(px(MIN_WIDTH), px(MIN_HEIGHT)));
        cx.run_until_parked();
        let input = |field: usize, cx: &mut gpui::VisualTestContext| {
            form_of(&scripts, &script, cx)
                .read_with(cx, |form, _| form.text(field).expect("a text field"))
        };
        let (name, offset) = (input(0, cx), input(4, cx));
        cx.update(|window, cx| window.focus(&name.focus_handle(cx), cx));
        cx.run_until_parked();
        for _ in 0..4 {
            cx.simulate_keystrokes("tab");
            cx.run_until_parked();
        }
        assert!(cx.update(|window, cx| offset.focus_handle(cx).is_focused(window)));
        let at_offset = scripts.read_with(cx, |scripts, cx| {
            scripts.library_navigation(cx).unwrap().detail.offset().y
        });
        assert!(
            at_offset < px(0.0),
            "Offset is below the fold, so tabbing to it scrolls"
        );
        for _ in 0..3 {
            cx.simulate_keystrokes("tab");
            cx.run_until_parked();
        }
        let at_mode = scripts.read_with(cx, |scripts, cx| {
            scripts.library_navigation(cx).unwrap().detail.offset().y
        });
        assert!(
            at_mode < at_offset,
            "tabbing on to Mode scrolls further, even with Offset still marked invalid"
        );
        fs::remove_dir_all(temp).unwrap();
    }

    #[gpui::test]
    fn a_long_source_name_leaves_room_for_its_problem_mark(cx: &mut gpui::TestAppContext) {
        let mut random = [0; 8];
        getrandom::getrandom(&mut random).unwrap();
        let temp =
            std::env::temp_dir().join(format!("mira-long-source-{:x}", u64::from_ne_bytes(random)));
        fs::create_dir_all(temp.join("scripts")).unwrap();
        let missing = temp.join("a folder whose name is far wider than the sidebar row");
        cx.update(mira_ui::init);
        let (scripts, cx) = cx.add_window_view(|window, cx| {
            crate::settings::init(temp.join("settings.json"), |_| {}, cx);
            crate::settings::add_script_folder(missing.clone(), cx);
            crate::packages::init(
                temp.join("packages"),
                temp.join("skua"),
                temp.join("github-token"),
                cx,
            );
            crate::script_inputs::init(temp.join("inputs.json"), cx);
            window.activate_window();
            let client = Client::empty_for_tests(&temp, cx);
            ScriptsWindow::new(
                client,
                temp.join("scripts"),
                temp.join("types"),
                Target::Selected,
                window,
                cx,
            )
        });
        cx.simulate_resize(gpui::size(px(MIN_WIDTH), px(MIN_HEIGHT)));
        cx.run_until_parked();
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
        let list = scripts.read_with(cx, |scripts, _| scripts.folder_scroll.bounds());
        let mark = cx.debug_bounds("source-mark").unwrap();
        assert!(
            mark.right() <= list.right() - px(8.0),
            "the problem mark stays inside the sources list: {mark:?} in {list:?}"
        );
        fs::remove_dir_all(temp).unwrap();
    }

    #[gpui::test]
    fn arrowing_through_sources_keeps_the_selected_one_in_view(cx: &mut gpui::TestAppContext) {
        let mut random = [0; 8];
        getrandom::getrandom(&mut random).unwrap();
        let temp =
            std::env::temp_dir().join(format!("mira-arrow-{:x}", u64::from_ne_bytes(random)));
        let folders: Vec<PathBuf> = (0..8)
            .map(|index| temp.join(format!("folder-{index}")))
            .collect();
        for folder in folders.iter().chain([&temp.join("scripts")]) {
            fs::create_dir_all(folder).unwrap();
            fs::write(folder.join("hunt.ts"), "").unwrap();
        }
        cx.update(mira_ui::init);
        let (scripts, cx) = cx.add_window_view(|window, cx| {
            crate::settings::init(temp.join("settings.json"), |_| {}, cx);
            for folder in &folders {
                crate::settings::add_script_folder(folder.clone(), cx);
            }
            crate::packages::init(
                temp.join("packages"),
                temp.join("skua"),
                temp.join("github-token"),
                cx,
            );
            crate::script_inputs::init(temp.join("inputs.json"), cx);
            window.activate_window();
            let client = Client::empty_for_tests(&temp, cx);
            ScriptsWindow::new(
                client,
                temp.join("scripts"),
                temp.join("types"),
                Target::Selected,
                window,
                cx,
            )
        });
        cx.simulate_resize(gpui::size(px(MIN_WIDTH), px(MIN_HEIGHT)));
        cx.run_until_parked();
        cx.simulate_click(gpui::point(px(100.0), px(222.0)), gpui::Modifiers::none());
        cx.run_until_parked();
        for _ in 0..4 {
            cx.simulate_keystrokes("down");
            cx.run_until_parked();
        }
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
        let shown = scripts.read_with(cx, |scripts, _| scripts.page.clone());
        assert_eq!(shown, Page::Library(Some(folders[3].clone())));
        let (viewport, row) = scripts.read_with(cx, |scripts, _| {
            let scroll = &scripts.folder_scroll;
            let laid_out = scroll.bounds_for_item(4).unwrap();
            (
                scroll.bounds(),
                laid_out.top() + scroll.offset().y..laid_out.bottom() + scroll.offset().y,
            )
        });
        let fade = cx.update(|_, cx| cx.theme().typography.body_line);
        assert!(
            row.start >= viewport.top() && row.end <= viewport.bottom() - fade,
            "the selected folder sits fully in view above the fade: {row:?} in {viewport:?}"
        );
        fs::remove_dir_all(temp).unwrap();
    }

    #[test]
    fn sources_with_the_same_name_show_the_nearest_folder_that_tells_them_apart() {
        let rows = |rows: &[(&str, &[&str])]| -> Vec<(SharedString, Vec<String>)> {
            rows.iter()
                .map(|(name, segments)| {
                    (
                        SharedString::from(*name),
                        segments.iter().map(|segment| segment.to_string()).collect(),
                    )
                })
                .collect()
        };
        assert_eq!(
            qualifiers(&rows(&[
                ("scripts", &["Mira", "Documents", "~"]),
                ("scripts", &["aqw", "~"]),
                ("community", &["aqw", "~"]),
            ])),
            [Some("Mira".into()), Some("aqw".into()), None]
        );
        assert_eq!(
            qualifiers(&rows(&[
                ("scripts", &["Mira", "a", "~"]),
                ("scripts", &["Mira", "b", "~"]),
            ])),
            [Some("a/Mira".into()), Some("b/Mira".into())]
        );
    }

    #[test]
    fn long_paths_drop_whole_folders_from_the_middle() {
        let fits = |limit: usize| move |text: &str| text.chars().count() <= limit;
        let path = "~/Documents/Mira/packages/story-scripts/scripts/merge/yulgar-merge.ts";
        assert_eq!(fit_path(path, fits(100)), path);
        assert_eq!(
            fit_path(path, fits(50)),
            "~/Documents/…/scripts/merge/yulgar-merge.ts"
        );
        assert_eq!(fit_path(path, fits(30)), "~/Documents/…/yulgar-merge.ts");
        assert_eq!(fit_path(path, fits(20)), "…/yulgar-merge.ts");
        assert_eq!(
            fit_path("/Volumes/aqw/community/bosses/dage.ts", fits(30)),
            "/Volumes/…/bosses/dage.ts"
        );
        assert_eq!(
            fit_path("~/Documents/dage.ts", fits(5)),
            "~/Documents/dage.ts"
        );
    }
}
