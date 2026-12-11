use std::{cell::RefCell, collections::HashMap, rc::Rc};

use gpui::{
    AnyElement, App, AppContext as _, Bounds, Context, DispatchPhase, Div, ElementId,
    InteractiveElement as _, IntoElement, KeyDownEvent, MouseUpEvent, ParentElement as _, Pixels,
    Point, Render, RenderOnce, Role, SharedString, StatefulInteractiveElement as _, Styled as _,
    Subscription, Window, anchored, canvas, deferred, div, point, prelude::FluentBuilder as _, px,
};

use super::layer;
use crate::{
    ActiveTheme as _, StyledExt as _, Theme, h_flex, motion,
    nav::{self, ActiveDescendant as _},
    theme::DISABLED_OPACITY,
    v_flex,
};

type Name = Rc<dyn Fn(usize) -> SharedString>;
type Accepts = Rc<dyn Fn(usize, usize) -> bool>;
type MoveHandler = Rc<dyn Fn(usize, usize, usize, &mut Window, &mut App)>;

const REACH: Pixels = px(4.0);
const LABEL_EMS: f32 = 6.2;

pub struct Lane {
    label: SharedString,
    items: Vec<usize>,
    hint: Option<SharedString>,
    apart: bool,
}

impl Lane {
    pub fn new(label: impl Into<SharedString>, items: impl IntoIterator<Item = usize>) -> Self {
        Self {
            label: label.into(),
            items: items.into_iter().collect(),
            hint: None,
            apart: false,
        }
    }

    pub fn hint(mut self, hint: impl Into<SharedString>) -> Self {
        self.hint = Some(hint.into());
        self
    }

    pub fn apart(mut self) -> Self {
        self.apart = true;
        self
    }
}

#[derive(IntoElement)]
pub struct Lanes {
    id: ElementId,
    label: SharedString,
    lanes: Vec<Lane>,
    name: Name,
    accepts: Accepts,
    on_move: Option<MoveHandler>,
}

impl Lanes {
    pub fn new(
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        lanes: impl IntoIterator<Item = Lane>,
        name: impl Fn(usize) -> SharedString + 'static,
    ) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            lanes: lanes.into_iter().collect(),
            name: Rc::new(name),
            accepts: Rc::new(|_, _| true),
            on_move: None,
        }
    }

    pub fn accepts(mut self, f: impl Fn(usize, usize) -> bool + 'static) -> Self {
        self.accepts = Rc::new(f);
        self
    }

    pub fn on_move(
        mut self,
        f: impl Fn(usize, usize, usize, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_move = Some(Rc::new(f));
        self
    }
}

struct Dragged;

struct Hidden;

impl Render for Hidden {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        gpui::Empty
    }
}

struct Drag {
    item: usize,
    grab: Point<Pixels>,
}

#[derive(Clone)]
struct Settle {
    item: usize,
    from: Point<Pixels>,
    to: Point<Pixels>,
    left: Point<Pixels>,
}

struct Landing {
    lane: usize,
    index: usize,
    shifts: HashMap<usize, Point<Pixels>>,
    at: Point<Pixels>,
    lines: usize,
}

fn flow(row: Bounds<Pixels>, widths: &[Pixels], pitch: Pixels, gap: Pixels) -> Vec<Point<Pixels>> {
    let mut next = row.origin;
    widths
        .iter()
        .map(|&width| {
            if next.x > row.left() && next.x + width > row.right() {
                next = point(row.left(), next.y + pitch);
            }
            let placed = next;
            next.x += width + gap;
            placed
        })
        .collect()
}

#[derive(Default)]
struct Measured {
    lanes: Vec<Bounds<Pixels>>,
    rows: Vec<Bounds<Pixels>>,
    chips: HashMap<usize, (usize, Bounds<Pixels>)>,
}

impl Measured {
    fn held(&self, drag: &Drag, pointer: Point<Pixels>) -> Option<Bounds<Pixels>> {
        let size = self.chips.get(&drag.item)?.1.size;
        let area = self
            .rows
            .iter()
            .copied()
            .reduce(|area, row| area.union(&row))?;
        let within = |value: Pixels, low: Pixels, high: Pixels| value.min(high.max(low)).max(low);
        let origin = pointer - drag.grab;
        Some(Bounds::new(
            point(
                within(origin.x, area.left(), area.right() - size.width),
                within(origin.y, area.top(), area.bottom() - size.height),
            ),
            size,
        ))
    }

    fn landing(
        &self,
        homes: &[Vec<usize>],
        accepts: &dyn Fn(usize, usize) -> bool,
        item: usize,
        lifted: Bounds<Pixels>,
        gap: Pixels,
    ) -> Option<Landing> {
        let center = lifted.center();
        let lane = self.lanes.iter().position(|lane| {
            center.y >= lane.top() - REACH
                && center.y <= lane.bottom() + REACH
                && center.x >= lane.left()
                && center.x <= lane.right()
        })?;
        if !accepts(item, lane) {
            return None;
        }
        let (home, rest) = *self.chips.get(&item)?;
        let from = homes.get(home)?.iter().position(|other| *other == item)?;
        let pitch = rest.size.height + gap;
        let placed = |lane: usize, chips: &[usize]| {
            let widths: Option<Vec<Pixels>> = chips
                .iter()
                .map(|chip| Some(self.chips.get(chip)?.1.size.width))
                .collect();
            Some(flow(*self.rows.get(lane)?, &widths?, pitch, gap))
        };
        let without = |lane: usize| -> Option<Vec<usize>> {
            Some(
                homes
                    .get(lane)?
                    .iter()
                    .copied()
                    .filter(|other| *other != item)
                    .collect(),
            )
        };
        let others = without(lane)?;
        let (index, chips, places) = (0..=others.len())
            .filter_map(|index| {
                let mut chips = others.clone();
                chips.insert(index, item);
                let places = placed(lane, &chips)?;
                Some((index, chips, places))
            })
            .min_by(|(a, _, near), (b, _, far)| {
                let away = |at: Point<Pixels>| {
                    let off = at - lifted.origin;
                    f32::from(off.x).hypot(f32::from(off.y))
                };
                away(near[*a]).total_cmp(&away(far[*b]))
            })?;
        if (lane, index) == (home, from) {
            return None;
        }
        let mut shifts = HashMap::new();
        let mut shift = |chips: &[usize], places: &[Point<Pixels>]| {
            for (chip, place) in chips.iter().zip(places) {
                if let Some((_, rest)) = self.chips.get(chip).filter(|_| *chip != item) {
                    shifts.insert(*chip, *place - rest.origin);
                }
            }
        };
        shift(&chips, &places);
        if home != lane {
            let stayed = without(home)?;
            shift(&stayed, &placed(home, &stayed)?);
        }
        let top = self.rows.get(lane)?.top();
        let lines = places
            .last()
            .map_or(1, |last| ((last.y - top) / pitch).round() as usize + 1);
        Some(Landing {
            lane,
            index,
            shifts,
            at: places[index],
            lines,
        })
    }
}

#[derive(Default)]
struct State {
    measured: Rc<RefCell<Measured>>,
    drag: Option<Drag>,
    settle: Option<Settle>,
    generation: usize,
    current: Option<usize>,
    escape: Option<Subscription>,
}

impl State {
    fn finish(
        &mut self,
        pointer: Point<Pixels>,
        land: impl FnOnce(&Measured, usize, Bounds<Pixels>) -> Option<Landing>,
    ) -> Option<(usize, usize, usize)> {
        self.escape = None;
        let drag = self.drag.take()?;
        let measured = self.measured.clone();
        let measured = measured.borrow();
        let lifted = measured.held(&drag, pointer)?;
        let rest = measured.chips.get(&drag.item)?.1.origin;
        let landing = land(&measured, drag.item, lifted);
        self.settle = Some(Settle {
            item: drag.item,
            from: lifted.origin,
            to: landing.as_ref().map_or(rest, |landing| landing.at),
            left: rest,
        });
        let landing = landing?;
        self.generation += 1;
        Some((drag.item, landing.lane, landing.index))
    }
}

fn face(theme: &Theme, label: SharedString) -> Div {
    let layout = theme.layout;
    h_flex()
        .h(layout.chip)
        .px(layout.space(2.5))
        .rounded(layout.chip / 2.0)
        .bg(theme.muted_foreground.opacity(0.1))
        .font_weight(gpui::FontWeight::MEDIUM)
        .text_body(theme.typography)
        .text_color(theme.foreground)
        .child(label)
}

impl RenderOnce for Lanes {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme().clone();
        let layout = theme.layout;
        let focus = nav::focus_handle((self.id.clone(), "focus"), window, cx);
        let state = window.use_keyed_state((self.id.clone(), "lanes"), cx, |_, _| State::default());
        let pointer = window.mouse_position();
        if !cx.has_active_drag() {
            let stale = {
                let state = state.read(cx);
                state.drag.is_some() || state.escape.is_some()
            };
            if stale {
                state.update(cx, |state, _| {
                    state.finish(pointer, |_, _, _| None);
                });
            }
        }
        let homes: Rc<[Vec<usize>]> = self.lanes.iter().map(|lane| lane.items.clone()).collect();
        let gap = layout.space(1.5);
        let radius = layout.chip / 2.0;
        let name = self.name;
        let accepts = self.accepts;
        let measured = state.read(cx).measured.clone();
        {
            let mut measured = measured.borrow_mut();
            measured.lanes.resize(homes.len(), Bounds::default());
            measured.rows.resize(homes.len(), Bounds::default());
        }
        let (lifted, landing, current, generation, settle) = {
            let state = state.read(cx);
            let measured = measured.borrow();
            let current = state
                .current
                .filter(|current| homes.iter().flatten().any(|item| item == current))
                .or_else(|| homes.iter().flatten().next().copied());
            let lifted = state
                .drag
                .as_ref()
                .and_then(|drag| Some((drag.item, measured.held(drag, pointer)?)));
            let landing = lifted
                .and_then(|(item, lifted)| measured.landing(&homes, &*accepts, item, lifted, gap));
            (
                lifted,
                landing,
                current,
                state.generation,
                state.settle.clone(),
            )
        };
        let settled = settle.is_some();
        let settling = settle.and_then(|settle| {
            let left = window.with_id(self.id.clone(), |window| {
                motion::travel_from(("settle", generation), 1.0, 0.0, window, cx)
            });
            let rest = measured
                .borrow()
                .chips
                .get(&settle.item)
                .map(|(_, rest)| rest.origin);
            let to = rest
                .filter(|rest| *rest != settle.left)
                .unwrap_or(settle.to);
            let offset = settle.from - to;
            (left != 0.0 && offset != Point::default())
                .then(|| (settle.item, to + point(offset.x * left, offset.y * left)))
        });
        if settled && settling.is_none() {
            state.update(cx, |state, _| state.settle = None);
        }
        let ring = nav::keyboard_focused(&focus, window, cx);
        let lanes: Vec<AnyElement> = window.with_id(self.id.clone(), |window| {
            window.with_id(generation, |window| {
                self.lanes
                    .into_iter()
                    .enumerate()
                    .map(|(at, lane)| {
                        let refuses = lifted.is_some_and(|(item, _)| !accepts(item, at));
                        let aimed = landing.as_ref().filter(|landing| landing.lane == at);
                        let lines = aimed.map_or(1.0, |landing| landing.lines as f32);
                        let chips: Vec<AnyElement> = lane
                            .items
                            .iter()
                            .map(|&item| {
                                let label = name(item);
                                let shift = landing
                                    .as_ref()
                                    .and_then(|landing| landing.shifts.get(&item).copied())
                                    .unwrap_or_default();
                                let key = ElementId::from(("chip", item));
                                let x = motion::travel(
                                    (key.clone(), "x"),
                                    f32::from(shift.x),
                                    window,
                                    cx,
                                );
                                let y = motion::travel((key, "y"), f32::from(shift.y), window, cx);
                                let content = match lifted.filter(|(held, _)| *held == item) {
                                    Some((_, lifted)) => {
                                        div().w(lifted.size.width).h(lifted.size.height)
                                    }
                                    None => face(&theme, label.clone()),
                                };
                                let measure = measured.clone();
                                let weak = state.downgrade();
                                let select = state.clone();
                                let focus = focus.clone();
                                let chip = div()
                                    .id(("chip", item))
                                    .debug_selector(move || format!("lane-chip-{item}"))
                                    .role(Role::ListBoxOption)
                                    .aria_label(label)
                                    .aria_selected(current == Some(item))
                                    .when(current == Some(item), |chip| {
                                        chip.aria_active_descendant_of(&focus, window)
                                    })
                                    .relative()
                                    .flex_none()
                                    .cursor_grab()
                                    .when(settling.is_some_and(|(held, _)| held == item), |chip| {
                                        chip.invisible()
                                    })
                                    .child(
                                        div()
                                            .relative()
                                            .left(px(x))
                                            .top(px(y))
                                            .child(content)
                                            .when(ring && current == Some(item), |chip| {
                                                chip.child(theme.focus_ring(radius))
                                            }),
                                    )
                                    .child(
                                        canvas(
                                            move |bounds, _, _| {
                                                measure
                                                    .borrow_mut()
                                                    .chips
                                                    .insert(item, (at, bounds));
                                            },
                                            |_, _, _, _| {},
                                        )
                                        .absolute()
                                        .inset_0(),
                                    )
                                    .on_click(move |_, window, cx| {
                                        select.update(cx, |state, cx| {
                                            state.current = Some(item);
                                            cx.notify();
                                        });
                                        window.focus(&focus, cx);
                                    });
                                #[expect(
                                    clippy::disallowed_methods,
                                    reason = "Lanes moves a chip between containers, which Sortable can't"
                                )]
                                let chip = chip.on_drag(Dragged, move |_, grab, _, cx| {
                                        let escape = cx.intercept_keystrokes({
                                            let weak = weak.clone();
                                            move |event, window, cx| {
                                                if event.keystroke.key != "escape" {
                                                    return;
                                                }
                                                let pointer = window.mouse_position();
                                                let lifted = weak
                                                    .update(cx, |state, _| {
                                                        let lifted = state.drag.is_some();
                                                        state.finish(pointer, |_, _, _| None);
                                                        lifted
                                                    })
                                                    .unwrap_or(false);
                                                if lifted {
                                                    cx.stop_active_drag(window);
                                                    cx.stop_propagation();
                                                }
                                            }
                                        });
                                        weak.update(cx, |state, _| {
                                            state.generation += 1;
                                            state.drag = Some(Drag { item, grab });
                                            state.settle = None;
                                            state.current = Some(item);
                                            state.escape = Some(escape);
                                        })
                                        .ok();
                                        cx.new(|_| Hidden)
                                    });
                                chip.into_any_element()
                            })
                            .collect();
                        let hint = lane
                            .hint
                            .filter(|_| lane.items.is_empty() && aimed.is_none());
                        let (measure_lane, measure_row) = (measured.clone(), measured.clone());
                        h_flex()
                            .id(("lane", at))
                            .role(Role::Group)
                            .aria_label(lane.label.clone())
                            .relative()
                            .min_h(layout.chip + layout.space(3.0))
                            .gap(layout.space(3.0))
                            .px(layout.space(3.0))
                            .py(layout.space(1.5))
                            .rounded(theme.radius.control)
                            .map(|strip| {
                                if lane.apart {
                                    strip.child(
                                        div()
                                            .absolute()
                                            .inset_0()
                                            .rounded(theme.radius.control)
                                            .border_1()
                                            .border_dashed()
                                            .border_color(theme.border),
                                    )
                                } else {
                                    strip.bg(theme.muted.opacity(0.5))
                                }
                            })
                            .when(refuses, |strip| strip.opacity(DISABLED_OPACITY))
                            .child(
                                div()
                                    .flex_none()
                                    .w(theme.typography.secondary * LABEL_EMS)
                                    .truncate()
                                    .text_caption(theme.typography)
                                    .text_color(theme.muted_foreground)
                                    .child(lane.label),
                            )
                            .child(
                                h_flex()
                                    .relative()
                                    .flex_1()
                                    .min_w_0()
                                    .min_h(layout.chip * lines + gap * (lines - 1.0))
                                    .flex_wrap()
                                    .content_start()
                                    .gap(gap)
                                    .children(chips)
                                    .children(hint.map(|hint| {
                                        h_flex()
                                            .h(layout.chip)
                                            .text_caption(theme.typography)
                                            .text_color(theme.muted_foreground.opacity(0.7))
                                            .child(hint)
                                    }))
                                    .child(
                                        canvas(
                                            move |bounds, _, _| {
                                                if let Some(row) =
                                                    measure_row.borrow_mut().rows.get_mut(at)
                                                {
                                                    *row = bounds;
                                                }
                                            },
                                            |_, _, _, _| {},
                                        )
                                        .absolute()
                                        .inset_0(),
                                    ),
                            )
                            .child(
                                canvas(
                                    move |bounds, _, _| {
                                        if let Some(lane) =
                                            measure_lane.borrow_mut().lanes.get_mut(at)
                                        {
                                            *lane = bounds;
                                        }
                                    },
                                    |_, _, _, _| {},
                                )
                                .absolute()
                                .inset_0(),
                            )
                            .into_any_element()
                    })
                    .collect()
            })
        });

        let ghost = lifted
            .map(|(item, lifted)| (item, lifted.origin))
            .or(settling)
            .map(|(item, origin)| {
                deferred(
                    anchored().position(origin).snap_to_window().child(
                        face(&theme, name(item))
                            .relative()
                            .bg(theme.popover)
                            .shadow(theme.popup_shadow())
                            .debug_selector(|| "lane-lifted".into())
                            .child(theme.surface_ring(radius)),
                    ),
                )
                .with_priority(layer::DRAG)
            });

        let keys = {
            let (state, homes, accepts) = (state.clone(), homes.clone(), accepts.clone());
            let on_move = self.on_move.clone();
            move |event: &KeyDownEvent, window: &mut Window, cx: &mut App| {
                let Some((item, lane, index)) = current.and_then(|item| {
                    homes.iter().enumerate().find_map(|(lane, items)| {
                        let index = items.iter().position(|other| *other == item)?;
                        Some((item, lane, index))
                    })
                }) else {
                    return;
                };
                let keystroke = &event.keystroke;
                let key = keystroke.key.as_str();
                let forward = matches!(key, "right" | "down");
                let across = matches!(key, "up" | "down");
                if !matches!(key, "left" | "right" | "up" | "down") {
                    return;
                }
                let beyond = |lane: usize| -> Box<dyn Iterator<Item = usize>> {
                    if forward {
                        Box::new(lane + 1..homes.len())
                    } else {
                        Box::new((0..lane).rev())
                    }
                };
                if keystroke.modifiers.alt {
                    let to = if across {
                        beyond(lane)
                            .find(|&lane| accepts(item, lane))
                            .map(|lane| (lane, index.min(homes[lane].len())))
                    } else if forward {
                        (index + 1 < homes[lane].len()).then_some((lane, index + 1))
                    } else {
                        index.checked_sub(1).map(|index| (lane, index))
                    };
                    if let Some(((lane, index), on_move)) = to.zip(on_move.as_ref()) {
                        state.update(cx, |state, _| state.current = Some(item));
                        on_move(item, lane, index, window, cx);
                    }
                } else if !keystroke.modifiers.modified() {
                    let next = if across {
                        beyond(lane).find_map(|lane| {
                            let items = &homes[lane];
                            items.get(index.min(items.len().checked_sub(1)?)).copied()
                        })
                    } else {
                        let order: Vec<usize> = homes.iter().flatten().copied().collect();
                        let at = order.iter().position(|other| *other == item);
                        at.and_then(|at| {
                            if forward {
                                at.checked_add(1)
                            } else {
                                at.checked_sub(1)
                            }
                        })
                        .and_then(|at| order.get(at).copied())
                    };
                    if let Some(next) = next {
                        state.update(cx, |state, cx| {
                            state.current = Some(next);
                            cx.notify();
                        });
                    }
                } else {
                    return;
                }
                cx.stop_propagation();
            }
        };
        let release = state.downgrade();
        let on_move = self.on_move;
        v_flex()
            .id(self.id)
            .role(Role::ListBox)
            .aria_label(self.label)
            .aria_keyshortcuts("Alt+ArrowLeft Alt+ArrowRight Alt+ArrowUp Alt+ArrowDown")
            .track_focus(&focus.tab_stop(true))
            .on_key_down(keys)
            .gap(layout.space(1.5))
            .children(lanes)
            .children(ghost)
            .child(
                canvas(
                    |_, _, _| {},
                    move |_, _, window, _| {
                        window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
                            if phase != DispatchPhase::Capture {
                                return;
                            }
                            let dropped = release
                                .update(cx, |state, cx| {
                                    cx.notify();
                                    state.finish(event.position, |measured, item, lifted| {
                                        measured.landing(&homes, &*accepts, item, lifted, gap)
                                    })
                                })
                                .ok()
                                .flatten();
                            if let Some(((item, lane, index), on_move)) =
                                dropped.zip(on_move.as_ref())
                            {
                                on_move(item, lane, index, window, cx);
                            }
                        });
                    },
                )
                .absolute(),
            )
    }
}

#[cfg(test)]
mod tests {
    use gpui::{Bounds, point, px, size};

    use super::Measured;

    fn board(row: f32) -> (Measured, [Vec<usize>; 3]) {
        let lane = |top: f32| Bounds::new(point(px(0.0), px(top)), size(px(300.0), px(36.0)));
        let row = |top: f32| Bounds::new(point(px(80.0), px(top + 6.0)), size(px(row), px(24.0)));
        let chip = |left: f32, top: f32, width: f32| {
            Bounds::new(point(px(left), px(top)), size(px(width), px(24.0)))
        };
        let measured = Measured {
            lanes: vec![lane(0.0), lane(42.0), lane(84.0)],
            rows: vec![row(0.0), row(42.0), row(84.0)],
            chips: [
                (0, (0, chip(80.0, 6.0, 70.0))),
                (1, (1, chip(80.0, 48.0, 60.0))),
                (2, (1, chip(146.0, 48.0, 60.0))),
            ]
            .into(),
        };
        (measured, [vec![0], vec![1, 2], vec![]])
    }

    #[derive(Debug, PartialEq)]
    struct Landed {
        lane: usize,
        index: usize,
        shifts: Vec<(usize, (f32, f32))>,
        at: (f32, f32),
        lines: usize,
    }

    fn land_in(row: f32, item: usize, center: (f32, f32)) -> Option<Landed> {
        let (measured, homes) = board(row);
        let lifted = Bounds::centered_at(
            point(px(center.0), px(center.1)),
            measured.chips[&item].1.size,
        );
        let landing = measured.landing(
            &homes,
            &|item, lane| !(item == 2 && lane == 0),
            item,
            lifted,
            px(6.0),
        )?;
        let pair = |at: gpui::Point<gpui::Pixels>| (f32::from(at.x), f32::from(at.y));
        let mut shifts: Vec<_> = landing
            .shifts
            .into_iter()
            .map(|(item, shift)| (item, pair(shift)))
            .filter(|(_, shift)| *shift != (0.0, 0.0))
            .collect();
        shifts.sort_by_key(|(item, _)| *item);
        Some(Landed {
            lane: landing.lane,
            index: landing.index,
            shifts,
            at: pair(landing.at),
            lines: landing.lines,
        })
    }

    fn land(item: usize, center: (f32, f32)) -> Option<Landed> {
        land_in(208.0, item, center)
    }

    fn landed(
        lane: usize,
        index: usize,
        shifts: &[(usize, f32)],
        at: (f32, f32),
    ) -> Option<Landed> {
        Some(Landed {
            lane,
            index,
            shifts: shifts.iter().map(|&(item, x)| (item, (x, 0.0))).collect(),
            at,
            lines: 1,
        })
    }

    #[test]
    fn a_chip_lands_in_the_nearest_slot_of_the_lane_under_it_and_the_rest_make_room() {
        let first = || landed(1, 0, &[(1, 76.0), (2, 76.0)], (80.0, 48.0));
        let last = || landed(1, 2, &[], (212.0, 48.0));
        assert_eq!(land(0, (90.0, 60.0)), first());
        assert_eq!(
            land(0, (115.0, 60.0)),
            first(),
            "at the row's start, a chip lands first even past a narrower chip's middle"
        );
        assert_eq!(
            land(0, (155.0, 60.0)),
            landed(1, 1, &[(2, 76.0)], (146.0, 48.0))
        );
        assert_eq!(land(0, (250.0, 60.0)), last());
        assert_eq!(
            land(0, (250.0, 81.0)),
            last(),
            "the gap belongs to the lane above"
        );
        assert_eq!(
            land(0, (250.0, 100.0)),
            landed(2, 0, &[], (80.0, 90.0)),
            "an empty lane starts its row"
        );
        assert_eq!(
            land(1, (200.0, 60.0)),
            landed(1, 1, &[(2, -66.0)], (146.0, 48.0)),
            "the chips it passed close the gap it left"
        );
        assert_eq!(
            land(2, (90.0, 60.0)),
            landed(1, 0, &[(1, 66.0)], (80.0, 48.0))
        );
    }

    #[test]
    fn a_chip_its_row_has_no_room_for_moves_to_the_next_line() {
        assert_eq!(
            land_in(140.0, 0, (90.0, 60.0)),
            Some(Landed {
                lane: 1,
                index: 0,
                shifts: vec![(1, (76.0, 0.0)), (2, (-66.0, 30.0))],
                at: (80.0, 48.0),
                lines: 2,
            })
        );
        assert_eq!(
            land_in(140.0, 0, (115.0, 80.0)),
            Some(Landed {
                lane: 1,
                index: 2,
                shifts: vec![],
                at: (80.0, 78.0),
                lines: 2,
            }),
            "the lifted chip takes the next line when it is the one that doesn't fit"
        );
    }

    #[test]
    fn a_chip_lands_nowhere_new_over_its_own_place_a_refusing_lane_or_no_lane() {
        assert_eq!(land(0, (250.0, 10.0)), None);
        assert_eq!(land(1, (90.0, 60.0)), None);
        assert_eq!(land(2, (250.0, 10.0)), None);
        assert_eq!(land(0, (250.0, 140.0)), None);
        assert_eq!(land(0, (320.0, 60.0)), None);
    }
}
