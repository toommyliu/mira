use std::path::{Path, PathBuf};

use gpui::{
    AnyElement, AppContext as _, Context, Entity, FontWeight, InteractiveElement as _, IntoElement,
    ParentElement as _, Role, ScrollHandle, SharedString, StatefulInteractiveElement as _,
    Styled as _, Subscription, Window, div, prelude::FluentBuilder as _, px,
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
    tabs::script_catalog::{self, LibraryEntry, ScriptCatalog},
    windows::scripts::home_relative,
};

pub(super) type Find = fn(&mut Manager) -> Option<&mut Picker>;
pub(super) type Choose = fn(&mut Manager, PathBuf, &mut Window, &mut Context<Manager>);

pub(super) struct Picker {
    pub(super) query: Entity<Input>,
    pub(super) source: Option<usize>,
    pub(super) selected: Option<PathBuf>,
    scroll: ScrollHandle,
    _query: Subscription,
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
            scroll: ScrollHandle::new(),
            _query: changes,
        }
    }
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

struct Row {
    path: PathBuf,
    name: SharedString,
    about: Option<SharedString>,
    recent: bool,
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
        let query = picker.query.read(cx).text().trim().to_lowercase();
        let library = ScriptCatalog::latest(cx);
        let sources: Vec<SharedString> = library
            .iter()
            .flat_map(|library| &library.sources)
            .map(|source| SharedString::from(source.name.to_string()))
            .collect();
        let mut groups: Vec<(SharedString, Vec<Row>)> = Vec::new();
        if query.is_empty() && picker.source.is_none() {
            let recent: Vec<Row> = self
                .recent_scripts(cx)
                .into_iter()
                .map(|path| {
                    let (name, about) = match about(&path, cx) {
                        Some(entry) => (entry.name, entry.description),
                        None => (
                            script_catalog::name(&path, cx),
                            path.parent().map(home_relative),
                        ),
                    };
                    Row {
                        name,
                        about,
                        path,
                        recent: true,
                    }
                })
                .collect();
            if !recent.is_empty() {
                groups.push(("Recent".into(), recent));
            }
        }
        if let Some(library) = &library {
            let mut entries: Vec<&LibraryEntry> = library
                .entries
                .iter()
                .filter(|entry| {
                    picker
                        .source
                        .is_none_or(|source| entry.source == Some(source))
                })
                .filter(|entry| query.is_empty() || entry.matches(&query))
                .collect();
            let folder = |entry: &LibraryEntry| -> SharedString {
                let source = entry
                    .source
                    .and_then(|source| sources.get(source).cloned())
                    .unwrap_or_else(|| "Other".into());
                match &entry.folder {
                    Some(folder) => format!("{source} / {folder}").into(),
                    None => source,
                }
            };
            entries.sort_by(|a, b| {
                (folder(a), a.name.to_lowercase()).cmp(&(folder(b), b.name.to_lowercase()))
            });
            for entry in entries {
                let label = folder(entry);
                let row = Row {
                    path: entry.path.clone(),
                    name: entry.name.clone(),
                    about: entry.description.clone(),
                    recent: false,
                };
                match groups.last_mut() {
                    Some((last, rows)) if *last == label => rows.push(row),
                    _ => groups.push((label, vec![row])),
                }
            }
        }
        let selected = picker.selected.clone();
        let mut rows: Vec<AnyElement> = Vec::new();
        for (label, entries) in groups {
            rows.push(group(theme, label));
            for (at, row) in entries.into_iter().enumerate() {
                let chosen = selected.as_ref() == Some(&row.path);
                let path = row.path.clone();
                let key = format!("{id}-{}-{at}", row.path.display());
                let forget = row.recent.then(|| {
                    let hidden = row.path.clone();
                    div()
                        .flex_none()
                        .when(!chosen, |slot| {
                            slot.invisible()
                                .group_hover(key.clone(), |slot| slot.visible())
                        })
                        .child(
                            Button::icon(
                                SharedString::from(format!("{key}-forget")),
                                Icon::X,
                                "Remove from recent",
                            )
                            .variant(Variant::Ghost)
                            .size(Size::XSmall)
                            .tooltip("Remove from recent")
                            .on_click(cx.listener(
                                move |_, _, _, cx| {
                                    crate::settings::hide_recent_script(hidden.clone(), cx);
                                    cx.notify();
                                },
                            )),
                        )
                });
                rows.push(
                    h_flex()
                        .id(SharedString::from(key.clone()))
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
                                picker.selected = Some(path.clone());
                            }
                            choose(this, path.clone(), window, cx);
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
                                        .child(row.name),
                                )
                                .children(row.about.map(|about| {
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
                .child(match (&library, query.is_empty()) {
                    (None, _) => "Loading your scripts…",
                    (Some(_), true) => "No scripts in this source.",
                    (Some(_), false) => "No scripts match the search.",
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
        v_flex()
            .size_full()
            .min_h(px(120.0))
            .gap(theme.space(1.5))
            .child(div().flex_none().child(picker.query.clone()))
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
