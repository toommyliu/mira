use gpui::{
    AnyElement, App, ElementId, FontWeight, InteractiveElement as _, IntoElement, KeyDownEvent,
    ParentElement as _, RenderOnce, Role, SharedString, StatefulInteractiveElement as _,
    Styled as _, Toggled, Window, div, prelude::FluentBuilder as _, px,
};
use std::rc::Rc;

use crate::{
    ActiveTheme as _, IndexHandler, PointerCursor as _,
    nav::{self, ActiveDescendant as _, Axis, Step},
    theme::DISABLED_OPACITY,
};

const INSET: gpui::Pixels = px(2.0);
const PILL: gpui::Pixels = px(22.0);

type SegmentToggle = Rc<dyn Fn(usize, bool, &mut Window, &mut App)>;

enum Pick {
    One {
        selected: usize,
        on_select: Option<IndexHandler>,
    },
    Many {
        on: Vec<bool>,
        on_toggle: Option<SegmentToggle>,
    },
}

pub struct ToggleItem {
    label: SharedString,
    start: Option<AnyElement>,
    end: Option<AnyElement>,
}

impl ToggleItem {
    pub fn new(label: impl Into<SharedString>) -> Self {
        Self {
            label: label.into(),
            start: None,
            end: None,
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
}

impl From<SharedString> for ToggleItem {
    fn from(label: SharedString) -> Self {
        Self::new(label)
    }
}

impl From<&'static str> for ToggleItem {
    fn from(label: &'static str) -> Self {
        Self::new(label)
    }
}

impl From<String> for ToggleItem {
    fn from(label: String) -> Self {
        Self::new(label)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Look {
    Segments,
    Pills,
    Grid(u16),
}

#[derive(IntoElement)]
pub struct ToggleGroup {
    id: ElementId,
    label: SharedString,
    options: Vec<ToggleItem>,
    pick: Pick,
    full_width: bool,
    small: bool,
    look: Look,
    disabled: bool,
}

impl ToggleGroup {
    pub fn new(
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        options: impl IntoIterator<Item = impl Into<ToggleItem>>,
        selected: usize,
    ) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            options: options.into_iter().map(Into::into).collect(),
            pick: Pick::One {
                selected,
                on_select: None,
            },
            full_width: false,
            small: false,
            look: Look::Segments,
            disabled: false,
        }
    }

    pub fn multiple(
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        options: impl IntoIterator<Item = impl Into<ToggleItem>>,
        on: impl IntoIterator<Item = bool>,
    ) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            options: options.into_iter().map(Into::into).collect(),
            pick: Pick::Many {
                on: on.into_iter().collect(),
                on_toggle: None,
            },
            full_width: false,
            small: false,
            look: Look::Segments,
            disabled: false,
        }
    }

    pub fn small(mut self) -> Self {
        self.small = true;
        self
    }

    pub fn pills(mut self) -> Self {
        self.look = Look::Pills;
        self
    }

    pub fn columns(mut self, columns: u16) -> Self {
        self.look = Look::Grid(columns);
        self.full_width = true;
        self
    }

    pub fn full_width(mut self) -> Self {
        self.full_width = true;
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub fn on_select(mut self, f: impl Fn(usize, &mut Window, &mut App) + 'static) -> Self {
        match &mut self.pick {
            Pick::One { on_select, .. } => *on_select = Some(Rc::new(f)),
            Pick::Many { .. } => debug_assert!(false, "a multiple toggle group takes on_toggle"),
        }
        self
    }

    pub fn on_toggle(mut self, f: impl Fn(usize, bool, &mut Window, &mut App) + 'static) -> Self {
        match &mut self.pick {
            Pick::Many { on_toggle, .. } => *on_toggle = Some(Rc::new(f)),
            Pick::One { .. } => debug_assert!(false, "a single toggle group takes on_select"),
        }
        self
    }
}

impl RenderOnce for ToggleGroup {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme().clone();
        let layout = theme.layout;
        let typography = theme.typography;
        let focus = nav::focus_handle((self.id.clone(), "focus"), window, cx);
        let disabled = self.disabled;
        let ring = !disabled && nav::keyboard_focused(&focus, window, cx);
        let count = self.options.len().max(1);
        let cursor = matches!(self.pick, Pick::Many { .. })
            .then(|| window.use_keyed_state((self.id.clone(), "cursor"), cx, |_, _| 0));
        let (current, on): (usize, Rc<[bool]>) = match &self.pick {
            Pick::One { selected, .. } => (
                *selected,
                (0..count).map(|index| index == *selected).collect(),
            ),
            Pick::Many { on, .. } => (
                cursor.as_ref().map_or(0, |cursor| *cursor.read(cx)),
                on.as_slice().into(),
            ),
        };
        let multiple = cursor.is_some();
        let choose: Option<IndexHandler> = match self.pick {
            Pick::One { on_select, .. } => on_select,
            Pick::Many { on_toggle, .. } => on_toggle.map(|on_toggle| {
                let on = on.clone();
                let cursor = cursor.clone();
                Rc::new(move |index: usize, window: &mut Window, cx: &mut App| {
                    if let Some(cursor) = &cursor {
                        cursor.update(cx, |cursor, cx| {
                            *cursor = index;
                            cx.notify();
                        });
                    }
                    on_toggle(index, !on.get(index).copied().unwrap_or(false), window, cx);
                }) as IndexHandler
            }),
        }
        .filter(|_| !disabled);
        let on_key = choose.clone();
        let full_width = self.full_width;
        let look = self.look;
        let pills = look == Look::Pills;
        let (height, text, line) = if pills {
            (PILL, typography.secondary, typography.secondary_line)
        } else if self.small {
            (
                layout.control_sm,
                typography.secondary,
                typography.secondary_line,
            )
        } else {
            (layout.control, typography.body, typography.body_line)
        };
        let (plate, plate_edge) = theme.plate();
        let radius = if pills {
            height / 2.0
        } else {
            theme.radius.small
        };
        let group = div()
            .id(self.id.clone())
            .role(if multiple {
                Role::Group
            } else {
                Role::RadioGroup
            })
            .aria_label(self.label)
            .when(!disabled, |group| {
                group.track_focus(&focus.clone().tab_stop(true))
            })
            .when(disabled, |group| group.opacity(DISABLED_OPACITY))
            .on_key_down(move |event: &KeyDownEvent, window, cx| {
                let pressed = matches!(event.keystroke.key.as_str(), "space" | "enter");
                if multiple && pressed {
                    if let Some(choose) = on_key.as_ref().filter(|_| !event.is_held) {
                        choose(current, window, cx);
                    }
                    cx.stop_propagation();
                    return;
                }
                let Some(step) = Step::from_key(event, Axis::Horizontal) else {
                    return;
                };
                let next = nav::step(Some(current), count, step, true, |_| true);
                match (next, &cursor) {
                    (Some(next), Some(cursor)) => cursor.update(cx, |cursor, cx| {
                        *cursor = next;
                        cx.notify();
                    }),
                    (Some(next), None) => {
                        if let Some(choose) = &on_key {
                            choose(next, window, cx);
                        }
                    }
                    (None, _) => {}
                }
                cx.stop_propagation();
            })
            .map(|group| match look {
                Look::Segments => group
                    .flex()
                    .h(height)
                    .p(INSET)
                    .rounded(theme.radius.control)
                    .bg(theme.muted),
                Look::Pills => group.flex().flex_wrap().gap(layout.space(1.0)),
                Look::Grid(columns) => group.grid().grid_cols(columns).gap(layout.space(1.0)),
            })
            .when(full_width, |group| group.w_full())
            .children(self.options.into_iter().enumerate().map(|(index, option)| {
                let checked = on.get(index).copied().unwrap_or(false);
                let choose = choose.clone();
                let focus = focus.clone();
                div()
                    .id(index)
                    .role(if multiple {
                        Role::Button
                    } else {
                        Role::RadioButton
                    })
                    .aria_label(option.label.clone())
                    .aria_toggled(if checked {
                        Toggled::True
                    } else {
                        Toggled::False
                    })
                    .aria_position_in_set(index + 1)
                    .aria_size_of_set(count)
                    .when(index == current, |segment| {
                        segment.aria_active_descendant_of(&focus, window)
                    })
                    .relative()
                    .flex()
                    .map(|segment| {
                        if full_width {
                            segment.flex_1().flex_basis(px(0.0)).min_w_0()
                        } else {
                            segment.flex_none().max_w_full()
                        }
                    })
                    .px(layout.space(2.0))
                    .items_center()
                    .justify_center()
                    .gap(layout.space(1.0))
                    .rounded(radius)
                    .border_1()
                    .map(|segment| match (look, checked) {
                        (Look::Segments, true) => {
                            segment.h_full().bg(plate).border_color(plate_edge)
                        }
                        (Look::Segments, false) => {
                            segment.h_full().border_color(gpui::transparent_black())
                        }
                        (Look::Pills, true) => segment
                            .h(height)
                            .bg(theme.secondary)
                            .border_color(gpui::transparent_black()),
                        (Look::Grid(_), true) => segment
                            .h(height)
                            .bg(theme.secondary)
                            .border_color(theme.input),
                        (_, false) => segment.h(height).border_color(theme.border),
                    })
                    .when(index == current && ring, |segment| {
                        segment.border_color(theme.ring).child(theme.halo(
                            theme.ring.opacity(0.5),
                            radius,
                            px(1.0),
                            px(3.0),
                        ))
                    })
                    .text_size(text)
                    .line_height(line)
                    .font_weight(if pills {
                        FontWeight::NORMAL
                    } else {
                        FontWeight::MEDIUM
                    })
                    .text_color(if checked {
                        theme.foreground
                    } else {
                        theme.muted_foreground
                    })
                    .when(!checked && !disabled, |segment| {
                        segment.hover(|style| style.text_color(theme.foreground))
                    })
                    .when(!disabled, |segment| segment.pointer_cursor(&theme))
                    .when_some(choose, |segment, choose| {
                        segment.on_click(move |_, window, cx| {
                            window.focus(&focus, cx);
                            choose(index, window, cx);
                        })
                    })
                    .children(option.start)
                    .child(div().truncate().child(option.label))
                    .children(option.end)
            }));
        div()
            .flex()
            .when(full_width, |row| row.w_full())
            .child(group)
    }
}
