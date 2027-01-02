use std::{ops::Range, rc::Rc, time::Instant};

use gpui::{
    AnyElement, App, ClickEvent, InteractiveElement as _, IntoElement, ParentElement as _, Pixels,
    RenderOnce, ScrollHandle, Styled as _, Window, canvas, div, linear_color_stop, linear_gradient,
    point, prelude::FluentBuilder as _, px,
};
use mira_ui::{
    ActiveTheme as _, StyledExt as _, motion,
    primitives::{
        Button, Icon,
        button::{Size, Variant},
        icon,
    },
};

use super::tab_row::Tally;

const PILL_HEIGHT: Pixels = px(26.0);
const PILL_ROOM: Pixels = px(40.0);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Edge {
    Top,
    Bottom,
}

impl Edge {
    const BOTH: [Self; 2] = [Self::Top, Self::Bottom];

    fn announces(self, tabs: usize) -> String {
        let side = match self {
            Self::Top => "above",
            Self::Bottom => "below",
        };
        match tabs {
            1 => format!("1 tab {side} needs you"),
            _ => format!("{tabs} tabs {side} need you"),
        }
    }

    fn past(self, rows: &[(usize, Pixels)], view: &Range<Pixels>) -> Option<Past> {
        let hidden = |room: Pixels| {
            rows.iter().filter(move |(_, middle)| match self {
                Self::Top => *middle < view.start + room,
                Self::Bottom => *middle > view.end - room,
            })
        };
        hidden(Pixels::ZERO).next()?;
        let mut covered = hidden(PILL_ROOM);
        let count = covered.clone().count();
        let nearest = match self {
            Self::Top => covered.next_back(),
            Self::Bottom => covered.next(),
        };
        nearest.map(|&(nearest, _)| Past { count, nearest })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Past {
    count: usize,
    nearest: usize,
}

fn measure(scroll: &ScrollHandle, needy: &[usize]) -> [Option<Past>; 2] {
    if needy.is_empty() {
        return [None; 2];
    }
    let bounds = scroll.bounds();
    let start = bounds.top() - scroll.offset().y;
    let view = start..start + bounds.size.height;
    let rows: Vec<(usize, Pixels)> = needy
        .iter()
        .filter_map(|&index| Some((index, scroll.bounds_for_item(index)?.center().y)))
        .collect();
    Edge::BOTH.map(|edge| edge.past(&rows, &view))
}

struct Jump {
    from: Pixels,
    to: Pixels,
    last: Pixels,
    started: Instant,
}

impl Jump {
    fn to(index: usize, scroll: &ScrollHandle, started: Instant) -> Option<Self> {
        let view = scroll.bounds();
        let from = scroll.offset().y;
        let middle = scroll.bounds_for_item(index)?.center().y - view.top();
        let to = (view.size.height / 2.0 - middle).clamp(-scroll.max_offset().y, Pixels::ZERO);
        Some(Self {
            from,
            to,
            last: from,
            started,
        })
    }
}

#[derive(Default)]
struct State {
    counts: [usize; 2],
    jump: Option<Jump>,
}

impl State {
    fn step(&mut self, scroll: &ScrollHandle, window: &mut Window, cx: &App) {
        let Some(jump) = &mut self.jump else {
            return;
        };
        let offset = scroll.offset();
        if (offset.y - jump.last).abs() > px(1.0) {
            self.jump = None;
            return;
        }
        let progress = motion::settling(jump.started, window, cx);
        jump.last = (jump.from + (jump.to - jump.from) * progress).round();
        scroll.set_offset(point(offset.x, jump.last));
        if progress >= 1.0 {
            self.jump = None;
        }
    }
}

type ClickHandler = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

#[derive(IntoElement)]
pub(super) struct EdgePills {
    list: AnyElement,
    scroll: ScrollHandle,
    needy: Rc<[usize]>,
    on_jump: ClickHandler,
}

impl EdgePills {
    pub(super) fn over(
        list: impl IntoElement,
        scroll: &ScrollHandle,
        needy: Rc<[usize]>,
        on_jump: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        Self {
            list: list.into_any_element(),
            scroll: scroll.clone(),
            needy,
            on_jump: Rc::new(on_jump),
        }
    }
}

impl RenderOnce for EdgePills {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let Self {
            list,
            scroll,
            needy,
            on_jump,
        } = self;
        let state = window.use_keyed_state("edge-pills", cx, |_, _| State::default());
        state.update(cx, |state, cx| state.step(&scroll, window, cx));
        let found = measure(&scroll, &needy);
        let counts = state.update(cx, |state, _| {
            for (count, past) in state.counts.iter_mut().zip(&found) {
                *count = past.map_or(*count, |past| past.count);
            }
            state.counts
        });
        let edges = Edge::BOTH.map(|edge| {
            let past = found[edge as usize];
            let shown = motion::travel(
                ("edge-pill", edge as usize),
                if past.is_some() { 1.0 } else { 0.0 },
                window,
                cx,
            );
            (shown > 0.0).then(|| {
                let theme = cx.theme();
                let frame = theme.frame;
                let clear = frame.opacity(0.0);
                let (glyph, id) = match edge {
                    Edge::Top => (Icon::ChevronUp, "need-you-above"),
                    Edge::Bottom => (Icon::ChevronDown, "need-you-below"),
                };
                let fade = div().absolute().left_0().right_0().map(|fade| match edge {
                    Edge::Top => fade.top_0().h(px(38.0)).bg(linear_gradient(
                        180.0,
                        linear_color_stop(frame, 0.55),
                        linear_color_stop(clear, 1.0),
                    )),
                    Edge::Bottom => fade.bottom_0().h(px(44.0)).bg(linear_gradient(
                        180.0,
                        linear_color_stop(clear, 0.0),
                        linear_color_stop(frame, 0.45),
                    )),
                });
                let tally = Tally::NeedYou(counts[edge as usize]);
                let (scroll, state, on_jump) = (scroll.clone(), state.clone(), on_jump.clone());
                let pill = div()
                    .relative()
                    .rounded_full()
                    .bg(theme.popover)
                    .shadow(theme.popup_shadow())
                    .block_mouse_except_scroll()
                    .debug_selector(move || id.into())
                    .child(
                        Button::new(id, edge.announces(counts[edge as usize]))
                            .child(tally.says())
                            .variant(Variant::Ghost)
                            .size(Size::Small)
                            .h(PILL_HEIGHT)
                            .px(theme.space(2.5))
                            .rounded(PILL_HEIGHT / 2.0)
                            .text_caption(theme.typography)
                            .start_slot(div().pr(theme.space(0.5)).child(tally.dot(theme)))
                            .end_slot(icon(glyph, theme.muted_foreground).size(px(12.0)))
                            .on_click(move |event, window, cx| {
                                if let Some(past) = past {
                                    let now = cx.background_executor().now();
                                    state.update(cx, |state, cx| {
                                        state.jump = Jump::to(past.nearest, &scroll, now);
                                        cx.notify();
                                    });
                                }
                                on_jump(event, window, cx);
                            }),
                    )
                    .child(theme.surface_ring(PILL_HEIGHT / 2.0));
                div().absolute().inset_0().opacity(shown).child(fade).child(
                    div()
                        .absolute()
                        .left_0()
                        .right_0()
                        .flex()
                        .justify_center()
                        .map(|row| match edge {
                            Edge::Top => row.top(px(6.0)),
                            Edge::Bottom => row.bottom(px(10.0)),
                        })
                        .child(pill),
                )
            })
        });
        div()
            .relative()
            .flex()
            .flex_col()
            .min_h_0()
            .child(list)
            .children(edges.into_iter().flatten())
            .child(
                canvas(
                    move |_, window, _| {
                        if measure(&scroll, &needy) != found {
                            window.request_animation_frame();
                        }
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0(),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pill_counts_the_rows_it_would_leave_hidden_and_names_the_nearest() {
        let rows: Vec<(usize, Pixels)> = [1, 4, 8, 9]
            .map(|index| (index, px(index as f32 * 50.0 + 25.0)))
            .into();
        let at = |top: f32| {
            let view = px(top)..px(top + 300.0);
            Edge::BOTH.map(|edge| {
                edge.past(&rows, &view)
                    .map(|past| (past.count, past.nearest))
            })
        };
        assert_eq!(at(0.0), [None, Some((2, 8))]);
        assert_eq!(
            at(74.0),
            [None, Some((2, 8))],
            "row 1 still shows its middle"
        );
        assert_eq!(at(76.0), [Some((1, 1)), Some((2, 8))]);
        assert_eq!(
            at(190.0),
            [Some((2, 4)), None],
            "row 4 sits under the pill row 1 brings in"
        );
        assert_eq!(at(1000.0), [Some((4, 9)), None]);
    }
}
