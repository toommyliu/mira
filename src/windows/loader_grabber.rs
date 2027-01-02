use std::collections::{HashMap, HashSet};

use gpui::{
    AnyElement, App, AppContext as _, ClipboardItem, Context, Div, Entity, EntityId, FocusHandle,
    FontWeight, Hsla, InteractiveElement as _, IntoElement, ParentElement as _, Pixels, Render,
    ScrollHandle, SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, Task,
    WeakEntity, Window, div, prelude::FluentBuilder as _, px, size,
};
use mira_ui::{
    ActiveTheme as _, FOCUS_SCOPE, PointerCursor as _, StyledExt as _, Theme,
    components::Empty,
    h_flex,
    primitives::{
        Align, Badge, Button, Checkbox, CheckedState, ContextMenu, Dialog, DropdownMenu, Icon,
        Input, InputEvent, ListItem, MenuItem, Scrollbar, Spinner, Tab, Tabs, VirtualList,
        VirtualListState,
        button::{Joined, Size, Variant},
        icon,
        text_field::Find,
    },
    theme::tabular,
    v_flex,
};

use super::{
    Client,
    client::CloseSession,
    file_panel,
    form::LABEL_WIDTH,
    inputs_form::status_text,
    shown_tab::{self, Followed, ShownTab, TabBinding, TabTool, ToolTarget, watch_changes},
    single_window::Spec,
};
use crate::{
    automation::{quests::Registered, register_items},
    bridge::BridgeError,
    domain::{
        grabber::{
            Act, Entry, GrabAction, GrabGroup, GrabJob, GrabLine, GrabReply, GrabSnapshot,
            GrabSource, Heading, Load, LoadKind, grouped, percent,
        },
        inventory::ItemQuery,
        world::Location,
    },
    session::Command,
    settings,
    tabs::presence::PresenceChanged,
};

const WIDTH: f32 = 880.0;
const HEIGHT: f32 = 640.0;
const MIN_WIDTH: f32 = 720.0;
const MIN_HEIGHT: f32 = 420.0;

const SEARCH: Pixels = px(200.0);
const META: Pixels = px(96.0);
const ID: Pixels = px(68.0);
const MAX_SEARCH: usize = 64;
const LINE: &str = "grab-line";
const SETTLE: std::time::Duration = std::time::Duration::from_millis(100);

pub(super) fn open(client: Entity<Client>, target: ToolTarget, cx: &mut App) {
    shown_tab::open(
        Spec {
            name: "the loader/grabber",
            title: "Loader/grabber",
            size: size(px(WIDTH), px(HEIGHT)),
            min_size: size(px(MIN_WIDTH), px(MIN_HEIGHT)),
            root: |grabber: &LoaderGrabber| &grabber.focus,
        },
        client,
        target,
        |client, target, window, cx| cx.new(|cx| LoaderGrabber::new(client, target, window, cx)),
        cx,
    );
}

enum Problem {
    NotInGame,
    Failed(SharedString),
}

enum Drops {
    Reading { _task: Task<()> },
    Ready(GrabGroup),
    Unavailable,
}

struct Outcome {
    text: SharedString,
    failed: bool,
}

impl Outcome {
    fn done(text: impl Into<SharedString>) -> Self {
        Self {
            text: text.into(),
            failed: false,
        }
    }

    fn failed(text: impl Into<SharedString>) -> Self {
        Self {
            text: text.into(),
            failed: true,
        }
    }

    fn color(&self, theme: &Theme) -> Hsla {
        if self.failed {
            theme.destructive
        } else {
            theme.muted_foreground
        }
    }
}

struct Loader {
    input: Entity<Input>,
    problem: Option<SharedString>,
    loading: Option<Task<()>>,
    _events: Subscription,
}

impl Loader {
    fn new(
        kind: LoadKind,
        label: &'static str,
        source: GrabSource,
        cx: &mut Context<LoaderGrabber>,
    ) -> Self {
        let input = cx.new(|cx| {
            Input::new(label, cx)
                .placeholder(kind.placeholder())
                .small()
        });
        let events = cx.subscribe(&input, move |this, input, event, cx| match event {
            InputEvent::Changed => {
                input.update(cx, |input, cx| input.set_invalid(false, cx));
                if let Some(loader) = this.loader_mut(source) {
                    loader.problem = None;
                }
                cx.notify();
            }
            InputEvent::Submitted => this.load(source, kind, cx),
        });
        Self {
            input,
            problem: None,
            loading: None,
            _events: events,
        }
    }

    fn reset(&mut self, cx: &mut App) {
        self.problem = None;
        self.loading = None;
        self.input
            .update(cx, |input, cx| input.set_invalid(false, cx));
    }
}

struct ShopWarning {
    load: Load,
    quiet: bool,
}

struct Listed {
    quests: Vec<i32>,
    drops: Vec<ItemQuery>,
}

impl Listed {
    fn has(&self, act: &Act) -> bool {
        match act {
            Act::Register { quest_id } => self.quests.contains(quest_id),
            Act::RegisterDrop { item_id, name } => self.has_drop(Some(*item_id), name),
            Act::Game(_) => false,
        }
    }

    fn has_drop(&self, item_id: Option<i32>, name: &str) -> bool {
        self.drops.iter().any(|known| known.picks(item_id, name))
    }
}

pub(super) struct LoaderGrabber {
    client: Followed,
    focus: FocusHandle,
    tab: ToolTarget,
    shown: Option<ShownTab>,
    shop: Loader,
    quests: Loader,
    search: Entity<Input>,
    source: GrabSource,
    snapshot: Option<GrabSnapshot>,
    shelved: HashMap<GrabSource, GrabSnapshot>,
    problem: Option<Problem>,
    sources: HashMap<(EntityId, SelectionSource), SourceNavigation>,
    drops: HashMap<i64, Drops>,
    refusal: Option<(i64, SharedString)>,
    reading: Option<Task<()>>,
    watching: Option<Task<()>>,
    acting: Option<(Act, Task<()>)>,
    refreshing: Option<Task<()>>,
    opened: HashSet<i32>,
    located: Option<Location>,
    status: Option<Outcome>,
    taking: Option<Task<()>>,
    shop_warning: Option<ShopWarning>,
    _location: Option<Subscription>,
    _subscriptions: [Subscription; 2],
}

#[derive(PartialEq, Eq, Hash)]
enum SelectionSource {
    Items(GrabSource),
    Monsters(String),
}

#[derive(Default)]
struct SourceNavigation {
    selected: Option<i64>,
    results: VirtualListState,
    inspector: ScrollHandle,
}

impl TabTool for LoaderGrabber {
    fn binding(&mut self) -> TabBinding<'_> {
        TabBinding {
            client: &mut self.client,
            target: &mut self.tab,
            shown: &mut self.shown,
        }
    }

    fn show(&mut self, cx: &mut Context<Self>) {
        let switched = shown_tab::refresh(
            self,
            |automation, cx| {
                vec![
                    watch_changes(automation.watch_drops(), cx),
                    watch_changes(automation.watch_quests(), cx),
                ]
            },
            cx,
        );
        let player = self.shown.as_ref().and_then(ShownTab::player);
        let location = self.shown_location(cx);
        if !switched {
            self.follow(location, cx);
            return;
        }
        self._location = player.map(|view| {
            cx.subscribe(&view, |this, _, _: &PresenceChanged, cx| {
                let location = this.shown_location(cx);
                this.follow(location, cx);
            })
        });
        self.located = location;
        self.shelved.clear();
        self.drops.clear();
        self.shop.reset(cx);
        self.quests.reset(cx);
        self.refusal = None;
        self.acting = None;
        self.status = None;
        self.taking = None;
        self.shop_warning = None;
        self.start_over(cx);
    }
}

impl LoaderGrabber {
    fn new(
        client: Entity<Client>,
        tab: ToolTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let search = cx.new(|cx| {
            Input::new("Search", cx)
                .placeholder("Search names and IDs")
                .search()
                .max_length(MAX_SEARCH)
        });
        let subscriptions = [
            cx.subscribe(&search, |_, _, event, cx| {
                if let InputEvent::Changed = event {
                    cx.notify();
                }
            }),
            cx.observe_window_activation(window, |this, window, cx| {
                if window.is_window_active() {
                    this.read(cx);
                }
            }),
        ];
        let mut grabber = Self {
            client: Followed::new(client, cx),
            focus: cx.focus_handle(),
            tab,
            shown: None,
            shop: Loader::new(LoadKind::Shop, "Shop ID", GrabSource::Shop, cx),
            quests: Loader::new(LoadKind::Quests, "Quest IDs", GrabSource::Quests, cx),
            search,
            source: GrabSource::Shop,
            snapshot: None,
            shelved: HashMap::new(),
            problem: None,
            sources: HashMap::new(),
            drops: HashMap::new(),
            refusal: None,
            reading: None,
            watching: None,
            acting: None,
            refreshing: None,
            opened: HashSet::new(),
            located: None,
            status: None,
            taking: None,
            shop_warning: None,
            _location: None,
            _subscriptions: subscriptions,
        };
        grabber.show(cx);
        grabber
    }

    fn shown_location(&self, cx: &App) -> Option<Location> {
        self.shown
            .as_ref()
            .and_then(ShownTab::player)
            .and_then(|view| view.read(cx).bar.location().cloned())
    }

    fn follow(&mut self, location: Option<Location>, cx: &mut Context<Self>) {
        if location == self.located {
            return;
        }
        let map = |location: &Option<Location>| location.as_ref().map(|at| at.map.clone());
        let new_map = map(&location) != map(&self.located);
        let entered_or_left = location.is_some() != self.located.is_some();
        self.located = location;
        if new_map {
            self.shelved.remove(&GrabSource::Monsters);
            self.drops.clear();
        }
        if entered_or_left {
            self.shelved.clear();
        }
        if entered_or_left || (new_map && self.source == GrabSource::Monsters) {
            self.start_over(cx);
        } else if self.source == GrabSource::Monsters {
            self.read(cx);
        }
    }

    fn loader_mut(&mut self, source: GrabSource) -> Option<&mut Loader> {
        match source {
            GrabSource::Shop => Some(&mut self.shop),
            GrabSource::Quests => Some(&mut self.quests),
            _ => None,
        }
    }

    fn send<T>(
        &self,
        job: impl FnOnce(GrabReply<T>) -> GrabJob,
        cx: &mut Context<Self>,
    ) -> Option<super::PlayerReply<Result<T, BridgeError>>> {
        let view = self.shown.as_ref()?.player()?;
        Some(view.read(cx).request(|reply| Command::Grabber(job(reply))))
    }

    fn start_over(&mut self, cx: &mut Context<Self>) {
        self.snapshot = None;
        self.open_source(self.source, cx);
    }

    fn open_source(&mut self, source: GrabSource, cx: &mut Context<Self>) {
        if source != self.source {
            self.search.update(cx, |search, cx| search.set_text("", cx));
            if let Some(left) = self.snapshot.take() {
                self.shelved.insert(self.source, left);
            }
            self.snapshot = self.shelved.remove(&source);
        }
        self.source = source;
        self.refreshing = None;
        self.problem = None;
        self.refusal = None;
        self.status = None;
        self.opened.clear();
        self.read(cx);
        self.watch(cx);
    }

    fn watch(&mut self, cx: &mut Context<Self>) {
        self.watching = None;
        let Some(view) = self.shown.as_ref().and_then(ShownTab::player) else {
            return;
        };
        let (changed, changes) = async_channel::bounded(1);
        let source = self.source;
        view.update(cx, |view, _| {
            view.command(Command::Grabber(GrabJob::Watch { source, changed }))
        });
        self.watching = Some(cx.spawn(async move |this, cx| {
            while changes.recv().await.is_ok() {
                cx.background_executor().timer(SETTLE).await;
                let _ = changes.try_recv();
                if this
                    .update(cx, |this, cx| {
                        if source == GrabSource::Monsters {
                            if let Some(key) = this.selected() {
                                this.refresh_counts(key, cx);
                            }
                        } else {
                            this.read(cx);
                        }
                    })
                    .is_err()
                {
                    return;
                }
            }
        }));
    }

    fn read(&mut self, cx: &mut Context<Self>) {
        let source = self.source;
        let Some(answer) = self.send(|reply| GrabJob::Read { source, reply }, cx) else {
            self.reading = None;
            cx.notify();
            return;
        };
        self.reading = Some(cx.spawn(async move |this, cx| {
            let result = answer.recv().await;
            let _ = this.update(cx, |this, cx| {
                this.reading = None;
                match result {
                    Ok(Ok(Some(snapshot))) => this.take(snapshot, cx),
                    Ok(Ok(None)) => {
                        this.snapshot = None;
                        this.problem = Some(Problem::NotInGame);
                    }
                    Ok(Err(error)) => {
                        this.problem = Some(Problem::Failed(error.to_string().into()))
                    }
                    Err(_) => {}
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn take(&mut self, snapshot: GrabSnapshot, cx: &mut Context<Self>) {
        self.problem = None;
        self.snapshot = Some(snapshot);
        let selected = self
            .selection_key()
            .and_then(|scope| self.sources.entry(scope).or_default().selected);
        if let Some(key) = selected {
            self.follow_drops(key, cx);
        }
    }

    fn selected(&self) -> Option<i64> {
        self.navigation()?.selected
    }

    fn navigation(&self) -> Option<&SourceNavigation> {
        self.sources.get(&self.selection_key()?)
    }

    fn selection_key(&self) -> Option<(EntityId, SelectionSource)> {
        let target = self.shown.as_ref()?.id;
        let source = match self.source {
            GrabSource::Monsters => {
                let map = self.snapshot.as_ref()?.map.as_ref()?;
                if map != &self.located.as_ref()?.map {
                    return None;
                }
                SelectionSource::Monsters(map.clone())
            }
            source => SelectionSource::Items(source),
        };
        Some((target, source))
    }

    fn entry(&self, key: i64) -> Option<&Entry> {
        self.snapshot
            .as_ref()?
            .entries
            .iter()
            .find(|entry| entry.key == key)
    }

    fn select(&mut self, key: i64, cx: &mut Context<Self>) {
        let Some(scope) = self.selection_key() else {
            return;
        };
        let navigation = self.sources.entry(scope).or_default();
        if navigation.selected.replace(key) != Some(key) {
            navigation.inspector = ScrollHandle::new();
            self.refusal = None;
            self.opened.clear();
        }
        self.follow_drops(key, cx);
        cx.notify();
    }

    fn follow_drops(&mut self, key: i64, cx: &mut Context<Self>) {
        if self.source != GrabSource::Monsters {
            return;
        }
        match self.drops.get(&key) {
            Some(Drops::Reading { .. }) => return,
            Some(Drops::Ready(_)) => return self.refresh_counts(key, cx),
            _ => {}
        }
        let Some(mon_map_id) = self.entry(key).and_then(|entry| entry.drops_from) else {
            return;
        };
        let Some(answer) = self.send(|reply| GrabJob::Drops { mon_map_id, reply }, cx) else {
            return;
        };
        let task = cx.spawn(async move |this, cx| {
            let result = answer.recv().await;
            let _ = this.update(cx, |this, cx| {
                let drops = match result {
                    Ok(Ok(Some(group))) => Drops::Ready(group),
                    _ => Drops::Unavailable,
                };
                this.drops.insert(key, drops);
                cx.notify();
            });
        });
        self.drops.insert(key, Drops::Reading { _task: task });
    }

    fn refresh_counts(&mut self, key: i64, cx: &mut Context<Self>) {
        let Some(Drops::Ready(group)) = self.drops.get(&key) else {
            return;
        };
        if group.lines.is_empty() || self.entry(key).is_none() {
            return;
        }
        let ids = group.lines.iter().filter_map(|line| line.item_id).collect();
        let Some(answer) = self.send(|reply| GrabJob::Holdings { ids, reply }, cx) else {
            return;
        };
        self.refreshing = Some(cx.spawn(async move |this, cx| {
            let Ok(Ok(held)) = answer.recv().await else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                if let Some(Drops::Ready(group)) = this.drops.get_mut(&key)
                    && group.refresh_drops(&held)
                {
                    cx.notify();
                }
            });
        }));
    }

    fn extra_loads(&self, cx: &App) -> bool {
        self.shown
            .as_ref()
            .and_then(ShownTab::player)
            .is_none_or(|view| view.read(cx).session.standard().is_some())
    }

    fn load(&mut self, source: GrabSource, kind: LoadKind, cx: &mut Context<Self>) {
        if matches!(kind, LoadKind::HairShop | LoadKind::ArmorCustomizer) && !self.extra_loads(cx) {
            return;
        }
        let Some(loader) = self.loader_mut(source) else {
            return;
        };
        if loader.loading.is_some() {
            return;
        }
        let text = loader.input.read(cx).text().to_owned();
        if kind.takes_ids() && text.trim().is_empty() {
            return;
        }
        let load = match kind.parse(&text) {
            Ok(load) => load,
            Err(problem) => {
                loader.problem = Some(problem.message().into());
                loader
                    .input
                    .update(cx, |input, cx| input.set_invalid(true, cx));
                cx.notify();
                return;
            }
        };
        if matches!(load, Load::Shop(_)) && settings::shop_warning(cx) {
            self.shop_warning = Some(ShopWarning { load, quiet: false });
            cx.notify();
            return;
        }
        self.start(source, load, cx);
    }

    fn confirm_shop_warning(&mut self, cx: &mut Context<Self>) {
        let Some(warning) = self.shop_warning.take() else {
            return;
        };
        if warning.quiet {
            settings::set_shop_warning(false, cx);
        }
        self.start(GrabSource::Shop, warning.load, cx);
    }

    fn dismiss_shop_warning(&mut self, cx: &mut Context<Self>) {
        self.shop_warning = None;
        cx.notify();
    }

    fn start(&mut self, source: GrabSource, load: Load, cx: &mut Context<Self>) {
        let described = describe(&load);
        let lists = matches!(load, Load::Shop(_) | Load::Quests(_));
        let first = match &load {
            Load::Quests(ids) => ids.first().map(|id| i64::from(*id)),
            _ => None,
        };
        let Some(answer) = self.send(|reply| GrabJob::Load { load, reply }, cx) else {
            return;
        };
        let task = cx.spawn(async move |this, cx| {
            let result = answer.recv().await;
            let _ = this.update(cx, |this, cx| {
                let problem = match result {
                    Ok(Ok(true)) => None,
                    Ok(Ok(false)) => Some(format!("Couldn't load {described}")),
                    Ok(Err(error)) => Some(error.to_string()),
                    Err(_) => Some("The tab closed".to_owned()),
                };
                let refresh = lists && problem.is_none() && this.source == source;
                if let Some(loader) = this.loader_mut(source) {
                    loader.loading = None;
                    loader.problem = problem.map(SharedString::from);
                }
                if refresh {
                    if let Some(scope) = this.selection_key() {
                        if let Some(key) = first {
                            this.sources.insert(
                                scope,
                                SourceNavigation {
                                    selected: Some(key),
                                    ..Default::default()
                                },
                            );
                        } else {
                            this.sources.remove(&scope);
                        }
                    }
                    this.open_source(source, cx);
                }
                cx.notify();
            });
        });
        if let Some(loader) = self.loader_mut(source) {
            loader.problem = None;
            loader.loading = Some(task);
        }
        cx.notify();
    }

    fn act(&mut self, act: Act, cx: &mut Context<Self>) {
        let Some(automation) = self.shown.as_ref().and_then(ShownTab::active_automation) else {
            return;
        };
        let action = match act {
            Act::Register { quest_id } => {
                automation.update_quests(|state| {
                    state.register([Registered {
                        quest_id,
                        reward_item_id: None,
                    }])
                });
                cx.notify();
                return;
            }
            Act::RegisterDrop { item_id, name } => {
                automation.update_drops(|state| {
                    if !state.items.contains(&ItemQuery::ItemId { item_id }) {
                        register_items(&mut state.items, vec![ItemQuery::Name(name.into())]);
                    }
                });
                cx.notify();
                return;
            }
            Act::Game(action) => action,
        };
        let Some(key) = self.selected().filter(|key| self.entry(*key).is_some()) else {
            return;
        };
        if self.acting.is_some() {
            return;
        }
        let request = action.clone();
        let Some(answer) = self.send(
            |reply| GrabJob::Act {
                action: request,
                reply,
            },
            cx,
        ) else {
            return;
        };
        self.refusal = None;
        let attempted = action.clone();
        let task = cx.spawn(async move |this, cx| {
            let result = answer.recv().await;
            let _ = this.update(cx, |this, cx| {
                this.acting = None;
                let refusal = match result {
                    Ok(Ok(true)) => None,
                    Ok(Ok(false)) => Some(attempted.failed().into()),
                    Ok(Err(error)) => Some(error.to_string().into()),
                    Err(_) => Some("The tab closed".into()),
                };
                this.refusal = refusal.map(|text| (key, text));
                this.read(cx);
            });
        });
        self.acting = Some((Act::Game(action), task));
        cx.notify();
    }

    fn copy(&mut self, text: String, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.status = Some(Outcome::done("Copied"));
        cx.notify();
    }

    fn take_all(&mut self, save: bool, window: &Window, cx: &mut Context<Self>) {
        let source = self.source;
        let Some(answer) = self.send(|reply| GrabJob::Raw { source, reply }, cx) else {
            return;
        };
        self.status = None;
        self.taking = Some(cx.spawn_in(window, async move |this, cx| {
            let text = match answer.recv().await {
                Ok(Ok(Some(text))) => Ok(text),
                Ok(Ok(None)) if save => Err("Nothing to export".to_owned()),
                Ok(Ok(None)) => Err("Nothing to copy".to_owned()),
                Ok(Err(error)) => Err(error.to_string()),
                Err(_) => Err("The tab closed".to_owned()),
            };
            let outcome = match (text, save) {
                (Err(problem), _) => Some(Outcome::failed(problem)),
                (Ok(text), false) => this
                    .update(cx, |_, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(text));
                    })
                    .ok()
                    .map(|()| Outcome::done("Copied")),
                (Ok(text), true) => {
                    let name = format!("{}.json", source.name().to_lowercase().replace(' ', "-"));
                    let Ok(chosen) = cx.update(|window, cx| file_panel::save(&name, window, cx))
                    else {
                        return;
                    };
                    match chosen.await {
                        Some(path) => Some(
                            match cx
                                .background_spawn(async move { std::fs::write(&path, text) })
                                .await
                            {
                                Ok(()) => Outcome::done("Saved"),
                                Err(error) => Outcome::failed(format!("Couldn't save: {error}")),
                            },
                        ),
                        None => None,
                    }
                }
            };
            let _ = this.update(cx, |this, cx| {
                this.taking = None;
                this.status = outcome;
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn toggle_details(&mut self, item_id: i32, cx: &mut Context<Self>) {
        if !self.opened.remove(&item_id) {
            self.opened.insert(item_id);
        }
        cx.notify();
    }

    fn listed(&self) -> Listed {
        match &self.shown {
            Some(shown) => Listed {
                quests: shown
                    .automation
                    .quests()
                    .quests
                    .iter()
                    .map(|registered| registered.quest_id)
                    .collect(),
                drops: shown.automation.drops().items,
            },
            None => Listed {
                quests: Vec::new(),
                drops: Vec::new(),
            },
        }
    }

    fn shown_entries(&self, cx: &App) -> Vec<Entry> {
        self.listed_entries(cx).cloned().collect()
    }

    fn listed_entries<'a>(&'a self, cx: &App) -> impl Iterator<Item = &'a Entry> + 'a {
        let query = self.search.read(cx).text().trim().to_lowercase();
        self.snapshot
            .iter()
            .flat_map(|snapshot| &snapshot.entries)
            .filter(move |entry| {
                query.is_empty()
                    || entry.name.to_lowercase().contains(&query)
                    || entry.id.contains(&query)
            })
    }

    fn toolbar(&self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let this = cx.weak_entity();
        let selected = GrabSource::ALL
            .iter()
            .position(|source| *source == self.source)
            .unwrap_or_default();
        let sources = Tabs::new("grab-sources", "Sources", GrabSource::ALL.len(), |index| {
            Tab::new(GrabSource::ALL[index].name())
        })
        .line()
        .selected(selected)
        .on_select(move |index, _, cx| {
            let _ = this.update(cx, |this, cx| {
                if this.source != GrabSource::ALL[index] {
                    this.open_source(GrabSource::ALL[index], cx);
                }
            });
        });
        theme
            .toolbar()
            .child(div().flex_none().child(sources))
            .child(div().flex_1())
            .child(div().w(SEARCH).min_w(px(120.0)).child(self.search.clone()))
    }

    fn source_header(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<Div> {
        let loader = match self.source {
            GrabSource::Shop => &self.shop,
            GrabSource::Quests => &self.quests,
            _ => return None,
        };
        let layout = theme.layout;
        let typography = theme.typography;
        let (name, facts) = match (self.source, &self.snapshot) {
            (
                GrabSource::Shop,
                Some(GrabSnapshot {
                    heading: Some(Heading { name, facts }),
                    ..
                }),
            ) => (Some(name.clone()), Some(facts.clone())),
            (GrabSource::Quests, Some(snapshot)) => match snapshot.entries.len() {
                0 => (None, None),
                count => (Some(super::manager::plural(count, "quest")), None),
            },
            _ => (None, None),
        };
        let detail = match &loader.problem {
            Some(problem) => div().text_color(theme.destructive).child(problem.clone()),
            None => div()
                .truncate()
                .text_color(theme.muted_foreground)
                .children(facts),
        };
        Some(
            h_flex()
                .flex_none()
                .gap(layout.space(2.0))
                .pl(layout.space(5.0))
                .pr(layout.space(3.0))
                .pt(layout.space(3.0))
                .pb(layout.space(2.0))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .self_start()
                        .children(name.map(|name| {
                            div()
                                .id("grab-source-title")
                                .role(gpui::Role::Heading)
                                .aria_level(1)
                                .truncate()
                                .text_title(typography)
                                .child(name)
                        }))
                        .child(detail.text_caption(typography)),
                )
                .child(self.loader_fields(loader, theme, cx)),
        )
    }

    fn loader_fields(&self, loader: &Loader, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let layout = theme.layout;
        let source = self.source;
        let busy = loader.loading.is_some();
        let empty = loader.input.read(cx).text().trim().is_empty();
        let load = Button::new(("load", source as usize), "Load")
            .size(Size::Small)
            .busy(busy)
            .disabled(empty)
            .on_click(cx.listener(move |this, _, _, cx| {
                let kind = match source {
                    GrabSource::Quests => LoadKind::Quests,
                    _ => LoadKind::Shop,
                };
                this.load(source, kind, cx)
            }));
        let control = if source == GrabSource::Shop && self.extra_loads(cx) {
            let this = cx.weak_entity();
            let more = DropdownMenu::new("load-more")
                .trigger(
                    Button::icon("load-more-trigger", Icon::ChevronDown, "Other loads")
                        .variant(Variant::Secondary)
                        .size(Size::Small)
                        .joined(Joined::Previous)
                        .disabled(busy)
                        .hide_tooltip(),
                )
                .align(Align::End)
                .items(move |_, _| {
                    [
                        ("Load as hair shop", LoadKind::HairShop, empty),
                        ("Open armor customizer", LoadKind::ArmorCustomizer, false),
                    ]
                    .into_iter()
                    .map(|(label, kind, off)| {
                        let this = this.clone();
                        MenuItem::action(label, move |_, cx| {
                            let _ =
                                this.update(cx, |this, cx| this.load(GrabSource::Shop, kind, cx));
                        })
                        .disabled(off)
                    })
                    .collect()
                });
            h_flex()
                .child(load.joined(Joined::Next))
                .child(more)
                .into_any_element()
        } else {
            load.into_any_element()
        };
        h_flex()
            .flex_none()
            .gap(layout.space(2.0))
            .child(
                div()
                    .w(px(if source == GrabSource::Shop {
                        120.0
                    } else {
                        160.0
                    }))
                    .child(loader.input.clone()),
            )
            .child(control)
    }

    fn shop_warning_dialog(&self, cx: &mut Context<Self>) -> Dialog {
        let warning = self.shop_warning.as_ref();
        let title = warning.map_or_else(String::new, |warning| {
            format!("Load {}?", describe(&warning.load))
        });
        let quiet = if warning.is_some_and(|warning| warning.quiet) {
            CheckedState::Checked
        } else {
            CheckedState::Unchecked
        };
        let toggling = cx.weak_entity();
        let closing = cx.weak_entity();
        Dialog::new("shop-warning", warning.is_some(), title)
            .alert()
            .description("Make sure you're in the correct map when loading this shop.")
            .footer_start_slot(
                Checkbox::new("shop-warning-quiet", "Don't warn me again", quiet).on_toggle(
                    move |on, _, cx| {
                        let _ = toggling.update(cx, |this, cx| {
                            if let Some(warning) = &mut this.shop_warning {
                                warning.quiet = on;
                            }
                            cx.notify();
                        });
                    },
                ),
            )
            .action(
                Button::new("shop-warning-cancel", "Cancel")
                    .on_click(cx.listener(|this, _, _, cx| this.dismiss_shop_warning(cx))),
            )
            .action(
                Button::new("shop-warning-load", "Load")
                    .variant(Variant::Primary)
                    .on_click(cx.listener(|this, _, _, cx| this.confirm_shop_warning(cx))),
            )
            .on_close(move |_, cx| {
                let _ = closing.update(cx, |this, cx| this.dismiss_shop_warning(cx));
            })
    }

    fn list_column(
        &self,
        theme: &Theme,
        navigation: Option<&SourceNavigation>,
        cx: &mut Context<Self>,
    ) -> Div {
        let layout = theme.layout;
        let entries = self.shown_entries(cx);
        let body = match (&self.snapshot, &self.problem) {
            (None, Some(problem)) => centered(problem_note(problem)),
            (None, None) => div()
                .flex()
                .flex_1()
                .items_center()
                .justify_center()
                .child(Spinner::new(("grab-reading", self.source as usize)).delayed())
                .into_any_element(),
            (Some(snapshot), _) if snapshot.entries.is_empty() => centered(empty_note(self.source)),
            (Some(_), _) if entries.is_empty() => centered(Empty::new(
                "No matches",
                format!(
                    "Nothing here matches “{}”.",
                    self.search.read(cx).text().trim()
                ),
            )),
            (Some(_), _) => {
                let rows: std::rc::Rc<[Entry]> = entries.into();
                let selected = navigation
                    .and_then(|navigation| navigation.selected)
                    .and_then(|key| rows.iter().position(|entry| entry.key == key));
                let (keys, row_theme) = (rows.clone(), theme.clone());
                let this = cx.weak_entity();
                let menu_this = cx.weak_entity();
                let (source, taking) = (self.source, self.taking.is_some());
                v_flex()
                    .flex_1()
                    .min_h_0()
                    .child(self.columns(theme))
                    .child(
                        VirtualList::new(
                            "grab-entries",
                            self.source.name(),
                            rows.len(),
                            move |index| {
                                let (rows, this) = (rows.clone(), menu_this.clone());
                                let record = rows[index].key.to_string();
                                line(&rows[index], &row_theme).context_menu(record, move |_, _| {
                                    record_menu(&this, &rows[index], source, taking)
                                })
                            },
                        )
                        .selected(selected)
                        .when_some(navigation, |list, navigation| {
                            list.state(&navigation.results)
                        })
                        .flush()
                        .fill()
                        .on_select(move |index, _, cx| {
                            let key = keys[index].key;
                            let _ = this.update(cx, |this, cx| this.select(key, cx));
                        }),
                    )
                    .into_any_element()
            }
        };
        let header = self.source_header(theme, cx);
        v_flex()
            .flex_1()
            .min_w_0()
            .when(header.is_none(), |column| column.pt(layout.space(2.0)))
            .children(header)
            .child(body)
    }

    fn columns(&self, theme: &Theme) -> Div {
        let layout = theme.layout;
        let typography = theme.typography;
        let (heading, color) = match &self.problem {
            Some(Problem::Failed(error)) => (
                SharedString::from(format!("Couldn't refresh: {error}")),
                theme.destructive,
            ),
            _ => ("Name".into(), theme.muted_foreground),
        };
        let [meta, id] = self.source.columns();
        h_flex()
            .flex_none()
            .h(layout.space(6.0))
            .gap(layout.space(2.0))
            .px(layout.space(5.0))
            .text_caption(typography)
            .text_color(theme.muted_foreground)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(color)
                    .child(heading),
            )
            .child(div().flex_none().w(META).text_right().child(meta))
            .child(div().flex_none().w(ID).text_right().child(id))
    }

    fn inspector_pane(
        &self,
        theme: &Theme,
        navigation: Option<&SourceNavigation>,
        cx: &mut Context<Self>,
    ) -> Div {
        let layout = theme.layout;
        let entry = navigation.and_then(|navigation| self.entry(navigation.selected?));
        let scroll = entry
            .and(navigation)
            .map(|navigation| &navigation.inspector);
        theme
            .inspector_pane()
            .debug_selector(|| "grab-inspector".into())
            .relative()
            .h_full()
            .child(
                div()
                    .id("grab-inspector")
                    .size_full()
                    .overflow_y_scroll()
                    .when_some(scroll, |pane, scroll| pane.track_scroll(scroll))
                    .p(layout.space(4.0))
                    .pt(layout.space(3.0))
                    .child(self.inspector(theme, entry, cx)),
            )
            .children(scroll.map(|scroll| {
                Scrollbar::new("grab-inspector-scrollbar", scroll.clone()).persistent()
            }))
    }

    fn inspector(
        &self,
        theme: &Theme,
        entry: Option<&Entry>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let layout = theme.layout;
        let typography = theme.typography;
        let Some(entry) = entry else {
            let pickable = self
                .snapshot
                .as_ref()
                .is_some_and(|snapshot| !snapshot.entries.is_empty());
            return div()
                .py(layout.space(8.0))
                .text_center()
                .text_caption(typography)
                .text_color(theme.muted_foreground)
                .when(pickable, |note| {
                    note.child("Pick something to see its details and actions.")
                })
                .into_any_element();
        };
        let listed = self.listed();
        let acting = self.acting.as_ref().map(|(act, _)| act.clone());
        let acts = entry.acts.iter().enumerate().map(|(index, offer)| {
            let act = offer.act.clone();
            let busy = acting.as_ref() == Some(&act);
            let waiting = acting.is_some() && !busy && matches!(act, Act::Game(_));
            Button::new(("grab-act", index), act.label())
                .size(Size::Small)
                .variant(if index == 0 {
                    Variant::Primary
                } else {
                    Variant::Secondary
                })
                .busy(busy)
                .disabled(!offer.enabled || waiting || listed.has(&act))
                .when_some(tooltip(&act), |button, tooltip| button.tooltip(tooltip))
                .on_click(cx.listener(move |this, _, _, cx| this.act(act.clone(), cx)))
        });
        let refusal = self
            .refusal
            .as_ref()
            .filter(|(key, _)| *key == entry.key)
            .map(|(_, text)| {
                div()
                    .max_w_full()
                    .truncate()
                    .text_caption(typography)
                    .text_color(theme.destructive)
                    .child(text.clone())
            });
        let drops = (self.source == GrabSource::Monsters)
            .then(|| self.drops.get(&entry.key))
            .flatten();
        let unseen = drops.is_none() && entry.drops_from.is_none();
        v_flex()
            .gap(theme.space(4.0))
            .child(
                v_flex()
                    .gap(layout.space(1.5))
                    .child(
                        div()
                            .text_size(typography.body)
                            .line_height(typography.body_line)
                            .font_weight(FontWeight::MEDIUM)
                            .child(entry.name.clone()),
                    )
                    .when(!entry.badges.is_empty(), |header| {
                        header.child(
                            div()
                                .flex()
                                .flex_wrap()
                                .gap(layout.space(1.0))
                                .children(entry.badges.iter().map(|badge| Badge::new(*badge))),
                        )
                    }),
            )
            .when(!entry.acts.is_empty() || refusal.is_some(), |inspector| {
                inspector.child(
                    h_flex()
                        .flex_wrap()
                        .gap(layout.space(1.5))
                        .children(acts)
                        .children(refusal),
                )
            })
            .child(self.facts(theme, "entry", &entry.facts, cx))
            .children(
                entry
                    .groups
                    .iter()
                    .enumerate()
                    .map(|(index, group)| self.group(theme, index, group, &listed, cx)),
            )
            .children(drops.map(|drops| {
                match drops {
                    Drops::Ready(group) => {
                        self.group(theme, entry.groups.len(), group, &listed, cx)
                    }
                    Drops::Reading { .. } => caption(theme, "Drops")
                        .child(
                            Spinner::new(SharedString::from(format!("grab-drops-{}", entry.key)))
                                .size(px(14.0))
                                .delayed(),
                        )
                        .into_any_element(),
                    Drops::Unavailable => caption(theme, "Drops")
                        .child(quiet(theme, "Couldn't read this monster's drops."))
                        .into_any_element(),
                }
            }))
            .when(unseen && self.source == GrabSource::Monsters, |inspector| {
                inspector.child(quiet(theme, "Drops show for monsters in your cell."))
            })
            .into_any_element()
    }

    fn facts(
        &self,
        theme: &Theme,
        scope: impl Into<SharedString>,
        facts: &[(&'static str, String)],
        cx: &mut Context<Self>,
    ) -> Div {
        let layout = theme.layout;
        let typography = theme.typography;
        let scope = scope.into();
        let all: std::rc::Rc<str> = facts
            .iter()
            .map(|(label, value)| format!("{label}: {value}"))
            .collect::<Vec<_>>()
            .join("\n")
            .into();
        v_flex().children(facts.iter().enumerate().map(|(index, (label, value))| {
            let this = cx.weak_entity();
            let copies = [
                (copy_command(label), value.as_str().into()),
                ("Copy all facts".to_owned(), all.clone()),
            ];
            ContextMenu::new((scope.clone(), index), *label)
                .items(move |_, _| {
                    copies
                        .iter()
                        .map(|(item, text)| copy_item(&this, item.clone(), text.clone()))
                        .collect()
                })
                .child(
                    h_flex()
                        .debug_selector(|| format!("{scope}-fact-{index}"))
                        .items_start()
                        .gap(layout.space(3.0))
                        .py(px(2.0))
                        .text_body(typography)
                        .child(
                            div()
                                .flex_none()
                                .w(LABEL_WIDTH)
                                .text_color(theme.muted_foreground)
                                .child(*label),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .font_features(tabular())
                                .child(value.clone()),
                        ),
                )
        }))
    }

    fn detailed_line(
        &self,
        theme: &Theme,
        id: usize,
        line: &GrabLine,
        register: Option<AnyElement>,
        registered: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let layout = theme.layout;
        let key = line.item_id.unwrap_or(id as i32);
        let open = self.opened.contains(&key);
        let row = h_flex()
            .id(("grab-line-row", id))
            .debug_selector(move || format!("grab-line-{id}"))
            .group(LINE)
            .gap(layout.space(1.5))
            .h(layout.control)
            .mx(layout.space(-1.0))
            .px(layout.space(1.0))
            .rounded(theme.radius.control)
            .pointer_cursor(theme)
            .hover(|style| style.bg(theme.muted))
            .on_click(cx.listener(move |this, _, _, cx| this.toggle_details(key, cx)))
            .child(
                Button::icon(
                    ("grab-line-open", id),
                    if open {
                        Icon::ChevronDown
                    } else {
                        Icon::ChevronRight
                    },
                    format!("Details for {}", line.name),
                )
                .size(Size::XSmall)
                .variant(Variant::Ghost)
                .hide_tooltip()
                .on_click(cx.listener(move |this, _, _, cx| this.toggle_details(key, cx))),
            )
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .gap(layout.space(1.5))
                    .child(div().min_w_0().truncate().child(line.name.clone()))
                    .when(line.quantity > 1, |name| {
                        let amount = if line.varies {
                            format!("×1–{}", grouped(line.quantity))
                        } else {
                            format!("×{}", grouped(line.quantity))
                        };
                        name.child(small(theme, amount, theme.muted_foreground))
                    }),
            )
            .children(
                line.item_id
                    .map(|item_id| small(theme, item_id.to_string(), theme.muted_foreground)),
            )
            .child(
                small(
                    theme,
                    line.chance.map(percent).unwrap_or_default(),
                    theme.muted_foreground,
                )
                .min_w(px(32.0))
                .text_right(),
            )
            .children(register);
        v_flex()
            .id(("grab-line", id))
            .child(self.line_menu(id, line, registered, row, cx))
            .when(open, |line_view| {
                line_view.child(
                    div()
                        .pl(px(26.0))
                        .pt(layout.space(0.5))
                        .pb(layout.space(2.0))
                        .child(self.facts(theme, format!("line-{id}"), &line.facts, cx)),
                )
            })
            .into_any_element()
    }

    fn line_menu(
        &self,
        id: usize,
        line: &GrabLine,
        registered: bool,
        row: impl IntoElement,
        cx: &mut Context<Self>,
    ) -> ContextMenu {
        let this = cx.weak_entity();
        let mut copies = vec![("Copy name", line.name.clone())];
        copies.extend(
            line.item_id
                .map(|item_id| ("Copy item ID", item_id.to_string())),
        );
        let register = line
            .item_id
            .filter(|_| !registered)
            .map(|item_id| Act::RegisterDrop {
                item_id,
                name: line.name.clone(),
            });
        ContextMenu::new(("grab-line-menu", id), line.name.clone())
            .items(move |_, _| {
                let copy = copies
                    .iter()
                    .map(|(label, text)| copy_item(&this, *label, text.clone()));
                let register = register.iter().flat_map(|act| {
                    let (this, act) = (this.clone(), act.clone());
                    [
                        MenuItem::separator(),
                        MenuItem::action("Register drop", move |_, cx| {
                            let _ = this.update(cx, |this, cx| this.act(act.clone(), cx));
                        }),
                    ]
                });
                copy.chain(register).collect()
            })
            .child(row)
    }

    fn group(
        &self,
        theme: &Theme,
        index: usize,
        group: &GrabGroup,
        listed: &Listed,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let layout = theme.layout;
        let rows = group.lines.iter().enumerate().map(|(line_index, line)| {
            let id = index * 1000 + line_index;
            let registered = listed.has_drop(line.item_id, &line.name);
            let register = line.item_id.map(|item_id| {
                let slot = h_flex()
                    .flex_none()
                    .size(layout.control_xs)
                    .justify_center();
                if registered {
                    return slot
                        .id(("grab-line-registered", id))
                        .role(gpui::Role::Image)
                        .aria_label(format!("{} is a registered drop", line.name))
                        .child(icon(Icon::Check, theme.muted_foreground).size(px(12.0)))
                        .into_any_element();
                }
                let act = Act::RegisterDrop {
                    item_id,
                    name: line.name.clone(),
                };
                slot.child(
                    Button::icon(
                        ("grab-line-add", id),
                        Icon::Plus,
                        format!("Register {} as a drop", line.name),
                    )
                    .size(Size::XSmall)
                    .icon_size(Size::Small.icon_size())
                    .revealed_by(LINE)
                    .tooltip("Register drop")
                    .on_click(cx.listener(move |this, _, _, cx| this.act(act.clone(), cx))),
                )
                .into_any_element()
            });
            if !line.facts.is_empty() {
                return self.detailed_line(theme, id, line, register, registered, cx);
            }
            let (amount, color) = amount(theme, line);
            let row = h_flex()
                .id(("grab-line", id))
                .debug_selector(move || format!("grab-line-{id}"))
                .group(LINE)
                .gap(layout.space(2.0))
                .h(layout.control)
                .child(div().flex_1().min_w_0().truncate().child(line.name.clone()))
                .children(detail(line).map(|text| small(theme, text, theme.muted_foreground)))
                .child(small(theme, amount, color).min_w(px(32.0)).text_right())
                .children(register);
            self.line_menu(id, line, registered, row, cx)
                .into_any_element()
        });
        caption(theme, group.title)
            .child(v_flex().children(rows))
            .into_any_element()
    }
}

fn describe(load: &Load) -> String {
    match load {
        Load::Shop(id) => format!("shop {id}"),
        Load::Quests(ids) if ids.len() == 1 => format!("quest {}", ids[0]),
        Load::Quests(ids) => format!("{} quests", ids.len()),
        Load::HairShop(id) => format!("hair shop {id}"),
        Load::ArmorCustomizer => "the armor customizer".into(),
    }
}

fn tooltip(act: &Act) -> Option<&'static str> {
    match act {
        Act::Game(GrabAction::FakeComplete { .. }) => Some("Marks it done on this client only"),
        Act::Register { .. } | Act::RegisterDrop { .. } | Act::Game(_) => None,
    }
}

fn copy_command(label: &str) -> String {
    let first_word = label.split(' ').next().unwrap_or_default();
    let mut letters = label.chars();
    match letters.next() {
        Some(first) if !first_word.chars().skip(1).any(char::is_uppercase) => {
            format!("Copy {}{}", first.to_lowercase(), letters.as_str())
        }
        _ => format!("Copy {label}"),
    }
}

fn line(entry: &Entry, theme: &Theme) -> ListItem {
    let layout = theme.layout;
    ListItem::new(entry.name.clone()).end_slot(
        h_flex()
            .gap(layout.space(2.0))
            .child(
                div()
                    .w(META)
                    .text_right()
                    .truncate()
                    .when(entry.drops_from.is_some(), |meta| {
                        meta.text_color(theme.foreground)
                    })
                    .child(entry.meta.clone()),
            )
            .child(div().w(ID).text_right().child(entry.id.clone())),
    )
}

fn copy_item(
    this: &WeakEntity<LoaderGrabber>,
    label: impl Into<SharedString>,
    text: impl AsRef<str> + 'static,
) -> MenuItem {
    let this = this.clone();
    MenuItem::action(label, move |_, cx| {
        let _ = this.update(cx, |this, cx| this.copy(text.as_ref().to_owned(), cx));
    })
}

fn record_menu(
    this: &WeakEntity<LoaderGrabber>,
    entry: &Entry,
    source: GrabSource,
    taking: bool,
) -> Vec<MenuItem> {
    let copies = [
        ("Copy name".to_owned(), entry.name.clone()),
        (copy_command(source.columns()[1]), entry.id.clone()),
        ("Copy JSON".to_owned(), entry.json.clone()),
    ];
    let whole = source.name().to_lowercase();
    copies
        .into_iter()
        .map(|(label, text)| copy_item(this, label, text))
        .chain([MenuItem::separator()])
        .chain(
            [
                (format!("Copy {whole} JSON"), false),
                (format!("Export {whole} JSON…"), true),
            ]
            .into_iter()
            .map(|(label, save)| {
                let this = this.clone();
                MenuItem::action(label, move |window, cx| {
                    let _ = this.update(cx, |this, cx| this.take_all(save, window, cx));
                })
                .disabled(taking)
            }),
        )
        .collect()
}

fn amount(theme: &Theme, line: &GrabLine) -> (String, Hsla) {
    let held = line.held.total;
    if line.needed {
        let color = if held >= line.quantity {
            theme.foreground
        } else {
            theme.muted_foreground
        };
        (
            format!("{}/{}", grouped(held), grouped(line.quantity)),
            color,
        )
    } else {
        (
            format!("×{}", grouped(line.quantity)),
            theme.muted_foreground,
        )
    }
}

fn detail(line: &GrabLine) -> Option<String> {
    let mut parts = Vec::new();
    if line.needed {
        if line.held.bank > 0 {
            parts.push(format!("{} in bank", grouped(line.held.bank)));
        }
    } else {
        if let Some(chance) = line.chance {
            parts.push(percent(chance));
        }
        let held = line.held.total;
        if held > 0 {
            parts.push(format!("{} owned", grouped(held)));
        }
    }
    (!parts.is_empty()).then(|| parts.join(" · "))
}

fn small(theme: &Theme, text: String, color: Hsla) -> Div {
    div()
        .flex_none()
        .text_caption(theme.typography)
        .font_features(tabular())
        .text_color(color)
        .child(text)
}

fn caption(theme: &Theme, title: &'static str) -> Div {
    let layout = theme.layout;
    let typography = theme.typography;
    v_flex().gap(layout.space(1.0)).child(
        div()
            .text_caption(typography)
            .font_weight(FontWeight::MEDIUM)
            .text_color(theme.muted_foreground)
            .child(title),
    )
}

fn quiet(theme: &Theme, text: &'static str) -> Div {
    let typography = theme.typography;
    div()
        .text_caption(typography)
        .text_color(theme.muted_foreground)
        .child(text)
}

fn centered(empty: Empty) -> AnyElement {
    div()
        .flex()
        .flex_1()
        .items_center()
        .justify_center()
        .child(empty)
        .into_any_element()
}

fn problem_note(problem: &Problem) -> Empty {
    match problem {
        Problem::NotInGame => Empty::new("Not in game", "Log this tab in to read the game."),
        Problem::Failed(error) => Empty::new("Couldn't read the game", error.clone()),
    }
}

fn empty_note(source: GrabSource) -> Empty {
    match source {
        GrabSource::Shop => Empty::new("No shop open", "Load a shop above to see what it sells."),
        GrabSource::Quests => Empty::new(
            "No quests loaded",
            "Load quests above, or open them in game.",
        ),
        GrabSource::Inventory => Empty::new("Inventory empty", "Nothing in your inventory."),
        GrabSource::TempInventory => {
            Empty::new("No temporary items", "Temporary quest items show here.")
        }
        GrabSource::Bank => Empty::new("Bank empty", "Nothing in your bank."),
        GrabSource::Monsters => Empty::new("No monsters", "This map has no monsters."),
    }
}

impl Render for LoaderGrabber {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let layout = theme.layout;
        let typography = theme.typography;
        let header = self
            .header("Loader/grabber", window, cx)
            .children(self.status.as_ref().map(|outcome| {
                status_text("grab-status", outcome.text.clone())
                    .min_w_0()
                    .max_w(px(360.0))
                    .pr(layout.space(4.0))
                    .truncate()
                    .text_body(typography)
                    .text_color(outcome.color(&theme))
            }));
        let has_tab = self.shown.as_ref().is_some_and(ShownTab::available);
        let body = if has_tab {
            let navigation = self.navigation();
            let empty = match &self.snapshot {
                Some(_) => self.listed_entries(cx).next().is_none(),
                None => self.problem.is_some(),
            };
            v_flex()
                .flex_1()
                .min_h_0()
                .child(self.toolbar(&theme, cx))
                .child(
                    h_flex()
                        .items_stretch()
                        .flex_1()
                        .min_h_0()
                        .child(self.list_column(&theme, navigation, cx))
                        .when(!empty, |panes| {
                            panes.child(self.inspector_pane(&theme, navigation, cx))
                        }),
                )
        } else {
            shown_tab::unavailable(
                self.shown.as_ref(),
                "Open a tab to load and grab game data.",
            )
        };
        div()
            .flex()
            .flex_col()
            .size_full()
            .window_surface(&theme)
            .key_context(FOCUS_SCOPE)
            .id("loader-grabber")
            .track_focus(&self.focus)
            .on_action(cx.listener(|_, _: &CloseSession, window, _| window.remove_window()))
            .on_action(cx.listener(Self::toggle_tab_menu))
            .when(has_tab, |root| {
                root.on_action(Find::in_search(&self.search))
            })
            .child(mira_ui::nav::pointer_probe())
            .child(crate::windows::quit::Overlay)
            .child(header)
            .child(body)
            .child(self.shop_warning_dialog(cx))
    }
}

#[cfg(test)]
mod tests {
    use gpui::{Focusable as _, TestAppContext, VisualTestContext};

    use super::*;
    use crate::test_support::press;
    use crate::{
        automation::settings::Automation,
        ruffle::{Msg, Runtime},
        test_support::located,
    };

    fn open(cx: &mut TestAppContext) -> (Entity<LoaderGrabber>, &mut VisualTestContext) {
        let folder = crate::test_support::scratch("grabber");
        let settings = folder.join("settings.json");
        cx.update(|cx| {
            mira_ui::init(cx);
            settings::init(settings, cx);
        });
        let (grabber, cx) = cx.add_window_view(|window, cx| {
            window.activate_window();
            let client = Client::empty_for_tests(&folder, cx);
            let mut grabber = LoaderGrabber::new(client, ToolTarget::Selected, window, cx);
            grabber.shown = Some(ShownTab::fake("Alt 1", Automation::default()));
            grabber
        });
        cx.run_until_parked();
        (grabber, cx)
    }

    fn observed(
        grabber: &Entity<LoaderGrabber>,
        cx: &mut VisualTestContext,
    ) -> (
        Entity<super::super::PlayerView>,
        std::sync::mpsc::Receiver<Msg>,
    ) {
        let (session, player) = Runtime::observed();
        (attach(grabber, session.into(), cx), player)
    }

    fn attach(
        grabber: &Entity<LoaderGrabber>,
        session: crate::tabs::Runtime,
        cx: &mut VisualTestContext,
    ) -> Entity<super::super::PlayerView> {
        cx.update(|window, cx| {
            let tab = cx.new(|cx| super::super::PlayerView::detached(window, cx));
            tab.update(cx, |tab, _| tab.session = session);
            grabber.update(cx, |grabber, cx| {
                grabber
                    .client
                    .update(cx, |client, cx| client.hold(tab.clone(), window, cx));
                grabber.show(cx);
            });
            tab
        })
    }

    #[gpui::test]
    fn lite_raw_copy_uses_the_selected_source_and_skips_flash_loads(cx: &mut TestAppContext) {
        use crate::lite::{Msg, Runtime};

        let (grabber, cx) = open(cx);
        let (session, player) = Runtime::observed();
        attach(&grabber, crate::tabs::Runtime::Lite(session), cx);
        grabber.update(cx, |grabber, cx| {
            grabber
                .shop
                .input
                .update(cx, |input, cx| input.set_text("45", cx));
            grabber.load(GrabSource::Shop, LoadKind::HairShop, cx);
            grabber.load(GrabSource::Shop, LoadKind::ArmorCustomizer, cx);
        });
        assert!(
            !player
                .try_iter()
                .any(|msg| matches!(msg, Msg::Command(Command::Grabber(GrabJob::Load { .. }))))
        );
        for source in GrabSource::ALL {
            cx.update(|window, cx| {
                grabber.update(cx, |grabber, cx| {
                    grabber.open_source(source, cx);
                    grabber.take_all(false, window, cx);
                });
            });
            let text = format!(r#"["{}"]"#, source.name());
            let (requested, reply) = player
                .try_iter()
                .find_map(|msg| match msg {
                    Msg::Command(Command::Grabber(GrabJob::Raw { source, reply })) => {
                        Some((source, reply))
                    }
                    _ => None,
                })
                .unwrap();
            assert_eq!(requested, source);
            reply.try_send(Ok(Some(text.clone()))).unwrap();
            cx.run_until_parked();
            assert_eq!(cx.read_from_clipboard().unwrap().text(), Some(text));
        }
    }

    #[gpui::test]
    fn player_failure_discards_a_buffered_copy_reply(cx: &mut TestAppContext) {
        let (grabber, cx) = open(cx);
        let (tab, player) = observed(&grabber, cx);
        cx.update(|window, cx| {
            grabber.update(cx, |grabber, cx| grabber.take_all(false, window, cx))
        });
        let reply = player
            .try_iter()
            .find_map(|msg| match msg {
                Msg::Command(Command::Grabber(GrabJob::Raw { reply, .. })) => Some(reply),
                _ => None,
            })
            .expect("the player was asked for the source");
        let before = cx.read_from_clipboard().and_then(|item| item.text());
        tab.update(cx, |tab, _| {
            reply.try_send(Ok(Some("buffered data".into()))).unwrap();
            tab.session.exit().fail("Player stopped");
        });
        cx.run_until_parked();
        assert_eq!(
            cx.read_from_clipboard().and_then(|item| item.text()),
            before
        );
    }

    fn pick_from_menu(cx: &mut VisualTestContext, at: gpui::Point<Pixels>, item: usize) {
        use gpui::{Modifiers, MouseButton};
        cx.simulate_mouse_down(at, MouseButton::Right, Modifiers::none());
        cx.simulate_mouse_up(at, MouseButton::Right, Modifiers::none());
        cx.run_until_parked();
        for _ in 0..=item {
            press(cx, "down");
        }
        press(cx, "enter");
    }

    fn focus_shop_field(grabber: &Entity<LoaderGrabber>, cx: &mut VisualTestContext) {
        let input = grabber.read_with(cx, |grabber, _| grabber.shop.input.clone());
        cx.update(|window, cx| window.focus(&input.focus_handle(cx), cx));
    }

    fn shop_warning(
        grabber: &Entity<LoaderGrabber>,
        cx: &mut VisualTestContext,
    ) -> Option<(String, bool)> {
        grabber.read_with(cx, |grabber, _| {
            let warning = grabber.shop_warning.as_ref()?;
            Some((describe(&warning.load), warning.quiet))
        })
    }

    fn shop_field(
        grabber: &Entity<LoaderGrabber>,
        cx: &mut VisualTestContext,
    ) -> (String, Option<String>) {
        grabber.read_with(cx, |grabber, cx| {
            (
                grabber.shop.input.read(cx).text().to_owned(),
                grabber.shop.problem.as_ref().map(ToString::to_string),
            )
        })
    }

    #[gpui::test]
    fn a_load_the_field_cant_read_keeps_the_text_and_says_why(cx: &mut TestAppContext) {
        let (grabber, cx) = open(cx);
        focus_shop_field(&grabber, cx);
        press(cx, "enter");
        assert_eq!(shop_field(&grabber, cx), (String::new(), None));

        cx.simulate_input("12a");
        press(cx, "enter");
        assert_eq!(
            shop_field(&grabber, cx),
            ("12a".into(), Some("IDs are whole numbers above 0".into()))
        );

        cx.simulate_input("4");
        assert_eq!(shop_field(&grabber, cx), ("12a4".into(), None));
    }

    fn results(key: i64, name: &str) -> GrabSnapshot {
        GrabSnapshot {
            heading: None,
            map: None,
            entries: vec![Entry {
                key,
                name: name.into(),
                id: key.to_string(),
                meta: String::new(),
                badges: Vec::new(),
                facts: Vec::new(),
                groups: Vec::new(),
                acts: Vec::new(),
                drops_from: None,
                json: "{}".into(),
            }],
        }
    }

    fn tall_shop() -> GrabSnapshot {
        let mut shop = results(12, "Potion");
        shop.heading = Some(Heading {
            name: "Blacksmith Shop".into(),
            facts: "Shop ID 1234 · 53 items · Merge".into(),
        });
        shop.entries[0].facts = (0..140)
            .map(|i| ("Ingredient", format!("Ingredient {i}")))
            .collect();
        shop.entries
            .extend((13..65).flat_map(|key| results(key, &format!("Item {key}")).entries));
        shop
    }

    #[gpui::test]
    fn returning_to_a_source_restores_its_record_and_scroll_positions(cx: &mut TestAppContext) {
        let (grabber, cx) = open(cx);
        grabber.update(cx, |grabber, cx| {
            grabber.take(tall_shop(), cx);
            cx.notify();
        });
        cx.run_until_parked();
        let pick = |cx: &mut VisualTestContext| {
            let row = cx
                .debug_bounds("row-0")
                .expect("the source shows its record");
            cx.simulate_click(row.center(), gpui::Modifiers::none());
            cx.run_until_parked();
        };
        let shown = |cx: &mut VisualTestContext| {
            grabber.read_with(cx, |grabber, _| {
                grabber
                    .selected()
                    .and_then(|key| grabber.entry(key))
                    .map(|entry| entry.name.clone())
            })
        };
        pick(cx);
        assert_eq!(shown(cx).as_deref(), Some("Potion"));
        let position = cx.debug_bounds("row-0").unwrap().center();
        cx.simulate_event(gpui::ScrollEvent {
            position,
            delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.0), px(-260.0))),
            ..Default::default()
        });
        let offset = gpui::point(px(0.0), px(-120.0));
        grabber.update(cx, |grabber, cx| {
            let scroll = &grabber.navigation().unwrap().inspector;
            assert!(scroll.max_offset().y >= -offset.y);
            scroll.set_offset(offset);
            cx.notify();
        });
        cx.run_until_parked();
        let place = cx.debug_bounds("row-12").unwrap();
        assert!(cx.debug_bounds("row-0").is_none());

        grabber.update(cx, |grabber, cx| {
            grabber.open_source(GrabSource::Inventory, cx);
            grabber.take(results(12, "Sword"), cx);
        });
        cx.run_until_parked();
        assert_eq!(shown(cx), None);
        pick(cx);
        assert_eq!(shown(cx).as_deref(), Some("Sword"));

        grabber.update(cx, |grabber, cx| grabber.open_source(GrabSource::Shop, cx));
        cx.run_until_parked();
        assert_eq!(shown(cx).as_deref(), Some("Potion"));
        assert_eq!(cx.debug_bounds("row-12"), Some(place));
        grabber.read_with(cx, |grabber, _| {
            assert_eq!(grabber.navigation().unwrap().inspector.offset(), offset)
        });

        grabber.update(cx, |grabber, cx| {
            grabber.located = Some(located("forest"));
            grabber.open_source(GrabSource::Monsters, cx);
            grabber.take(
                GrabSnapshot {
                    map: Some("forest".into()),
                    ..results(12, "Wolf")
                },
                cx,
            );
        });
        cx.run_until_parked();
        pick(cx);
        assert_eq!(shown(cx).as_deref(), Some("Wolf"));

        grabber.update(cx, |grabber, cx| {
            grabber.take(
                GrabSnapshot {
                    map: Some("graveyard".into()),
                    ..results(12, "Skeleton")
                },
                cx,
            );
            cx.notify();
        });
        cx.run_until_parked();
        assert_eq!(shown(cx), None);
    }

    #[gpui::test]
    fn logging_in_or_out_reads_the_shown_source_again(cx: &mut TestAppContext) {
        let (grabber, cx) = open(cx);
        let (_tab, player) = observed(&grabber, cx);
        let reads = || {
            player
                .try_iter()
                .filter_map(|msg| match msg {
                    Msg::Command(Command::Grabber(GrabJob::Read { source, .. })) => Some(source),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        let _ = reads();
        grabber.update(cx, |grabber, cx| {
            grabber.problem = Some(Problem::NotInGame);
            grabber.follow(Some(located("battleon")), cx);
        });
        assert_eq!(reads(), [GrabSource::Shop]);
        assert!(grabber.read_with(cx, |grabber, _| grabber.problem.is_none()));

        grabber.update(cx, |grabber, cx| {
            grabber.take(blacksmith(), cx);
            grabber.follow(None, cx);
        });
        assert_eq!(reads(), [GrabSource::Shop]);
        assert!(grabber.read_with(cx, |grabber, _| grabber.snapshot.is_none()));
    }

    #[gpui::test]
    fn loader_grabber_follows_session_location_without_player_redraw(cx: &mut TestAppContext) {
        use crate::{
            accounts::{Account, account_settings},
            domain::{
                player::Identity,
                world::{Arrival, Location},
            },
            session::Output,
            tabs::{jobs::Queue, registry::TabPlayer as _},
        };

        let settings_dir = tempfile::tempdir().unwrap();
        let (grabber, cx) = open(cx);
        cx.update(|_, cx| account_settings::init(settings_dir.path().into(), cx));
        let (tab, player) = observed(&grabber, cx);
        let (_exit, exit_rx) = tokio::sync::oneshot::channel();
        let (send, outputs) = async_channel::unbounded();
        let (_stats_tx, stats) = tokio::sync::watch::channel(None);
        let main = Account {
            custom_name: None,
            username: "main".into(),
            password: "hunter2".into(),
            server: None,
        };
        tab.update(cx, |tab, cx| {
            tab.adopt(&main, Queue::default(), cx);
            tab.outputs = Some(super::super::PlayerView::watch_player(
                tab.session.exit().clone(),
                exit_rx,
                outputs,
                stats,
                &tab.automation,
                |_, _, _| Task::ready(()),
                cx,
            ));
        });
        cx.run_until_parked();
        grabber.update(cx, |grabber, cx| {
            grabber.open_source(GrabSource::Monsters, cx);
        });
        cx.run_until_parked();

        let location = |map: &str, cell: &str, joined: bool| {
            Output::Location(Some(Arrival {
                location: Location {
                    map: map.into(),
                    room: Some(1),
                    house: None,
                    cell: cell.into(),
                    pad: "Spawn".into(),
                },
                joined,
                identity: Some(Identity {
                    name: "main".into(),
                    guild: None,
                    level: Some(50),
                    class: Some("Mage".into()),
                }),
            }))
            .into()
        };
        let reads = || {
            player
                .try_iter()
                .filter_map(|msg| match msg {
                    Msg::Command(Command::Grabber(GrabJob::Read { source, .. })) => Some(source),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };

        send.try_send(location("battleon", "Enter", true)).unwrap();
        cx.run_until_parked();
        let _ = reads();

        let player_notifies = std::rc::Rc::new(std::cell::Cell::new(0usize));
        let _watch = cx.update(|_, cx| {
            let count = player_notifies.clone();
            cx.observe(&tab, move |_, _| count.set(count.get() + 1))
        });

        send.try_send(location("battleon", "r2", false)).unwrap();
        cx.run_until_parked();
        assert_eq!(reads(), [GrabSource::Monsters]);
        assert_eq!(player_notifies.get(), 0);

        send.try_send(location("shadowattack", "Enter", true))
            .unwrap();
        cx.run_until_parked();
        assert_eq!(reads(), [GrabSource::Monsters]);
        assert_eq!(player_notifies.get(), 0);
        assert_eq!(
            grabber
                .read_with(cx, |grabber, _| grabber.located.clone())
                .unwrap()
                .map,
            "shadowattack"
        );

        let (second, second_player) = observed(&grabber, cx);
        let (_exit_second, second_exit_rx) = tokio::sync::oneshot::channel();
        let (second_send, second_outputs) = async_channel::unbounded();
        let (_second_stats_tx, second_stats) = tokio::sync::watch::channel(None);
        let alt = Account {
            custom_name: None,
            username: "alt".into(),
            password: "hunter2".into(),
            server: None,
        };
        second.update(cx, |tab, cx| {
            tab.adopt(&alt, Queue::default(), cx);
            tab.outputs = Some(super::super::PlayerView::watch_player(
                tab.session.exit().clone(),
                second_exit_rx,
                second_outputs,
                second_stats,
                &tab.automation,
                |_, _, _| Task::ready(()),
                cx,
            ));
        });
        let alt_location = |map: &str, cell: &str, joined: bool| {
            Output::Location(Some(Arrival {
                location: Location {
                    map: map.into(),
                    room: Some(2),
                    house: None,
                    cell: cell.into(),
                    pad: "Spawn".into(),
                },
                joined,
                identity: Some(Identity {
                    name: "alt".into(),
                    guild: None,
                    level: Some(50),
                    class: Some("Mage".into()),
                }),
            }))
            .into()
        };
        second_send
            .try_send(alt_location("battleon", "Enter", true))
            .unwrap();
        cx.run_until_parked();

        let second_id = second.entity_id();
        grabber.update(cx, |grabber, cx| {
            grabber.tab = ToolTarget::Pinned(second_id);
            grabber.show(cx);
            grabber.open_source(GrabSource::Monsters, cx);
        });
        cx.run_until_parked();
        let second_reads = || {
            second_player
                .try_iter()
                .filter_map(|msg| match msg {
                    Msg::Command(Command::Grabber(GrabJob::Read { source, .. })) => Some(source),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        let _ = reads();
        let _ = second_reads();

        let second_notifies = std::rc::Rc::new(std::cell::Cell::new(0usize));
        let _second_watch = cx.update(|_, cx| {
            let count = second_notifies.clone();
            cx.observe(&second, move |_, _| count.set(count.get() + 1))
        });

        send.try_send(location("dage", "r3", true)).unwrap();
        cx.run_until_parked();
        assert!(reads().is_empty());
        assert!(second_reads().is_empty());

        second_send
            .try_send(alt_location("dage", "r2", true))
            .unwrap();
        cx.run_until_parked();
        assert_eq!(second_reads(), [GrabSource::Monsters]);
        assert_eq!(second_notifies.get(), 0);
        assert_eq!(
            grabber
                .read_with(cx, |grabber, _| grabber.located.clone())
                .unwrap()
                .map,
            "dage"
        );
    }

    #[gpui::test]
    fn loading_a_shop_warns_until_told_not_to(cx: &mut TestAppContext) {
        let (grabber, cx) = open(cx);
        focus_shop_field(&grabber, cx);
        press(cx, "cmd-f");
        cx.simulate_input("chest");
        assert_eq!(
            grabber.read_with(cx, |grabber, cx| grabber.search.read(cx).text().to_owned()),
            "chest"
        );

        focus_shop_field(&grabber, cx);
        cx.simulate_input("1234");
        grabber.update(cx, |grabber, cx| {
            grabber.load(GrabSource::Shop, LoadKind::HairShop, cx)
        });
        assert_eq!(shop_warning(&grabber, cx), None);
        press(cx, "enter");
        assert_eq!(
            shop_warning(&grabber, cx),
            Some(("shop 1234".into(), false))
        );

        let dialog_focus = cx.update(|window, cx| window.focused(cx).unwrap());
        press(cx, "cmd-f");
        assert!(cx.update(|window, _| dialog_focus.is_focused(window)));
        press(cx, "escape");
        assert_eq!(shop_warning(&grabber, cx), None);
        assert!(cx.update(|_, cx| settings::shop_warning(cx)));

        press(cx, "enter");
        assert_eq!(
            shop_warning(&grabber, cx),
            Some(("shop 1234".into(), false))
        );
        press(cx, "shift-tab");
        press(cx, "space");
        assert_eq!(shop_warning(&grabber, cx), Some(("shop 1234".into(), true)));
        press(cx, "tab");
        press(cx, "tab");
        press(cx, "enter");
        assert_eq!(shop_warning(&grabber, cx), None);
        assert!(!cx.update(|_, cx| settings::shop_warning(cx)));

        focus_shop_field(&grabber, cx);
        press(cx, "enter");
        assert_eq!(shop_warning(&grabber, cx), None);
    }

    #[test]
    fn snapshot_scrolled_source() {
        let folder = crate::test_support::scratch("grabber-scrolled");
        mira_ui::snapshot_with(
            "grabber-scrolled",
            gpui::size(px(WIDTH), px(HEIGHT)),
            |window, cx| {
                cx.new(|cx| {
                    let client = Client::empty_for_tests(&folder, cx);
                    let mut grabber = LoaderGrabber::new(client, ToolTarget::Selected, window, cx);
                    grabber.shown = Some(ShownTab::fake("Alt 1", Automation::default()));
                    grabber.take(tall_shop(), cx);
                    grabber.select(12, cx);
                    grabber
                })
            },
            |cx, window| {
                cx.update_window(window, |root, window, cx| {
                    root.downcast::<LoaderGrabber>()
                        .unwrap()
                        .update(cx, |grabber, _| {
                            grabber
                                .navigation()
                                .unwrap()
                                .inspector
                                .set_offset(gpui::point(px(0.0), px(-120.0)));
                        });
                    window.dispatch_event(
                        gpui::PlatformInput::Scroll(gpui::ScrollEvent {
                            position: gpui::point(px(100.0), px(180.0)),
                            delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.0), px(-260.0))),
                            ..Default::default()
                        }),
                        cx,
                    );
                })
                .unwrap();
            },
        );
    }

    fn blacksmith() -> GrabSnapshot {
        let item = |key: i32, name: &str, price: &str, badges: Vec<&'static str>| Entry {
            key: i64::from(key),
            name: name.into(),
            id: (8800 + key).to_string(),
            meta: price.into(),
            badges,
            facts: vec![
                ("Item ID", (8800 + key).to_string()),
                ("Shop item ID", (44100 + key).to_string()),
                ("Category", "Sword".into()),
                ("Price", price.into()),
            ],
            groups: Vec::new(),
            acts: vec![
                Act::Game(GrabAction::Buy {
                    shop_item_id: 44100 + key,
                })
                .into(),
            ],
            drops_from: None,
            json: "{}".into(),
        };
        GrabSnapshot {
            heading: Some(Heading {
                name: "Blacksmith Shop".into(),
                facts: "Shop ID 1234 · 6 items · Merge".into(),
            }),
            map: None,
            entries: vec![
                item(1, "Blade of Awe", "120,000 gold", Vec::new()),
                item(2, "Dragon Blade", "40 AC", vec!["Member"]),
                item(3, "Necrotic Sword of Doom", "250 AC", vec!["Member"]),
                item(4, "Iron Helm", "2,500 gold", Vec::new()),
                item(5, "Steel Cape", "9,000 gold", Vec::new()),
                item(6, "Rusty Dagger", "10 gold", Vec::new()),
            ],
        }
    }

    #[gpui::test]
    fn a_search_that_lists_nothing_drops_the_inspector(cx: &mut TestAppContext) {
        let (grabber, cx) = open(cx);
        grabber.update(cx, |grabber, cx| {
            grabber.take(blacksmith(), cx);
            grabber.select(2, cx);
        });
        cx.run_until_parked();
        assert!(cx.debug_bounds("grab-inspector").is_some());
        let search = grabber.read_with(cx, |grabber, _| grabber.search.clone());
        cx.update(|_, cx| search.update(cx, |search, cx| search.set_text("zzz", cx)));
        cx.run_until_parked();
        assert!(cx.debug_bounds("grab-inspector").is_none());
    }

    #[gpui::test]
    fn a_record_copies_from_its_row_menu_and_its_facts(cx: &mut TestAppContext) {
        let (grabber, cx) = open(cx);
        grabber.update(cx, |grabber, cx| {
            grabber.take(blacksmith(), cx);
            grabber.select(2, cx);
        });
        cx.run_until_parked();
        let clipboard =
            |cx: &mut VisualTestContext| cx.read_from_clipboard().and_then(|item| item.text());

        let third = cx.debug_bounds("row-2").unwrap().center();
        pick_from_menu(cx, third, 1);
        assert_eq!(clipboard(cx).as_deref(), Some("8803"));

        let fact = cx.debug_bounds("entry-fact-1").unwrap().center();
        pick_from_menu(cx, fact, 0);
        assert_eq!(clipboard(cx).as_deref(), Some("44102"));
        pick_from_menu(cx, fact, 1);
        assert_eq!(
            clipboard(cx).as_deref(),
            Some("Item ID: 8802\nShop item ID: 44102\nCategory: Sword\nPrice: 40 AC")
        );
    }

    #[test]
    fn snapshot_lite_grabber_loads() {
        let folder = crate::test_support::scratch("lite-grabber");
        mira_ui::snapshot(
            "lite-grabber-loads",
            size(px(WIDTH), px(HEIGHT)),
            |window, cx| {
                let client = Client::empty_for_tests(&folder, cx);
                let tab = cx.new(|cx| {
                    let mut view = super::super::PlayerView::detached(window, cx);
                    view.session = crate::tabs::Runtime::Lite(crate::lite::Runtime::observed().0);
                    view.native = None;
                    view
                });
                client.update(cx, |client, cx| client.hold(tab, window, cx));
                cx.new(|cx| {
                    let mut grabber = LoaderGrabber::new(client, ToolTarget::Selected, window, cx);
                    grabber
                        .shop
                        .input
                        .update(cx, |input, cx| input.set_text("1234", cx));
                    grabber.take(blacksmith(), cx);
                    grabber.select(2, cx);
                    grabber
                })
            },
        );
    }

    #[test]
    fn snapshot_loaded_shop() {
        let folder = crate::test_support::scratch("grabber-shop");
        mira_ui::snapshot_with(
            "grabber-shop",
            gpui::size(px(WIDTH), px(HEIGHT)),
            |window, cx| {
                cx.new(|cx| {
                    let client = Client::empty_for_tests(&folder, cx);
                    let mut grabber = LoaderGrabber::new(client, ToolTarget::Selected, window, cx);
                    grabber.shown = Some(ShownTab::fake("Alt 1", Automation::default()));
                    grabber.take(blacksmith(), cx);
                    grabber.select(2, cx);
                    grabber
                })
            },
            |cx, window| mira_ui::click(cx, window, gpui::MouseButton::Right, 690.0, 205.0),
        );
    }

    fn line(item_id: i32, name: &str, quantity: i32) -> GrabLine {
        GrabLine {
            item_id: Some(item_id),
            name: name.into(),
            quantity,
            chance: None,
            needed: false,
            held: Default::default(),
            max_stack: None,
            varies: false,
            facts: Vec::new(),
        }
    }

    fn frogzard() -> Entry {
        Entry {
            meta: "Enter".into(),
            drops_from: Some(crate::domain::world::MonMapId(3)),
            facts: vec![
                ("MonMapID", "3".into()),
                ("Monster ID", "2045".into()),
                ("Cell", "Enter".into()),
                ("Level", "25".into()),
            ],
            ..results(3, "Frogzard").entries.remove(0)
        }
    }

    fn frogzard_drops() -> GrabGroup {
        GrabGroup {
            title: "Drops",
            lines: vec![
                GrabLine {
                    chance: Some(2.5),
                    max_stack: Some(1),
                    facts: vec![
                        ("Category", "Helm".into()),
                        ("Rarity", "Rare".into()),
                        ("Owned", "0/1".into()),
                    ],
                    ..line(12, "Frog Hat", 1)
                },
                GrabLine {
                    chance: Some(50.0),
                    varies: true,
                    facts: vec![("Category", "Item".into())],
                    ..line(13, "Frogzard Scale", 4)
                },
            ],
        }
    }

    #[gpui::test]
    fn pickups_refresh_only_the_selected_monsters_cached_counts(cx: &mut TestAppContext) {
        use crate::domain::grabber::{Holding, Holdings};

        let (grabber, cx) = open(cx);
        let (_tab, player) = observed(&grabber, cx);
        grabber.update(cx, |grabber, cx| {
            grabber.located = Some(located("battleontown"));
            grabber.open_source(GrabSource::Monsters, cx);
            grabber.take(
                GrabSnapshot {
                    heading: None,
                    map: Some("battleontown".into()),
                    entries: vec![frogzard()],
                },
                cx,
            );
            let other = GrabGroup {
                title: "Drops",
                lines: vec![line(74, "Bone Dust", 1)],
            };
            grabber.drops.insert(4, Drops::Ready(other));
            grabber.drops.insert(3, Drops::Ready(frogzard_drops()));
            grabber.select(3, cx);
        });
        let changed = player
            .try_iter()
            .find_map(|msg| match msg {
                Msg::Command(Command::Grabber(GrabJob::Watch {
                    source: GrabSource::Monsters,
                    changed,
                })) => Some(changed),
                _ => None,
            })
            .expect("watching monster drops");
        let counts = || {
            let mut jobs = player.try_iter().filter_map(|msg| match msg {
                Msg::Command(Command::Grabber(job)) => Some(job),
                _ => None,
            });
            let Some(GrabJob::Holdings { ids, reply }) = jobs.next() else {
                panic!("expected a single read of cached drop counts");
            };
            assert_eq!(ids, [12, 13]);
            assert!(jobs.next().is_none());
            reply
        };
        counts().try_send(Ok(Holdings::default())).unwrap();
        cx.run_until_parked();
        changed.try_send(()).unwrap();
        cx.run_until_parked();
        changed.try_send(()).unwrap();
        cx.executor().advance_clock(SETTLE);
        cx.run_until_parked();
        let hat = Holding {
            total: 1,
            ..Default::default()
        };
        counts().try_send(Ok(Holdings([(12, hat)].into()))).unwrap();
        cx.run_until_parked();
        grabber.read_with(cx, |grabber, _| {
            let Drops::Ready(group) = &grabber.drops[&3] else {
                panic!("lost cached drops")
            };
            let line = &group.lines[0];
            assert_eq!(line.held, hat);
            assert!(line.facts.contains(&("Owned", "1/1".into())));
        });
    }

    #[gpui::test]
    fn a_drop_row_copies_and_registers_from_its_menu(cx: &mut TestAppContext) {
        let (grabber, cx) = open(cx);
        cx.simulate_accessibility_activation();
        grabber.update(cx, |grabber, cx| {
            grabber
                .shown
                .as_ref()
                .unwrap()
                .automation
                .update_drops(|state| {
                    register_items(&mut state.items, vec![ItemQuery::ItemId { item_id: 12 }])
                });
            grabber.source = GrabSource::Monsters;
            grabber.located = Some(located("battleontown"));
            grabber.take(
                GrabSnapshot {
                    heading: None,
                    map: Some("battleontown".into()),
                    entries: vec![frogzard()],
                },
                cx,
            );
            grabber.select(3, cx);
            grabber.drops.insert(3, Drops::Ready(frogzard_drops()));
            cx.notify();
        });
        cx.run_until_parked();
        let tree = cx.update(|window, _| window.debug_a11y_tree_json().unwrap());
        assert!(tree.contains("Frog Hat is a registered drop"));
        let scale = cx.debug_bounds("grab-line-1").unwrap().center();
        pick_from_menu(cx, scale, 1);
        let copied = cx.read_from_clipboard().and_then(|item| item.text());
        assert_eq!(copied.as_deref(), Some("13"));

        pick_from_menu(cx, scale, 2);
        assert!(grabber.read_with(cx, |grabber, _| {
            grabber.listed().has_drop(Some(13), "Frogzard Scale")
        }));
    }

    #[test]
    fn snapshot_quest_and_drops() {
        const LINE_Y: f32 = 300.0;
        let folder = crate::test_support::scratch("grabber-records");
        let tab = || {
            let automation = Automation::default();
            automation.update_drops(|state| {
                register_items(&mut state.items, vec![ItemQuery::ItemId { item_id: 12 }])
            });
            ShownTab::fake("Alt 1", automation)
        };
        let quest = Entry {
            meta: "In progress".into(),
            badges: vec!["Daily"],
            facts: vec![
                ("Quest ID", "4570".into()),
                ("Status", "In progress".into()),
            ],
            groups: vec![
                GrabGroup {
                    title: "Requirements",
                    lines: vec![
                        GrabLine {
                            needed: true,
                            held: crate::domain::grabber::Holding {
                                total: 7,
                                bank: 4,
                                ..Default::default()
                            },
                            ..line(1, "Bone Dust", 10)
                        },
                        GrabLine {
                            needed: true,
                            held: crate::domain::grabber::Holding {
                                total: 5,
                                ..Default::default()
                            },
                            ..line(2, "Slime Sample", 5)
                        },
                    ],
                },
                GrabGroup {
                    title: "Rewards",
                    lines: vec![
                        GrabLine {
                            chance: Some(25.0),
                            ..line(11, "Dragon Blade", 1)
                        },
                        line(12, "Frog Hat", 1),
                    ],
                },
            ],
            acts: vec![
                Act::Register { quest_id: 4570 }.into(),
                Act::Game(GrabAction::FakeComplete { quest_id: 4570 }).into(),
            ],
            ..results(4570, "Gather Bone Dust").entries.remove(0)
        };
        let (monster, drops) = (frogzard(), frogzard_drops());
        let size = gpui::size(px(WIDTH), px(HEIGHT));
        let hover_line = |cx: &mut gpui::HeadlessAppContext, window: gpui::AnyWindowHandle| {
            mira_ui::hover(cx, window, 640.0, LINE_Y);
        };
        mira_ui::snapshot_with(
            "grabber-quest",
            size,
            |window, cx| {
                let quest = quest.clone();
                cx.new(|cx| {
                    let client = Client::empty_for_tests(&folder, cx);
                    let mut grabber = LoaderGrabber::new(client, ToolTarget::Selected, window, cx);
                    grabber.shown = Some(tab());
                    grabber.source = GrabSource::Quests;
                    grabber.take(
                        GrabSnapshot {
                            heading: None,
                            map: None,
                            entries: vec![quest],
                        },
                        cx,
                    );
                    grabber.select(4570, cx);
                    grabber
                })
            },
            hover_line,
        );
        mira_ui::snapshot_with(
            "grabber-drops",
            size,
            |window, cx| {
                let (monster, drops) = (monster.clone(), drops.clone());
                cx.new(|cx| {
                    let client = Client::empty_for_tests(&folder, cx);
                    let mut grabber = LoaderGrabber::new(client, ToolTarget::Selected, window, cx);
                    grabber.shown = Some(tab());
                    grabber.source = GrabSource::Monsters;
                    grabber.located = Some(located("battleontown"));
                    grabber.take(
                        GrabSnapshot {
                            heading: None,
                            map: Some("battleontown".into()),
                            entries: vec![monster],
                        },
                        cx,
                    );
                    grabber.select(3, cx);
                    grabber.drops.insert(3, Drops::Ready(drops));
                    grabber.opened.insert(12);
                    grabber
                })
            },
            |cx, window| mira_ui::click(cx, window, gpui::MouseButton::Right, 700.0, 273.0),
        );
    }

    #[test]
    fn snapshot_narrow_toolbar() {
        let folder = crate::test_support::scratch("grabber");
        let size = gpui::size(px(MIN_WIDTH), px(MIN_HEIGHT));
        mira_ui::snapshot("grabber-narrow", size, move |window, cx| {
            cx.new(|cx| {
                let client = Client::empty_for_tests(&folder, cx);
                let mut grabber = LoaderGrabber::new(client, ToolTarget::Selected, window, cx);
                grabber.shown = Some(ShownTab::fake("Alt 1", Automation::default()));
                grabber.source = GrabSource::Quests;
                let quest = |key: i64, name: &str, status: &str| Entry {
                    meta: status.into(),
                    ..results(key, name).entries.remove(0)
                };
                grabber.take(
                    GrabSnapshot {
                        heading: None,
                        map: None,
                        entries: vec![
                            quest(4567, "The Dragon's Hoard of Unreasonably Long Names", ""),
                            quest(4570, "Gather Bone Dust", "In progress"),
                            quest(4571, "Slay the Lich", "Done"),
                        ],
                    },
                    cx,
                );
                grabber.select(4570, cx);
                grabber.quests.problem = Some("IDs are whole numbers above 0".into());
                grabber.status = Some(Outcome {
                    text: "Couldn't save: the volume is read-only".into(),
                    failed: true,
                });
                grabber
            })
        });
    }

    #[test]
    fn a_quick_read_shows_no_spinner_and_a_slow_one_waits_before_showing_it() {
        use std::time::Duration;
        let ms = Duration::from_millis;
        let folder = crate::test_support::scratch("grabber-spinner");
        let recording = mira_ui::observe(
            gpui::size(px(WIDTH), px(HEIGHT)),
            ms(2000),
            |window, cx| {
                cx.new(|cx| {
                    let client = Client::empty_for_tests(&folder, cx);
                    let mut grabber = LoaderGrabber::new(client, ToolTarget::Selected, window, cx);
                    grabber.shown = Some(ShownTab::fake("Alt 1", Automation::default()));
                    grabber.take(blacksmith(), cx);
                    grabber
                })
            },
            |cx, window| {
                cx.update_window(window, |root, _, cx| {
                    let grabber = root.downcast::<LoaderGrabber>().unwrap();
                    grabber.update(cx, |grabber, cx| {
                        grabber.open_source(GrabSource::Inventory, cx);
                        cx.spawn(async move |this, cx| {
                            let mut at = Duration::ZERO;
                            for (when, step) in [
                                (80, Step::Rows(results(1, "Bone Dust"))),
                                (300, Step::Open(GrabSource::Bank)),
                                (900, Step::Rows(results(4, "Bone Dust"))),
                                (1000, Step::Open(GrabSource::TempInventory)),
                                (1150, Step::Open(GrabSource::Monsters)),
                                (1400, Step::Rows(results(3, "Frogzard"))),
                                (1500, Step::Open(GrabSource::Quests)),
                            ] {
                                cx.background_executor().timer(ms(when) - at).await;
                                at = ms(when);
                                let _ = this.update(cx, |grabber, cx| match step {
                                    Step::Rows(rows) => grabber.take(rows, cx),
                                    Step::Open(source) => grabber.open_source(source, cx),
                                });
                            }
                        })
                        .detach();
                    });
                })
                .unwrap();
            },
        );
        let between = |from: u64, to: u64| {
            recording
                .frames
                .iter()
                .filter(move |frame| frame.at > ms(from) && frame.at < ms(to))
        };
        let still = |from, to| between(from, to).all(|frame| frame.changed == 0);
        let spinning = |from, to| between(from, to).all(|frame| frame.changed > 0);
        assert!(still(20, 75), "a quick read drew something while it waited");
        assert!(still(320, 595), "a slow read showed its spinner too soon");
        assert!(spinning(620, 890), "a slow read never showed its spinner");
        assert!(still(1020, 1145), "a slow read showed its spinner too soon");
        assert!(
            still(1170, 1395),
            "switching sources mid-wait kept the old wait's delay"
        );
        assert!(
            still(1520, 1795),
            "the next slow read showed its spinner at once"
        );
        assert!(
            spinning(1820, 2000),
            "the next slow read never showed its spinner"
        );
    }

    enum Step {
        Rows(GrabSnapshot),
        Open(GrabSource),
    }

    #[test]
    fn snapshot_shop_warning() {
        let folder = crate::test_support::scratch("grabber");
        let size = gpui::size(px(WIDTH), px(HEIGHT));
        mira_ui::snapshot("grabber-shop-warning", size, move |window, cx| {
            cx.new(|cx| {
                let client = Client::empty_for_tests(&folder, cx);
                let mut grabber = LoaderGrabber::new(client, ToolTarget::Selected, window, cx);
                grabber.shown = Some(ShownTab::fake("Alt 1", Automation::default()));
                grabber.take(
                    GrabSnapshot {
                        heading: None,
                        map: None,
                        entries: Vec::new(),
                    },
                    cx,
                );
                grabber.shop_warning = Some(ShopWarning {
                    load: Load::Shop(1234),
                    quiet: false,
                });
                grabber
            })
        });
    }
}
