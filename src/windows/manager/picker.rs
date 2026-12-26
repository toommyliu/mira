use std::{
    cell::{Cell, RefCell},
    path::{Path, PathBuf},
    rc::Rc,
    sync::Arc,
};

use gpui::{
    AnyElement, App, AppContext as _, Context, DefiniteLength, Entity, FocusHandle, Focusable as _,
    FontWeight, InteractiveElement as _, IntoElement, KeyDownEvent, ListAlignment, ListOffset,
    ListState, ParentElement as _, Pixels, Role, SharedString, StatefulInteractiveElement as _,
    Styled as _, Subscription, WeakEntity, Window, div, list, prelude::FluentBuilder as _, px,
    relative,
};
use mira_ui::{
    ActiveTheme as _, PointerCursor as _, StyledExt as _, Theme, h_flex,
    nav::{self, ActiveDescendant as _, Axis, Step},
    primitives::{Icon, Input, InputEvent, Marquee, Scrollbar, small_icon},
    v_flex,
};

use super::{
    Manager,
    library::{Twins, folders, search},
    overview::small,
    run::RunDialog,
    schedule::loading,
    view::list_fade,
};
use crate::{
    tabs::script_catalog::{self, LibrarySnapshot, ScriptCatalog},
    windows::scripts::home_relative,
};

const OVERDRAW: Pixels = px(120.0);
pub(super) const ROW: Pixels = px(30.0);
const ROWS_ABOVE_CHOSEN: usize = 2;
const NAME_BESIDE_SOURCE: DefiniteLength = relative(0.6);

#[derive(Clone)]
pub(super) struct About {
    pub(super) name: SharedString,
    pub(super) place: Option<SharedString>,
    pub(super) description: Option<SharedString>,
    pub(super) tags: Vec<SharedString>,
}

impl About {
    pub(super) fn of(script: &Path, listing: &Listing, cx: &App) -> Option<Self> {
        let library = listing.library.as_ref();
        let entry =
            library.and_then(|library| library.entries.iter().find(|entry| entry.path == script));
        match entry {
            Some(entry) => Some(Self {
                name: entry.name.clone(),
                place: place(entry.folder.as_ref(), listing.twins.source(script)),
                description: entry.description.clone(),
                tags: entry.tags.clone(),
            }),
            None => script.is_file().then(|| Self {
                name: script_catalog::name(script, cx),
                place: script.parent().map(home_relative),
                description: None,
                tags: Vec::new(),
            }),
        }
    }
}

fn place(folder: Option<&SharedString>, source: Option<&SharedString>) -> Option<SharedString> {
    match (folder, source) {
        (Some(folder), Some(source)) => Some(format!("{folder} · {source}").into()),
        (folder, source) => folder.or(source).cloned(),
    }
}

struct Row {
    script: PathBuf,
    name: SharedString,
    source: Option<SharedString>,
}

enum Item {
    Folder(SharedString),
    Script(Row),
}

pub(super) struct Listing {
    library: Option<Arc<LibrarySnapshot>>,
    twins: Rc<Twins>,
    query: String,
    items: Vec<Item>,
}

impl Listing {
    fn of(library: Option<Arc<LibrarySnapshot>>, twins: Rc<Twins>, query: String) -> Self {
        let mut items = Vec::new();
        for folder in library
            .iter()
            .flat_map(|library| folders(search(library, &query)))
        {
            items.extend(folder.name.map(Item::Folder));
            items.extend(folder.entries.into_iter().map(|entry| {
                Item::Script(Row {
                    script: entry.path.clone(),
                    name: entry.name.clone(),
                    source: twins.source(&entry.path).cloned(),
                })
            }));
        }
        Self {
            library,
            twins,
            query,
            items,
        }
    }

    fn lists(&self, library: Option<&Arc<LibrarySnapshot>>) -> bool {
        self.library.as_ref().map(Arc::as_ptr) == library.map(Arc::as_ptr)
    }

    fn rows(&self) -> impl Iterator<Item = (usize, &Path)> {
        self.items
            .iter()
            .enumerate()
            .filter_map(|(at, item)| match item {
                Item::Script(row) => Some((at, row.script.as_path())),
                Item::Folder(_) => None,
            })
    }

    pub(super) fn searching(&self) -> bool {
        !self.query.is_empty()
    }

    pub(super) fn finds_nothing(&self) -> bool {
        self.searching() && self.items.is_empty()
    }

    pub(super) fn keeps(&self, script: Option<&Path>) -> bool {
        script.is_some() && (!self.searching() || self.at(script).is_some())
    }

    pub(super) fn first(&self) -> Option<&Path> {
        self.rows().next().map(|(_, script)| script)
    }

    pub(super) fn at(&self, script: Option<&Path>) -> Option<usize> {
        let (at, _) = self.rows().find(|(_, listed)| Some(*listed) == script)?;
        Some(at)
    }

    pub(super) fn step(&self, chosen: Option<&Path>, step: Step) -> Option<PathBuf> {
        let rows: Vec<&Path> = self.rows().map(|(_, script)| script).collect();
        let from = rows.iter().position(|script| Some(*script) == chosen);
        let to = nav::step(from, rows.len(), step, false, |_| true)?;
        Some(rows[to].to_owned())
    }
}

pub(super) struct Picker {
    pub(super) search: Entity<Input>,
    focus: FocusHandle,
    list: ListState,
    listing: RefCell<Rc<Listing>>,
    placed: Cell<bool>,
    _search: Subscription,
}

impl Picker {
    pub(super) fn new(
        style: impl FnOnce(Input) -> Input,
        on_search: fn(&mut Manager, &InputEvent, &mut Context<Manager>),
        cx: &mut Context<Manager>,
    ) -> Self {
        let search = cx.new(|cx| style(Input::new("Search scripts", cx).search()));
        let changes = cx.subscribe(&search, move |this, _, event: &InputEvent, cx| {
            on_search(this, event, cx)
        });
        Self {
            search,
            focus: cx.focus_handle(),
            list: ListState::new(0, ListAlignment::Top, OVERDRAW),
            listing: RefCell::new(Rc::new(Listing::of(None, Rc::default(), String::new()))),
            placed: Cell::new(false),
            _search: changes,
        }
    }

    fn holds_focus(&self, window: &Window, cx: &App) -> bool {
        self.focus.is_focused(window) || self.search.focus_handle(cx).is_focused(window)
    }

    pub(super) fn listing(&self, cx: &App) -> Rc<Listing> {
        let library = ScriptCatalog::latest(cx);
        let query = self.search.read(cx).text().trim();
        let held = self.listing.borrow().clone();
        let (listed, searching) = (held.lists(library.as_ref()), held.query != query);
        if listed && !searching {
            return held;
        }
        let twins = match &library {
            Some(library) if !listed => Rc::new(Twins::of(library)),
            _ => held.twins.clone(),
        };
        let listing = Rc::new(Listing::of(library, twins, query.to_owned()));
        let top = self.list.logical_scroll_top();
        self.list
            .reset_with_uniform_height(listing.items.len(), ROW);
        if !searching {
            self.list.scroll_to(top);
        }
        self.listing.replace(listing.clone());
        listing
    }

    pub(super) fn reveal(&self, script: &Path, cx: &App) {
        let Some(at) = self.listing(cx).at(Some(script)) else {
            return;
        };
        if self.placed.replace(true) {
            self.list.scroll_to_reveal_item(at.saturating_sub(1));
            self.list.scroll_to_reveal_item(at);
        } else {
            self.list.scroll_to(ListOffset {
                item_ix: at.saturating_sub(ROWS_ABOVE_CHOSEN),
                offset_in_item: px(0.0),
            });
        }
    }
}

fn empty(theme: &Theme, text: &'static str) -> AnyElement {
    div()
        .id("scripts-empty")
        .role(Role::Status)
        .aria_label(text)
        .py(theme.space(2.0))
        .px(theme.space(4.0))
        .text_size(small(theme))
        .text_color(theme.muted_foreground)
        .child(text)
        .into_any_element()
}

fn heading(theme: &Theme, at: usize, folder: SharedString) -> AnyElement {
    div()
        .pt(theme.space(2.5))
        .pb(theme.space(1.0))
        .px(theme.space(2.0))
        .font_family(theme.mono_family.clone())
        .text_caption(theme.typography)
        .text_color(theme.muted_foreground)
        .child(Marquee::new(("run-folder", at), folder))
        .into_any_element()
}

pub(super) fn tag(theme: &Theme, text: impl Into<SharedString>) -> impl IntoElement {
    div()
        .flex_none()
        .max_w_full()
        .truncate()
        .h(px(18.0))
        .px(theme.space(1.5))
        .rounded(theme.radius.tag)
        .bg(theme.muted)
        .text_size(theme.typography.secondary)
        .line_height(px(18.0))
        .font_weight(FontWeight::NORMAL)
        .text_color(theme.muted_foreground)
        .child(text.into())
}

type Pick = fn(&mut Manager, PathBuf, &mut Context<Manager>);

pub(super) struct Rows {
    pub(super) listing: Rc<Listing>,
    pub(super) lit: Option<usize>,
    pub(super) current: Option<usize>,
    pub(super) ring: bool,
    pub(super) checks: bool,
    pub(super) owners: Vec<FocusHandle>,
    pub(super) manager: WeakEntity<Manager>,
    pub(super) on_pick: Pick,
    pub(super) on_point: Option<Pick>,
}

impl Rows {
    fn draw(&self, at: usize, window: &mut Window, cx: &mut App) -> AnyElement {
        let theme = cx.theme().clone();
        match self.listing.items.get(at) {
            Some(Item::Folder(folder)) => heading(&theme, at, folder.clone()),
            Some(Item::Script(row)) => self.row(&theme, at, row, window),
            None => div().into_any_element(),
        }
    }

    fn row(&self, theme: &Theme, at: usize, row: &Row, window: &Window) -> AnyElement {
        let lit = self.lit == Some(at);
        let current = self.current == Some(at);
        let answer = |act: Pick| {
            let (manager, script) = (self.manager.clone(), row.script.clone());
            move |cx: &mut App| {
                let _ = manager.update(cx, |manager, cx| act(manager, script.clone(), cx));
            }
        };
        let pick = answer(self.on_pick);
        h_flex()
            .id(("script", at))
            .debug_selector(|| format!("script-{}", row.name))
            .role(Role::ListBoxOption)
            .aria_label(row.name.clone())
            .aria_selected(current)
            .when_some(row.source.clone(), |option, source| {
                option.aria_description(source)
            })
            .when(lit, |option| {
                self.owners.iter().fold(option, |option, owner| {
                    option.aria_active_descendant_of(owner, window)
                })
            })
            .h(ROW)
            .gap(theme.space(2.0))
            .px(theme.space(2.0))
            .rounded(theme.radius.small)
            .pointer_cursor(theme)
            .map(|option| {
                if lit {
                    option.bg(theme.accent)
                } else {
                    let hover = theme.ghost_hover();
                    option.hover(move |option| option.bg(hover))
                }
            })
            .when(lit && self.ring, |option| {
                option.child(
                    theme
                        .focus_ring(theme.radius.small)
                        .inset_0()
                        .rounded(theme.radius.small),
                )
            })
            .when_some(self.on_point.filter(|_| !lit), |option, point| {
                let point = answer(point);
                option.on_mouse_move(move |_, _, cx| point(cx))
            })
            .on_click(move |_, _, cx| pick(cx))
            .child(
                div()
                    .map(|name| match row.source {
                        Some(_) => name.flex_none().max_w(NAME_BESIDE_SOURCE),
                        None => name.flex_1().min_w_0(),
                    })
                    .truncate()
                    .font_weight(FontWeight::MEDIUM)
                    .child(row.name.clone()),
            )
            .children(row.source.clone().map(|source| {
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_right()
                    .text_size(small(theme))
                    .text_color(theme.muted_foreground)
                    .child(source)
            }))
            .children((self.checks && current).then(|| small_icon(Icon::Check, theme.foreground)))
            .into_any_element()
    }
}

pub(super) struct Edges {
    pub(super) top: Pixels,
    pub(super) side: Pixels,
    pub(super) bottom: Pixels,
}

impl Picker {
    pub(super) fn rows(&self, theme: &Theme, rows: Rows, edges: Edges) -> AnyElement {
        let listing = &rows.listing;
        let last = listing.items.len().saturating_sub(1);
        match (&listing.library, listing.items.is_empty()) {
            (None, _) => loading(theme, "scripts-loading", "Loading scripts…")
                .py(theme.space(2.0))
                .px(theme.space(4.0))
                .into_any_element(),
            (Some(_), true) if !listing.searching() => empty(theme, "No scripts yet."),
            (Some(_), true) => empty(theme, "No scripts match."),
            (Some(_), false) => list(self.list.clone(), move |at, window, cx| {
                div()
                    .px(edges.side)
                    .when(at == 0, |row| row.pt(edges.top))
                    .when(at == last, |row| row.pb(edges.bottom))
                    .child(rows.draw(at, window, cx))
                    .into_any_element()
            })
            .size_full()
            .into_any_element(),
        }
    }

    pub(super) fn scrolled(&self) -> Pixels {
        -self.list.scroll_px_offset_for_scrollbar().y
    }

    pub(super) fn scrollbar(&self) -> Scrollbar {
        Scrollbar::list("scripts-scrollbar", self.list.clone())
    }
}

impl Manager {
    pub(super) fn run_searched(&mut self, event: &InputEvent, cx: &mut Context<Self>) {
        let Some(run) = self
            .run
            .as_ref()
            .filter(|_| matches!(event, InputEvent::Changed))
        else {
            return;
        };
        cx.notify();
        if let Some(script) = run.script() {
            run.picker.reveal(script, cx);
        }
        self.choose_a_match(cx);
    }

    pub(super) fn choose_a_match(&mut self, cx: &mut Context<Self>) {
        let Some(run) = &self.run else {
            return;
        };
        let listing = run.picker.listing(cx);
        let kept = listing.keeps(run.script());
        let next = listing.first().filter(|_| !kept).map(Path::to_owned);
        if let Some(next) = next {
            self.choose_script(next, cx);
        }
    }

    fn picker_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(run) = self
            .run
            .as_ref()
            .filter(|run| run.open && run.picker.holds_focus(window, cx))
        else {
            return;
        };
        let Some(step) = Step::from_key(event, Axis::Vertical) else {
            return;
        };
        cx.stop_propagation();
        if let Some(next) = run.picker.listing(cx).step(run.script(), step) {
            self.choose_script(next, cx);
        }
    }

    pub(super) fn script_picker(
        &self,
        theme: &Theme,
        run: &RunDialog,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let picker = &run.picker;
        let listing = picker.listing(cx);
        let ring = nav::keyboard_focused(&picker.focus, window, cx);
        let chosen = listing.at(run.script());
        let side = theme.space(2.0);
        let scripts = picker.rows(
            theme,
            Rows {
                listing,
                lit: chosen,
                current: chosen,
                ring,
                checks: false,
                owners: vec![picker.search.focus_handle(cx), picker.focus.clone()],
                manager: cx.weak_entity(),
                on_pick: Self::choose_script,
                on_point: None,
            },
            Edges {
                top: theme.space(1.0),
                side,
                bottom: theme.space(3.0),
            },
        );
        v_flex()
            .size_full()
            .min_h_0()
            .on_key_down(cx.listener(Self::picker_key))
            .child(
                div()
                    .flex_none()
                    .pt(theme.space(3.0))
                    .px(side)
                    .child(picker.search.clone()),
            )
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .occlude()
                    .child(
                        div()
                            .id("run-scripts")
                            .role(Role::ListBox)
                            .aria_label("Scripts")
                            .track_focus(&picker.focus.clone().tab_stop(true))
                            .size_full()
                            .child(scripts),
                    )
                    .child(list_fade(theme.popover, picker.scrolled()))
                    .when(ring && chosen.is_none(), |list| {
                        list.child(theme.focus_ring(theme.radius.small).inset(theme.space(0.5)))
                    })
                    .child(picker.scrollbar()),
            )
    }
}
