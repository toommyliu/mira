use std::{cell::Cell, rc::Rc};

use gpui::{
    App, Bounds, Canvas, ElementId, ListState, MouseButton, MouseMoveEvent, MouseUpEvent, Pixels,
    ScrollHandle, Styled as _, Window, canvas, point, px,
};

use super::LogLine;

#[derive(Clone, Copy)]
struct Press {
    y: Pixels,
    row: usize,
}

#[derive(Default)]
pub struct LogDrag {
    press: Cell<Option<Press>>,
    crossed_row: Cell<bool>,
}

impl LogDrag {
    pub fn for_log(id: impl Into<ElementId>, window: &mut Window, cx: &mut App) -> Rc<Self> {
        window
            .use_keyed_state((id.into(), "selection-drag"), cx, |_, _| {
                Rc::new(Self::default())
            })
            .read(cx)
            .clone()
    }

    pub fn begin(&self, row: usize, y: Pixels) {
        self.press.set(Some(Press { y, row }));
        self.crossed_row.set(false);
    }

    pub fn active(&self) -> bool {
        self.press.get().is_some()
    }

    pub fn crossed_row(&self) -> bool {
        self.crossed_row.get()
    }

    pub fn end(&self) {
        self.press.set(None);
    }

    pub(super) fn wrapped(
        self: &Rc<Self>,
        list: ListState,
        head: Option<usize>,
        extend: impl Fn(usize, &mut Window, &mut App) + 'static,
    ) -> Canvas<()> {
        self.track(Rows::Wrapped(list), head, extend)
    }

    pub fn uniform(
        self: &Rc<Self>,
        scroll: ScrollHandle,
        count: usize,
        head: Option<usize>,
        extend: impl Fn(usize, &mut Window, &mut App) + 'static,
    ) -> Canvas<()> {
        self.track(Rows::Uniform { scroll, count }, head, extend)
    }

    fn track(
        self: &Rc<Self>,
        rows: Rows,
        head: Option<usize>,
        extend: impl Fn(usize, &mut Window, &mut App) + 'static,
    ) -> Canvas<()> {
        if let Some(press) = self.press.get() {
            self.press.set(head.map(|row| Press { row, ..press }));
        }
        let drag = self.clone();
        canvas(
            |_, _, _| {},
            move |bounds, _, window, cx| {
                let track = Rc::new(Tracker {
                    drag,
                    rows,
                    bounds,
                    extend,
                });
                track.autoscroll(window, cx);
                let moved = track.clone();
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                    if phase.capture()
                        && let Some(press) = moved.drag.press.get()
                    {
                        if event.pressed_button != Some(MouseButton::Left) {
                            moved.drag.end();
                            window.refresh();
                        } else if event.position.y != press.y {
                            moved.select_to(press, event.position.y, window, cx);
                            if moved.pull(event.position.y) != Pixels::ZERO {
                                window.refresh();
                            }
                        }
                    }
                });
                window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
                    if phase.capture()
                        && event.button == MouseButton::Left
                        && let Some(press) = track.drag.press.get()
                    {
                        if event.position.y != press.y {
                            track.select_to(press, event.position.y, window, cx);
                        }
                        track.drag.end();
                        window.refresh();
                    }
                });
            },
        )
        .absolute()
        .inset_0()
    }
}

struct Tracker<F> {
    drag: Rc<LogDrag>,
    rows: Rows,
    bounds: Bounds<Pixels>,
    extend: F,
}

impl<F: Fn(usize, &mut Window, &mut App) + 'static> Tracker<F> {
    fn select_to(&self, press: Press, y: Pixels, window: &mut Window, cx: &mut App) {
        let at = y
            .min(px(f32::from(self.bounds.bottom()).next_down()))
            .max(self.bounds.top());
        let Some(row) = self.rows.at(at, self.bounds.top()) else {
            return;
        };
        self.drag.press.set(Some(Press { y, row }));
        if row != press.row {
            self.drag.crossed_row.set(true);
            (self.extend)(row, window, cx);
        }
    }

    fn pull(&self, y: Pixels) -> Pixels {
        y - y.clamp(self.bounds.top(), self.bounds.bottom())
    }

    fn autoscroll(self: &Rc<Self>, window: &Window, cx: &App) {
        let Some(press) = self.drag.press.get() else {
            return;
        };
        if self.pull(press.y) == Pixels::ZERO {
            return;
        }
        let started = cx.background_executor().now();
        let track = Rc::downgrade(self);
        window.on_next_frame(move |window, cx| {
            if let Some(track) = track.upgrade()
                && let Some(held) = track.drag.press.get()
            {
                let pull = f32::from(track.pull(held.y));
                if pull == 0.0 {
                    return;
                }
                let speed = px(pull.signum() * (pull.abs() * 12.0).clamp(100.0, 1600.0));
                let elapsed = (cx.background_executor().now() - started)
                    .as_secs_f32()
                    .min(0.05);
                if track.rows.scroll(speed, elapsed) {
                    track.select_to(held, held.y, window, cx);
                    window.refresh();
                }
            }
        });
    }
}

enum Rows {
    Wrapped(ListState),
    Uniform { scroll: ScrollHandle, count: usize },
}

impl Rows {
    fn at(&self, y: Pixels, top: Pixels) -> Option<usize> {
        match self {
            Self::Uniform { scroll, count } => {
                let last = count.checked_sub(1)?;
                let index = (y - top - scroll.offset().y) / LogLine::height();
                Some((index as usize).min(last))
            }
            Self::Wrapped(list) => {
                let mut high = list.item_count().checked_sub(1)?;
                let mut low = list.logical_scroll_top().item_ix.min(high);
                while low < high {
                    let mid = low.midpoint(high);
                    if list
                        .bounds_for_item(mid)
                        .is_some_and(|row| row.bottom() <= y)
                    {
                        low = mid + 1;
                    } else {
                        high = mid;
                    }
                }
                Some(low)
            }
        }
    }

    fn scroll(&self, speed: Pixels, elapsed: f32) -> bool {
        let (offset, max) = match self {
            Self::Wrapped(list) => (
                list.scroll_px_offset_for_scrollbar().y,
                list.max_offset_for_scrollbar().y,
            ),
            Self::Uniform { scroll, .. } => (scroll.offset().y, scroll.max_offset().y),
        };
        let limit = if speed > Pixels::ZERO {
            -max
        } else {
            Pixels::ZERO
        };
        if offset == limit {
            return false;
        }
        let next = (offset - speed * elapsed).clamp(-max, Pixels::ZERO);
        match self {
            Self::Wrapped(list) => list.scroll_by(offset - next),
            Self::Uniform { scroll, .. } => scroll.set_offset(point(scroll.offset().x, next)),
        }
        true
    }
}
