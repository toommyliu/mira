#![expect(
    clippy::disallowed_methods,
    reason = "motion is the one owner of gpui animations and decides what Reduce Motion skips"
)]

use std::time::{Duration, Instant};

use gpui::{
    Animation, AnimationElement, AnimationExt as _, AnyElement, App, Canvas, ElementId,
    IntoElement, Styled, Svg, Transformation, Window, canvas, percentage, px,
};

pub const ARRIVE: Duration = Duration::from_millis(100);
pub const LEAVE: Duration = Duration::from_millis(100);
pub const TRAVEL: Duration = Duration::from_millis(150);
pub const GLIDE: Duration = Duration::from_millis(400);
pub const SETTLE: Duration = Duration::from_millis(200);
pub const MORPH: Duration = Duration::from_millis(250);
pub const PATIENCE: Duration = Duration::from_millis(300);
pub const FOLLOW: Duration = Duration::from_millis(100);
const SPIN: Duration = Duration::from_millis(1000);
const FOLLOW_REST: f32 = 0.001;
const ARRIVE_DISTANCE: f32 = 8.0;
const SETTLE_DISTANCE: f32 = 4.0;

pub fn ease_out(t: f32) -> f32 {
    1.0 - (1.0 - t).powi(3)
}

pub fn ease_out_quint(t: f32) -> f32 {
    1.0 - (1.0 - t).powi(5)
}

pub fn ease(t: f32) -> f32 {
    match t {
        t if t <= 0.0 => 0.0,
        t if t >= 1.0 => 1.0,
        t => cubic_bezier((0.25, 0.1), (0.25, 1.0), t),
    }
}

fn ease_in_out(t: f32) -> f32 {
    cubic_bezier((0.4, 0.0), (0.2, 1.0), t)
}

fn cubic_bezier(p1: (f32, f32), p2: (f32, f32), x: f32) -> f32 {
    let curve = |a: f32, b: f32, t: f32| {
        let u = 1.0 - t;
        3.0 * u * u * t * a + 3.0 * u * t * t * b + t * t * t
    };
    let (mut low, mut high) = (0.0, 1.0);
    for _ in 0..24 {
        let mid = (low + high) / 2.0;
        if curve(p1.0, p2.0, mid) < x {
            low = mid;
        } else {
            high = mid;
        }
    }
    curve(p1.1, p2.1, (low + high) / 2.0)
}

#[derive(Clone, Copy)]
pub enum From {
    Left,
    Right,
    Above,
    Below,
}

pub(crate) fn anchored_frame<E: Styled>(element: E, from: From, progress: f32) -> E {
    let shift = px((1.0 - progress) * ARRIVE_DISTANCE);
    let element = element.relative().opacity(progress);
    match from {
        From::Left => element.left(-shift),
        From::Right => element.left(shift),
        From::Above => element.top(-shift),
        From::Below => element.top(shift),
    }
}

pub fn from_above<E: Styled>(element: E, progress: f32) -> E {
    element
        .relative()
        .top(px((progress - 1.0) * SETTLE_DISTANCE))
        .opacity(progress)
}

pub fn from_below<E: Styled>(element: E, progress: f32) -> E {
    element
        .relative()
        .top(px((1.0 - progress) * SETTLE_DISTANCE))
        .opacity(progress)
}

pub fn fade<E: IntoElement + Styled + 'static>(
    id: impl Into<ElementId>,
    element: E,
) -> AnimationElement<E> {
    element.with_animation(
        id,
        Animation::new(ARRIVE).with_easing(ease_out),
        |element, t| element.opacity(t),
    )
}

pub fn spin(id: impl Into<ElementId>, element: Svg, cx: &App) -> AnyElement {
    if cx.reduce_motion() {
        return element.into_any_element();
    }
    element
        .with_animation(id, Animation::new(SPIN).repeat(), |svg, t| {
            svg.with_transformation(Transformation::rotate(percentage(t)))
        })
        .into_any_element()
}

pub fn leaving(since: Instant, window: &mut Window, cx: &App) -> Option<f32> {
    if cx.reduce_motion() {
        return None;
    }
    let t = (cx.background_executor().now() - since).as_secs_f32() / LEAVE.as_secs_f32();
    if t >= 1.0 {
        return None;
    }
    window.request_animation_frame();
    Some(1.0 - ease_out(t))
}

pub fn settling(since: Instant, window: &mut Window, cx: &App) -> f32 {
    if cx.reduce_motion() {
        return 1.0;
    }
    let t = (cx.background_executor().now() - since).as_secs_f32() / SETTLE.as_secs_f32();
    if t >= 1.0 {
        return 1.0;
    }
    window.request_animation_frame();
    ease_out_quint(t)
}

pub trait Blend: Copy + PartialEq + 'static {
    fn blend(self, to: Self, t: f32) -> Self;
}

impl Blend for f32 {
    fn blend(self, to: Self, t: f32) -> Self {
        self + (to - self) * t
    }
}

struct Tween<V> {
    from: V,
    to: V,
    start: Instant,
}

pub fn travel(id: impl Into<ElementId>, target: f32, window: &mut Window, cx: &mut App) -> f32 {
    tween(id, None, target, TRAVEL, ease_in_out, window, cx)
}

pub fn travel_from(
    id: impl Into<ElementId>,
    from: f32,
    target: f32,
    window: &mut Window,
    cx: &mut App,
) -> f32 {
    tween(id, Some(from), target, TRAVEL, ease_in_out, window, cx)
}

pub fn morph<V: Blend>(
    id: impl Into<ElementId>,
    target: V,
    window: &mut Window,
    cx: &mut App,
) -> Option<V> {
    in_between(id, None, target, MORPH, ease_in_out, window, cx)
}

pub fn settle(id: impl Into<ElementId>, target: f32, window: &mut Window, cx: &mut App) -> f32 {
    tween(id, Some(0.0), target, SETTLE, ease_out_quint, window, cx)
}

pub fn glide(
    id: impl Into<ElementId>,
    from: Option<f32>,
    target: f32,
    window: &mut Window,
    cx: &mut App,
) -> f32 {
    tween(id, from, target, GLIDE, ease, window, cx)
}

struct Follow {
    value: f32,
    to: f32,
    at: Instant,
}

pub fn follow_fraction(
    id: impl Into<ElementId>,
    target: f32,
    window: &mut Window,
    cx: &mut App,
) -> f32 {
    if cx.reduce_motion() {
        return target;
    }
    let now = cx.background_executor().now();
    let state = window.use_keyed_state(id, cx, |_, _| Follow {
        value: target,
        to: target,
        at: now,
    });
    state.update(cx, |follow, _| {
        let elapsed = now.saturating_duration_since(follow.at).as_secs_f32();
        follow.value =
            follow.to + (follow.value - follow.to) * (-elapsed / FOLLOW.as_secs_f32()).exp();
        if (follow.value - follow.to).abs() < FOLLOW_REST {
            follow.value = follow.to;
        }
        follow.to = target;
        follow.at = now;
        follow.value
    })
}

pub fn frame_if_visible() -> Canvas<()> {
    canvas(
        |bounds, window, _| {
            if window.content_mask().bounds.intersects(&bounds) {
                window.request_animation_frame();
            }
        },
        |_, _, _, _| {},
    )
}

fn tween(
    id: impl Into<ElementId>,
    from: Option<f32>,
    target: f32,
    duration: Duration,
    ease: fn(f32) -> f32,
    window: &mut Window,
    cx: &mut App,
) -> f32 {
    let Some(value) = in_between(id, from, target, duration, ease, window, cx) else {
        return target;
    };
    window.request_animation_frame();
    value
}

fn in_between<V: Blend>(
    id: impl Into<ElementId>,
    from: Option<V>,
    target: V,
    duration: Duration,
    ease: fn(f32) -> f32,
    window: &mut Window,
    cx: &mut App,
) -> Option<V> {
    if cx.reduce_motion() {
        return None;
    }
    let now = cx.background_executor().now();
    let state = window.use_keyed_state(id, cx, |_, _| Tween {
        from: from.unwrap_or(target),
        to: target,
        start: if from.is_some() { now } else { now - duration },
    });
    state.update(cx, |tween, _| {
        let value = |tween: &Tween<V>| {
            let p = now.duration_since(tween.start).as_secs_f32() / duration.as_secs_f32();
            (p < 1.0).then(|| tween.from.blend(tween.to, ease(p)))
        };
        if tween.to != target {
            tween.from = value(tween).unwrap_or(tween.to);
            tween.to = target;
            tween.start = now;
        }
        value(tween)
    })
}

#[cfg(test)]
mod tests {
    use super::ease;

    #[test]
    fn ease_matches_the_css_curve() {
        assert_eq!(ease(0.0), 0.0);
        assert_eq!(ease(1.0), 1.0);
        assert!((ease(0.5) - 0.8024).abs() < 1e-3);
        assert!((ease(0.25) - 0.4085).abs() < 1e-3);
    }
}
