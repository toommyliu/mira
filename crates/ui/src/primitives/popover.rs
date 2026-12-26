use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use gpui::{
    AnyElement, App, Div, ElementId, Entity, FocusHandle, InteractiveElement as _, IntoElement,
    ParentElement as _, Pixels, RenderOnce, Role, SharedString, Stateful,
    StatefulInteractiveElement as _, Styled as _, Window, div, prelude::FluentBuilder as _, px,
};

use super::{
    Align, Button, Placement, Side, input,
    menu::{self, MenuState},
    placement::COLLISION_MARGIN,
};
use crate::{
    ActiveTheme as _, FOCUS_SCOPE, FocusNext, FocusPrevious,
    nav::{self, Axis, Step},
};

pub(crate) type Content = Rc<dyn Fn(&PopoverClose, &mut Window, &mut App) -> AnyElement>;

type OpenChange = Rc<dyn Fn(bool, &mut Window, &mut App)>;

pub(super) const POPOVER_WIDTH: Pixels = px(288.0);

#[derive(Clone)]
pub struct PopoverClose {
    state: Entity<MenuState>,
    focus: Option<FocusHandle>,
}

impl PopoverClose {
    pub(crate) fn returning_focus(state: Entity<MenuState>) -> Self {
        Self { state, focus: None }
    }

    pub fn close(&self, window: &mut Window, cx: &mut App) {
        menu::close(&self.state, self.focus.is_none(), window, cx);
        if let Some(focus) = &self.focus {
            window.focus(focus, cx);
        }
    }
}

pub(crate) fn focus_first_on_open(
    id: &ElementId,
    state: &Entity<MenuState>,
    rows: bool,
    window: &mut Window,
    cx: &mut App,
) {
    let (is_open, panel) = {
        let state = state.read(cx);
        (state.is_open(), state.focus())
    };
    let was_open = window
        .use_keyed_state((id.clone(), "was-open"), cx, |_, _| {
            Rc::new(Cell::new(false))
        })
        .read(cx)
        .clone();
    if was_open.replace(is_open) != is_open && is_open {
        let pointer = rows && !state.read(cx).opened_from_keyboard;
        window.defer(cx, move |window, cx| {
            if pointer {
                window.focus(&panel, cx);
            } else {
                nav::focus_first(&panel, window, cx);
            }
        });
    }
}

type LeftField = Rc<RefCell<Option<FocusHandle>>>;

fn left_field(id: &ElementId, window: &mut Window, cx: &mut App) -> LeftField {
    window
        .use_keyed_state((id.clone(), "left-field"), cx, |_, _| LeftField::default())
        .read(cx)
        .clone()
}

fn resume(panel: &FocusHandle, left: &LeftField, window: &mut Window, cx: &mut App) {
    if panel.is_focused(window)
        && let Some(field) = left.borrow_mut().take()
    {
        window.focus(&field, cx);
    }
}

fn editing(window: &Window) -> bool {
    window
        .context_stack()
        .iter()
        .any(|context| context.contains(input::CONTEXT))
}

pub(crate) fn panel(
    id: &ElementId,
    label: SharedString,
    close: PopoverClose,
    width: Option<Pixels>,
    window: &mut Window,
    cx: &mut App,
) -> Stateful<Div> {
    let left = left_field(id, window, cx);
    let theme = cx.theme();
    let available = (window.viewport_size().width - COLLISION_MARGIN * 2.0).max(Pixels::ZERO);
    let focus = close.state.read(cx).focus();
    let (next, previous, panel) = (focus.clone(), focus.clone(), focus.clone());
    let (next_left, previous_left) = (left.clone(), left.clone());
    div()
        .id((id.clone(), "panel"))
        .debug_selector(|| "popover-panel".into())
        .role(Role::Dialog)
        .aria_label(label)
        .occlude()
        .key_context(FOCUS_SCOPE)
        .track_focus(&focus)
        .on_action(move |_: &FocusNext, window, cx| {
            resume(&next, &next_left, window, cx);
            nav::trap_tab(&next, false, window, cx)
        })
        .on_action(move |_: &FocusPrevious, window, cx| {
            resume(&previous, &previous_left, window, cx);
            nav::trap_tab(&previous, true, window, cx)
        })
        .on_key_down(move |event, window, cx| {
            if event.keystroke.key != "escape" {
                return;
            }
            if editing(window) {
                *left.borrow_mut() = window.focused(cx);
                window.focus(&panel, cx);
            } else {
                close.close(window, cx);
            }
            cx.stop_propagation();
        })
        .max_w(available)
        .when_some(width, |panel, width| panel.w(width))
        .p(theme.space(2.5))
        .rounded(theme.radius.panel)
        .bg(theme.popover)
        .text_color(theme.popover_foreground)
        .shadow(theme.popup_shadow())
        .child(theme.surface_ring(theme.radius.panel))
}

pub(crate) fn rows(
    panel: Stateful<Div>,
    id: &ElementId,
    close: &PopoverClose,
    window: &mut Window,
    cx: &mut App,
) -> Stateful<Div> {
    let left = left_field(id, window, cx);
    let focus = close.state.read(cx).focus();
    panel
        .p(menu::PANEL_INSET)
        .on_key_down(move |event, window, cx| {
            let Some(step) = Step::from_key(event, Axis::Vertical) else {
                return;
            };
            resume(&focus, &left, window, cx);
            match step {
                Step::Next => nav::trap_tab(&focus, false, window, cx),
                Step::Prev => nav::trap_tab(&focus, true, window, cx),
                Step::First | Step::PageUp => nav::focus_first(&focus, window, cx),
                Step::Last | Step::PageDown => {
                    nav::focus_first(&focus, window, cx);
                    nav::trap_tab(&focus, true, window, cx);
                }
            }
            cx.stop_propagation();
        })
}

#[derive(IntoElement)]
pub struct Popover {
    id: ElementId,
    trigger: Option<Button>,
    content: Content,
    placement: Placement,
    width: Pixels,
    height: Option<Pixels>,
    max_height: Option<Pixels>,
    spans_trigger: bool,
    inset: Option<Pixels>,
    default_open: bool,
    open: Option<bool>,
    stays_open_in_background: bool,
    on_open_change: Option<OpenChange>,
}

impl Popover {
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self {
            id: id.into(),
            trigger: None,
            content: Rc::new(|_, _, _| div().into_any_element()),
            placement: Placement::new(Side::Bottom, Align::Center),
            width: POPOVER_WIDTH,
            height: None,
            max_height: None,
            spans_trigger: false,
            inset: None,
            default_open: false,
            open: None,
            stays_open_in_background: false,
            on_open_change: None,
        }
    }

    pub fn trigger(mut self, trigger: Button) -> Self {
        self.trigger = Some(trigger);
        self
    }

    pub fn content(
        mut self,
        f: impl Fn(&PopoverClose, &mut Window, &mut App) -> AnyElement + 'static,
    ) -> Self {
        self.content = Rc::new(f);
        self
    }

    pub fn width(mut self, width: Pixels) -> Self {
        self.width = width;
        self
    }

    pub fn height(mut self, height: Pixels) -> Self {
        self.height = Some(height);
        self
    }

    pub fn max_height(mut self, height: Pixels) -> Self {
        self.max_height = Some(height);
        self
    }

    pub fn spans_trigger(mut self) -> Self {
        self.spans_trigger = true;
        self
    }

    pub fn inset(mut self, inset: Pixels) -> Self {
        self.inset = Some(inset);
        self
    }

    pub fn placement(mut self, placement: Placement) -> Self {
        self.placement = placement;
        self
    }

    pub fn align(mut self, align: Align) -> Self {
        self.placement.align = align;
        self
    }

    pub fn default_open(mut self, open: bool) -> Self {
        self.default_open = open;
        self
    }

    pub fn open(mut self, open: bool) -> Self {
        self.open = Some(open);
        self
    }

    pub fn stays_open_in_background(mut self) -> Self {
        self.stays_open_in_background = true;
        self
    }

    pub fn on_open_change(mut self, f: impl Fn(bool, &mut Window, &mut App) + 'static) -> Self {
        self.on_open_change = Some(Rc::new(f));
        self
    }
}

impl RenderOnce for Popover {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let state = menu::state(&self.id, self.default_open, window, cx);
        let trigger = self
            .trigger
            .unwrap_or_else(|| Button::new((self.id.clone(), "trigger"), "Open"));
        let label = trigger.label().clone();
        let trigger_focus = trigger
            .own_focus()
            .unwrap_or_else(|| nav::focus_handle((self.id.clone(), "trigger"), window, cx));
        let closer = PopoverClose {
            state: state.clone(),
            focus: Some(trigger_focus.clone()),
        };
        let on_open_change = self.on_open_change;
        let changed = on_open_change.clone();
        state.update(cx, |menu, _| {
            menu.stays_open_in_background = self.stays_open_in_background;
            if let Some(changed) = changed {
                menu.on_close = Some(Rc::new(move |window, cx| changed(false, window, cx)));
            }
        });
        let was_open = state.read(cx).is_open();
        if let Some(open) = self.open.filter(|open| *open != was_open) {
            let (state, closer) = (state.clone(), closer.clone());
            window.defer(cx, move |window, cx| {
                if open {
                    menu::open(&state, None, None, window, cx);
                } else {
                    closer.close(window, cx);
                }
            });
        }
        menu::close_when_focus_leaves(&state, window, cx);
        focus_first_on_open(&self.id, &state, false, window, cx);
        let is_open = was_open && self.open != Some(false);
        let toggle = {
            let (state, closer) = (state.clone(), closer.clone());
            Rc::new(move |window: &mut Window, cx: &mut App| {
                if state.read(cx).is_open() {
                    closer.close(window, cx);
                } else {
                    menu::open(&state, None, None, window, cx);
                    if let Some(changed) = &on_open_change {
                        changed(true, window, cx);
                    }
                }
            })
        };
        let key_toggle = toggle.clone();
        let mut trigger = trigger
            .focus(trigger_focus)
            .trigger(
                is_open,
                Rc::new(move |_, window, cx| {
                    toggle(window, cx);
                    cx.stop_propagation();
                }),
                Rc::new(move |event, window, cx| {
                    match event.keystroke.key.as_str() {
                        "enter" | "space" if event.is_held => return,
                        "enter" | "space" | "down" => key_toggle(window, cx),
                        _ => return,
                    }
                    cx.stop_propagation();
                }),
            )
            .attach(menu::trigger_probe(&state).into_any_element());
        if !is_open {
            return trigger;
        }
        let content = (self.content)(&closer, window, cx);
        let anchor = state.read(cx).trigger_bounds();
        let width = if self.spans_trigger {
            self.width.max(anchor.size.width)
        } else {
            self.width
        };
        let room = self.placement.room(anchor, window.viewport_size());
        let panel = panel(&self.id, label, closer, Some(width), window, cx)
            .when_some(self.inset, |panel, inset| panel.p(inset))
            .when_some(self.height, |panel, height| panel.h(height.min(room)))
            .when_some(self.max_height, |panel, height| {
                panel.flex().flex_col().max_h(height.min(room))
            })
            .child(content);
        trigger = trigger.attach(
            menu::attach(
                self.placement,
                anchor,
                &state,
                menu::dismiss(&state),
                window,
                |_| panel.into_any_element(),
            )
            .into_any_element(),
        );
        trigger
    }
}
