use std::rc::Rc;

use gpui::{
    AnyElement, App, Bounds, Div, ElementId, Entity, FontWeight, InteractiveElement as _,
    IntoElement, KeyDownEvent, ParentElement, Pixels, RenderOnce, Role, ScrollHandle, SharedString,
    Stateful, StatefulInteractiveElement as _, Styled as _, Window, div,
    prelude::FluentBuilder as _, px,
};

use super::{
    Align, Button, Carried, Carry, ContextMenu, DropdownMenu, Flow, Guests, HoverCard, Icon,
    MenuItem, Pose, Scrollbar, Sortable,
    button::{Size, Variant},
    menu::{self, Handler, ItemsBuilder, MenuState},
};
use crate::{
    ActiveTheme as _, IndexHandler, PointerCursor as _, StyledExt as _, Theme, h_flex,
    nav::{self, ActiveDescendant as _, Axis, Step},
    v_flex,
};

type TabBuilder = Rc<dyn Fn(usize) -> Tab>;
type PickHandler = Rc<dyn Fn(Pick, &mut Window, &mut App)>;
type MoveHandler = Rc<dyn Fn(&[usize], usize, &mut Window, &mut App)>;
type HeldRenderer = Rc<dyn Fn(&Carried, &mut Window, &mut App) -> Option<AnyElement>>;
type CarryHandler = Rc<dyn Fn(Carry, &mut Window, &mut App)>;

const GROUP: &str = "tab";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pick {
    Toggle(usize),
    Extend(usize),
    Clear,
}

impl Pick {
    fn of(event: &gpui::ClickEvent, index: usize) -> Option<Self> {
        let modifiers = event.modifiers();
        if modifiers.platform {
            Some(Self::Toggle(index))
        } else if modifiers.shift {
            Some(Self::Extend(index))
        } else {
            None
        }
    }
}

pub struct Tab {
    label: SharedString,
    start: Option<AnyElement>,
    end: Option<AnyElement>,
    description: Option<SharedString>,
    children: Vec<AnyElement>,
    detail: Option<AnyElement>,
    on_close: Option<Handler>,
    menu: Option<ItemsBuilder>,
    menu_trigger: bool,
    hover_card: Option<HoverCard>,
}

impl Tab {
    pub fn new(label: impl Into<SharedString>) -> Self {
        Self {
            label: label.into(),
            start: None,
            end: None,
            description: None,
            children: Vec::new(),
            detail: None,
            on_close: None,
            menu: None,
            menu_trigger: false,
            hover_card: None,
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

    pub fn detail(mut self, element: impl IntoElement) -> Self {
        self.detail = Some(element.into_any_element());
        self
    }

    pub fn on_close(mut self, f: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_close = Some(Rc::new(f));
        self
    }

    pub fn menu(mut self, f: impl Fn(&mut Window, &mut App) -> Vec<MenuItem> + 'static) -> Self {
        self.menu = Some(Rc::new(f));
        self.menu_trigger = true;
        self
    }

    pub fn context_menu(
        mut self,
        f: impl Fn(&mut Window, &mut App) -> Vec<MenuItem> + 'static,
    ) -> Self {
        self.menu = Some(Rc::new(f));
        self.menu_trigger = false;
        self
    }

    pub fn hover_card(mut self, card: HoverCard) -> Self {
        self.hover_card = Some(card);
        self
    }
}

impl ParentElement for Tab {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.children.extend(elements);
    }
}

impl From<SharedString> for Tab {
    fn from(label: SharedString) -> Self {
        Self::new(label)
    }
}

impl From<&'static str> for Tab {
    fn from(label: &'static str) -> Self {
        Self::new(label)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum TabLayout {
    Horizontal,
    Sidebar,
    PageSidebar,
}

#[derive(IntoElement)]
pub struct Tabs {
    id: ElementId,
    label: SharedString,
    count: usize,
    tab: TabBuilder,
    selected: usize,
    layout: TabLayout,
    line: bool,
    small: bool,
    scroll: Option<ScrollHandle>,
    on_select: Option<IndexHandler>,
    on_activate: Option<IndexHandler>,
    keys: Option<Rc<[ElementId]>>,
    picked: Rc<[usize]>,
    on_pick: Option<PickHandler>,
    on_move: Option<MoveHandler>,
    roaming: Option<(Bounds<Pixels>, HeldRenderer, CarryHandler)>,
    hosting: Option<(Guests, IndexHandler)>,
}

impl Tabs {
    pub fn new(
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        count: usize,
        tab: impl Fn(usize) -> Tab + 'static,
    ) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            count,
            tab: Rc::new(tab),
            selected: 0,
            layout: TabLayout::Horizontal,
            line: false,
            small: false,
            scroll: None,
            on_select: None,
            on_activate: None,
            keys: None,
            picked: Rc::default(),
            on_pick: None,
            on_move: None,
            roaming: None,
            hosting: None,
        }
    }

    pub fn selected(mut self, selected: usize) -> Self {
        self.selected = selected;
        self
    }

    pub fn line(mut self) -> Self {
        self.line = true;
        self
    }

    pub fn small(mut self) -> Self {
        self.small = true;
        self
    }

    pub fn vertical(mut self) -> Self {
        self.layout = TabLayout::Sidebar;
        self
    }

    pub fn page_sidebar(mut self) -> Self {
        self.layout = TabLayout::PageSidebar;
        self
    }

    pub fn track_scroll(mut self, handle: &ScrollHandle) -> Self {
        self.scroll = Some(handle.clone());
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

    pub fn keys(mut self, keys: impl IntoIterator<Item = impl Into<ElementId>>) -> Self {
        self.keys = Some(keys.into_iter().map(Into::into).collect());
        self
    }

    pub fn picked(mut self, picked: Rc<[usize]>) -> Self {
        self.picked = picked;
        self
    }

    pub fn on_pick(mut self, f: impl Fn(Pick, &mut Window, &mut App) + 'static) -> Self {
        self.on_pick = Some(Rc::new(f));
        self
    }

    pub fn on_move(mut self, f: impl Fn(&[usize], usize, &mut Window, &mut App) + 'static) -> Self {
        self.on_move = Some(Rc::new(f));
        self
    }

    pub fn roams(
        mut self,
        home: Bounds<Pixels>,
        held: impl Fn(&Carried, &mut Window, &mut App) -> Option<AnyElement> + 'static,
        on_carry: impl Fn(Carry, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.roaming = Some((home, Rc::new(held), Rc::new(on_carry)));
        self
    }

    pub fn hosts(
        mut self,
        guests: Option<Guests>,
        on_arrive: impl Fn(usize, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.hosting = guests.map(|guests| (guests, Rc::new(on_arrive) as IndexHandler));
        self
    }
}

#[derive(Clone)]
struct Render {
    id: ElementId,
    tab: TabBuilder,
    selected: usize,
    count: usize,
    layout: TabLayout,
    line: bool,
    small: bool,
    ring: bool,
    focus: gpui::FocusHandle,
    menu: Entity<MenuState>,
    on_select: Option<IndexHandler>,
    on_activate: Option<IndexHandler>,
    picked: Rc<[usize]>,
    on_pick: Option<PickHandler>,
    theme: Theme,
}

impl Render {
    fn tab(&self, index: usize, pose: Pose, window: &mut Window, cx: &mut App) -> AnyElement {
        let mut tab = (self.tab)(index);
        let current = index == self.selected && pose != Pose::Lifted;
        let theme = &self.theme;
        let focus = self.focus.clone();
        let on_select = self.on_select.clone();
        let on_activate = self.on_activate.clone();
        let on_pick = self.on_pick.clone();
        let picked = self.picked.contains(&index);
        let clickable = on_select.is_some() || on_activate.is_some();
        let base = div()
            .id(index)
            .role(Role::Tab)
            .aria_label(tab.label.clone())
            .when_some(tab.description.clone(), |tab, description| {
                tab.aria_description(description)
            })
            .aria_selected(current || picked)
            .aria_position_in_set(index + 1)
            .aria_size_of_set(self.count)
            .when(current, |tab| {
                tab.aria_active_descendant_of(&self.focus, window)
            })
            .relative()
            .pointer_cursor(theme)
            .when(clickable && pose == Pose::Rest, |tab| {
                tab.on_click(move |event, window, cx| {
                    window.focus(&focus, cx);
                    if let Some(on_pick) = &on_pick
                        && let Some(pick) = Pick::of(event, index)
                    {
                        on_pick(pick, window, cx);
                    } else if event.click_count() >= 2
                        && let Some(on_activate) = &on_activate
                    {
                        on_activate(index, window, cx);
                    } else if let Some(on_select) = &on_select {
                        on_select(index, window, cx);
                    }
                })
            });
        let label = tab.label.clone();
        let menu = tab.menu.take().filter(|_| pose != Pose::Lifted);
        let more = menu
            .clone()
            .filter(|_| {
                tab.menu_trigger && self.layout != TabLayout::Horizontal && pose == Pose::Rest
            })
            .map(|items| {
                let id = ElementId::from((self.id.clone(), format!("more-{index}")));
                let state = menu::state(&id, false, window, cx);
                let open = state.read(cx).open;
                let focus = nav::focus_handle((id.clone(), "focus"), window, cx);
                let held = open || focus.is_focused(window);
                let trigger = DropdownMenu::new(id)
                    .state(state)
                    .align(Align::End)
                    .trigger(
                        Button::icon(("more", index), Icon::Ellipsis, format!("{label} actions"))
                            .variant(if open { Variant::Ghost } else { Variant::Inset })
                            .size(Size::Small)
                            .focus(focus)
                            .hide_tooltip(),
                    )
                    .items(move |window, cx| items(window, cx));
                (trigger, held)
            });
        let context_menu = menu.map(|items| {
            let id = ElementId::from((self.id.clone(), format!("context-{index}")));
            let state = if current {
                self.menu.clone()
            } else {
                menu::state(&id, false, window, cx)
            };
            let open = state.read(cx).open;
            let context_menu = ContextMenu::new(id, label)
                .state(state)
                .items(move |window, cx| items(window, cx));
            (context_menu, open)
        });
        let menu_held = more.as_ref().is_some_and(|(_, held)| *held)
            || context_menu.as_ref().is_some_and(|(_, open)| *open);
        let card = tab
            .hover_card
            .take()
            .filter(|_| pose == Pose::Rest && !menu_held);
        let row = if self.layout != TabLayout::Horizontal {
            self.vertical_tab(base, tab, index, current, pose, more)
        } else {
            self.horizontal_tab(base, tab, current)
        }
        .when_some(card, |row, card| {
            card.attach(row, current && self.ring, window, cx)
        });
        match context_menu {
            Some((menu, _)) => menu.child(row).into_any_element(),
            None => row.into_any_element(),
        }
    }

    fn vertical_tab(
        &self,
        base: Stateful<Div>,
        tab: Tab,
        index: usize,
        current: bool,
        pose: Pose,
        more: Option<(DropdownMenu, bool)>,
    ) -> Stateful<Div> {
        let layout = self.theme.layout;
        let typography = self.theme.typography;
        let theme = &self.theme;
        let quiet = theme.muted_foreground;
        let page = self.layout == TabLayout::PageSidebar;
        let (height, padding_y) = if self.small {
            (layout.control, theme.space(1.0))
        } else {
            (layout.control_lg, theme.space(1.5))
        };
        let padding_x = layout.space(2.0);
        let hover_fill = theme.sidebar_accent.opacity(if page { 0.5 } else { 0.6 });
        let close = tab.on_close.filter(|_| pose == Pose::Rest).map(|close| {
            Button::icon(("close", index), Icon::X, "Close")
                .size(Size::XSmall)
                .icon_size(Size::Small.icon_size())
                .on_click(move |_, window, cx| close(window, cx))
        });
        let (close_over, close_beside) = if tab.end.is_some() {
            (close, None)
        } else {
            (None, close)
        };
        let line = div()
            .flex()
            .items_start()
            .gap(layout.space(2.0))
            .when_some(tab.start, |row, start| {
                row.child(h_flex().flex_none().h(typography.body_line).child(start))
            })
            .child(v_flex().flex_1().min_w_0().map(|body| {
                if tab.children.is_empty() {
                    body.child(div().truncate().child(tab.label)).when_some(
                        tab.description,
                        |body, description| {
                            body.child(
                                div()
                                    .truncate()
                                    .text_caption(typography)
                                    .text_color(quiet)
                                    .child(description),
                            )
                        },
                    )
                } else {
                    body.children(tab.children)
                }
            }))
            .when(tab.end.is_some() || more.is_some(), |row| {
                let reveals = more.is_some() || close_over.is_some();
                let shown = more.as_ref().is_some_and(|(_, held)| *held)
                    || (reveals && current && self.ring);
                let over = |top: Pixels, right: Pixels, button: AnyElement| {
                    div()
                        .absolute()
                        .top(top)
                        .right(right)
                        .when(!shown, |over| {
                            over.invisible().group_hover(GROUP, |over| over.visible())
                        })
                        .child(button)
                };
                row.child(
                    div()
                        .relative()
                        .flex_none()
                        .h(typography.body_line)
                        .min_w(layout.control_xs)
                        .flex()
                        .items_center()
                        .justify_end()
                        .when_some(tab.end, |slot, end| {
                            slot.child(
                                h_flex()
                                    .text_caption(typography)
                                    .text_color(quiet)
                                    .when(shown, |end| end.invisible())
                                    .when(reveals, |end| {
                                        end.group_hover(GROUP, |end| end.invisible())
                                    })
                                    .child(end),
                            )
                        })
                        .when_some(more, |slot, (trigger, _)| {
                            let inset = px(3.0);
                            let (top, right) = (inset - padding_y, inset - padding_x);
                            slot.child(over(top, right, trigger.into_any_element()))
                        })
                        .when_some(close_over, |slot, close| {
                            slot.child(over(px(0.0), px(-4.0), close.into_any_element()))
                        }),
                )
            })
            .when_some(close_beside, |row, close| {
                row.child(
                    div()
                        .flex_none()
                        .mt(px(-1.0))
                        .when(!current, |slot| {
                            slot.invisible().group_hover(GROUP, |slot| slot.visible())
                        })
                        .child(close),
                )
            });
        base.flex()
            .flex_col()
            .flex_none()
            .px(padding_x)
            .min_h(height)
            .py(padding_y)
            .rounded(theme.radius.control)
            .group(GROUP)
            .text_body(typography)
            .text_color(theme.sidebar_foreground)
            .when(current, |tab| {
                let fill = if page {
                    crate::theme::perceptual_mix(
                        theme.sidebar_accent,
                        theme.sidebar_accent_foreground,
                        0.05,
                    )
                } else {
                    theme.sidebar_accent
                };
                tab.bg(fill)
                    .text_color(theme.sidebar_accent_foreground)
                    .when(!page, |row| row.font_weight(FontWeight::MEDIUM))
            })
            .when(
                !current && pose != Pose::Lifted && self.picked.contains(&index),
                |tab| {
                    tab.bg(hover_fill)
                        .text_color(theme.sidebar_accent_foreground)
                        .child(
                            div()
                                .absolute()
                                .inset_0()
                                .rounded(theme.radius.control)
                                .border_1()
                                .border_color(theme.sidebar_ring.opacity(0.5)),
                        )
                },
            )
            .when(!current && pose == Pose::Rest, |tab| {
                tab.hover(|style| style.bg(hover_fill))
            })
            .when(current && self.ring, |tab| {
                tab.child(
                    div()
                        .absolute()
                        .inset_0()
                        .rounded(theme.radius.control)
                        .border_2()
                        .border_color(theme.sidebar_ring)
                        .child(crate::nav::reveal_probe()),
                )
            })
            .child(line)
            .children(tab.detail)
    }

    fn horizontal_tab(&self, base: Stateful<Div>, tab: Tab, current: bool) -> Stateful<Div> {
        let layout = self.theme.layout;
        let typography = self.theme.typography;
        let theme = &self.theme;
        base.flex()
            .items_center()
            .gap(layout.space(1.5))
            .relative()
            .h(px(25.0))
            .px(theme.space(2.0))
            .rounded(theme.radius.control)
            .border_1()
            .border_color(gpui::transparent_black())
            .when(current && !self.line, |tab| {
                let (plate, edge) = theme.plate();
                tab.bg(plate).border_color(edge)
            })
            .when(current && self.ring, |tab| {
                tab.border_color(theme.ring)
                    .child(theme.halo(
                        theme.ring.opacity(0.5),
                        theme.radius.control,
                        px(1.0),
                        px(3.0),
                    ))
                    .child(theme.halo(theme.ring, theme.radius.control, px(1.0), px(1.0)))
            })
            .text_body(typography)
            .font_weight(FontWeight::MEDIUM)
            .text_color(if current {
                theme.foreground
            } else {
                theme.muted_foreground
            })
            .when(!current, |tab| {
                tab.hover(|style| style.text_color(theme.foreground))
            })
            .when_some(tab.start, |row, start| row.child(start))
            .child(div().relative().px(layout.space(0.5)).map(|label| {
                if tab.children.is_empty() {
                    label.child(tab.label)
                } else {
                    label.children(tab.children)
                }
            }))
            .when_some(tab.end, |row, end| {
                row.child(
                    div()
                        .text_caption(typography)
                        .text_color(theme.muted_foreground)
                        .child(end),
                )
            })
            .when(current && self.line, |tab| {
                tab.child(
                    div()
                        .absolute()
                        .left_0()
                        .right_0()
                        .bottom(px(-5.0))
                        .h(px(2.0))
                        .rounded_full()
                        .bg(theme.foreground),
                )
            })
    }
}

impl RenderOnce for Tabs {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let layout = cx.theme().layout;
        let focus = nav::focus_handle((self.id.clone(), "focus"), window, cx);
        let menu = menu::state(
            &ElementId::from((self.id.clone(), "menu")),
            false,
            window,
            cx,
        );
        let render = Render {
            id: self.id.clone(),
            tab: self.tab.clone(),
            selected: self.selected,
            count: self.count,
            layout: self.layout,
            line: self.line,
            small: self.small,
            ring: nav::keyboard_focused(&focus, window, cx),
            focus: focus.clone(),
            menu: menu.clone(),
            on_select: self.on_select.clone(),
            on_activate: self.on_activate.clone(),
            picked: self.picked.clone(),
            on_pick: self.on_pick.clone(),
            theme: cx.theme().clone(),
        };
        let (selected, count) = (self.selected, self.count);
        let vertical = self.layout != TabLayout::Horizontal;
        let row_gap = px(match self.layout {
            TabLayout::Sidebar => 2.0,
            TabLayout::PageSidebar | TabLayout::Horizontal => 1.0,
        });
        let axis = if vertical {
            Axis::Vertical
        } else {
            Axis::Horizontal
        };
        let on_key = self.on_select;
        let on_activate = self.on_activate;
        let on_pick = self.on_pick.filter(|_| !self.picked.is_empty());
        let scrolls = self.scroll.is_some();
        let tab = self.tab;
        let list = div()
            .id(self.id.clone())
            .role(Role::TabList)
            .aria_label(self.label)
            .track_focus(&focus.tab_stop(true))
            .on_key_down(move |event: &KeyDownEvent, window, cx| {
                let stroke = &event.keystroke;
                if stroke.key == "f10" && stroke.modifiers.shift {
                    if selected < count
                        && let Some(items) = tab(selected).menu
                    {
                        let first = menu::first_navigable(&items(window, cx), false);
                        menu::open(&menu, first, None, window, cx);
                        cx.stop_propagation();
                    }
                    return;
                }
                if stroke.key == "enter" {
                    if selected < count
                        && let Some(on_activate) = &on_activate
                    {
                        on_activate(selected, window, cx);
                        cx.stop_propagation();
                    }
                    return;
                }
                if stroke.key == "escape"
                    && let Some(on_pick) = &on_pick
                {
                    on_pick(Pick::Clear, window, cx);
                    cx.stop_propagation();
                    return;
                }
                let Some(step) = Step::from_key(event, axis) else {
                    return;
                };
                if let (Some(next), Some(on_select)) = (
                    nav::step(Some(selected), count, step, true, |_| true),
                    &on_key,
                ) {
                    if scrolls {
                        nav::request_reveal(cx);
                    }
                    on_select(next, window, cx);
                }
                cx.stop_propagation();
            })
            .flex()
            .map(|list| {
                if vertical {
                    list.flex_col()
                        .gap(row_gap)
                        .px(layout.space(2.0))
                        .py(layout.space(if self.small { 1.0 } else { 2.0 }))
                } else {
                    list.h(layout.control_lg)
                        .items_center()
                        .p(px(3.0))
                        .rounded(render.theme.radius.panel)
                        .map(|list| {
                            if self.line {
                                list.gap(render.theme.space(1.0))
                            } else {
                                list.bg(render.theme.muted)
                            }
                        })
                }
            });
        let tabs = match self.on_move {
            Some(on_move) => {
                let flow = if vertical { Flow::Column } else { Flow::Row };
                let keys = self
                    .keys
                    .unwrap_or_else(|| (0..count).map(ElementId::from).collect());
                let mut sortable = Sortable::new(
                    list,
                    flow,
                    keys.iter().cloned(),
                    move |(index, pose), window, cx| render.tab(index, pose, window, cx),
                    move |rows, to, window, cx| on_move(rows, to, window, cx),
                )
                .picked(self.picked);
                if let Some((guests, on_arrive)) = self.hosting {
                    sortable = sortable.hosts(Some(guests), move |at, window, cx| {
                        on_arrive(at, window, cx)
                    });
                }
                if let Some((home, held, on_carry)) = self.roaming {
                    sortable = sortable.roams(
                        home,
                        move |carried, window, cx| held(carried, window, cx),
                        move |carry, window, cx| on_carry(carry, window, cx),
                    );
                }
                match &self.scroll {
                    Some(scroll) => sortable.scrolls(scroll).into_any_element(),
                    None => sortable.into_any_element(),
                }
            }
            None => list
                .when_some(self.scroll.clone(), |list, scroll| {
                    list.overflow_y_scroll().track_scroll(&scroll)
                })
                .children((0..count).map(|index| render.tab(index, Pose::Rest, window, cx)))
                .into_any_element(),
        };
        match self.scroll {
            Some(scroll) => div()
                .relative()
                .flex()
                .flex_col()
                .min_h_0()
                .child(tabs)
                .child(Scrollbar::new((self.id, "scrollbar"), scroll).persistent())
                .into_any_element(),
            None => tabs,
        }
    }
}
