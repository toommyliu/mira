use std::{cell::RefCell, rc::Rc};

use gpui::{
    AnyElement, App, Bounds, Context, DefiniteLength, ElementId, FocusHandle, FontWeight,
    InteractiveElement as _, IntoElement, MouseButton, ParentElement as _, Pixels, RenderOnce,
    Role, ScrollHandle, SharedString, StatefulInteractiveElement as _, Styled as _, Window,
    anchored, deferred, div, prelude::FluentBuilder as _, px,
};

use super::{Button, Icon, Scrollbar, button::Size};
use crate::{
    ActiveTheme as _, FOCUS_SCOPE, FocusNext, FocusPrevious, h_flex, motion, nav, theme::RING_ROOM,
};

type CloseHandler = Rc<dyn Fn(&mut Window, &mut App)>;
type Palette = Box<dyn FnOnce(&mut Window, &mut App) -> AnyElement>;

const PALETTE_TOP: f32 = 0.14;

#[derive(Clone, Copy)]
pub struct DialogBackdrop {
    pub bounds: Bounds<Pixels>,
    pub bottom_left_radius: Pixels,
}

#[derive(Clone)]
pub struct DialogFocus {
    panel: FocusHandle,
    returns_to: Option<FocusHandle>,
    kept: Rc<RefCell<KeptFocus>>,
}

#[derive(Default)]
struct KeptFocus {
    last: Option<FocusHandle>,
    within: Option<FocusHandle>,
    slots: Vec<FocusHandle>,
}

const FOOTER_START: usize = 0;
const FIRST_ACTION: usize = 1;

impl DialogFocus {
    pub fn new(cx: &App) -> Self {
        Self {
            panel: cx.focus_handle(),
            returns_to: None,
            kept: Rc::default(),
        }
    }

    pub fn returning_to(mut self, handle: FocusHandle) -> Self {
        self.returns_to = Some(handle);
        self
    }

    pub fn last(&self) -> Option<FocusHandle> {
        self.kept.borrow().last.clone()
    }

    fn slot(&self, index: usize, cx: &App) -> FocusHandle {
        let slots = &mut self.kept.borrow_mut().slots;
        while slots.len() <= index {
            slots.push(cx.focus_handle());
        }
        slots[index].clone()
    }

    fn remember(&self, window: &Window, cx: &App) {
        let focused = window.focused(cx);
        if focused == self.last()
            || !self.panel.contains_focused(window, cx)
            || self.panel.is_focused(window)
        {
            return;
        }
        let mut kept = self.kept.borrow_mut();
        kept.within = kept
            .slots
            .iter()
            .find(|slot| slot.contains_focused(window, cx))
            .cloned();
        kept.last = focused;
    }

    fn forget(&self) {
        self.kept.borrow_mut().last = None;
    }

    fn resume(&self, window: &mut Window, cx: &mut App) -> bool {
        let Some(last) = self.last() else {
            return false;
        };
        let within = self.kept.borrow().within.clone();
        window.focus(&last, cx);
        if !self.panel.contains_focused(window, cx)
            && let Some(within) = within
        {
            nav::focus_first(&within, window, cx);
        }
        if !self.panel.contains_focused(window, cx) {
            window.focus(&self.panel, cx);
        }
        self.kept.borrow_mut().last = window.focused(cx);
        true
    }
}

pub(crate) struct DialogState {
    was_open: bool,
    closed_at: Option<std::time::Instant>,
    return_focus: Option<FocusHandle>,
    focus: DialogFocus,
    actions: FocusHandle,
    scroll: ScrollHandle,
}

impl DialogState {
    fn new(cx: &mut Context<Self>) -> Self {
        Self {
            was_open: false,
            closed_at: None,
            return_focus: None,
            focus: DialogFocus::new(cx),
            actions: cx.focus_handle(),
            scroll: ScrollHandle::new(),
        }
    }
}

#[derive(IntoElement)]
pub struct Dialog {
    id: ElementId,
    open: bool,
    alert: bool,
    title: SharedString,
    width: Option<Pixels>,
    max_height: Option<DefiniteLength>,
    description: Option<SharedString>,
    title_slot: Option<AnyElement>,
    header_end: Option<AnyElement>,
    palette: Option<Palette>,
    body: Vec<AnyElement>,
    panes: Option<(Pixels, AnyElement)>,
    footer_start: Option<AnyElement>,
    actions: Vec<AnyElement>,
    default_action: Option<usize>,
    on_close: Option<CloseHandler>,
    scroll: Option<ScrollHandle>,
    over: Option<DialogBackdrop>,
    focus: Option<DialogFocus>,
    opens_on_panel: bool,
}

impl Dialog {
    pub fn new(id: impl Into<ElementId>, open: bool, title: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            open,
            alert: false,
            title: title.into(),
            width: None,
            max_height: None,
            description: None,
            title_slot: None,
            header_end: None,
            palette: None,
            body: Vec::new(),
            panes: None,
            footer_start: None,
            actions: Vec::new(),
            default_action: None,
            on_close: None,
            scroll: None,
            over: None,
            focus: None,
            opens_on_panel: false,
        }
    }

    pub fn palette(
        id: impl Into<ElementId>,
        open: bool,
        label: impl Into<SharedString>,
        content: impl FnOnce(&mut Window, &mut App) -> AnyElement + 'static,
    ) -> Self {
        Self {
            palette: Some(Box::new(content)),
            ..Self::new(id, open, label)
        }
    }

    pub fn alert(mut self) -> Self {
        self.alert = true;
        self
    }

    pub fn width(mut self, width: Pixels) -> Self {
        self.width = Some(width);
        self
    }

    pub fn max_height(mut self, height: impl Into<DefiniteLength>) -> Self {
        self.max_height = Some(height.into());
        self
    }

    pub fn description(mut self, description: impl Into<SharedString>) -> Self {
        self.description = Some(description.into());
        self
    }

    pub fn title_slot(mut self, element: impl IntoElement) -> Self {
        self.title_slot = Some(element.into_any_element());
        self
    }

    pub fn header_end_slot(mut self, element: impl IntoElement) -> Self {
        self.header_end = Some(element.into_any_element());
        self
    }

    pub fn body(mut self, body: impl IntoElement) -> Self {
        self.body.push(body.into_any_element());
        self
    }

    pub fn panes(mut self, height: Pixels, panes: impl IntoElement) -> Self {
        self.panes = Some((height, panes.into_any_element()));
        self
    }

    pub fn footer_start_slot(mut self, element: impl IntoElement) -> Self {
        self.footer_start = Some(element.into_any_element());
        self
    }

    pub fn action(mut self, action: impl IntoElement) -> Self {
        self.actions.push(action.into_any_element());
        self
    }

    pub fn default_action(mut self, action: impl IntoElement) -> Self {
        self.default_action = Some(self.actions.len());
        self.action(action)
    }

    pub fn on_close(mut self, f: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_close = Some(Rc::new(f));
        self
    }

    pub fn scroll(mut self, handle: ScrollHandle) -> Self {
        self.scroll = Some(handle);
        self
    }

    pub fn over(mut self, area: DialogBackdrop) -> Self {
        self.over = Some(area);
        self
    }

    pub fn focus(mut self, focus: DialogFocus) -> Self {
        self.focus = Some(focus);
        self
    }

    pub fn opens_on_panel(mut self) -> Self {
        self.opens_on_panel = true;
        self
    }
}

impl RenderOnce for Dialog {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let layout = cx.theme().layout;
        let typography = cx.theme().typography;
        let state = window.use_keyed_state((self.id.clone(), "dialog"), cx, |_, cx| {
            DialogState::new(cx)
        });
        let (was_open, kept_focus, actions, scroll) = {
            let state = state.read(cx);
            (
                state.was_open,
                state.focus.clone(),
                state.actions.clone(),
                state.scroll.clone(),
            )
        };
        let default_index = self.default_action;
        let scroll = self.scroll.clone().unwrap_or(scroll);
        let kept_focus = self.focus.clone().unwrap_or(kept_focus);
        let focus = kept_focus.panel.clone();
        let footer_start = kept_focus.slot(FOOTER_START, cx);
        if self.open {
            kept_focus.remember(window, cx);
        } else {
            kept_focus.forget();
        }
        if self.open != was_open {
            let opening = self.open;
            let focused = window.focused(cx);
            let held = focused.is_none() || focus.contains_focused(window, cx);
            let target = state.update(cx, |state, cx| {
                state.was_open = opening;
                state.closed_at = (!opening).then(|| cx.background_executor().now());
                if opening {
                    state.return_focus = kept_focus.returns_to.clone().or(focused);
                    Some(kept_focus.last().unwrap_or_else(|| focus.clone()))
                } else {
                    state.return_focus.take().filter(|_| held)
                }
            });
            if let Some(target) = target {
                window.focus(&target, cx);
                window.defer(cx, |window, _| window.refresh());
            }
            let focus = focus.clone();
            let (footer_start, actions) = (footer_start.clone(), actions.clone());
            let default_action =
                default_index.map(|index| kept_focus.slot(FIRST_ACTION + index, cx));
            let kept_focus = kept_focus.clone();
            let opens_on_panel = self.opens_on_panel;
            window.defer(cx, move |window, cx| {
                if opening {
                    if kept_focus.resume(window, cx) {
                        return;
                    }
                    if opens_on_panel {
                        return window.focus(&focus, cx);
                    }
                    nav::focus_first(&focus, window, cx);
                    if let Some(default_action) = &default_action {
                        nav::focus_first(default_action, window, cx);
                    } else if footer_start.contains_focused(window, cx) {
                        nav::focus_first(&actions, window, cx);
                    }
                }
            });
        }
        let shown = if self.open {
            Some(1.0)
        } else {
            state
                .read(cx)
                .closed_at
                .and_then(|since| motion::leaving(since, window, cx))
        };
        let Some(shown) = shown else {
            return div().absolute().into_any_element();
        };
        let theme = cx.theme().clone();
        let escape = self.on_close.clone();
        let dismiss = self.on_close.clone().filter(|_| !self.alert);
        let close_size = Size::Small;
        let backdrop_close = dismiss.clone().filter(|_| self.open);
        let close_focus = nav::focus_handle((self.id.clone(), "close"), window, cx).tab_index(1);
        let close_id = self.id.clone();
        let panel = |id, content| self.open.then(|| motion::fade(id, content));
        let next_focus = focus.clone();
        let prev_focus = focus.clone();
        let DialogBackdrop {
            bounds: Bounds {
                origin,
                size: viewport,
            },
            bottom_left_radius,
        } = self.over.unwrap_or_else(|| DialogBackdrop {
            bounds: Bounds::new(gpui::Point::default(), window.viewport_size()),
            bottom_left_radius: Pixels::ZERO,
        });
        let inset = layout.space(4.0);
        let narrow = viewport.width < layout.compact_overlay;
        let stack_actions = narrow && !self.alert;
        let equal_choices = narrow && self.alert && self.actions.len() == 2;
        let palette = self
            .palette
            .filter(|_| self.open)
            .map(|content| content(window, cx));
        let top = if palette.is_some() {
            viewport.height * PALETTE_TOP
        } else {
            inset
        };
        let titled = palette.is_none();
        let split = self.panes.is_some();
        if self.open && titled {
            nav::set_scroll_root(&scroll, window, cx);
        }
        deferred(
            anchored().position(gpui::point(px(0.0), px(0.0))).child(
                div().opacity(shown).child(motion::fade(
                    (self.id.clone(), "backdrop"),
                    div()
                        .id((self.id.clone(), "backdrop"))
                        .debug_selector(|| "dialog-backdrop".into())
                        .occlude()
                        .absolute()
                        .left(origin.x)
                        .top(origin.y)
                        .w(viewport.width)
                        .h(viewport.height)
                        .flex()
                        .justify_center()
                        .rounded_bl(bottom_left_radius)
                        .map(|backdrop| {
                            if titled {
                                backdrop.items_center()
                            } else {
                                backdrop.items_start().pt(top)
                            }
                        })
                        .bg(theme.scrim())
                        .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                            if let Some(close) = &backdrop_close {
                                close(window, cx);
                            }
                        })
                        .children(panel(
                            (self.id.clone(), "panel"),
                            div()
                                .id((self.id.clone(), "panel"))
                                .role(if self.alert {
                                    Role::AlertDialog
                                } else {
                                    Role::Dialog
                                })
                                .aria_label(self.title.clone())
                                .when(window.is_a11y_active() && self.over.is_none(), |panel| {
                                    panel.a11y_synthetic_children(|builder| {
                                        builder.parent_node().set_modal();
                                    })
                                })
                                .when_some(self.description.clone(), |panel, description| {
                                    panel.aria_description(description)
                                })
                                .key_context(format!("{FOCUS_SCOPE} Modal").as_str())
                                .track_focus(&focus)
                                .on_action(move |_: &FocusNext, window, cx| {
                                    nav::trap_tab(&next_focus, false, window, cx)
                                })
                                .on_action(move |_: &FocusPrevious, window, cx| {
                                    nav::trap_tab(&prev_focus, true, window, cx)
                                })
                                .on_key_down(move |event, window, cx| {
                                    if event.keystroke.key == "escape" {
                                        if let Some(escape) = &escape {
                                            escape(window, cx);
                                        }
                                        cx.stop_propagation();
                                    }
                                })
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .relative()
                                .flex()
                                .flex_col()
                                .when(titled && !split, |panel| {
                                    panel
                                        .gap(theme.space(if self.alert { 3.0 } else { 4.0 }))
                                        .p(inset)
                                })
                                .when_some(
                                    self.panes.as_ref().map(|(height, _)| *height),
                                    |panel, height| panel.h(height),
                                )
                                .w(self.width.unwrap_or_else(|| {
                                    if !narrow {
                                        layout.overlay_max_width
                                    } else if self.alert {
                                        px(320.0)
                                    } else {
                                        viewport.width - inset * 2.0
                                    }
                                }))
                                .max_w(viewport.width - inset * 2.0)
                                .max_h(self.max_height.map_or(
                                    viewport.height - top - inset,
                                    |height| {
                                        height
                                            .to_pixels(viewport.height.into(), window.rem_size())
                                            .min(viewport.height - top - inset)
                                    },
                                ))
                                .rounded(theme.radius.dialog)
                                .bg(theme.popover)
                                .text_color(theme.popover_foreground)
                                .child(theme.surface_ring(theme.radius.dialog))
                                .children(palette)
                                .when(titled, |panel| {
                                    panel.child(
                                        div()
                                            .flex()
                                            .flex_none()
                                            .flex_col()
                                            .gap(layout.space(0.5))
                                            .when(split, |header| {
                                                header
                                                    .pl(inset)
                                                    .pr(layout.space(2.5))
                                                    .pt(layout.space(3.0))
                                                    .pb(layout.space(2.5))
                                            })
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .justify_between()
                                                    .gap(layout.space(3.0))
                                                    .child(
                                                        div()
                                                            .min_w_0()
                                                            .text_size(typography.body + px(1.0))
                                                            .line_height(typography.body_line)
                                                            .font_weight(FontWeight::SEMIBOLD)
                                                            .map(|title| match self.title_slot {
                                                                Some(slot) => {
                                                                    title.flex_1().child(slot)
                                                                }
                                                                None => title.child(
                                                                    div()
                                                                        .id((
                                                                            self.id.clone(),
                                                                            "title",
                                                                        ))
                                                                        .role(Role::Heading)
                                                                        .aria_label(
                                                                            self.title.clone(),
                                                                        )
                                                                        .aria_level(2)
                                                                        .child(self.title),
                                                                ),
                                                            }),
                                                    )
                                                    .when_some(self.header_end, |row, end| {
                                                        row.child(
                                                            div().flex_1().min_w_0().child(end),
                                                        )
                                                    })
                                                    .when_some(dismiss, |row, dismiss| {
                                                        row.child(
                                                            Button::icon(
                                                                (close_id, "close"),
                                                                Icon::X,
                                                                "Close",
                                                            )
                                                            .size(close_size)
                                                            .focus(close_focus)
                                                            .on_click(move |_, window, cx| {
                                                                dismiss(window, cx)
                                                            }),
                                                        )
                                                    }),
                                            )
                                            .when_some(self.description, |header, description| {
                                                header.child(
                                                    div()
                                                        .text_size(typography.body)
                                                        .line_height(typography.body_line)
                                                        .text_color(theme.muted_foreground)
                                                        .child(description),
                                                )
                                            }),
                                    )
                                })
                                .when(!self.body.is_empty(), |panel| {
                                    panel.child(
                                        div()
                                            .relative()
                                            .flex()
                                            .flex_col()
                                            .min_h_0()
                                            .mx(-inset)
                                            .my(-RING_ROOM)
                                            .child(
                                                div()
                                                    .id((self.id.clone(), "body"))
                                                    .flex()
                                                    .flex_col()
                                                    .gap(layout.space(3.0))
                                                    .min_h_0()
                                                    .px(inset)
                                                    .py(RING_ROOM)
                                                    .overflow_y_scroll()
                                                    .track_scroll(&scroll)
                                                    .children(self.body),
                                            )
                                            .child(
                                                Scrollbar::new(
                                                    (self.id.clone(), "scrollbar"),
                                                    scroll,
                                                )
                                                .persistent(),
                                            ),
                                    )
                                })
                                .when_some(self.panes, |panel, (_, panes)| {
                                    panel.child(
                                        div()
                                            .flex()
                                            .flex_1()
                                            .min_h_0()
                                            .border_t_1()
                                            .border_color(theme.border)
                                            .child(panes),
                                    )
                                })
                                .when(
                                    !self.actions.is_empty() || self.footer_start.is_some(),
                                    |panel| {
                                        panel.child(
                                            h_flex()
                                                .flex_none()
                                                .flex_wrap()
                                                .justify_end()
                                                .gap(theme.space(1.5))
                                                .px(layout.space(3.0))
                                                .py(layout.space(2.5))
                                                .border_t_1()
                                                .border_color(theme.border)
                                                .map(|footer| {
                                                    if split {
                                                        footer.flex_nowrap()
                                                    } else {
                                                        footer.mx(-inset).mb(-inset)
                                                    }
                                                })
                                                .when(stack_actions, |footer| {
                                                    footer.flex_col_reverse().items_stretch()
                                                })
                                                .when_some(self.footer_start, |footer, start| {
                                                    footer.child(
                                                        h_flex()
                                                            .id((self.id.clone(), "footer-start"))
                                                            .track_focus(&footer_start)
                                                            .flex_grow(1.0)
                                                            .min_w_0()
                                                            .gap(theme.space(1.5))
                                                            .child(start),
                                                    )
                                                })
                                                .child(
                                                    h_flex()
                                                        .id((self.id.clone(), "actions"))
                                                        .track_focus(&actions)
                                                        .when(equal_choices, |group| group.w_full())
                                                        .when(split, |group| group.flex_none())
                                                        .flex_wrap()
                                                        .when(stack_actions, |group| {
                                                            group.flex_col_reverse().items_stretch()
                                                        })
                                                        .justify_end()
                                                        .gap(theme.space(1.5))
                                                        .children(
                                                            self.actions
                                                                .into_iter()
                                                                .enumerate()
                                                                .map(|(index, action)| {
                                                                    let slot = kept_focus.slot(
                                                                        FIRST_ACTION + index,
                                                                        cx,
                                                                    );
                                                                    crate::v_flex()
                                                                        .track_focus(&slot)
                                                                        .when(
                                                                            equal_choices,
                                                                            |action| {
                                                                                action
                                                                                    .flex_1()
                                                                                    .min_w_0()
                                                                            },
                                                                        )
                                                                        .child(action)
                                                                }),
                                                        ),
                                                ),
                                        )
                                    },
                                ),
                        )),
                )),
            ),
        )
        .with_priority(super::layer::DIALOG)
        .into_any_element()
    }
}
