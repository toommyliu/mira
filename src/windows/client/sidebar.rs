use gpui::{
    AccessibleAction, App, Context, InteractiveElement as _, IntoElement, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, Orientation, ParentElement as _, Pixels, Role,
    StatefulInteractiveElement as _, Styled as _, Subscription, Window, canvas, div,
    prelude::FluentBuilder as _, px,
};
use mira_ui::{ActiveTheme as _, Theme};

use super::{Arrangement, Client};
use crate::{
    settings::{self, SidebarWidth},
    windows::game_bar,
};

const STEP: Pixels = px(8.0);
const GRIP_INSIDE: Pixels = px(3.0);
const GRIP: Pixels = px(8.0);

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
            self.full_width(window, theme)
        } else {
            Pixels::ZERO
        }
    }

    pub(super) fn full_width(self, window: &Window, theme: &Theme) -> Pixels {
        self.width.pixels().min(widest(window, theme))
    }

    pub(super) fn stage_radius(self, theme: &Theme) -> Pixels {
        if self.open {
            theme.radius.control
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
    pub(super) fn toggle_sidebar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let wanted = self.wanted().sidebar;
        let next = Sidebar {
            open: !wanted.open,
            ..wanted
        };
        self.save_sidebar(next, window, cx);
    }

    fn save_sidebar(&mut self, next: Sidebar, window: &mut Window, cx: &mut Context<Self>) {
        let before = match self.resizing.take() {
            Some(Resize::Dragging { before, .. }) => before,
            Some(Resize::Settled) | None => self.wanted().sidebar,
        };
        if next.open != before.open {
            self.picked.clear();
            self.peek = None;
            settings::set_sidebar(next.open, cx);
        }
        if next.width != before.width {
            settings::set_sidebar_width(next.width, cx);
        }
        if next == self.sidebar && self.transition.is_none() {
            self.prepare_players(window, cx);
            cx.notify();
            return;
        }
        self.arrange(
            Arrangement {
                sidebar: next,
                ..self.wanted()
            },
            window,
            cx,
        );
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
            before: self.wanted().sidebar,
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
            self.preview_sidebar(next, cx);
        }
    }

    fn preview_sidebar(&mut self, sidebar: Sidebar, cx: &mut Context<Self>) {
        self.sidebar = sidebar;
        if let Some(change) = &mut self.transition {
            change.to.sidebar = sidebar;
        }
        cx.notify();
    }

    fn drop_sidebar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.resizing {
            None => return,
            Some(Resize::Dragging { .. }) => self.save_sidebar(self.wanted().sidebar, window, cx),
            Some(Resize::Settled) => {
                self.resizing = None;
                cx.notify();
            }
        }
        cx.stop_propagation();
    }

    fn cancel_resize(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(Resize::Dragging { before, .. }) = self.resizing else {
            return false;
        };
        self.resizing = Some(Resize::Settled);
        self.preview_sidebar(before, cx);
        true
    }

    fn step_sidebar(&mut self, by: Pixels, window: &mut Window, cx: &mut Context<Self>) {
        let sidebar = self.wanted().sidebar;
        let to = sidebar.shown_width(window, cx.theme()) + by;
        self.save_sidebar(sidebar.resized(to, window, cx.theme()), window, cx);
    }

    pub(super) fn sidebar_edge(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let width = self.sidebar.shown_width(window, cx.theme());
        let theme = cx.theme();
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
            .on_mouse_down(MouseButton::Left, cx.listener(Self::press_sidebar_edge))
            .absolute()
            .top_0()
            .bottom_0()
            .left(width - GRIP_INSIDE)
            .w(GRIP)
            .block_mouse_except_scroll()
            .cursor_col_resize()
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
