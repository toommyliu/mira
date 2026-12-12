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

define_class!(
    #[unsafe(super(CAMetalLayer))]
    #[name = "MiraPlayerLayer"]
    #[ivars = AtomicBool]
    struct PlayerLayer;

    impl PlayerLayer {
        #[unsafe(method_id(nextDrawable))]
        fn next_drawable(&self) -> Option<Retained<ProtocolObject<dyn CAMetalDrawable>>> {
            // wgpu disables the timeout every time it configures a swap chain.
            if !self.allowsNextDrawableTimeout() {
                self.setAllowsNextDrawableTimeout(true);
            }
            let drawable: Option<Retained<ProtocolObject<dyn CAMetalDrawable>>> =
                unsafe { msg_send![super(self), nextDrawable] };
            self.ivars().store(drawable.is_some(), Ordering::Relaxed);
            drawable
        }
    }
);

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
                super(PlayerLayer::alloc().set_ivars(AtomicBool::new(false))),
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
        self.layer.ivars().store(false, Ordering::Relaxed);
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
        self.layer.ivars().load(Ordering::Relaxed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ruffle_core::PlayerBuilder;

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
