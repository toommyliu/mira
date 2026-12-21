use std::{
    cell::RefCell,
    path::{Path, PathBuf},
    rc::Rc,
    sync::Arc,
};

use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, FontWeight, InteractiveElement as _,
    IntoElement, KeyBinding, KeyDownEvent, NoAction, ParentElement as _, Role, ScrollHandle,
    SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, Window, div,
    prelude::FluentBuilder as _, px,
};
use mira_ui::{
    PointerCursor as _, StyledExt as _, Theme, h_flex,
    primitives::{
        Button, Icon, Input, InputEvent, Scrollbar, ToggleGroup,
        button::{Size, Variant},
    },
    v_flex,
};

use super::{Manager, with};
use crate::{
    tabs::script_catalog::{self, LibraryEntry, LibrarySnapshot, ScriptCatalog},
    windows::scripts::home_relative,
};

const PICKER: &str = "ManagerPicker";

pub(super) fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("enter", NoAction, Some(&format!("{PICKER} > Input"))),
        KeyBinding::new("up", NoAction, Some(&format!("{PICKER} > Input"))),
        KeyBinding::new("down", NoAction, Some(&format!("{PICKER} > Input"))),
    ]);
}

pub(super) type Find = fn(&mut Manager) -> Option<&mut Picker>;
pub(super) type Choose = fn(&mut Manager, PathBuf, Via, &mut Window, &mut Context<Manager>);

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Via {
    Pointer,
    Arrow,
    Enter,
}

pub(super) struct Picker {
    pub(super) query: Entity<Input>,
    pub(super) source: Option<usize>,
    pub(super) selected: Option<PathBuf>,
    cursor: Option<SharedString>,
    scroll: ScrollHandle,
    listing: RefCell<Option<Listing>>,
    _query: Subscription,
}

struct Listing {
    library: Option<Arc<LibrarySnapshot>>,
    query: String,
    source: Option<usize>,
    recent: Vec<PathBuf>,
    groups: Rc<[Group]>,
}

impl Listing {
    fn holds(
        &self,
        library: &Option<Arc<LibrarySnapshot>>,
        query: &str,
        source: Option<usize>,
        recent: &[PathBuf],
    ) -> bool {
        let same_library = match (&self.library, library) {
            (Some(held), Some(latest)) => Arc::ptr_eq(held, latest),
            (None, None) => true,
            _ => false,
        };
        same_library && self.query == query && self.source == source && self.recent == recent
    }
}

struct Group {
    label: SharedString,
    rows: Vec<Row>,
}

struct Row {
    key: SharedString,
    path: PathBuf,
    name: SharedString,
    about: Option<SharedString>,
    recent: bool,
}

impl Picker {
    pub(super) fn new(selected: Option<PathBuf>, cx: &mut Context<Manager>) -> Self {
        drop(ScriptCatalog::ensure_fresh(cx));
        let query = cx.new(|cx| {
            Input::new("Search scripts", cx)
                .placeholder("Search scripts")
                .search()
                .small()
        });
        let changes = cx.subscribe(&query, |_, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Changed) {
                cx.notify();
            }
        });
        Self {
            query,
            source: None,
            selected,
            cursor: None,
            scroll: ScrollHandle::new(),
            listing: RefCell::new(None),
            _query: changes,
        }
    }

    fn groups(&self, id: &'static str, recent: Vec<PathBuf>, cx: &App) -> Rc<[Group]> {
        let query = self.query.read(cx).text().trim();
        let library = ScriptCatalog::latest(cx);
        if let Some(listing) = self.listing.borrow().as_ref()
            && listing.holds(&library, query, self.source, &recent)
        {
            return listing.groups.clone();
        }
        let groups = list(id, &library, query, self.source, &recent, cx);
        *self.listing.borrow_mut() = Some(Listing {
            library,
            query: query.to_owned(),
            source: self.source,
            recent,
            groups: groups.clone(),
        });
        groups
    }

    fn highlighted<'a>(&self, groups: &'a [Group]) -> Option<&'a Row> {
        let selected = self.selected.as_ref()?;
        let mut rows = groups
            .iter()
            .flat_map(|group| &group.rows)
            .filter(|row| row.path == *selected);
        let first = rows.clone().next();
        self.cursor
            .as_ref()
            .and_then(|cursor| rows.find(|row| row.key == *cursor))
            .or(first)
    }

    fn pick(&mut self, row: &Row) -> PathBuf {
        self.cursor = Some(row.key.clone());
        self.selected = Some(row.path.clone());
        row.path.clone()
    }

    fn step(&mut self, groups: &[Group], by: isize) -> Option<PathBuf> {
        let mut rows = Vec::new();
        let mut child = 0;
        for group in groups {
            child += 1;
            for row in &group.rows {
                rows.push((child, row));
                child += 1;
            }
        }
        let at = self
            .highlighted(groups)
            .and_then(|shown| rows.iter().position(|(_, row)| row.key == shown.key));
        let last = rows.len().checked_sub(1)?;
        let to = match at {
            Some(at) => at.saturating_add_signed(by).min(last),
            None if by < 0 => last,
            None => 0,
        };
        let (child, row) = rows[to];
        self.scroll.scroll_to_item(child);
        Some(self.pick(row))
    }
}

fn list(
    id: &'static str,
    library: &Option<Arc<LibrarySnapshot>>,
    query: &str,
    source: Option<usize>,
    recent: &[PathBuf],
    cx: &App,
) -> Rc<[Group]> {
    let query = query.to_lowercase();
    let mut groups: Vec<Group> = Vec::new();
    if query.is_empty() && source.is_none() {
        let rows: Vec<Row> = recent
            .iter()
            .map(|path| {
                let (name, about) = match about(path, cx) {
                    Some(entry) => (entry.name, entry.description),
                    None => (
                        script_catalog::name(path, cx),
                        path.parent().map(home_relative),
                    ),
                };
                Row {
                    key: format!("{id}-recent-{}", path.display()).into(),
                    path: path.clone(),
                    name,
                    about,
                    recent: true,
                }
            })
            .collect();
        if !rows.is_empty() {
            groups.push(Group {
                label: "Recent".into(),
                rows,
            });
        }
    }
    let Some(library) = library else {
        return groups.into();
    };
    let names: Vec<SharedString> = library
        .sources
        .iter()
        .map(|source| SharedString::from(source.name.to_string()))
        .collect();
    let folder = |entry: &LibraryEntry| -> SharedString {
        let source = entry
            .source
            .and_then(|source| names.get(source).cloned())
            .unwrap_or_else(|| "Other".into());
        match &entry.folder {
            Some(folder) => format!("{source} / {folder}").into(),
            None => source,
        }
    };
    let mut entries: Vec<(SharedString, String, &LibraryEntry)> = library
        .entries
        .iter()
        .filter(|entry| source.is_none_or(|source| entry.source == Some(source)))
        .filter(|entry| query.is_empty() || entry.matches(&query))
        .map(|entry| (folder(entry), entry.name.to_lowercase(), entry))
        .collect();
    entries.sort_by(|a, b| (&a.0, &a.1).cmp(&(&b.0, &b.1)));
    let first = groups.len();
    for (label, _, entry) in entries {
        if groups.last().is_none_or(|group| group.label != label) || groups.len() == first {
            groups.push(Group {
                label,
                rows: Vec::new(),
            });
        }
        let group = groups.last_mut().expect("a group was just pushed");
        group.rows.push(Row {
            key: format!("{id}-library-{}-{}", group.label, entry.path.display()).into(),
            path: entry.path.clone(),
            name: entry.name.clone(),
            about: entry.description.clone(),
            recent: false,
        });
    }
    groups.into()
}

pub(super) struct About {
    pub(super) name: SharedString,
    pub(super) description: Option<SharedString>,
    pub(super) tags: Vec<SharedString>,
}

pub(super) fn about(path: &Path, cx: &gpui::App) -> Option<About> {
    let library = ScriptCatalog::latest(cx)?;
    let entry = library.entries.iter().find(|entry| entry.path == path)?;
    Some(About {
        name: entry.name.clone(),
        description: entry.description.clone(),
        tags: entry.tags.clone(),
    })
}

fn group(theme: &Theme, label: SharedString) -> AnyElement {
    div()
        .flex_none()
        .px(theme.space(2.0))
        .pt(theme.space(2.0))
        .pb(theme.space(0.5))
        .text_caption(theme.typography)
        .text_color(theme.muted_foreground)
        .truncate()
        .child(label)
        .into_any_element()
}

impl Manager {
    pub(super) fn picker(
        &self,
        picker: &Picker,
        id: &'static str,
        theme: &Theme,
        find: Find,
        choose: Choose,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let typography = theme.typography;
        let searching = !picker.query.read(cx).text().trim().is_empty();
        let groups = picker.groups(id, self.recent_scripts(cx), cx);
        let library = ScriptCatalog::latest(cx);
        let sources: Vec<SharedString> = library
            .iter()
            .flat_map(|library| &library.sources)
            .map(|source| SharedString::from(source.name.to_string()))
            .collect();
        let shown = picker.highlighted(&groups).map(|row| row.key.clone());
        let mut rows: Vec<AnyElement> = Vec::new();
        for entries in groups.iter() {
            rows.push(group(theme, entries.label.clone()));
            for row in &entries.rows {
                let chosen = shown.as_ref() == Some(&row.key);
                let path = row.path.clone();
                let key = row.key.clone();
                let forget = row.recent.then(|| {
                    let hidden = row.path.clone();
                    Button::icon((key.clone(), 0usize), Icon::X, "Remove from recent")
                        .variant(Variant::Ghost)
                        .size(Size::XSmall)
                        .tooltip("Remove from recent")
                        .when(!chosen, |button| button.revealed_by(key.clone()))
                        .on_click(cx.listener(move |_, _, _, cx| {
                            crate::settings::hide_recent_script(hidden.clone(), cx);
                            cx.notify();
                        }))
                });
                rows.push(
                    h_flex()
                        .id(key.clone())
                        .group(key.clone())
                        .gap(theme.space(1.0))
                        .role(Role::ListBoxOption)
                        .aria_label(row.name.clone())
                        .aria_selected(chosen)
                        .flex_none()
                        .mx(theme.space(1.0))
                        .px(theme.space(2.0))
                        .py(theme.space(1.0))
                        .rounded(theme.radius.control)
                        .pointer_cursor(theme)
                        .map(|row| {
                            if chosen {
                                row.bg(theme.accent).text_color(theme.accent_foreground)
                            } else {
                                row.hover(|row| row.bg(theme.secondary))
                            }
                        })
                        .on_click(cx.listener(move |this, _, window, cx| {
                            if let Some(picker) = find(this) {
                                picker.cursor = Some(key.clone());
                                picker.selected = Some(path.clone());
                            }
                            choose(this, path.clone(), Via::Pointer, window, cx);
                            cx.notify();
                        }))
                        .child(
                            v_flex()
                                .flex_1()
                                .min_w_0()
                                .child(
                                    div()
                                        .truncate()
                                        .font_weight(FontWeight::MEDIUM)
                                        .child(row.name.clone()),
                                )
                                .children(row.about.clone().map(|about| {
                                    div()
                                        .truncate()
                                        .text_caption(typography)
                                        .text_color(theme.muted_foreground)
                                        .child(about)
                                })),
                        )
                        .children(forget)
                        .into_any_element(),
                );
            }
        }
        let empty = rows.is_empty().then(|| {
            div()
                .p(theme.space(3.0))
                .text_caption(typography)
                .text_color(theme.muted_foreground)
                .child(match (&library, searching) {
                    (None, _) => "Loading your scripts…",
                    (Some(_), false) => "No scripts in this source.",
                    (Some(_), true) => "No scripts match the search.",
                })
        });
        let source_picker = (sources.len() > 1).then(|| {
            let options: Vec<SharedString> = std::iter::once("All".into())
                .chain(sources.iter().cloned())
                .collect();
            ToggleGroup::new(
                SharedString::from(format!("{id}-sources")),
                "Source",
                options,
                picker.source.map_or(0, |source| source + 1),
            )
            .small()
            .on_select(with(cx, move |this, index: usize, cx| {
                if let Some(picker) = find(this) {
                    picker.source = index.checked_sub(1);
                }
                cx.notify();
            }))
        });
        let keys = cx.listener(move |this, event: &KeyDownEvent, window, cx| {
            let modifiers = event.keystroke.modifiers;
            if modifiers.modified() {
                return;
            }
            let via = match event.keystroke.key.as_str() {
                "up" | "down" => Via::Arrow,
                "enter" => Via::Enter,
                _ => return,
            };
            cx.stop_propagation();
            if event.is_held && via == Via::Enter {
                return;
            }
            let recent = this.recent_scripts(cx);
            let Some(picker) = find(this) else {
                return;
            };
            let groups = picker.groups(id, recent, cx);
            let chosen = match event.keystroke.key.as_str() {
                "up" => picker.step(&groups, -1).map(|path| (path, via)),
                "down" => picker.step(&groups, 1).map(|path| (path, via)),
                _ => match picker.highlighted(&groups) {
                    Some(row) => Some((row.path.clone(), Via::Enter)),
                    None => groups
                        .iter()
                        .flat_map(|group| group.rows.first())
                        .next()
                        .map(|row| (picker.pick(row), Via::Pointer)),
                },
            };
            if let Some((path, via)) = chosen {
                choose(this, path, via, window, cx);
            }
            cx.notify();
        });
        v_flex()
            .size_full()
            .min_h(px(120.0))
            .gap(theme.space(1.5))
            .child(
                div()
                    .flex_none()
                    .key_context(PICKER)
                    .on_key_down(keys)
                    .child(picker.query.clone()),
            )
            .children(source_picker.map(|group| div().flex_none().child(group)))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .rounded(theme.radius.control)
                    .border_1()
                    .border_color(theme.border)
                    .child(
                        v_flex()
                            .id(SharedString::from(format!("{id}-list")))
                            .role(Role::ListBox)
                            .aria_label("Scripts")
                            .size_full()
                            .overflow_y_scroll()
                            .track_scroll(&picker.scroll)
                            .pb(theme.space(1.0))
                            .children(rows)
                            .children(empty),
                    )
                    .child(Scrollbar::new(
                        SharedString::from(format!("{id}-scrollbar")),
                        picker.scroll.clone(),
                    )),
            )
    }
}
