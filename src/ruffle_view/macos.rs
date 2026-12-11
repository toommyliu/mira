use std::time::{Duration, Instant};

use crate::ruffle::{PlayerLayer, PreparedDrawable, Surface, view::Viewport};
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
    kCAGravityCenter,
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
    shown: bool,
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

pub(super) fn in_live_resize(window: &Window) -> bool {
    let Ok(handle) = HasWindowHandle::window_handle(window) else {
        return false;
    };
    let RawWindowHandle::AppKit(handle) = handle.as_raw() else {
        return false;
    };
    unsafe { handle.ns_view.cast::<NSView>().as_ref() }.inLiveResize()
}

pub(super) struct LayerCommit {
    layer: Retained<PlayerLayer>,
    token: u64,
    viewport: Option<Viewport>,
}

impl LayerCommit {
    pub(super) fn finish(self) {
        self.layer.finish_commit(self.token, self.viewport);
    }
}

// A player thread can commit its Metal drawable while the main thread lays out the window.
pub(super) fn apply_layout<T>(flush: bool, update: impl FnOnce() -> T) -> T {
    struct LayoutTransaction {
        flush: bool,
    }
    impl Drop for LayoutTransaction {
        fn drop(&mut self) {
            // SAFETY: The transaction and recursive lock both belong to this thread.
            unsafe { CATransaction::unlock() };
            CATransaction::commit();
            if self.flush {
                CATransaction::flush();
            }
        }
    }

    CATransaction::begin();
    CATransaction::setDisableActions(true);
    // SAFETY: The guard releases the lock before returning or unwinding.
    unsafe { CATransaction::lock() };
    let _transaction = LayoutTransaction { flush };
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
        let layer = PlayerLayer::new();
        layer.setBackgroundColor(Some(&CGColor::new_srgb(0.0, 0.0, 0.0, 1.0)));
        layer.setOpaque(true);
        // Keep mismatched fallback drawables at 1 physical pixel per texel instead of scaling.
        layer.setContentsGravity(unsafe { kCAGravityCenter });
        layer.setMasksToBounds(true);
        let view = NSView::initWithFrame(NSView::alloc(mtm), NSRect::ZERO);
        view.setLayer(Some(&layer));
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
            layer,
            geometry: None,
            shown: false,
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

    pub(super) fn surface(&self) -> Surface {
        Surface {
            layer: self.layer.clone(),
        }
    }

    pub(super) fn presented(&self) -> Option<Viewport> {
        self.layer.presented()
    }

    pub(super) fn begin_sync(&self) {
        self.layer.begin_sync();
    }

    pub(super) fn commit_release(&self, viewport: Option<Viewport>) -> LayerCommit {
        LayerCommit {
            layer: self.layer.clone(),
            token: self.layer.sync_token(),
            viewport,
        }
    }

    pub(super) fn needs_commit(&self, viewport: Option<Viewport>) -> bool {
        self.layer.needs_commit(viewport)
    }

    pub(super) fn invalidate_presented(&self) {
        self.layer.invalidate_presented();
    }

    pub(super) fn player_views(&self) -> (Retained<NSView>, Retained<PlayerLayer>) {
        (self.view.clone(), self.layer.clone())
    }

    pub(super) fn menu_views(&self) -> (Retained<NSView>, Retained<NSView>) {
        (self.view.clone(), self.input_view.clone())
    }

    fn resolved_frame(&self, bounds: Bounds<Pixels>) -> Option<NSRect> {
        let content = unsafe { self.view.superview() }?;
        let width = f64::from(f32::from(bounds.size.width));
        let height = f64::from(f32::from(bounds.size.height));
        let x = f64::from(f32::from(bounds.origin.x));
        let y = content.bounds().size.height - f64::from(f32::from(bounds.origin.y)) - height;
        Some(NSRect::new(NSPoint::new(x, y), NSSize::new(width, height)))
    }

    pub(super) fn needs_apply(
        &self,
        bounds: Option<(Bounds<Pixels>, f32)>,
        shown: bool,
        has_prepared: bool,
    ) -> bool {
        if has_prepared || self.shown != shown {
            return true;
        }
        if let Some((bounds, scale)) = bounds
            && let Some(frame) = self.resolved_frame(bounds)
        {
            return self.geometry != Some((frame, scale));
        }
        false
    }

    pub(super) fn apply(
        &mut self,
        bounds: Option<(Bounds<Pixels>, f32)>,
        shown: bool,
        prepared: Option<PreparedDrawable>,
    ) {
        if let Some((bounds, scale)) = bounds
            && let Some(frame) = self.resolved_frame(bounds)
            && self.geometry.replace((frame, scale)) != Some((frame, scale))
        {
            self.view.setFrame(frame);
            self.layer.setFrame(frame);
            self.layer.setContentsScale(scale.into());
        }
        if let Some(prepared) = prepared {
            self.layer.present_prepared(prepared);
        }
        if self.shown != shown {
            self.shown = shown;
            self.view.setHidden(!shown);
        }
    }
}

#[cfg(test)]
impl NativeView {
    pub(super) fn detached() -> NativeView {
        // SAFETY: Tests run off the main thread, and this view never joins a window.
        let mtm = unsafe { MainThreadMarker::new_unchecked() };
        let view = NSView::initWithFrame(NSView::alloc(mtm), NSRect::ZERO);
        NativeView {
            input_view: view.clone(),
            view,
            layer: PlayerLayer::new(),
            geometry: None,
            shown: false,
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
                apply_layout(false, || {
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
