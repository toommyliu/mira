use std::sync::atomic::{AtomicBool, Ordering};

use objc2::{
    AnyThread, DefinedClass, define_class, msg_send, rc::Retained, runtime::ProtocolObject,
};
use objc2_quartz_core::{CAMetalDrawable, CAMetalLayer, CATransaction};
use ruffle_render::backend::RenderBackend;
use ruffle_render_wgpu::{backend::WgpuRenderBackend, wgpu};

use super::view::Viewport;

#[derive(Default)]
pub(crate) struct LayerState {
    acquired_drawable: AtomicBool,
}

define_class!(
    #[unsafe(super(CAMetalLayer))]
    #[name = "MiraPlayerLayer"]
    #[ivars = LayerState]
    pub(crate) struct PlayerLayer;

    impl PlayerLayer {
        #[unsafe(method_id(nextDrawable))]
        fn next_drawable(&self) -> Option<Retained<ProtocolObject<dyn CAMetalDrawable>>> {
            let drawable: Option<Retained<ProtocolObject<dyn CAMetalDrawable>>> =
                unsafe { msg_send![super(self), nextDrawable] };
            self.ivars().acquired_drawable.store(drawable.is_some(), Ordering::Relaxed);
            drawable
        }
    }
);

impl PlayerLayer {
    pub(crate) fn new() -> Retained<Self> {
        unsafe { msg_send![super(Self::alloc().set_ivars(LayerState::default())), init] }
    }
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

    pub(super) fn commit_frame(&self, render: impl FnOnce()) -> bool {
        self.layer
            .ivars()
            .acquired_drawable
            .store(false, Ordering::Relaxed);
        CATransaction::begin();
        CATransaction::setDisableActions(true);
        // wgpu schedules the GPU work and presents the drawable on this thread when this is set.
        self.layer.setPresentsWithTransaction(true);
        render();
        self.layer.setPresentsWithTransaction(false);
        CATransaction::commit();
        // The player thread has no run loop to flush the enclosing implicit transaction.
        CATransaction::flush();
        self.layer.ivars().acquired_drawable.load(Ordering::Relaxed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use objc2_foundation::{NSPoint, NSRect, NSSize};
    use ruffle_core::PlayerBuilder;

    #[test]
    fn the_full_size_frame_can_commit_while_the_layer_is_still_tile_sized_and_offscreen() {
        let surface = Surface {
            layer: PlayerLayer::new(),
        };
        let tile = Viewport::new(64.0, 36.0, 1.0).unwrap();
        let full = Viewport::new(256.0, 144.0, 1.0).unwrap();
        let bounds = NSRect::new(NSPoint::ZERO, NSSize::new(64.0, 36.0));
        surface.layer.setFrame(bounds);
        let player = PlayerBuilder::new()
            .with_boxed_renderer(surface.renderer(tile).unwrap())
            .with_viewport_dimensions(tile.width(), tile.height(), tile.scale())
            .build();
        let mut player = player.lock().unwrap();
        player.render();
        player.set_viewport_dimensions(full.dimensions());
        assert!(
            !surface.commit_frame(|| {}),
            "the previous tile drawable cannot release the resize"
        );
        assert!(surface.commit_frame(|| player.render()));
        assert_eq!(surface.layer.frame(), bounds);
        assert_eq!(surface.layer.drawableSize(), NSSize::new(256.0, 144.0));
    }
}
