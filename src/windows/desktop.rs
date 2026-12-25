use gpui::{App, Bounds, Pixels, Point, Window, point, px, size};
use objc2::{MainThreadMarker, rc::Retained};
use objc2_app_kit::{NSScreen, NSWindow};
use objc2_foundation::NSPoint;

use super::native;

struct Placed {
    window: Retained<NSWindow>,
    primary_height: f64,
    mtm: MainThreadMarker,
}

impl Placed {
    fn of(window: &Window) -> Option<Self> {
        let mtm = MainThreadMarker::new()?;
        let window = native::view_of(window).ok()?.window()?;
        let primary = NSScreen::screens(mtm).firstObject()?;
        Some(Self {
            window,
            primary_height: primary.frame().size.height,
            mtm,
        })
    }

    fn flip(&self, at: Point<Pixels>) -> NSPoint {
        NSPoint::new(
            f64::from(f32::from(at.x)),
            self.primary_height - f64::from(f32::from(at.y)),
        )
    }
}

pub(super) fn frame(window: &Window) -> Bounds<Pixels> {
    let Some(placed) = Placed::of(window) else {
        return window.bounds();
    };
    let frame = placed.window.frame();
    let top = placed.primary_height - frame.origin.y - frame.size.height;
    Bounds::new(
        point(px(frame.origin.x as f32), px(top as f32)),
        size(px(frame.size.width as f32), px(frame.size.height as f32)),
    )
}

pub(super) fn is_uncovered_at(window: &Window, at: Point<Pixels>) -> bool {
    let Some(placed) = Placed::of(window) else {
        return frame(window).contains(&at);
    };
    let hit =
        NSWindow::windowNumberAtPoint_belowWindowWithWindowNumber(placed.flip(at), 0, placed.mtm);
    hit == placed.window.windowNumber()
}

// AppKit reports a move before the call that made it returns, and GPUI's
// handler borrows the App. These functions wait until the App is free.
fn arrange(window: &Window, cx: &App, change: impl FnOnce(Placed) + 'static) {
    if let Some(placed) = Placed::of(window) {
        cx.spawn(async move |_| change(placed)).detach();
    }
}

pub(super) fn place(window: &Window, corner: Point<Pixels>, cx: &App) {
    arrange(window, cx, move |placed| {
        placed.window.setFrameTopLeftPoint(placed.flip(corner));
    });
}

pub(super) fn float_at(window: &Window, corner: Point<Pixels>, cx: &App) {
    arrange(window, cx, move |placed| {
        placed.window.setIgnoresMouseEvents(true);
        placed.window.setHasShadow(false);
        placed.window.setFrameTopLeftPoint(placed.flip(corner));
        placed.window.orderFrontRegardless();
    });
}
