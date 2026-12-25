use gpui::{
    AccessibleAction, App, Context, InteractiveElement as _, IntoElement, KeyDownEvent,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Orientation, ParentElement as _,
    Pixels, Role, StatefulInteractiveElement as _, Styled as _, Subscription, Window, canvas, div,
    prelude::FluentBuilder as _, px,
};
use mira_ui::{ActiveTheme as _, FOCUS_SCOPE, Theme, nav};

use super::Client;
use crate::{
    settings::{self, SidebarWidth},
    windows::game_bar,
};

const STEP: Pixels = px(8.0);
const LARGE_STEP: Pixels = px(40.0);
const GRIP_INSIDE: Pixels = px(3.0);
const GRIP: Pixels = px(8.0);
const EDGE: Pixels = px(2.0);

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Sidebar {
    pub(super) open: bool,
    pub(super) width: SidebarWidth,
}

impl Sidebar {
    pub(super) fn saved(cx: &App) -> Self {
        Self {
            open: settings::sidebar(cx),
            width: settings::sidebar_width(cx),
        }
    }

    pub(super) fn shown_width(self, window: &Window, theme: &Theme) -> Pixels {
        if self.open {
            self.width.pixels().min(widest(window, theme))
        } else {
            Pixels::ZERO
        }
    }

    fn hidden(self) -> Self {
        Self {
            open: false,
            ..self
        }
    }

    fn resized(self, to: Pixels, window: &Window, theme: &Theme) -> Self {
        let width = SidebarWidth::new(to.min(widest(window, theme)));
        if width.pixels() == self.shown_width(window, theme) {
            self
        } else {
            Self { open: true, width }
        }
    }
}

fn widest(window: &Window, theme: &Theme) -> Pixels {
    (window.viewport_size().width - game_bar::min_width(window, theme))
        .clamp(SidebarWidth::MIN, SidebarWidth::MAX)
}

pub(super) enum Resize {
    Dragging {
        before: Sidebar,
        grab: Pixels,
        _escape: Subscription,
    },
    Settled,
}

impl Client {
    pub(super) fn toggle_sidebar(&mut self, window: &Window, cx: &mut Context<Self>) {
        let next = Sidebar {
            open: !self.sidebar.open,
            ..self.sidebar
        };
        self.save_sidebar(next, window, cx);
    }

    fn save_sidebar(&mut self, next: Sidebar, window: &Window, cx: &mut Context<Self>) {
        let before = match self.resizing.take() {
            Some(Resize::Dragging { before, .. }) => before,
            Some(Resize::Settled) | None => self.sidebar,
        };
        self.sidebar = next;
        if next.open != before.open {
            settings::set_sidebar(next.open, cx);
        }
        if next.width != before.width {
            settings::set_sidebar_width(next.width, cx);
        }
        self.prepare_players(window, cx);
        cx.notify();
    }

    fn press_sidebar_edge(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.prevent_default();
        cx.stop_propagation();
        if event.click_count == 2 {
            let next = Sidebar {
                width: SidebarWidth::default(),
                ..self.sidebar
            };
            self.save_sidebar(next, window, cx);
            self.resizing = Some(Resize::Settled);
            return;
        }
        let client = cx.weak_entity();
        let owner = window.window_handle().window_id();
        self.resizing = Some(Resize::Dragging {
            before: self.sidebar,
            grab: event.position.x - self.sidebar.shown_width(window, cx.theme()),
            _escape: cx.intercept_keystrokes(move |event, window, cx| {
                if window.window_handle().window_id() != owner || event.keystroke.key != "escape" {
                    return;
                }
                let canceled = client.update(cx, |client, cx| client.cancel_resize(cx));
                if canceled.unwrap_or(false) {
                    cx.stop_propagation();
                }
            }),
        });
        cx.notify();
    }

    fn drag_sidebar(
        &mut self,
        event: &MouseMoveEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(resize) = &self.resizing else {
            return;
        };
        cx.stop_propagation();
        if event.pressed_button != Some(MouseButton::Left) {
            return self.drop_sidebar(window, cx);
        }
        let Resize::Dragging { before, grab, .. } = resize else {
            return;
        };
        let to = event.position.x - *grab;
        let next = if to < SidebarWidth::MIN / 2.0 {
            before.hidden()
        } else {
            before.resized(to, window, cx.theme())
        };
        if next != self.sidebar {
            self.sidebar = next;
            cx.notify();
        }
    }

    fn drop_sidebar(&mut self, window: &Window, cx: &mut Context<Self>) {
        if self.resizing.is_some() {
            cx.stop_propagation();
            self.save_sidebar(self.sidebar, window, cx);
        }
    }

    fn cancel_resize(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(Resize::Dragging { before, .. }) = self.resizing else {
            return false;
        };
        self.sidebar = before;
        self.resizing = Some(Resize::Settled);
        cx.notify();
        true
    }

    fn step_sidebar(&mut self, by: Pixels, window: &Window, cx: &mut Context<Self>) {
        let to = self.sidebar.shown_width(window, cx.theme()) + by;
        self.save_sidebar(self.sidebar.resized(to, window, cx.theme()), window, cx);
    }

    fn sidebar_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let modifiers = event.keystroke.modifiers;
        if modifiers.alt || modifiers.control || modifiers.platform {
            return;
        }
        let step = if modifiers.shift { LARGE_STEP } else { STEP };
        match event.keystroke.key.as_str() {
            "left" => self.step_sidebar(-step, window, cx),
            "right" => self.step_sidebar(step, window, cx),
            "home" => self.step_sidebar(-SidebarWidth::MAX, window, cx),
            "end" => self.step_sidebar(SidebarWidth::MAX, window, cx),
            "enter" => self.toggle_sidebar(window, cx),
            _ => return,
        }
        cx.stop_propagation();
    }

    pub(super) fn sidebar_edge(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let focused = nav::keyboard_focused(&self.sidebar_edge, window, cx);
        let width = self.sidebar.shown_width(window, cx.theme());
        let theme = cx.theme();
        let (ring, inset) = (theme.ring, theme.radius.control);
        div()
            .id("sidebar-edge")
            .debug_selector(|| "sidebar-edge".into())
            .role(Role::Splitter)
            .aria_label("Resize sidebar")
            .aria_orientation(Orientation::Vertical)
            .aria_numeric_value(f64::from(width))
            .aria_min_numeric_value(f64::from(SidebarWidth::MIN))
            .aria_max_numeric_value(f64::from(widest(window, theme)))
            .aria_numeric_value_step(f64::from(STEP))
            .on_a11y_action(AccessibleAction::Increment, {
                let client = cx.weak_entity();
                move |_, window, cx| {
                    client
                        .update(cx, |client, cx| client.step_sidebar(STEP, window, cx))
                        .ok();
                }
            })
            .on_a11y_action(AccessibleAction::Decrement, {
                let client = cx.weak_entity();
                move |_, window, cx| {
                    client
                        .update(cx, |client, cx| client.step_sidebar(-STEP, window, cx))
                        .ok();
                }
            })
            .track_focus(&self.sidebar_edge)
            .key_context(FOCUS_SCOPE)
            .on_key_down(cx.listener(Self::sidebar_key))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::press_sidebar_edge))
            .absolute()
            .top_0()
            .bottom_0()
            .left(width - GRIP_INSIDE)
            .w(GRIP)
            .block_mouse_except_scroll()
            .cursor_col_resize()
            .when(focused, |edge| {
                edge.child(
                    div()
                        .absolute()
                        .top(inset)
                        .bottom(inset)
                        .left(GRIP_INSIDE - EDGE / 2.0)
                        .w(EDGE)
                        .rounded_full()
                        .bg(ring),
                )
            })
    }

    pub(super) fn sidebar_drag(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let resizing = self.resizing.is_some();
        if !resizing && !self.sidebar.open {
            return None;
        }
        let moved = cx.listener(Self::drag_sidebar);
        let released =
            cx.listener(|client, _: &MouseUpEvent, window, cx| client.drop_sidebar(window, cx));
        Some(
            div()
                .absolute()
                .inset_0()
                .when(resizing, |drag| drag.occlude().cursor_col_resize())
                .child(canvas(
                    |_, _, _| {},
                    move |_, _, window, _| {
                        window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                            if phase.capture() {
                                moved(event, window, cx);
                            }
                        });
                        window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
                            if phase.capture() && event.button == MouseButton::Left {
                                released(event, window, cx);
                            }
                        });
                    },
                )),
        )
    }
}
