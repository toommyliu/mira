use std::{cell::Cell, ops::Range, rc::Rc};

use gpui::{
    AnyElement, App, Div, ElementId, Entity, FocusHandle, FontWeight, InteractiveElement as _,
    IntoElement, KeyDownEvent, ParentElement, Pixels, RenderOnce, Role, ScrollEvent, ScrollHandle,
    ScrollStrategy, SharedString, Stateful, StatefulInteractiveElement as _, Styled as _,
    UniformListScrollHandle, Window, div, prelude::FluentBuilder as _, px, uniform_list,
};

use super::{
    ContextMenu, Flow, Icon, MenuItem, Pose, Scrollbar, Sortable, icon,
    menu::{self, ItemsBuilder, MenuState},
};
use crate::{
    ActiveTheme as _, IndexHandler, PointerCursor as _, StyledExt as _, Theme, h_flex,
    nav::{self, ActiveDescendant as _, Axis, Step, Typeahead},
    theme::tabular,
    v_flex,
};

type ReorderHandler = Rc<dyn Fn(usize, usize, &mut Window, &mut App)>;
type RowBuilder = Rc<dyn Fn(usize) -> ListItem>;
type RangeHandler = Rc<dyn Fn(Range<usize>, &mut Window, &mut App)>;

const LIST_INSET: Pixels = px(4.0);
const PANE_INSET: Pixels = px(12.0);
const PANE_BLOCK_INSET: Pixels = px(8.0);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Row,
    Header,
}

pub struct ListItem {
    kind: Kind,
    label: SharedString,
    start: Option<AnyElement>,
    end: Option<AnyElement>,
    description: Option<SharedString>,
    children: Vec<AnyElement>,
    disabled: bool,
    selection_check: bool,
    menu: Option<(SharedString, ItemsBuilder)>,
}

impl ListItem {
    pub fn new(label: impl Into<SharedString>) -> Self {
        Self {
            kind: Kind::Row,
            label: label.into(),
            start: None,
            end: None,
            description: None,
            children: Vec::new(),
            disabled: false,
            selection_check: false,
            menu: None,
        }
    }

    pub fn header(label: impl Into<SharedString>) -> Self {
        Self {
            kind: Kind::Header,
            ..Self::new(label)
        }
    }

    pub fn start_slot(mut self, element: impl IntoElement) -> Self {
        self.start = Some(element.into_any_element());
        self
    }

    pub fn end_slot(mut self, element: impl IntoElement) -> Self {
        self.end = Some(element.into_any_element());
        self
    }

    pub fn description(mut self, description: impl Into<SharedString>) -> Self {
        self.description = Some(description.into());
        self
    }

    pub fn disabled(mut self) -> Self {
        self.disabled = true;
        self
    }

    pub fn selection_check(mut self) -> Self {
        self.selection_check = true;
        self
    }

    pub fn context_menu(
        mut self,
        record: impl Into<SharedString>,
        f: impl Fn(&mut Window, &mut App) -> Vec<MenuItem> + 'static,
    ) -> Self {
        self.menu = Some((record.into(), Rc::new(f)));
        self
    }

    fn selectable(&self) -> bool {
        self.kind == Kind::Row && !self.disabled
    }
}

impl ParentElement for ListItem {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.children.extend(elements);
    }
}

#[derive(Clone)]
struct Options {
    id: ElementId,
    menu: Entity<MenuState>,
    count: usize,
    row: RowBuilder,
    selected: Option<usize>,
    ring: bool,
    focus: FocusHandle,
    typeahead: Entity<Typeahead>,
    on_select: Option<IndexHandler>,
    on_activate: Option<IndexHandler>,
    uniform: bool,
    theme: Theme,
}

impl Options {
    fn keys(
        &self,
        reveal: impl Fn(usize) + 'static,
    ) -> impl Fn(&KeyDownEvent, &mut Window, &mut App) + 'static {
        let options = self.clone();
        move |event, window, cx| {
            let Options {
                menu,
                count,
                row,
                selected,
                typeahead,
                on_select,
                on_activate,
                ..
            } = &options;
            let stroke = &event.keystroke;
            if stroke.key == "f10" && stroke.modifiers.shift {
                if let Some((index, (_, items))) = selected
                    .filter(|index| index < count)
                    .and_then(|index| Some((index, row(index).menu?)))
                {
                    reveal(index);
                    let first = menu::first_navigable(&items(window, cx), false);
                    menu::open(menu, first, None, window, cx);
                    cx.stop_propagation();
                }
                return;
            }
            typeahead.update(cx, |typeahead, _| {
                typeahead.end_unless_typed(&event.keystroke)
            });
            if event.keystroke.key == "enter" {
                if let (Some(index), Some(on_activate)) = (selected, on_activate) {
                    on_activate(*index, window, cx);
                    cx.stop_propagation();
                }
                return;
            }
            let next = Step::from_key(event, Axis::Vertical)
                .and_then(|step| nav::step(*selected, *count, step, false, |i| row(i).selectable()))
                .or_else(|| {
                    typeahead.update(cx, |typeahead, cx| {
                        typeahead.find(
                            &event.keystroke,
                            cx.background_executor().now(),
                            (0..*count)
                                .map(|i| (i, row(i)))
                                .filter(|(_, item)| item.selectable())
                                .map(|(i, item)| (i, item.label)),
                            *selected,
                        )
                    })
                });
            let Some(next) = next else {
                return;
            };
            reveal(next);
            if let Some(on_select) = on_select {
                on_select(next, window, cx);
            }
            cx.stop_propagation();
        }
    }

    fn render(&self, index: usize, pose: Pose, window: &mut Window, cx: &mut App) -> AnyElement {
        let mut item = (self.row)(index);
        let menu = item.menu.take().filter(|_| pose == Pose::Rest);
        let label = item.label.clone();
        let row = match item.kind {
            Kind::Header => self.header(index, item),
            Kind::Row => self.item(index, item, pose, window),
        };
        let Some((record, items)) = menu else {
            return row.into_any_element();
        };
        let id = ElementId::from((self.id.clone(), format!("menu-{record}")));
        let state = if self.selected == Some(index) {
            self.menu.clone()
        } else {
            menu::state(&id, false, window, cx)
        };
        ContextMenu::new(id, label)
            .state(state)
            .items(move |window, cx| items(window, cx))
            .child(row)
            .into_any_element()
    }

    fn header(&self, index: usize, item: ListItem) -> Stateful<Div> {
        let layout = self.theme.layout;
        let typography = self.theme.typography;
        h_flex()
            .id(index)
            .role(Role::Heading)
            .aria_label(item.label.clone())
            .flex_none()
            .items_end()
            .gap(layout.space(1.5))
            .px(layout.space(2.0))
            .pb(layout.space(0.5))
            .map(|header| {
                if self.uniform {
                    header.h(layout.control)
                } else {
                    header.pt(px(if index == 0 { 4.0 } else { 10.0 }))
                }
            })
            .text_caption(typography)
            .font_weight(FontWeight::MEDIUM)
            .text_color(self.theme.muted_foreground)
            .when_some(item.start, |header, start| header.child(start))
            .child(div().flex_1().min_w_0().truncate().child(item.label))
            .when_some(item.end, |header, end| header.child(end))
    }

    fn item(&self, index: usize, item: ListItem, pose: Pose, window: &Window) -> Stateful<Div> {
        let layout = self.theme.layout;
        let typography = self.theme.typography;
        let theme = &self.theme;
        let current = self.selected == Some(index) && pose != Pose::Lifted;
        let focus = self.focus.clone();
        let on_select = self.on_select.clone();
        let on_activate = self.on_activate.clone();
        let disabled = item.disabled;
        let quiet = theme.muted_foreground;
        h_flex()
            .id(index)
            .debug_selector(move || format!("row-{index}"))
            .role(Role::ListBoxOption)
            .aria_label(item.label.clone())
            .when_some(item.description.clone(), |row, description| {
                row.aria_description(description)
            })
            .aria_selected(current)
            .aria_position_in_set(index + 1)
            .aria_size_of_set(self.count)
            .when(current, |row| {
                row.aria_active_descendant_of(&self.focus, window)
            })
            .relative()
            .flex_none()
            .gap(layout.space(2.0))
            .min_h(layout.control)
            .px(layout.space(2.0))
            .py(layout.space(1.0))
            .rounded(theme.radius.control)
            .text_body(typography)
            .text_color(theme.foreground)
            .when(disabled, |row| row.opacity(crate::theme::DISABLED_OPACITY))
            .when(current, |row| row.bg(theme.muted))
            .when(current && self.ring, |row| {
                row.child(theme.halo(
                    theme.ring.opacity(0.5),
                    theme.radius.control,
                    Pixels::ZERO,
                    px(3.0),
                ))
            })
            .when(!current && !disabled && pose == Pose::Rest, |row| {
                row.hover(|style| style.bg(theme.muted.opacity(0.5)))
            })
            .when(!disabled, |row| {
                row.pointer_cursor(theme)
                    .on_click(move |event, window, cx| {
                        window.focus(&focus, cx);
                        if event.click_count() >= 2
                            && let Some(on_activate) = &on_activate
                        {
                            on_activate(index, window, cx);
                        } else if let Some(on_select) = &on_select {
                            on_select(index, window, cx);
                        }
                    })
            })
            .when_some(item.start, |row, start| {
                row.child(h_flex().flex_none().child(start))
            })
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .map(|body| {
                        if item.children.is_empty() {
                            body.child(div().truncate().child(item.label))
                        } else {
                            body.children(item.children)
                        }
                    })
                    .when_some(item.description, |body, description| {
                        body.child(
                            div()
                                .truncate()
                                .text_caption(typography)
                                .text_color(quiet)
                                .child(description),
                        )
                    }),
            )
            .when_some(item.end, |row, end| {
                row.child(
                    h_flex()
                        .flex_none()
                        .gap(layout.space(1.0))
                        .text_caption(typography)
                        .font_features(tabular())
                        .text_color(quiet)
                        .child(end),
                )
            })
            .when(item.selection_check, |row| {
                row.child(
                    h_flex()
                        .size(layout.space(3.0))
                        .flex_none()
                        .justify_center()
                        .when(current, |mark| {
                            mark.child(icon(Icon::Check, theme.foreground).size(layout.space(3.0)))
                        }),
                )
            })
    }
}

fn selected_menu(
    id: &ElementId,
    row: &RowBuilder,
    selected: Option<usize>,
    count: usize,
    window: &mut Window,
    cx: &mut App,
) -> Entity<MenuState> {
    let record = selected
        .filter(|index| *index < count)
        .and_then(|index| row(index).menu)
        .map(|(record, _)| record)
        .unwrap_or_default();
    menu::state(
        &ElementId::from((id.clone(), format!("selected-menu-{record}"))),
        false,
        window,
        cx,
    )
}

fn scroll_into_view(scroll: &ScrollHandle, index: usize, inset: Pixels) {
    let Some(item) = scroll.bounds_for_item(index) else {
        return;
    };
    let view = scroll.bounds();
    let mut offset = scroll.offset();
    if item.top() + offset.y < view.top() + inset {
        offset.y = view.top() + inset - item.top();
    } else if item.bottom() + offset.y > view.bottom() - inset {
        offset.y = view.bottom() - inset - item.bottom();
    }
    scroll.set_offset(offset);
}

fn contain_scroll(_: &ScrollEvent, _: &mut Window, cx: &mut App) {
    cx.stop_propagation();
}

fn list_frame(id: ElementId, label: SharedString, flush: bool, options: &Options) -> Stateful<Div> {
    div()
        .id(id)
        .role(Role::ListBox)
        .aria_label(label)
        .track_focus(&options.focus.clone().tab_stop(true))
        .when(!flush, |frame| {
            frame
                .rounded(options.theme.radius.panel)
                .bg(options.theme.card)
                .border_1()
                .border_color(options.theme.border)
        })
}

#[derive(Clone, Copy)]
enum Height {
    Content,
    Fixed(Pixels),
    Fill,
}

#[derive(IntoElement)]
pub struct List {
    id: ElementId,
    label: SharedString,
    count: usize,
    row: RowBuilder,
    selected: Option<usize>,
    height: Height,
    on_select: Option<IndexHandler>,
    on_activate: Option<IndexHandler>,
    on_reorder: Option<ReorderHandler>,
    pinned: usize,
    flush: bool,
    scroll: Option<ScrollHandle>,
}

impl List {
    pub fn new(
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        count: usize,
        row: impl Fn(usize) -> ListItem + 'static,
    ) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            count,
            row: Rc::new(row),
            selected: None,
            height: Height::Content,
            on_select: None,
            on_activate: None,
            on_reorder: None,
            pinned: 0,
            flush: false,
            scroll: None,
        }
    }

    pub fn selected(mut self, selected: Option<usize>) -> Self {
        self.selected = selected;
        self
    }

    pub fn height(mut self, height: Pixels) -> Self {
        self.height = Height::Fixed(height);
        self
    }

    pub fn fill(mut self) -> Self {
        self.height = Height::Fill;
        self
    }

    pub fn flush(mut self) -> Self {
        self.flush = true;
        self
    }

    pub fn track_scroll(mut self, scroll: &ScrollHandle) -> Self {
        self.scroll = Some(scroll.clone());
        self
    }

    pub fn on_reorder(mut self, f: impl Fn(usize, usize, &mut Window, &mut App) + 'static) -> Self {
        self.on_reorder = Some(Rc::new(f));
        self
    }

    pub fn pin_first(mut self, count: usize) -> Self {
        self.pinned = count;
        self
    }

    pub fn on_select(mut self, f: impl Fn(usize, &mut Window, &mut App) + 'static) -> Self {
        self.on_select = Some(Rc::new(f));
        self
    }

    pub fn on_activate(mut self, f: impl Fn(usize, &mut Window, &mut App) + 'static) -> Self {
        self.on_activate = Some(Rc::new(f));
        self
    }
}

impl RenderOnce for List {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let focus = nav::focus_handle((self.id.clone(), "focus"), window, cx);
        let scroll = self.scroll.unwrap_or_else(|| {
            window
                .use_keyed_state((self.id.clone(), "scroll"), cx, |_, _| ScrollHandle::new())
                .read(cx)
                .clone()
        });
        let options = Options {
            id: self.id.clone(),
            menu: selected_menu(&self.id, &self.row, self.selected, self.count, window, cx),
            count: self.count,
            row: self.row,
            selected: self.selected,
            ring: nav::keyboard_focused(&focus, window, cx),
            focus,
            typeahead: window.use_keyed_state((self.id.clone(), "typeahead"), cx, |_, _| {
                Typeahead::default()
            }),
            on_select: self.on_select,
            on_activate: self.on_activate,
            uniform: false,
            theme: cx.theme().clone(),
        };
        let reveal = scroll.clone();
        let block_inset = if self.flush {
            PANE_BLOCK_INSET
        } else {
            LIST_INSET
        };
        let bar = Scrollbar::new((self.id.clone(), "scrollbar"), scroll.clone());
        let keys = options.keys({
            let reveal = reveal.clone();
            move |index| scroll_into_view(&reveal, index, block_inset)
        });
        let (selected, count, pinned) = (self.selected, self.count, self.pinned);
        let move_by_key = self.on_reorder.clone();
        let list = list_frame(self.id, self.label, self.flush, &options)
            .on_key_down(move |event, window, cx| {
                let stroke = &event.keystroke;
                let alone = gpui::Modifiers {
                    alt: true,
                    ..Default::default()
                };
                let (Some(reorder), Some(from), true) =
                    (&move_by_key, selected, stroke.modifiers == alone)
                else {
                    return keys(event, window, cx);
                };
                let to = match stroke.key.as_str() {
                    "up" if from > pinned => from - 1,
                    "down" if from >= pinned && from + 1 < count => from + 1,
                    _ => return keys(event, window, cx),
                };
                scroll_into_view(&reveal, to, block_inset);
                reorder(from, to, window, cx);
                cx.stop_propagation();
            })
            .flex()
            .flex_col()
            .gap(px(1.0))
            .map(|list| match self.height {
                Height::Content => list,
                Height::Fixed(height) => list.h(height),
                Height::Fill => list.size_full(),
            })
            .map(|list| {
                if self.flush {
                    list.px(PANE_INSET).py(PANE_BLOCK_INSET)
                } else if matches!(self.height, Height::Content) {
                    list.p(LIST_INSET)
                } else {
                    list.p(LIST_INSET).pr(Scrollbar::GUTTER)
                }
            });
        let count = self.count;
        let list = match self.on_reorder {
            Some(reorder) => Sortable::new(
                list,
                Flow::Column,
                0..count,
                move |(index, pose), window, cx| options.render(index, pose, window, cx),
                move |from, to, window, cx| reorder(from, to, window, cx),
            )
            .scrolls(&scroll)
            .pin_first(self.pinned)
            .into_any_element(),
            None => list
                .overflow_y_scroll()
                .track_scroll(&scroll)
                .children(
                    (0..count)
                        .map(|index| options.render(index, Pose::Rest, window, cx))
                        .collect::<Vec<_>>(),
                )
                .into_any_element(),
        };
        div()
            .relative()
            .when(matches!(self.height, Height::Fill), |root| {
                root.flex_1().min_h_0()
            })
            .when(!matches!(self.height, Height::Content), |root| {
                root.on_scroll(contain_scroll)
            })
            .child(list)
            .child(bar)
    }
}

#[derive(Clone, Default)]
pub struct VirtualListState {
    scroll: UniformListScrollHandle,
    selected: Rc<Cell<Option<usize>>>,
}

#[derive(IntoElement)]
pub struct VirtualList {
    id: ElementId,
    label: SharedString,
    count: usize,
    row: RowBuilder,
    selected: Option<usize>,
    height: Height,
    on_select: Option<IndexHandler>,
    on_activate: Option<IndexHandler>,
    on_visible: Option<RangeHandler>,
    flush: bool,
    state: Option<VirtualListState>,
}

impl VirtualList {
    pub fn new(
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        count: usize,
        row: impl Fn(usize) -> ListItem + 'static,
    ) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            count,
            row: Rc::new(row),
            selected: None,
            height: Height::Fixed(px(320.0)),
            on_select: None,
            on_activate: None,
            on_visible: None,
            flush: false,
            state: None,
        }
    }

    pub fn selected(mut self, selected: Option<usize>) -> Self {
        self.selected = selected;
        self
    }

    pub fn height(mut self, height: Pixels) -> Self {
        self.height = Height::Fixed(height);
        self
    }

    pub fn fill(mut self) -> Self {
        self.height = Height::Fill;
        self
    }

    pub fn flush(mut self) -> Self {
        self.flush = true;
        self
    }

    pub fn state(mut self, state: &VirtualListState) -> Self {
        self.state = Some(state.clone());
        self
    }

    pub fn on_select(mut self, f: impl Fn(usize, &mut Window, &mut App) + 'static) -> Self {
        self.on_select = Some(Rc::new(f));
        self
    }

    pub fn on_activate(mut self, f: impl Fn(usize, &mut Window, &mut App) + 'static) -> Self {
        self.on_activate = Some(Rc::new(f));
        self
    }

    pub fn on_visible(mut self, f: impl Fn(Range<usize>, &mut Window, &mut App) + 'static) -> Self {
        self.on_visible = Some(Rc::new(f));
        self
    }
}

struct Watch(RangeHandler);

impl gpui::UniformListDecoration for Watch {
    fn compute(
        &self,
        visible_range: Range<usize>,
        _: gpui::Bounds<Pixels>,
        _: gpui::Point<Pixels>,
        _: Pixels,
        _: usize,
        window: &mut Window,
        cx: &mut App,
    ) -> gpui::AnyElement {
        (self.0)(visible_range, window, cx);
        div().into_any_element()
    }
}

impl RenderOnce for VirtualList {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let focus = nav::focus_handle((self.id.clone(), "focus"), window, cx);
        let state = self.state.unwrap_or_else(|| {
            window
                .use_keyed_state((self.id.clone(), "state"), cx, |_, _| {
                    VirtualListState::default()
                })
                .read(cx)
                .clone()
        });
        let scroll = state.scroll;
        let options = Options {
            id: self.id.clone(),
            menu: selected_menu(&self.id, &self.row, self.selected, self.count, window, cx),
            count: self.count,
            row: self.row,
            selected: self.selected,
            ring: nav::keyboard_focused(&focus, window, cx),
            focus,
            typeahead: window.use_keyed_state((self.id.clone(), "typeahead"), cx, |_, _| {
                Typeahead::default()
            }),
            on_select: self.on_select,
            on_activate: self.on_activate,
            uniform: true,
            theme: cx.theme().clone(),
        };
        if state.selected.replace(self.selected) != self.selected
            && let Some(selected) = self.selected
        {
            scroll.scroll_to_item(selected, ScrollStrategy::Nearest);
        }
        let reveal = scroll.clone();
        let render_options = options.clone();
        let bar = Scrollbar::new(
            (self.id.clone(), "scrollbar"),
            scroll.0.borrow().base_handle.clone(),
        );
        let flush = self.flush;
        let on_visible = self.on_visible;
        list_frame(self.id.clone(), self.label, flush, &options)
            .relative()
            .on_scroll(contain_scroll)
            .on_key_down(
                options.keys(move |index| reveal.scroll_to_item(index, ScrollStrategy::Nearest)),
            )
            .map(|list| match self.height {
                Height::Fixed(height) => list.h(height),
                Height::Content | Height::Fill => list.flex_1().min_h_0(),
            })
            .child(
                uniform_list((self.id, "rows"), self.count, move |range, window, cx| {
                    range
                        .map(|index| {
                            div().pb(px(1.0)).child(render_options.render(
                                index,
                                Pose::Rest,
                                window,
                                cx,
                            ))
                        })
                        .collect()
                })
                .track_scroll(&scroll)
                .size_full()
                .when_some(on_visible, |rows, on_visible| {
                    rows.with_decoration(Watch(on_visible))
                })
                .map(|rows| {
                    if flush {
                        rows.px(PANE_INSET).py(PANE_BLOCK_INSET)
                    } else {
                        rows.p(LIST_INSET).pr(Scrollbar::GUTTER)
                    }
                }),
            )
            .child(bar)
    }
}
