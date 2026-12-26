use std::{collections::HashSet, rc::Rc};

use gpui::{
    App, Bounds, Canvas, Context, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    Pixels, Point, ScrollHandle, Styled as _, Subscription, Window, canvas, point, px,
};
use mira_ui::ActiveTheme as _;

use super::Manager;
use crate::accounts::AccountId;

const THRESHOLD: f64 = 4.0;
const EDGE: Pixels = px(24.0);
const LONGEST_FRAME: f32 = 0.05;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Pressed,
    Moving,
    Cancelled,
}

pub(super) enum Over {
    Grid { from: Option<AccountId> },
    Targets { from: AccountId },
}

pub(super) struct Drag {
    over: Over,
    phase: Phase,
    pressed: Point<Pixels>,
    pointer: Point<Pixels>,
    from: Point<Pixels>,
    before: HashSet<AccountId>,
    _escape: Option<Subscription>,
}

pub(super) struct Rows {
    pub(super) scroll: ScrollHandle,
    pub(super) ids: Vec<AccountId>,
    pub(super) first: usize,
}

impl Rows {
    fn content(&self, at: Point<Pixels>) -> Point<Pixels> {
        let view = self.scroll.bounds();
        point(
            at.x.clamp(view.left(), view.right()),
            at.y.clamp(view.top(), view.bottom()),
        ) - self.scroll.offset()
    }

    fn placed(&self) -> impl DoubleEndedIterator<Item = (&AccountId, Bounds<Pixels>)> {
        self.ids.iter().enumerate().filter_map(|(at, id)| {
            let bounds = self.scroll.bounds_for_item(self.first + at)?;
            Some((id, bounds))
        })
    }

    pub(super) fn at(&self, position: Point<Pixels>) -> Option<AccountId> {
        let position = self.content(position);
        let mut placed = self.placed();
        placed
            .find(|(_, row)| row.contains(&position))
            .map(|(id, _)| id.clone())
    }

    fn touching(&self, area: Bounds<Pixels>) -> Vec<AccountId> {
        self.placed()
            .filter(|(_, row)| row.intersects(&area))
            .map(|(id, _)| id.clone())
            .collect()
    }

    fn nearest(&self, y: Pixels) -> Option<&AccountId> {
        let above = self.placed().rev().find(|(_, row)| row.top() <= y);
        above.map(|(id, _)| id).or(self.ids.first())
    }
}

fn sweep(
    order: &[AccountId],
    before: &HashSet<AccountId>,
    from: &AccountId,
    to: &AccountId,
) -> HashSet<AccountId> {
    let at = |wanted: &AccountId| order.iter().position(|id| id == wanted);
    let (Some(from_at), Some(to_at)) = (at(from), at(to)) else {
        return before.clone();
    };
    let swept = order[from_at.min(to_at)..=from_at.max(to_at)].iter();
    let mut picked = before.clone();
    if before.contains(from) {
        swept.for_each(|id| {
            picked.remove(id);
        });
    } else {
        picked.extend(swept.cloned());
    }
    picked
}

impl Drag {
    fn area(&self, rows: &Rows) -> Bounds<Pixels> {
        let to = rows.content(self.pointer);
        Bounds::from_corners(self.from.min(&to), self.from.max(&to))
    }

    fn pull(&self, view: Bounds<Pixels>) -> Pixels {
        let y = self.pointer.y;
        if self.phase != Phase::Moving {
            px(0.0)
        } else if y > self.pressed.y {
            (y - (view.bottom() - EDGE)).max(px(0.0))
        } else {
            (y - (view.top() + EDGE)).min(px(0.0))
        }
    }
}

impl Manager {
    pub(super) fn press(
        &mut self,
        over: Over,
        scroll: &ScrollHandle,
        event: &MouseDownEvent,
        cx: &mut Context<Self>,
    ) {
        let before = match &over {
            Over::Grid { .. } => self.checked.clone(),
            Over::Targets { .. } => self.picked_targets().cloned().unwrap_or_default(),
        };
        self.drag = Some(Drag {
            over,
            phase: Phase::Pressed,
            pressed: event.position,
            pointer: event.position,
            from: event.position - scroll.offset(),
            before,
            _escape: None,
        });
        cx.notify();
    }

    fn drag_to(&mut self, at: Point<Pixels>, rows: &Rows, cx: &mut Context<Self>) {
        let Some(drag) = &mut self.drag else {
            return;
        };
        match drag.phase {
            Phase::Cancelled => return,
            Phase::Pressed if (at - drag.pressed).magnitude() < THRESHOLD => return,
            Phase::Pressed => {
                let manager = cx.weak_entity();
                drag.phase = Phase::Moving;
                drag._escape = Some(cx.intercept_keystrokes(move |event, _, cx| {
                    if event.keystroke.key == "escape" {
                        cx.stop_propagation();
                        let _ = manager.update(cx, |manager, cx| manager.cancel_drag(cx));
                    }
                }));
            }
            Phase::Moving => {}
        }
        drag.pointer = at;
        self.select_dragged(rows, cx);
    }

    fn select_dragged(&mut self, rows: &Rows, cx: &mut Context<Self>) {
        let Some(drag) = &self.drag else {
            return;
        };
        cx.notify();
        match &drag.over {
            Over::Grid { from } => {
                let found = rows.touching(drag.area(rows));
                let nearest = if drag.pointer.y < drag.pressed.y {
                    found.last()
                } else {
                    found.first()
                };
                if let Some(start) = from.as_ref().or(nearest) {
                    self.cursor = Some(start.clone());
                }
                let mut checked = drag.before.clone();
                if from.as_ref().is_some_and(|from| drag.before.contains(from)) {
                    checked.retain(|id| !found.contains(id));
                } else {
                    checked.extend(found);
                }
                if self.checked.is_empty() && !checked.is_empty() {
                    self.check_stale_servers(cx);
                }
                self.checked = checked;
            }
            Over::Targets { from } => {
                let Some(to) = rows.nearest(rows.content(drag.pointer).y) else {
                    return;
                };
                let picked = sweep(&rows.ids, &drag.before, from, to);
                let from = from.clone();
                self.drag_targets(from, picked, cx);
            }
        }
    }

    fn cancel_drag(&mut self, cx: &mut Context<Self>) {
        let Some(drag) = &mut self.drag else {
            return;
        };
        drag.phase = Phase::Cancelled;
        let before = drag.before.clone();
        match drag.over {
            Over::Grid { .. } => self.checked = before,
            Over::Targets { .. } => self.pick_targets(before, cx),
        }
        cx.notify();
    }

    fn end_drag(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(drag) = self.drag.take() else {
            return false;
        };
        cx.notify();
        drag.phase != Phase::Pressed
    }

    fn scroll_dragged(&mut self, rows: &Rows, elapsed: f32, cx: &mut Context<Self>) {
        let Some(drag) = &self.drag else {
            return;
        };
        let pull = f32::from(drag.pull(rows.scroll.bounds()));
        if pull == 0.0 {
            return;
        }
        let speed = pull.signum() * (pull.abs() * 12.0).clamp(60.0, 1600.0);
        let offset = rows.scroll.offset();
        let next = (offset.y - px(speed * elapsed)).clamp(-rows.scroll.max_offset().y, px(0.0));
        if next != offset.y {
            rows.scroll.set_offset(point(offset.x, next));
            self.select_dragged(rows, cx);
        }
    }

    pub(super) fn dragging_grid(&self) -> bool {
        matches!(&self.drag, Some(drag) if matches!(drag.over, Over::Grid { .. }))
    }

    pub(super) fn dragging_targets(&self) -> bool {
        matches!(&self.drag, Some(drag) if matches!(drag.over, Over::Targets { .. }))
    }

    pub(super) fn drag_layer(&self, rows: Rows, cx: &Context<Self>) -> Canvas<()> {
        let (rows, manager) = (Rc::new(rows), cx.weak_entity());
        canvas(
            |_, _, _| {},
            move |bounds, _, window, cx| {
                let Some(drag) = manager
                    .upgrade()
                    .and_then(|manager| manager.read(cx).drag.as_ref())
                else {
                    return;
                };
                let pulled = drag.pull(bounds) != px(0.0);
                if drag.phase == Phase::Moving && matches!(drag.over, Over::Grid { .. }) {
                    let area = drag.area(&rows) + rows.scroll.offset();
                    paint_box(area, bounds, window, cx);
                }
                if pulled {
                    let (rows, manager) = (rows.clone(), manager.clone());
                    let since = cx.background_executor().now();
                    window.on_next_frame(move |_, cx| {
                        let elapsed = cx.background_executor().now() - since;
                        let elapsed = elapsed.as_secs_f32().min(LONGEST_FRAME);
                        let _ = manager
                            .update(cx, |manager, cx| manager.scroll_dragged(&rows, elapsed, cx));
                    });
                }
                let (moved, moving) = (rows.clone(), manager.clone());
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                    if phase.capture() {
                        let _ = moving.update(cx, |manager, cx| {
                            if event.pressed_button == Some(MouseButton::Left) {
                                manager.drag_to(event.position, &moved, cx);
                            } else {
                                manager.end_drag(cx);
                            }
                        });
                    }
                });
                window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
                    if phase.capture() && event.button == MouseButton::Left {
                        let dragged = manager.update(cx, |manager, cx| manager.end_drag(cx));
                        if dragged.unwrap_or_default() {
                            cx.stop_propagation();
                        }
                    }
                });
            },
        )
        .absolute()
        .inset_0()
    }
}

fn paint_box(area: Bounds<Pixels>, list: Bounds<Pixels>, window: &mut Window, cx: &App) {
    let theme = cx.theme();
    window.with_content_mask(Some(gpui::ContentMask { bounds: list }), |window| {
        window.paint_quad(gpui::quad(
            area,
            px(2.0),
            theme.foreground.opacity(0.05),
            px(1.0),
            theme.foreground.opacity(0.25),
            gpui::BorderStyle::Solid,
        ));
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sweep_picks_or_drops_every_account_between_its_ends() {
        let order = ["a", "b", "c", "d"].map(AccountId::of);
        let ids = |names: &[&str]| -> HashSet<AccountId> {
            names.iter().map(|name| AccountId::of(name)).collect()
        };
        let cases = [
            (vec![], "b", "d", vec!["b", "c", "d"]),
            (vec!["a"], "d", "c", vec!["a", "c", "d"]),
            (vec!["a", "b", "c", "d"], "b", "c", vec!["a", "d"]),
            (vec!["a"], "gone", "c", vec!["a"]),
        ];
        for (before, from, to, picked) in cases {
            assert_eq!(
                sweep(
                    &order,
                    &ids(&before),
                    &AccountId::of(from),
                    &AccountId::of(to)
                ),
                ids(&picked),
                "{from} to {to} over {before:?}"
            );
        }
    }
}
