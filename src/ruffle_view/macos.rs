use std::time::{Duration, Instant};

use crate::ruffle::Surface;
use gpui::{Bounds, Pixels, Window};
use objc2::{
    AnyThread, DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send,
    rc::Retained,
    runtime::{AnyObject, NSObject},
    sel,
};
use objc2_app_kit::{
    NSColor, NSView, NSWindow, NSWindowDidChangeOcclusionStateNotification, NSWindowOcclusionState,
    NSWindowOrderingMode,
};
use objc2_foundation::{
    NSNotificationCenter, NSPoint, NSRect, NSRunLoop, NSRunLoopCommonModes, NSSize,
};
use objc2_quartz_core::{
    CACurrentMediaTime, CADisplayLink, CAFrameRateRange, CALayer, CAMetalLayer, CATransaction,
};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("the window has no AppKit view")]
    NoAppKitView,
    #[error("GPUI's view isn't in a window's content view")]
    NoContentView,
}

pub(super) struct NativeView {
    view: Retained<NSView>,
    input_view: Retained<NSView>,
    host: Retained<CALayer>,
    displayed: Option<Surface>,
    frame: Option<NSRect>,
    frame_clock: Option<Retained<CADisplayLink>>,
    occlusion_observer: Option<Retained<Callback>>,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[name = "MiraCallback"]
    #[ivars = Box<dyn Fn(&AnyObject)>]
    struct Callback;

    impl Callback {
        #[unsafe(method(call:))]
        fn call(&self, sender: &AnyObject) {
            (self.ivars())(sender);
        }
    }
);

impl Callback {
    fn new(callback: impl Fn(&AnyObject) + 'static) -> Retained<Callback> {
        unsafe { msg_send![super(Callback::alloc().set_ivars(Box::new(callback))), init] }
    }
}

fn is_visible(window: &NSWindow) -> bool {
    window
        .occlusionState()
        .contains(NSWindowOcclusionState::Visible)
}

fn gpui_metal_layer(window: &Window) -> Option<Retained<CAMetalLayer>> {
    let RawWindowHandle::AppKit(handle) = HasWindowHandle::window_handle(window).ok()?.as_raw()
    else {
        return None;
    };
    unsafe { handle.ns_view.cast::<NSView>().as_ref() }
        .layer()?
        .downcast()
        .ok()
}

pub(super) fn present_next_frame_with_players(window: &Window) {
    if let Some(layer) = gpui_metal_layer(window) {
        layer.setNeedsDisplay();
    }
}

// GPUI's displayLayer: draws in the current transaction. A display-link callback can arrive first.
pub(super) fn presents_with_players(window: &Window) -> bool {
    if let Some(layer) = gpui_metal_layer(window)
        && !layer.presentsWithTransaction()
    {
        layer.setNeedsDisplay();
        window.request_animation_frame();
        return false;
    }
    true
}

pub(super) fn apply_layout(update: impl FnOnce()) {
    struct Transaction;
    impl Drop for Transaction {
        fn drop(&mut self) {
            // SAFETY: The transaction and recursive lock both belong to this thread.
            unsafe { CATransaction::unlock() };
            CATransaction::commit();
        }
    }
    CATransaction::begin();
    CATransaction::setDisableActions(true);
    // SAFETY: Keep other threads' commits from seeing a partially updated grid.
    unsafe { CATransaction::lock() };
    let _transaction = Transaction;
    update()
}

impl NativeView {
    pub(super) fn attach(window: &Window) -> Result<NativeView, Error> {
        let handle = HasWindowHandle::window_handle(window).map_err(|_| Error::NoAppKitView)?;
        let RawWindowHandle::AppKit(handle) = handle.as_raw() else {
            return Err(Error::NoAppKitView);
        };
        let gpui_view = unsafe { handle.ns_view.cast::<NSView>().as_ref() };
        let content = unsafe { gpui_view.superview() }.ok_or(Error::NoContentView)?;
        // GPUI's layer is transparent over the players, so any area no player covers shows the window background.
        if let Some(window) = content.window() {
            window.setBackgroundColor(Some(&NSColor::blackColor()));
        }
        let mtm = MainThreadMarker::new().unwrap();
        let host = CALayer::new();
        host.setMasksToBounds(true);
        let view = NSView::initWithFrame(NSView::alloc(mtm), NSRect::ZERO);
        view.setLayer(Some(&host));
        view.setWantsLayer(true);
        view.setHidden(true);
        content.addSubview_positioned_relativeTo(
            &view,
            NSWindowOrderingMode::Below,
            Some(gpui_view),
        );
        let input_view =
            unsafe { Retained::retain(handle.ns_view.cast::<NSView>().as_ptr()) }.unwrap();
        Ok(NativeView {
            view,
            input_view,
            host,
            displayed: None,
            frame: None,
            frame_clock: None,
            occlusion_observer: None,
        })
    }

    pub(super) fn detach(&mut self) {
        if let Some(clock) = self.frame_clock.take() {
            clock.invalidate();
        }
        if let Some(observer) = self.occlusion_observer.take() {
            unsafe { NSNotificationCenter::defaultCenter().removeObserver(&observer) };
        }
        self.view.removeFromSuperview();
    }

    pub(super) fn connect_frames(&mut self, on_frame: impl Fn(Instant) + 'static) {
        let target = Callback::new(move |sender| {
            if let Some(clock) = sender.downcast_ref::<CADisplayLink>() {
                let ahead = clock.targetTimestamp() - CACurrentMediaTime();
                on_frame(Instant::now() + Duration::from_secs_f64(ahead.max(0.0)));
            }
        });
        let clock = unsafe {
            self.view
                .displayLinkWithTarget_selector(&target, sel!(call:))
        };
        clock.setPaused(true);
        clock.setPreferredFrameRateRange(CAFrameRateRange {
            minimum: 60.0,
            maximum: 72.0,
            preferred: 72.0,
        });
        unsafe {
            clock.addToRunLoop_forMode(&NSRunLoop::mainRunLoop(), NSRunLoopCommonModes);
        }
        self.frame_clock = Some(clock);
    }

    pub(super) fn connect_visibility(&mut self, on_change: impl Fn(bool) + 'static) {
        let Some(window) = self.view.window() else {
            return;
        };
        on_change(is_visible(&window));
        let observer = Callback::new({
            let window = window.clone();
            move |_| on_change(is_visible(&window))
        });
        unsafe {
            NSNotificationCenter::defaultCenter().addObserver_selector_name_object(
                &observer,
                sel!(call:),
                Some(NSWindowDidChangeOcclusionStateNotification),
                Some(&window),
            );
        }
        self.occlusion_observer = Some(observer);
    }

    pub(super) fn set_frame_clock(&self, enabled: bool) {
        if let Some(clock) = &self.frame_clock {
            clock.setPaused(!enabled);
        }
    }

    pub(super) fn in_live_resize(&self) -> bool {
        self.input_view.inLiveResize()
    }

    pub(super) fn player_view(&self) -> Retained<NSView> {
        self.view.clone()
    }

    pub(super) fn menu_views(&self) -> (Retained<NSView>, Retained<NSView>) {
        (self.view.clone(), self.input_view.clone())
    }

    fn resolved_frame(&self, bounds: Bounds<Pixels>) -> NSRect {
        let width = f64::from(f32::from(bounds.size.width));
        let height = f64::from(f32::from(bounds.size.height));
        let x = f64::from(f32::from(bounds.origin.x));
        let gpui = self.input_view.frame();
        let y = gpui.origin.y + gpui.size.height - f64::from(f32::from(bounds.origin.y)) - height;
        NSRect::new(
            NSPoint::new(gpui.origin.x + x, y),
            NSSize::new(width, height),
        )
    }

    pub(super) fn displays(&self, surface: &Surface) -> bool {
        self.displayed
            .as_ref()
            .is_some_and(|shown| std::ptr::eq(shown.layer(), surface.layer()))
    }

    pub(super) fn needs_apply(
        &self,
        bounds: Option<Bounds<Pixels>>,
        ready: Option<&Surface>,
    ) -> bool {
        if let Some(bounds) = bounds {
            ready.is_some_and(|surface| !self.displays(surface))
                || self
                    .frame
                    .is_some_and(|frame| frame != self.resolved_frame(bounds))
        } else {
            self.displayed.is_some()
        }
    }

    pub(super) fn apply(&mut self, bounds: Option<Bounds<Pixels>>, ready: Option<&Surface>) {
        let Some(bounds) = bounds else {
            if let Some(previous) = self.displayed.take() {
                self.view.setHidden(true);
                previous.layer().removeFromSuperlayer();
                self.frame = None;
            }
            return;
        };
        if let Some(surface) = ready
            && !self.displays(surface)
        {
            if let Some(previous) = self.displayed.replace(surface.clone()) {
                previous.layer().removeFromSuperlayer();
            }
            self.host.addSublayer(surface.layer());
        }
        let Some(displayed) = &self.displayed else {
            return;
        };
        let frame = self.resolved_frame(bounds);
        self.view.setFrame(frame);
        self.host.setFrame(frame);
        let layer = displayed.layer();
        let size = layer.bounds().size;
        let scale = displayed.viewport.scale();
        let center = |free: f64| (free * scale / 2.).floor() / scale;
        let origin = NSPoint::new(
            center(frame.size.width - size.width),
            center(frame.size.height - size.height),
        );
        layer.setFrame(NSRect::new(origin, size));
        if self.frame.replace(frame).is_none() {
            self.view.setHidden(false);
        }
    }
}

#[cfg(test)]
impl NativeView {
    pub(super) fn detached() -> NativeView {
        // SAFETY: Tests run off the main thread, and this view never joins a window.
        let mtm = unsafe { MainThreadMarker::new_unchecked() };
        let host = CALayer::new();
        host.setMasksToBounds(true);
        NativeView {
            input_view: NSView::initWithFrame(NSView::alloc(mtm), NSRect::ZERO),
            view: NSView::initWithFrame(NSView::alloc(mtm), NSRect::ZERO),
            host,
            displayed: None,
            frame: None,
            frame_clock: None,
            occlusion_observer: None,
        }
    }
}

impl Drop for NativeView {
    fn drop(&mut self) {
        self.detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{sync::Barrier, thread};

    #[test]
    fn resizing_the_clip_never_stretches_the_last_frame() {
        use crate::ruffle::view::Viewport;
        use gpui::{point, px, size};

        let mut view = NativeView::detached();
        let original = Surface::new(Viewport::new(100., 60., 2.).unwrap());
        let bounds =
            |width, height| Bounds::new(point(px(0.), px(0.)), size(px(width), px(height)));
        apply_layout(|| view.apply(Some(bounds(100., 60.)), Some(&original)));
        assert!(!view.needs_apply(Some(bounds(100., 60.)), Some(&original)));
        for (width, height) in [(241.5, 109.), (75., 42.5)] {
            apply_layout(|| view.apply(Some(bounds(width, height)), None));
            assert!(!view.needs_apply(Some(bounds(width, height)), None));
            let frame = original.layer().frame();
            assert_eq!(frame.size, NSSize::new(100., 60.));
            assert_eq!((frame.origin.x * 2.).fract(), 0.);
            assert_eq!((frame.origin.y * 2.).fract(), 0.);
        }
        apply_layout(|| view.apply(None, None));
        assert!(original.layer().superlayer().is_none());
    }

    #[test]
    fn a_player_thread_sees_the_bounds_and_neighbor_visibility_change_together() {
        let viewport = crate::ruffle::view::Viewport::new(160., 90., 1.).unwrap();
        let player = Surface::new(viewport);
        let neighbor = Surface::new(viewport);
        let surfaces = [player.clone(), neighbor.clone()];
        let step = Barrier::new(2);
        thread::scope(|scope| {
            let step = &step;
            let observer = scope.spawn(move || {
                let [player, neighbor] = &surfaces;
                let mut mixed = 0;
                for _ in 0..128 {
                    step.wait();
                    // Sample one coherent layer-tree state, as a transaction commit does.
                    unsafe { CATransaction::lock() };
                    let expanded = player.layer().bounds().size.width == 320.;
                    mixed += usize::from(expanded != neighbor.layer().isHidden());
                    unsafe { CATransaction::unlock() };
                    step.wait();
                }
                mixed
            });
            for i in 0..128 {
                let expanded = i % 2 == 0;
                let width = if expanded { 320. } else { 160. };
                apply_layout(|| {
                    player
                        .layer()
                        .setBounds(NSRect::new(NSPoint::ZERO, NSSize::new(width, 90.)));
                    step.wait();
                    thread::yield_now();
                    neighbor.layer().setHidden(expanded);
                });
                step.wait();
            }
            assert_eq!(observer.join().unwrap(), 0, "a partial layout was visible");
        });
    }
}
