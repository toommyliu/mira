use std::time::{Duration, Instant};

use crate::ruffle::{PlayerLayer, Surface};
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
use objc2_core_graphics::CGColor;
use objc2_foundation::{
    NSNotificationCenter, NSPoint, NSRect, NSRunLoop, NSRunLoopCommonModes, NSSize,
};
use objc2_quartz_core::{
    CACurrentMediaTime, CADisplayLink, CAFrameRateRange, CAMetalLayer, CATransaction,
    kCAGravityResizeAspect,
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
    layer: Retained<PlayerLayer>,
    geometry: Option<(NSRect, f32)>,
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
    gpui_metal_layer(window).is_none_or(|layer| layer.presentsWithTransaction())
}

// A player thread can commit its Metal drawable while the main thread lays out the window.
pub(super) fn apply_layout(update: impl FnOnce()) {
    struct LayoutTransaction;
    impl Drop for LayoutTransaction {
        fn drop(&mut self) {
            // SAFETY: The transaction and recursive lock both belong to this thread.
            unsafe { CATransaction::unlock() };
            CATransaction::commit();
        }
    }

    CATransaction::begin();
    CATransaction::setDisableActions(true);
    // SAFETY: The guard releases the lock before returning or unwinding.
    unsafe { CATransaction::lock() };
    let _transaction = LayoutTransaction;
    update();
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
        let layer = PlayerLayer::new();
        layer.setBackgroundColor(Some(&CGColor::new_srgb(0.0, 0.0, 0.0, 1.0)));
        layer.setOpaque(true);
        // Until the player draws at a new size, Core Animation scales the previous frame into the layer's bounds.
        layer.setContentsGravity(unsafe { kCAGravityResizeAspect });
        let view = NSView::initWithFrame(NSView::alloc(mtm), NSRect::ZERO);
        view.setLayer(Some(&layer));
        view.setWantsLayer(true);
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
            layer,
            geometry: None,
            frame_clock: None,
            occlusion_observer: None,
        })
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

    pub(super) fn set_shown(&self, shown: bool) {
        CATransaction::begin();
        CATransaction::setDisableActions(true);
        self.view.setHidden(!shown);
        CATransaction::commit();
    }

    pub(super) fn set_frame_clock(&self, enabled: bool) {
        if let Some(clock) = &self.frame_clock {
            clock.setPaused(!enabled);
        }
    }

    pub(super) fn surface(&self) -> Surface {
        Surface {
            layer: self.layer.clone(),
        }
    }

    pub(super) fn menu_views(&self) -> (Retained<NSView>, Retained<NSView>) {
        (self.view.clone(), self.input_view.clone())
    }

    pub(super) fn set_frame(&mut self, bounds: Bounds<Pixels>, scale: f32) {
        let Some(content) = (unsafe { self.view.superview() }) else {
            return;
        };
        let width = f64::from(f32::from(bounds.size.width));
        let height = f64::from(f32::from(bounds.size.height));
        let x = f64::from(f32::from(bounds.origin.x));
        let y = content.bounds().size.height - f64::from(f32::from(bounds.origin.y)) - height;
        let frame = NSRect::new(NSPoint::new(x, y), NSSize::new(width, height));
        if self.geometry.replace((frame, scale)) == Some((frame, scale)) {
            return;
        }
        CATransaction::begin();
        CATransaction::setDisableActions(true);
        self.view.setFrame(frame);
        self.layer.setFrame(frame);
        self.layer.setContentsScale(scale.into());
        CATransaction::commit();
    }
}

impl Drop for NativeView {
    fn drop(&mut self) {
        if let Some(clock) = &self.frame_clock {
            clock.invalidate();
        }
        if let Some(observer) = &self.occlusion_observer {
            unsafe { NSNotificationCenter::defaultCenter().removeObserver(observer) };
        }
        self.view.removeFromSuperview();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{sync::Barrier, thread};

    #[test]
    fn a_player_thread_sees_the_bounds_and_neighbor_visibility_change_together() {
        let player = PlayerLayer::new();
        let neighbor = PlayerLayer::new();
        let surfaces = [
            Surface {
                layer: player.clone(),
            },
            Surface {
                layer: neighbor.clone(),
            },
        ];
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
                    let expanded = player.layer.bounds().size.width == 320.;
                    mixed += usize::from(expanded != neighbor.layer.isHidden());
                    unsafe { CATransaction::unlock() };
                    step.wait();
                }
                mixed
            });
            for i in 0..128 {
                let expanded = i % 2 == 0;
                let width = if expanded { 320. } else { 160. };
                apply_layout(|| {
                    player.setBounds(NSRect::new(NSPoint::ZERO, NSSize::new(width, 90.)));
                    step.wait();
                    thread::yield_now();
                    neighbor.setHidden(expanded);
                });
                step.wait();
            }
            assert_eq!(observer.join().unwrap(), 0, "a partial layout was visible");
        });
    }
}
