use std::{
    any::Any,
    sync::atomic::{AtomicBool, Ordering},
};

use objc2::{
    AnyThread, DefinedClass, define_class, msg_send, rc::Retained, runtime::ProtocolObject,
};
use objc2_foundation::{NSPoint, NSRect, NSSize};
use objc2_quartz_core::{CAMetalDrawable, CAMetalLayer, CATransaction, kCAGravityCenter};
use ruffle_core::Player;
use ruffle_render::backend::RenderBackend;
use ruffle_render_wgpu::{backend::WgpuRenderBackend, target::SwapChainTarget, wgpu};

use super::view::Viewport;

#[derive(Default)]
struct Drawables {
    acquired: AtomicBool,
    #[cfg(test)]
    unavailable: AtomicBool,
}

define_class!(
    #[unsafe(super(CAMetalLayer))]
    #[name = "MiraPlayerLayer"]
    #[ivars = Drawables]
    struct PlayerLayer;

    impl PlayerLayer {
        #[unsafe(method_id(nextDrawable))]
        fn next_drawable(&self) -> Option<Retained<ProtocolObject<dyn CAMetalDrawable>>> {
            // wgpu disables the timeout every time it configures a swap chain.
            if !self.allowsNextDrawableTimeout() {
                self.setAllowsNextDrawableTimeout(true);
            }
            let drawable = self.acquire();
            self.ivars().acquired.store(drawable.is_some(), Ordering::Relaxed);
            drawable
        }
    }
);

impl PlayerLayer {
    fn acquire(&self) -> Option<Retained<ProtocolObject<dyn CAMetalDrawable>>> {
        #[cfg(test)]
        if self.ivars().unavailable.swap(false, Ordering::Relaxed) {
            return None;
        }
        unsafe { msg_send![super(self), nextDrawable] }
    }
}

#[derive(Clone)]
pub(crate) struct Surface {
    layer: Retained<PlayerLayer>,
    pub(crate) viewport: Viewport,
}

// Metal retains the render target on the player thread. Only the UI moves it
// into the layer tree, after the first transaction has been flushed.
unsafe impl Send for Surface {}

impl Surface {
    pub(crate) fn new(viewport: Viewport) -> Self {
        let layer: Retained<PlayerLayer> = unsafe {
            msg_send![
                super(PlayerLayer::alloc().set_ivars(Drawables::default())),
                init
            ]
        };
        let scale = viewport.scale();
        let size = NSSize::new(
            viewport.width() as f64 / scale,
            viewport.height() as f64 / scale,
        );
        layer.setContentsScale(scale);
        layer.setFrame(NSRect::new(NSPoint::ZERO, size));
        layer.setOpaque(true);
        layer.setContentsGravity(unsafe { kCAGravityCenter });
        Self { layer, viewport }
    }

    pub(crate) fn layer(&self) -> &CAMetalLayer {
        &self.layer
    }

    fn target(&self) -> wgpu::SurfaceTargetUnsafe {
        wgpu::SurfaceTargetUnsafe::CoreAnimationLayer(
            Retained::as_ptr(&self.layer).cast_mut().cast(),
        )
    }

    pub(super) fn renderer(&self) -> anyhow::Result<Box<dyn RenderBackend>> {
        let renderer = unsafe {
            WgpuRenderBackend::for_window_unsafe(
                self.target(),
                (self.viewport.width(), self.viewport.height()),
                wgpu::Backends::METAL,
                wgpu::PowerPreference::LowPower,
                None,
            )
        }
        .map_err(|e| anyhow::anyhow!(e.to_string()))?;
        Ok(Box::new(renderer))
    }

    pub(super) fn resize(&mut self, player: &mut Player, viewport: Viewport) -> anyhow::Result<()> {
        let next = Self::new(viewport);
        let renderer = (player.renderer_mut() as &mut dyn Any)
            .downcast_mut::<WgpuRenderBackend<SwapChainTarget>>()
            .expect("a full player renders to Metal");
        unsafe {
            renderer.recreate_surface_unsafe(next.target(), (viewport.width(), viewport.height()))
        }
        .map_err(|e| anyhow::anyhow!(e.to_string()))?;
        *self = next;
        Ok(())
    }

    pub(super) fn render(&self, player: &mut Player, first: bool) -> bool {
        self.layer.ivars().acquired.store(false, Ordering::Relaxed);
        if first {
            // wgpu schedules the first drawable synchronously in this transaction.
            CATransaction::begin();
            CATransaction::setDisableActions(true);
            self.layer.setPresentsWithTransaction(true);
        }
        player.render();
        if first {
            self.layer.setPresentsWithTransaction(false);
            CATransaction::commit();
            CATransaction::flush();
        }
        self.layer.ivars().acquired.load(Ordering::Relaxed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ruffle::FrameRequest;
    use ruffle_core::PlayerBuilder;
    use tokio::sync::oneshot;

    #[test]
    fn two_failed_drawable_acquisitions_release_the_request_and_allow_a_fresh_frame() {
        let viewport = Viewport::new(64., 36., 1.).unwrap();
        let mut surface = Surface::new(viewport);
        let player = PlayerBuilder::new()
            .with_boxed_renderer(surface.renderer().unwrap())
            .with_viewport_dimensions(viewport.width(), viewport.height(), viewport.scale())
            .build();
        let mut player = player.lock().unwrap();
        let (reply, mut receiver) = oneshot::channel();
        let mut request = Some(FrameRequest::new(reply));
        for attempt in 0..2 {
            let original = surface.clone();
            let layer = original.layer();
            original
                .layer
                .ivars()
                .unavailable
                .store(true, Ordering::Relaxed);
            request = request
                .take()
                .unwrap()
                .render(&mut surface, &mut player)
                .unwrap();
            if attempt == 0 {
                assert!(!std::ptr::eq(layer, surface.layer()));
                assert!(matches!(
                    receiver.try_recv(),
                    Err(oneshot::error::TryRecvError::Empty)
                ));
            }
        }
        assert!(request.is_none());
        assert!(matches!(
            receiver.try_recv(),
            Err(oneshot::error::TryRecvError::Closed)
        ));
        let (reply, mut receiver) = oneshot::channel();
        assert!(
            FrameRequest::new(reply)
                .render(&mut surface, &mut player)
                .unwrap()
                .is_none()
        );
        assert!(receiver.try_recv().is_ok());
    }

    #[test]
    fn preparing_another_size_never_reconfigures_the_visible_layer() {
        let tile = Viewport::new(64.0, 36.0, 1.0).unwrap();
        let full = Viewport::new(256.0, 144.0, 2.0).unwrap();
        let visible = Surface::new(tile);
        let player = PlayerBuilder::new()
            .with_boxed_renderer(visible.renderer().unwrap())
            .with_viewport_dimensions(tile.width(), tile.height(), tile.scale())
            .build();
        let mut player = player.lock().unwrap();
        assert!(visible.render(&mut player, true));
        let renderer = player.renderer().id();
        let mut next = visible.clone();
        next.resize(&mut player, full).unwrap();
        player.set_viewport_dimensions(full.dimensions());
        assert!(next.render(&mut player, true));
        assert_eq!(next.layer.drawableSize(), NSSize::new(512., 288.));
        assert_eq!(next.layer.bounds().size, NSSize::new(256., 144.));
        assert_eq!(next.layer.contentsScale(), 2.);
        assert!(next.layer.allowsNextDrawableTimeout());
        assert_eq!(visible.layer.drawableSize(), NSSize::new(64., 36.));
        assert!(next.render(&mut player, false));
        let mut shrunk = next.clone();
        shrunk.resize(&mut player, tile).unwrap();
        player.set_viewport_dimensions(tile.dimensions());
        assert!(shrunk.render(&mut player, true));
        assert_eq!(shrunk.layer.drawableSize(), NSSize::new(64., 36.));
        assert_eq!(next.layer.drawableSize(), NSSize::new(512., 288.));
        assert_eq!(player.renderer().id(), renderer);
    }
}
