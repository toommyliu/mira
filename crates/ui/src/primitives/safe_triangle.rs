use std::{
    cell::Cell,
    rc::{Rc, Weak},
    time::{Duration, Instant},
};

use gpui::{
    Along as _, App, Axis, Bounds, DispatchPhase, ElementId, Global, IntoElement, MouseExitEvent,
    MouseMoveEvent, Pixels, Point, Styled as _, Task, Window, WindowId, canvas, px,
};

const SLOP: Pixels = px(4.0);
const REST: Duration = Duration::from_millis(300);

type Action = Rc<dyn Fn(&mut Window, &mut App)>;

// GPUI sends hover changes to the old and new triggers separately, in either order.
struct Crossing {
    window: WindowId,
    aim: Weak<SafeTriangle>,
}

impl Global for Crossing {}

#[derive(Default)]
pub(super) struct SafeTriangle {
    origin: Cell<Option<Point<Pixels>>>,
    progress: Cell<Pixels>,
    pending: Cell<Option<Action>>,
    enter: Cell<Option<Action>>,
    timer: Cell<Option<Task<()>>>,
    deadline: Cell<Option<Instant>>,
}

impl SafeTriangle {
    pub fn for_panel(id: &ElementId, window: &mut Window, cx: &mut App) -> Rc<Self> {
        window
            .use_keyed_state((id.clone(), "safe-triangle"), cx, |_, _| {
                Rc::<Self>::default()
            })
            .read(cx)
            .clone()
    }

    pub fn active(window: &Window, cx: &App) -> Option<Rc<Self>> {
        let crossing = cx.try_global::<Crossing>()?;
        if crossing.window != window.window_handle().window_id() {
            return None;
        }
        crossing.aim.upgrade().filter(|aim| aim.crossing())
    }

    pub fn on_enter(&self, action: impl Fn(&mut Window, &mut App) + 'static) {
        self.enter.set(Some(Rc::new(action)));
    }

    pub fn start(&self, at: Point<Pixels>) {
        self.reset();
        self.origin.set(Some(at));
    }

    pub fn reset(&self) {
        self.origin.set(None);
        self.progress.set(Pixels::ZERO);
        self.pending.take();
        self.enter.take();
        self.deadline.set(None);
        self.timer.take();
    }

    fn finish(&self, action: Option<Action>, window: &mut Window, cx: &mut App) {
        let enter = self.enter.take();
        self.reset();
        if let Some(action) = action {
            action(window, cx);
        }
        if let Some(enter) = enter {
            enter(window, cx);
        }
    }

    pub fn select(
        self: &Rc<Self>,
        window: &mut Window,
        cx: &mut App,
        action: impl Fn(&mut Window, &mut App) + 'static,
    ) {
        if self.crossing() {
            self.on_rest(window, cx, Rc::new(action));
        } else {
            action(window, cx);
        }
    }

    fn crossing(&self) -> bool {
        self.progress.get() > Pixels::ZERO
    }

    // Keep the apex on the trigger. Rebuilding it from every mouse sample makes a
    // single vertical pixel in an otherwise diagonal path switch the hovered row.
    fn advance(&self, at: Point<Pixels>, panel: Bounds<Pixels>, axis: Axis) -> bool {
        let Some(from) = self.origin.get() else {
            return false;
        };
        let start = from.along(axis);
        let edge = start.clamp(panel.origin.along(axis), panel.bottom_right().along(axis));
        if start == edge {
            return false;
        }
        let travel = at.along(axis) - start;
        let fraction = travel / (edge - start);
        let progress = travel.abs();
        if fraction <= 0.0 || fraction > 1.0 || progress + SLOP < self.progress.get() {
            return false;
        }
        let cross = axis.invert();
        let at_edge = |end: Point<Pixels>| {
            from.along(cross) + (end.along(cross) - from.along(cross)) * fraction
        };
        let offset = at.along(cross);
        if offset < at_edge(panel.origin) - SLOP || offset > at_edge(panel.bottom_right()) + SLOP {
            return false;
        }
        self.progress.set(progress.max(self.progress.get()));
        true
    }

    pub fn watch(self: &Rc<Self>, axis: Axis) -> impl IntoElement + use<> {
        self.probe(axis, None)
    }

    pub fn hover<F: Fn(&mut Window, &mut App) + 'static>(
        self: &Rc<Self>,
        trigger: Bounds<Pixels>,
        axis: Axis,
        leave: F,
    ) -> impl IntoElement + use<F> {
        self.probe(axis, Some((trigger, Rc::new(leave))))
    }

    fn probe(
        self: &Rc<Self>,
        axis: Axis,
        hover: Option<(Bounds<Pixels>, Action)>,
    ) -> impl IntoElement + use<> {
        let aim = self.clone();
        canvas(
            |_, _, _| {},
            move |panel, _, window, _| {
                let trigger = hover.as_ref().map(|(bounds, _)| *bounds);
                let on_trigger = move |at| trigger.is_some_and(|trigger| trigger.contains(&at));
                if on_trigger(window.mouse_position()) && !window.last_input_was_keyboard() {
                    aim.start(window.mouse_position());
                }
                let exit = aim.clone();
                let leave = hover.as_ref().map(|(_, leave)| leave.clone());
                window.on_mouse_event(move |_: &MouseExitEvent, phase, window, cx| {
                    if phase == DispatchPhase::Capture {
                        exit.reset();
                        if let Some(leave) = &leave {
                            leave(window, cx);
                        }
                    }
                });
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                    if phase != DispatchPhase::Capture {
                        return;
                    }
                    let at = event.position;
                    if panel.contains(&at) {
                        aim.reset();
                    } else if on_trigger(at) {
                        aim.start(at);
                    } else if aim.advance(at, panel, axis) {
                        // A sibling may register a new action during the bubble phase.
                        aim.pending.take();
                        if let Some((_, leave)) = &hover {
                            if aim.deadline.get().is_none() {
                                cx.set_global(Crossing {
                                    window: window.window_handle().window_id(),
                                    aim: Rc::downgrade(&aim),
                                });
                            }
                            aim.on_rest(window, cx, leave.clone());
                        }
                    } else if let Some((_, leave)) = &hover {
                        aim.finish(Some(leave.clone()), window, cx);
                    } else {
                        aim.reset();
                    }
                });
            },
        )
        .absolute()
        .inset_0()
    }

    fn on_rest(self: &Rc<Self>, window: &mut Window, cx: &mut App, action: Action) {
        self.pending.set(Some(action));
        if self
            .deadline
            .replace(Some(cx.background_executor().now() + REST))
            .is_some()
        {
            return;
        }
        let aim = Rc::downgrade(self);
        self.timer.set(Some(window.spawn(cx, async move |cx| {
            let mut delay = REST;
            loop {
                cx.background_executor().timer(delay).await;
                let Some(aim) = aim.upgrade() else { return };
                if let Some(left) = aim
                    .deadline
                    .get()
                    .and_then(|end| end.checked_duration_since(cx.background_executor().now()))
                    .filter(|left| !left.is_zero())
                {
                    delay = left;
                    continue;
                }
                let _ = cx.update(|window, cx| {
                    if window.last_input_was_keyboard() {
                        aim.reset();
                    } else {
                        aim.finish(aim.pending.take(), window, cx);
                    }
                });
                return;
            }
        })));
    }
}
