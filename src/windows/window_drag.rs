use std::{cell::Cell, ptr::NonNull};

use block2::RcBlock;
use gpui::Window;
use objc2::{MainThreadMarker, available, rc::Retained, runtime::AnyObject};
use objc2_app_kit::{
    NSApplication, NSEvent, NSEventMask, NSEventType, NSScreen, NSWindow,
    NSWindowDidResignKeyNotification, NSWindowWillCloseNotification,
    NSWindowWillEnterFullScreenNotification, NSWindowWillMoveNotification,
};
use objc2_core_graphics::{CGEvent, CGRectGetMaxY};
use objc2_foundation::{NSNotificationCenter, NSPoint, NSPointInRect, NSRect};

use super::native::Callback;

pub(super) fn start(window: &Window) {
    // On macOS 27.2 WindowServer can decline a title bar drag. Watch the press
    // until AppKit announces a native move or sends us the drag events instead.
    if available!(macos = 27.2) && !window.is_simple_fullscreen() && !window.is_fullscreen() {
        ACTIVE.set(Monitor::for_current_press());
    }
    #[cfg(not(test))]
    window.start_window_move();
    #[cfg(test)]
    STARTED.set(true);
}

#[cfg(test)]
thread_local! {
    static STARTED: Cell<bool> = const { Cell::new(false) };
}

#[cfg(test)]
pub(super) fn starts_at(
    position: gpui::Point<gpui::Pixels>,
    cx: &mut gpui::VisualTestContext,
) -> bool {
    STARTED.set(false);
    cx.simulate_mouse_down(position, gpui::MouseButton::Left, Default::default());
    let started = STARTED.get();
    cx.simulate_mouse_up(
        Default::default(),
        gpui::MouseButton::Left,
        Default::default(),
    );
    started
}

// AppKit may omit mouse-up once it takes over a drag. There is only one
// left-button press to track, even when several Mira windows are open.
thread_local! {
    static ACTIVE: Cell<Option<Monitor>> = const { Cell::new(None) };
}

struct Monitor {
    events: Retained<AnyObject>,
    observer: Retained<Callback>,
}

impl Drop for Monitor {
    fn drop(&mut self) {
        unsafe {
            NSEvent::removeMonitor(&self.events);
            NSNotificationCenter::defaultCenter().removeObserver(&self.observer);
        }
    }
}

impl Monitor {
    fn for_current_press() -> Option<Self> {
        let mtm = MainThreadMarker::new()?;
        let press = NSApplication::sharedApplication(mtm).currentEvent()?;
        Self::watch(&press, mtm)
    }

    fn watch(press: &NSEvent, mtm: MainThreadMarker) -> Option<Self> {
        let window = press.window(mtm)?;
        if press.r#type() != NSEventType::LeftMouseDown || !window.isMovable() {
            return None;
        }
        let number = window.windowNumber();
        let drag = Drag::new(location(press)?, window.frame());
        let handler = RcBlock::new(move |ptr: NonNull<NSEvent>| {
            // AppKit lends us the event for this call. Consume only drag motion
            // so GPUI still sees the release and clears its pressed state.
            let event = unsafe { ptr.as_ref() };
            if event.windowNumber() == number && drag.handle(event, mtm) {
                return std::ptr::null_mut();
            }
            ACTIVE.take();
            ptr.as_ptr()
        });
        let mask = NSEventMask::LeftMouseDragged
            | NSEventMask::LeftMouseUp
            | NSEventMask::LeftMouseDown
            | NSEventMask::MouseMoved;
        let events =
            unsafe { NSEvent::addLocalMonitorForEventsMatchingMask_handler(mask, &handler) }?;
        let observer = Callback::new(|_| {
            ACTIVE.take();
        });
        let center = NSNotificationCenter::defaultCenter();
        unsafe {
            for name in [
                NSWindowWillMoveNotification,
                NSWindowWillCloseNotification,
                NSWindowDidResignKeyNotification,
                NSWindowWillEnterFullScreenNotification,
            ] {
                center.addObserver_selector_name_object(
                    &observer,
                    objc2::sel!(call:),
                    Some(name),
                    Some(&window),
                );
            }
        }
        Some(Self { events, observer })
    }
}

fn location(event: &NSEvent) -> Option<NSPoint> {
    // A queued event may predate the last frame change. Its CGEvent still
    // has the original screen position even if the pointer has moved on.
    Some(CGEvent::unflipped_location(Some(&*event.CGEvent()?)))
}

struct Drag {
    press: NSPoint,
    frame: NSRect,
    moving: Cell<bool>,
}

#[derive(Debug, PartialEq)]
enum Step {
    Cancel,
    Wait,
    Move(NSRect),
}

impl Drag {
    fn new(press: NSPoint, frame: NSRect) -> Self {
        Self {
            press,
            frame,
            moving: Cell::new(false),
        }
    }

    fn handle(&self, event: &NSEvent, mtm: MainThreadMarker) -> bool {
        let kind = event.r#type();
        if !matches!(
            kind,
            NSEventType::LeftMouseDragged | NSEventType::LeftMouseUp
        ) {
            return false;
        }
        let (Some(window), Some(pointer)) = (event.window(mtm), location(event)) else {
            return false;
        };
        match self.step(pointer, window.frame()) {
            Step::Cancel => return false,
            Step::Wait => (),
            Step::Move(frame) => move_window(&window, frame, pointer, mtm),
        }
        kind == NSEventType::LeftMouseDragged
    }

    fn step(&self, pointer: NSPoint, current: NSRect) -> Step {
        const DRAG_THRESHOLD: f64 = 3.0;
        let dx = pointer.x - self.press.x;
        let dy = pointer.y - self.press.y;
        if !self.moving.get() {
            if current != self.frame {
                return Step::Cancel;
            }
            if dx.hypot(dy) <= DRAG_THRESHOLD {
                return Step::Wait;
            }
            self.moving.set(true);
        }
        let origin = NSPoint::new(self.frame.origin.x + dx, self.frame.origin.y + dy);
        Step::Move(NSRect::new(origin, current.size))
    }
}

fn move_window(window: &NSWindow, frame: NSRect, pointer: NSPoint, mtm: MainThreadMarker) {
    let screen = NSScreen::screens(mtm)
        .into_iter()
        .find(|screen| NSPointInRect(pointer, screen.frame()));
    let frame = window.constrainFrameRect_toScreen(frame, screen.as_deref());
    // AppKit can shorten the proposed frame on a smaller display. Keep its
    // top edge so the title bar stays reachable without resizing the window.
    window.setFrameTopLeftPoint(NSPoint::new(frame.origin.x, CGRectGetMaxY(frame)));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(x: f64, y: f64) -> NSRect {
        NSRect::new(
            NSPoint::new(x, y),
            objc2_foundation::NSSize::new(900.0, 600.0),
        )
    }

    #[test]
    fn a_click_stays_put_but_a_drag_can_return_inside_the_threshold() {
        let start = frame(100.0, 50.0);
        let drag = Drag::new(NSPoint::new(400.0, 300.0), start);
        assert_eq!(drag.step(NSPoint::new(402.0, 302.0), start), Step::Wait);
        let moved = frame(-50.0, 270.0);
        assert_eq!(
            drag.step(NSPoint::new(250.0, 520.0), start),
            Step::Move(moved)
        );
        assert_eq!(
            drag.step(NSPoint::new(401.0, 299.0), moved),
            Step::Move(frame(101.0, 49.0))
        );
    }

    #[test]
    fn a_late_release_leaves_a_native_move_alone() {
        let drag = Drag::new(NSPoint::new(400.0, 300.0), frame(100.0, 50.0));
        assert_eq!(
            drag.step(NSPoint::new(450.0, 400.0), frame(150.0, 135.0)),
            Step::Cancel
        );
    }
}
