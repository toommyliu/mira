use std::{
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::Instant,
};

use objc2::{
    AnyThread, DefinedClass, define_class, msg_send,
    rc::Retained,
    runtime::{AnyObject, NSObject, ProtocolObject},
};
use objc2_quartz_core::{CAMetalDrawable, CAMetalLayer};
use ruffle_render::backend::RenderBackend;
use ruffle_render_wgpu::{backend::WgpuRenderBackend, wgpu};

use super::view::Viewport;

fn pack_size(width: u32, height: u32) -> u64 {
    (u64::from(width) << 32) | u64::from(height)
}

fn unpack_size(packed: u64) -> Option<(u32, u32)> {
    (packed != 0).then_some(((packed >> 32) as u32, packed as u32))
}

struct CapturedDrawable {
    drawable: Retained<ProtocolObject<dyn CAMetalDrawable>>,
    width: u32,
    height: u32,
}

// SAFETY: `CapturedDrawable` is created in `DeferredDrawable::present` after wgpu's
// `waitUntilScheduled()` and immediately transferred into `PreparedDrawable`.
unsafe impl Send for CapturedDrawable {}

type CaptureSlot = Arc<Mutex<Option<CapturedDrawable>>>;

struct DeferredDrawableState {
    drawable: Mutex<Option<Retained<ProtocolObject<dyn CAMetalDrawable>>>>,
    width: u32,
    height: u32,
    slot: CaptureSlot,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[name = "MiraDeferredDrawable"]
    #[ivars = DeferredDrawableState]
    struct DeferredDrawable;

    impl DeferredDrawable {
        #[unsafe(method_id(texture))]
        fn texture(&self) -> Retained<AnyObject> {
            let guard = self.ivars().drawable.lock().unwrap();
            let drawable = guard.as_ref().expect("texture read before present");
            unsafe { msg_send![&**drawable, texture] }
        }

        #[unsafe(method_id(layer))]
        fn layer(&self) -> Retained<CAMetalLayer> {
            let guard = self.ivars().drawable.lock().unwrap();
            let drawable = guard.as_ref().expect("layer read before present");
            unsafe { msg_send![&**drawable, layer] }
        }

        #[unsafe(method(present))]
        fn present(&self) {
            if let Some(drawable) = self.ivars().drawable.lock().unwrap().take() {
                *self.ivars().slot.lock().unwrap() = Some(CapturedDrawable {
                    drawable,
                    width: self.ivars().width,
                    height: self.ivars().height,
                });
            }
        }
    }
);

impl DeferredDrawable {
    fn new(
        drawable: Retained<ProtocolObject<dyn CAMetalDrawable>>,
        width: u32,
        height: u32,
        slot: CaptureSlot,
    ) -> Retained<Self> {
        let state = DeferredDrawableState {
            drawable: Mutex::new(Some(drawable)),
            width,
            height,
            slot,
        };
        unsafe { msg_send![super(Self::alloc().set_ivars(state)), init] }
    }
}

#[derive(Default)]
struct PresentationState {
    presented: Option<Viewport>,
    committed: Option<Viewport>,
    sync_hold: bool,
    sync_token: u64,
}

#[derive(Default)]
pub(crate) struct LayerState {
    capture: Mutex<Option<CaptureSlot>>,
    acquired_size: AtomicU64,
    presentation: Mutex<PresentationState>,
}

define_class!(
    #[unsafe(super(CAMetalLayer))]
    #[name = "MiraPlayerLayer"]
    #[ivars = LayerState]
    pub(crate) struct PlayerLayer;

    impl PlayerLayer {
        #[unsafe(method_id(nextDrawable))]
        fn next_drawable(&self) -> Option<Retained<ProtocolObject<dyn CAMetalDrawable>>> {
            // wgpu's Metal backend disables nextDrawable timeouts on every configure; restore
            // bounded acquisition so a stalled pool returns None and the loop can retry or cancel.
            if !self.allowsNextDrawableTimeout() {
                self.setAllowsNextDrawableTimeout(true);
            }
            let drawable: Option<Retained<ProtocolObject<dyn CAMetalDrawable>>> =
                unsafe { msg_send![super(self), nextDrawable] };
            self.wrap_drawable(drawable)
        }
    }
);

impl PlayerLayer {
    fn wrap_drawable(
        &self,
        drawable: Option<Retained<ProtocolObject<dyn CAMetalDrawable>>>,
    ) -> Option<Retained<ProtocolObject<dyn CAMetalDrawable>>> {
        let Some(drawable) = drawable else {
            self.ivars().acquired_size.store(0, Ordering::Relaxed);
            return None;
        };
        let texture: Retained<AnyObject> = unsafe { msg_send![&*drawable, texture] };
        let width: usize = unsafe { msg_send![&*texture, width] };
        let height: usize = unsafe { msg_send![&*texture, height] };
        let (width, height) = (width as u32, height as u32);
        self.ivars()
            .acquired_size
            .store(pack_size(width, height), Ordering::Relaxed);
        if let Some(slot) = self.ivars().capture.lock().unwrap().clone() {
            let proxy = DeferredDrawable::new(drawable, width, height, slot);
            // SAFETY: `DeferredDrawable` implements the `CAMetalDrawable` / `MTLDrawable`
            // selectors (`texture`, `layer`, `present`) that wgpu invokes when
            // `presentsWithTransaction` is enabled.
            let proxy: Retained<ProtocolObject<dyn CAMetalDrawable>> =
                unsafe { Retained::cast_unchecked(proxy) };
            return Some(proxy);
        }
        Some(drawable)
    }

    pub(crate) fn new() -> Retained<Self> {
        unsafe { msg_send![super(Self::alloc().set_ivars(LayerState::default())), init] }
    }

    pub(crate) fn presented(&self) -> Option<Viewport> {
        self.ivars().presentation.lock().unwrap().presented
    }

    pub(crate) fn begin_sync(&self) -> u64 {
        let mut state = self.ivars().presentation.lock().unwrap();
        state.sync_token = state.sync_token.wrapping_add(1);
        state.sync_hold = true;
        state.sync_token
    }

    pub(crate) fn sync_token(&self) -> u64 {
        self.ivars().presentation.lock().unwrap().sync_token
    }

    pub(crate) fn finish_commit(&self, token: u64, viewport: Option<Viewport>) {
        let mut state = self.ivars().presentation.lock().unwrap();
        if state.sync_token != token {
            return;
        }
        if let Some(viewport) = viewport {
            state.committed = Some(viewport);
        }
        state.sync_hold = false;
    }

    pub(crate) fn invalidate_presented(&self) {
        let mut state = self.ivars().presentation.lock().unwrap();
        state.sync_token = state.sync_token.wrapping_add(1);
        state.presented = None;
        state.committed = None;
        state.sync_hold = false;
    }

    pub(crate) fn can_present_async(&self, viewport: Viewport) -> bool {
        let state = self.ivars().presentation.lock().unwrap();
        !state.sync_hold && state.committed == Some(viewport)
    }

    pub(crate) fn needs_commit(&self, viewport: Option<Viewport>) -> bool {
        let state = self.ivars().presentation.lock().unwrap();
        state.sync_hold || viewport.is_some_and(|viewport| state.committed != Some(viewport))
    }

    pub(crate) fn present_prepared(&self, mut prepared: PreparedDrawable) {
        if let Some(drawable) = prepared.drawable.take() {
            self.setPresentsWithTransaction(true);
            unsafe {
                let _: () = msg_send![&*drawable, present];
            }
            self.setPresentsWithTransaction(false);
            self.ivars().presentation.lock().unwrap().presented = Some(prepared.viewport);
        }
    }
}

pub(crate) struct PreparedDrawable {
    drawable: Option<Retained<ProtocolObject<dyn CAMetalDrawable>>>,
    viewport: Viewport,
}

// SAFETY: wgpu waited for the Metal command buffer to be scheduled before
// `DeferredDrawable::present` stashed this drawable, so presenting or dropping it
// on the main thread inside a Core Animation transaction is sound.
unsafe impl Send for PreparedDrawable {}

impl PreparedDrawable {
    pub(crate) fn matches(&self, viewport: Viewport) -> bool {
        self.viewport == viewport
    }
}

enum SlotState {
    Pending,
    Ready(PreparedDrawable),
    Closed,
}

struct FrameSignal {
    state: Mutex<SlotState>,
    ready: Condvar,
    wake: async_channel::Sender<()>,
}

pub(crate) struct FrameRequest {
    signal: Arc<FrameSignal>,
    completed: bool,
}

impl FrameRequest {
    pub(crate) fn is_cancelled(&self) -> bool {
        self.signal.wake.is_closed()
    }

    pub(crate) fn complete(mut self, prepared: PreparedDrawable) {
        self.completed = true;
        let mut state = self.signal.state.lock().unwrap();
        if self.signal.wake.is_closed() || matches!(*state, SlotState::Closed) {
            return;
        }
        *state = SlotState::Ready(prepared);
        drop(state);
        self.signal.ready.notify_all();
        let _ = self.signal.wake.try_send(());
    }
}

impl Drop for FrameRequest {
    fn drop(&mut self) {
        if !self.completed {
            let mut state = self.signal.state.lock().unwrap();
            if matches!(*state, SlotState::Pending) {
                *state = SlotState::Closed;
            }
            drop(state);
            self.signal.ready.notify_all();
            self.signal.wake.close();
        }
    }
}

pub(crate) struct FrameWaiter {
    signal: Arc<FrameSignal>,
    wake: async_channel::Receiver<()>,
}

impl FrameWaiter {
    pub(crate) fn try_take(&self) -> Option<PreparedDrawable> {
        let mut state = self.signal.state.lock().unwrap();
        match std::mem::replace(&mut *state, SlotState::Closed) {
            SlotState::Ready(prepared) => Some(prepared),
            other => {
                *state = other;
                None
            }
        }
    }

    pub(crate) fn wait_until(&self, deadline: Instant) -> Option<PreparedDrawable> {
        let mut state = self.signal.state.lock().unwrap();
        if matches!(*state, SlotState::Pending) {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if !remaining.is_zero() {
                (state, _) = self
                    .signal
                    .ready
                    .wait_timeout_while(state, remaining, |s| matches!(s, SlotState::Pending))
                    .unwrap();
            }
        }
        match &*state {
            SlotState::Ready(_) => {
                let SlotState::Ready(prepared) = std::mem::replace(&mut *state, SlotState::Closed)
                else {
                    unreachable!();
                };
                Some(prepared)
            }
            SlotState::Pending | SlotState::Closed => None,
        }
    }

    pub(crate) fn wake_receiver(&self) -> async_channel::Receiver<()> {
        self.wake.clone()
    }
}

impl Drop for FrameWaiter {
    fn drop(&mut self) {
        self.wake.close();
        *self.signal.state.lock().unwrap() = SlotState::Closed;
    }
}

pub(crate) fn frame_channel() -> (FrameRequest, FrameWaiter) {
    let (wake_tx, wake_rx) = async_channel::bounded(1);
    let signal = Arc::new(FrameSignal {
        state: Mutex::new(SlotState::Pending),
        ready: Condvar::new(),
        wake: wake_tx,
    });
    (
        FrameRequest {
            signal: Arc::clone(&signal),
            completed: false,
        },
        FrameWaiter {
            signal,
            wake: wake_rx,
        },
    )
}

pub(crate) struct Surface {
    pub(crate) layer: Retained<PlayerLayer>,
}

// wgpu accepts a retained CAMetalLayer on the player thread.
unsafe impl Send for Surface {}

impl Surface {
    pub(crate) fn renderer(&self, viewport: Viewport) -> anyhow::Result<Box<dyn RenderBackend>> {
        let target = wgpu::SurfaceTargetUnsafe::CoreAnimationLayer(
            Retained::as_ptr(&self.layer).cast_mut().cast(),
        );
        let renderer = unsafe {
            WgpuRenderBackend::for_window_unsafe(
                target,
                (viewport.width(), viewport.height()),
                wgpu::Backends::METAL,
                wgpu::PowerPreference::LowPower,
                None,
            )
        }
        .map_err(|e| anyhow::anyhow!(e.to_string()))?;
        Ok(Box::new(renderer))
    }

    pub(super) fn can_present_async(&self, viewport: Viewport) -> bool {
        self.layer.can_present_async(viewport)
    }

    pub(super) fn render_frame(&self, viewport: Viewport, render: impl FnOnce()) -> bool {
        self.layer.ivars().acquired_size.store(0, Ordering::Relaxed);
        render();
        let Some((width, height)) =
            unpack_size(self.layer.ivars().acquired_size.load(Ordering::Relaxed))
        else {
            return false;
        };
        if width != viewport.width() || height != viewport.height() {
            return false;
        }
        self.layer.ivars().presentation.lock().unwrap().presented = Some(viewport);
        true
    }

    pub(super) fn capture_frame(
        &self,
        viewport: Viewport,
        render: impl FnOnce(),
    ) -> Option<PreparedDrawable> {
        struct CaptureGuard<'a> {
            layer: &'a PlayerLayer,
        }
        impl Drop for CaptureGuard<'_> {
            fn drop(&mut self) {
                self.layer.setPresentsWithTransaction(false);
                *self.layer.ivars().capture.lock().unwrap() = None;
            }
        }

        let slot: CaptureSlot = Arc::new(Mutex::new(None));
        *self.layer.ivars().capture.lock().unwrap() = Some(Arc::clone(&slot));
        self.layer.ivars().acquired_size.store(0, Ordering::Relaxed);
        // wgpu schedules GPU work and calls `DeferredDrawable::present()` on this thread
        // after `command_buffer.waitUntilScheduled()` when this is set.
        self.layer.setPresentsWithTransaction(true);
        let guard = CaptureGuard { layer: &self.layer };
        render();
        drop(guard);

        let captured = slot.lock().unwrap().take()?;
        if captured.width != viewport.width() || captured.height != viewport.height() {
            return None;
        }
        Some(PreparedDrawable {
            drawable: Some(captured.drawable),
            viewport,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use objc2_foundation::NSSize;
    use objc2_quartz_core::CATransaction;
    use ruffle_core::PlayerBuilder;
    use std::time::Duration;

    #[test]
    fn capture_defers_presentation_and_blocks_async_renders_until_commit() {
        let surface = Surface {
            layer: PlayerLayer::new(),
        };
        let tile = Viewport::new(64.0, 36.0, 1.0).unwrap();
        let full = Viewport::new(256.0, 144.0, 2.0).unwrap();
        let player = PlayerBuilder::new()
            .with_boxed_renderer(surface.renderer(tile).unwrap())
            .with_viewport_dimensions(tile.width(), tile.height(), tile.scale())
            .build();
        let mut player = player.lock().unwrap();

        assert!(!surface.can_present_async(tile));
        let token = surface.layer.sync_token();
        surface.layer.finish_commit(token, Some(tile));
        assert!(surface.can_present_async(tile));
        assert!(surface.render_frame(tile, || player.render()));
        assert!(surface.layer.allowsNextDrawableTimeout());
        assert_eq!(surface.layer.presented(), Some(tile));
        assert!(!surface.render_frame(full, || {}));
        assert_eq!(surface.layer.presented(), Some(tile));

        let grow_token = surface.layer.begin_sync();
        player.set_viewport_dimensions(full.dimensions());
        assert!(surface.capture_frame(full, || {}).is_none());
        assert!(
            !surface.can_present_async(full),
            "a failed capture cannot permit an async render at the uncommitted size"
        );

        let abandoned = surface
            .capture_frame(full, || player.render())
            .expect("full-size drawable captured");
        drop(abandoned);
        assert!(
            !surface.can_present_async(full),
            "dropping an abandoned prepared drawable cannot unblock an async render at that size"
        );

        let prepared = surface
            .capture_frame(full, || player.render())
            .expect("full-size drawable captured");
        assert!(prepared.matches(full));
        assert_eq!(surface.layer.presented(), Some(tile));

        CATransaction::begin();
        CATransaction::setDisableActions(true);
        surface.layer.present_prepared(prepared);
        assert!(
            !surface.can_present_async(full),
            "hold stays active until after CATransaction::commit"
        );
        CATransaction::commit();
        CATransaction::flush();
        surface.layer.finish_commit(grow_token, Some(full));

        assert!(surface.can_present_async(full));
        assert_eq!(surface.layer.presented(), Some(full));
        assert_eq!(surface.layer.drawableSize(), NSSize::new(512.0, 288.0));

        // Shrinking captures the smaller drawable without lifting the hold before commit.
        let shrink_token = surface.layer.begin_sync();
        player.set_viewport_dimensions(tile.dimensions());
        let shrunk = surface
            .capture_frame(tile, || player.render())
            .expect("shrunk drawable captured");
        assert!(shrunk.matches(tile));
        assert!(!surface.can_present_async(tile));
        CATransaction::begin();
        CATransaction::setDisableActions(true);
        surface.layer.present_prepared(shrunk);
        CATransaction::commit();
        CATransaction::flush();
        // A stale token cannot lift the active hold.
        surface.layer.finish_commit(grow_token, Some(full));
        assert!(!surface.can_present_async(tile));
        surface.layer.finish_commit(shrink_token, Some(tile));
        assert!(surface.can_present_async(tile));
        assert_eq!(surface.layer.presented(), Some(tile));
    }

    #[test]
    fn frame_waiter_returns_none_on_timeout_and_keeps_slot_pending_for_late_delivery() {
        let surface = Surface {
            layer: PlayerLayer::new(),
        };
        let viewport = Viewport::new(64.0, 36.0, 1.0).unwrap();
        let player = PlayerBuilder::new()
            .with_boxed_renderer(surface.renderer(viewport).unwrap())
            .with_viewport_dimensions(viewport.width(), viewport.height(), viewport.scale())
            .build();
        let (request, waiter) = frame_channel();
        assert!(
            waiter
                .wait_until(Instant::now() + Duration::from_millis(2))
                .is_none()
        );
        let prepared = surface
            .capture_frame(viewport, || player.lock().unwrap().render())
            .unwrap();
        request.complete(prepared);
        assert!(waiter.wake_receiver().try_recv().is_ok());
        let delivered = waiter.try_take().expect("late drawable still available");
        assert!(delivered.matches(viewport));
    }
}
