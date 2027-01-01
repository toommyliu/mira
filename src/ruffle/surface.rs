use std::{
    any::Any,
    cell::{Cell, RefCell},
    ptr::{self, NonNull},
    rc::Rc,
    sync::{Arc, Mutex},
};

use anyhow::{Context, Result, ensure};
use block2::RcBlock;
use objc2::{
    rc::{Retained, autoreleasepool},
    runtime::ProtocolObject,
};
use objc2_core_foundation::{CFBoolean, CFDictionary, CFNumber, CFRetained, CFType};
use objc2_core_video::{
    CVPixelBuffer, CVPixelBufferPool, kCVPixelBufferHeightKey,
    kCVPixelBufferIOSurfacePropertiesKey, kCVPixelBufferMetalCompatibilityKey,
    kCVPixelBufferPixelFormatTypeKey, kCVPixelBufferWidthKey, kCVPixelFormatType_32BGRA,
    kCVReturnSuccess,
};
use objc2_metal::{
    MTLDevice, MTLSharedEvent, MTLSharedEventListener, MTLTextureType, MTLTextureUsage,
};
use ruffle_core::Player;
use ruffle_render::backend::RenderBackend;
use ruffle_render_wgpu::{
    backend::{WgpuRenderBackend, create_wgpu_instance, request_adapter_and_device},
    descriptors::Descriptors,
    target::{RenderTarget, RenderTargetFrame},
    wgpu::{self, hal::api::Metal},
};

#[cfg(test)]
use super::view::StageFit;
use super::view::{FrameLayout, Viewport};

#[derive(Clone, Debug)]
pub(crate) struct Surface {
    pub(crate) image: CFRetained<CVPixelBuffer>,
    pub(crate) layout: FrameLayout,
    pub(crate) redacted: bool,
}

// Only completed, immutable buffers cross threads. The pool cannot recycle a
// buffer while the scene or its Metal command buffer still retains it.
unsafe impl Send for Surface {}

fn pool(width: u32, height: u32) -> Result<CFRetained<CVPixelBufferPool>> {
    let keys = unsafe {
        [
            kCVPixelBufferWidthKey,
            kCVPixelBufferHeightKey,
            kCVPixelBufferPixelFormatTypeKey,
            kCVPixelBufferIOSurfacePropertiesKey,
            kCVPixelBufferMetalCompatibilityKey,
        ]
    };
    let attrs = CFDictionary::<_, CFType>::from_slices(
        &keys,
        &[
            &CFNumber::new_i64(width.into()),
            &CFNumber::new_i64(height.into()),
            &CFNumber::new_i64(kCVPixelFormatType_32BGRA.into()),
            &CFDictionary::<CFType, CFType>::empty(),
            CFBoolean::new(true),
        ],
    );
    let mut pool = ptr::null_mut();
    // SAFETY: The dictionary lives through creation and the out pointer is writable.
    let status = unsafe {
        CVPixelBufferPool::create(
            None,
            None,
            Some(attrs.as_opaque()),
            NonNull::from(&mut pool),
        )
    };
    ensure!(
        status == kCVReturnSuccess,
        "creating game buffer pool failed ({status})"
    );
    // SAFETY: Core Video transferred ownership of the created pool.
    Ok(unsafe { CFRetained::from_raw(NonNull::new(pool).context("missing game buffer pool")?) })
}

fn buffer(pool: &CVPixelBufferPool) -> Result<CFRetained<CVPixelBuffer>> {
    let mut image = ptr::null_mut();
    // SAFETY: The writable out pointer receives a retained pixel buffer on success.
    let status =
        unsafe { CVPixelBufferPool::create_pixel_buffer(None, pool, NonNull::from(&mut image)) };
    ensure!(
        status == kCVReturnSuccess,
        "acquiring game buffer failed ({status})"
    );
    Ok(unsafe { CFRetained::from_raw(NonNull::new(image).context("missing game buffer")?) })
}

#[cfg(test)]
impl Surface {
    pub(crate) fn new(viewport: Viewport) -> Self {
        Self::fitted(viewport, None)
    }

    pub(crate) fn fitted(slot: Viewport, stage: Option<StageFit>) -> Self {
        let layout = FrameLayout::new(slot, stage);
        let viewport = layout.viewport;
        Self {
            image: buffer(&pool(viewport.width(), viewport.height()).unwrap()).unwrap(),
            layout,
            redacted: false,
        }
    }

    pub(crate) fn redacted(self) -> Self {
        Self {
            redacted: true,
            ..self
        }
    }
}

pub(super) type Frames = async_channel::Sender<Surface>;

pub(super) fn release_idle_buffers(player: &mut Player) {
    autoreleasepool(|_| {
        let renderer = player.renderer_mut();
        renderer.release_pooled_resources();
        if let Some(gpu) = (renderer as &dyn Any).downcast_ref::<WgpuRenderBackend<Target>>() {
            gpu.target().pool.take();
        }
    });
}

#[derive(Debug)]
struct Draw {
    frames: Frames,
    layout: FrameLayout,
    redacted: bool,
}

#[derive(Debug, Default)]
pub(super) struct Output {
    draw: RefCell<Option<Draw>>,
    failed: Cell<bool>,
    submitted: Cell<u64>,
    delivered: Arc<Mutex<u64>>,
}

impl Output {
    // Bound writes as well as the completed-frame channel. A busy GPU
    // should skip a draw, never block the player or grow its pool.
    pub(super) fn has_capacity(&self) -> bool {
        self.delivered
            .try_lock()
            .is_ok_and(|last| self.submitted.get() - *last < 2)
    }

    pub(super) fn render(
        &self,
        player: &mut Player,
        frames: &Frames,
        layout: FrameLayout,
        fresh: bool,
        redacted: bool,
    ) -> bool {
        self.failed.set(false);
        self.draw.replace(Some(Draw {
            frames: frames.clone(),
            layout,
            redacted,
        }));
        autoreleasepool(|_| {
            if redacted {
                player.mutate_with_update_context(|context| context.stage.set_invalidated(true));
            }
            if fresh {
                player.render()
            } else {
                player.render_if_changed()
            }
        });
        self.draw.take();
        !self.failed.get()
    }

    pub(super) fn renderer(self: &Rc<Self>, viewport: Viewport) -> Result<Box<dyn RenderBackend>> {
        let backend = wgpu::Backends::METAL;
        let instance = create_wgpu_instance(backend, wgpu::BackendOptions::default(), None);
        let (adapter, device, queue) = futures::executor::block_on(request_adapter_and_device(
            backend,
            &instance,
            None,
            wgpu::PowerPreference::LowPower,
        ))
        .map_err(|err| anyhow::anyhow!(err.to_string()))?;
        // SAFETY: This backend only requests Metal, and the retained device
        // is used solely to allocate shared textures and an event on it.
        let metal = unsafe { device.as_hal::<Metal>() }
            .context("missing Metal device")?
            .raw_device()
            .to_owned();
        let event = metal
            .newSharedEvent()
            .context("missing Metal frame event")?;
        let target = Target {
            device: device.clone(),
            output: self.clone(),
            metal,
            event,
            listener: MTLSharedEventListener::new(),
            width: viewport.width(),
            height: viewport.height(),
            pool: RefCell::default(),
        };
        let descriptors = Arc::new(Descriptors::new(instance, adapter, device, queue));
        let renderer = WgpuRenderBackend::new(descriptors, target)
            .map_err(|err| anyhow::anyhow!(err.to_string()))?;
        Ok(Box::new(renderer))
    }
}

#[derive(Debug)]
struct Target {
    device: wgpu::Device,
    output: Rc<Output>,
    width: u32,
    height: u32,
    pool: RefCell<Option<CFRetained<CVPixelBufferPool>>>,
    metal: Retained<ProtocolObject<dyn MTLDevice>>,
    event: Retained<ProtocolObject<dyn MTLSharedEvent>>,
    listener: Retained<MTLSharedEventListener>,
}

#[derive(Debug)]
struct Frame {
    frames: Frames,
    image: Surface,
    view: wgpu::TextureView,
}

impl RenderTargetFrame for Frame {
    fn into_view(self) -> wgpu::TextureView {
        self.view
    }

    fn view(&self) -> &wgpu::TextureView {
        &self.view
    }
}

impl Target {
    fn acquire(&mut self) -> Result<Frame> {
        let Draw {
            frames,
            layout,
            redacted,
        } = self
            .output
            .draw
            .take()
            .context("missing game frame destination")?;
        let viewport = layout.viewport;
        ensure!(
            (self.width, self.height) == (viewport.width(), viewport.height()),
            "game buffer dimensions differ from the requested viewport"
        );
        let pool = match self.pool.get_mut() {
            Some(existing) => existing,
            empty => empty.insert(pool(self.width, self.height)?),
        };
        let image = buffer(pool)?;
        let metal =
            gpui_platform_apple::bgra_texture(&self.metal, &image, MTLTextureUsage::RenderTarget)?;
        let size = wgpu::Extent3d {
            width: self.width,
            height: self.height,
            depth_or_array_layers: 1,
        };
        // SAFETY: The texture belongs to this wgpu device and maps the entire
        // nonplanar BGRA buffer. Each acquisition starts with a full clear.
        let target = unsafe {
            let raw = wgpu::hal::metal::Device::texture_from_raw(
                metal,
                self.format(),
                MTLTextureType::Type2D,
                1,
                1,
                size.into(),
                None,
            );
            self.device.create_texture_from_hal::<Metal>(
                raw,
                &wgpu::TextureDescriptor {
                    label: Some("Game frame"),
                    size,
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: self.format(),
                    usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
                    view_formats: &[],
                },
                wgpu::TextureUses::UNINITIALIZED,
            )
        };
        Ok(Frame {
            frames,
            image: Surface {
                image,
                layout,
                redacted,
            },
            view: target.create_view(&Default::default()),
        })
    }
}

impl RenderTarget for Target {
    type Frame = Frame;

    fn resize(&mut self, _: &wgpu::Device, width: u32, height: u32) {
        self.width = width;
        self.height = height;
        self.pool.take();
    }

    fn format(&self) -> wgpu::TextureFormat {
        wgpu::TextureFormat::Bgra8Unorm
    }

    fn width(&self) -> u32 {
        self.width
    }

    fn height(&self) -> u32 {
        self.height
    }

    fn get_next_texture(&mut self) -> Option<Frame> {
        match self.acquire() {
            Ok(frame) => Some(frame),
            Err(error) => {
                tracing::warn!(%error, "game display unavailable");
                self.output.failed.set(true);
                None
            }
        }
    }

    fn submit<I: IntoIterator<Item = wgpu::CommandBuffer>>(
        &self,
        _: &wgpu::Device,
        queue: &wgpu::Queue,
        commands: I,
        frame: Frame,
    ) -> wgpu::SubmissionIndex {
        let serial = self.output.submitted.get() + 1;
        self.output.submitted.set(serial);
        let delivered = self.output.delivered.clone();
        // Metal may retain the block past completion. Give up the buffer
        // and the sender in the callback so both can be recycled immediately.
        let pending = Cell::new(Some((frame.frames, frame.image)));
        let done = RcBlock::new(
            move |_: NonNull<ProtocolObject<dyn MTLSharedEvent>>, _: u64| {
                if let Some((frames, image)) = pending.take() {
                    let mut last = delivered.lock().unwrap();
                    if serial > *last {
                        *last = serial;
                        let _ = frames.force_send(image);
                    }
                }
            },
        );
        // SAFETY: The player is the sole submitter. Metal copies this block
        // and signals it after all writes to the shared image finish.
        unsafe {
            self.event
                .notifyListener_atValue_block(&self.listener, serial, RcBlock::as_ptr(&done));
            queue
                .as_hal::<Metal>()
                .unwrap()
                .add_signal_event(self.event.clone(), serial);
        }
        queue.submit(commands)
    }
}

#[cfg(test)]
impl Surface {
    pub(crate) fn rendered(slot: Viewport, color: ruffle_core::Color) -> Self {
        Self::render_stage(slot, None, color)
    }

    pub(crate) fn render_stage(
        slot: Viewport,
        stage: Option<StageFit>,
        color: ruffle_core::Color,
    ) -> Self {
        let layout = FrameLayout::new(slot, stage);
        let viewport = layout.viewport;
        let output = Rc::new(Output::default());
        let player = ruffle_core::PlayerBuilder::new()
            .with_boxed_renderer(output.renderer(viewport).unwrap())
            .with_viewport_dimensions(viewport.width(), viewport.height(), viewport.scale())
            .build();
        let (send, receive) = async_channel::bounded(1);
        let mut player = player.lock().unwrap();
        player.set_background_color(Some(color));
        assert!(output.render(&mut player, &send, layout, true, false));
        receive_frame(&receive)
    }

    pub(crate) fn stripes(slot: Viewport, stage: StageFit, period: usize) -> Self {
        use ruffle_render::{
            commands::{CommandHandler, CommandList},
            matrix::Matrix,
        };
        use swf::{Color, Twips};
        let output = Rc::new(Output::default());
        let layout = FrameLayout::new(slot, Some(stage));
        let viewport = layout.viewport;
        let mut renderer = output.renderer(viewport).unwrap();
        let (send, receive) = async_channel::bounded(1);
        output.draw.replace(Some(Draw {
            frames: send,
            layout,
            redacted: false,
        }));
        let mut commands = CommandList::new();
        for x in (0..viewport.width()).step_by(period) {
            commands.draw_rect(
                Color::WHITE,
                Matrix::create_box(
                    1.,
                    viewport.height() as f32,
                    Twips::from_pixels(x.into()),
                    Twips::ZERO,
                ),
            );
        }
        renderer.submit_frame(Color::BLACK, commands, vec![]);
        receive_frame(&receive)
    }
}

#[cfg(test)]
fn receive_frame(receive: &async_channel::Receiver<Surface>) -> Surface {
    tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap()
        .block_on(async {
            tokio::time::timeout(std::time::Duration::from_secs(5), receive.recv())
                .await
                .expect("Metal frame timed out")
                .unwrap()
        })
}

#[cfg(test)]
#[test]
fn resizing_preserves_the_front_buffer_and_reuses_released_images() {
    use objc2_core_video::{
        CVPixelBufferGetBaseAddress, CVPixelBufferGetHeight, CVPixelBufferGetWidth,
        CVPixelBufferLockBaseAddress, CVPixelBufferLockFlags, CVPixelBufferUnlockBaseAddress,
    };
    use ruffle_core::Color;

    fn pixel(image: &Surface) -> [u8; 4] {
        let flags = CVPixelBufferLockFlags::ReadOnly;
        // SAFETY: The completed frame owns a nonempty BGRA image. Only
        // read its first pixel while its base address is locked.
        unsafe {
            assert_eq!(
                CVPixelBufferLockBaseAddress(&image.image, flags),
                kCVReturnSuccess
            );
            let base = NonNull::new(CVPixelBufferGetBaseAddress(&image.image)).unwrap();
            let pixel = base.cast::<[u8; 4]>().read();
            assert_eq!(
                CVPixelBufferUnlockBaseAddress(&image.image, flags),
                kCVReturnSuccess
            );
            pixel
        }
    }

    let output = Rc::new(Output::default());
    let full = Viewport::new(960., 550., 2.).unwrap();
    let tile = Viewport::new(320., 184., 2.).unwrap();
    let player = ruffle_core::PlayerBuilder::new()
        .with_boxed_renderer(output.renderer(full).unwrap())
        .with_viewport_dimensions(full.width(), full.height(), full.scale())
        .build();
    let (send, receive) = async_channel::bounded(1);
    let draw = |size: Viewport, color, resize| {
        let mut player = player.lock().unwrap();
        if resize {
            player.set_viewport_dimensions(size.dimensions());
        }
        player.set_background_color(Some(color));
        assert!(output.render(
            &mut player,
            &send,
            FrameLayout::new(size, None),
            true,
            false
        ));
        let image = receive_frame(&receive);
        assert_eq!(CVPixelBufferGetWidth(&image.image), size.width() as usize);
        assert_eq!(CVPixelBufferGetHeight(&image.image), size.height() as usize);
        image
    };
    let front = draw(full, Color::RED, false);
    // Core Video can return different wrappers for one IOSurface. Retain
    // the storage so a new pool cannot reuse its address.
    let mut surfaces = std::collections::HashMap::new();
    for _ in 0..32 {
        let image = draw(full, Color::BLUE, false);
        assert_eq!(pixel(&image), [255, 0, 0, 255]);
        let storage = objc2_core_video::CVPixelBufferGetIOSurface(Some(&image.image)).unwrap();
        surfaces.insert(ptr::from_ref(&*storage), storage);
    }
    assert!(
        surfaces.len() <= 3,
        "used {} IOSurfaces in 32 sequential frames",
        surfaces.len()
    );
    let in_flight = draw(full, Color::BLUE, false);
    let storage = objc2_core_video::CVPixelBufferGetIOSurface(Some(&in_flight.image)).unwrap();
    surfaces.insert(ptr::from_ref(&*storage), storage);
    release_idle_buffers(&mut player.lock().unwrap());
    drop(in_flight);
    let resumed = draw(full, Color::GREEN, false);
    let storage = objc2_core_video::CVPixelBufferGetIOSurface(Some(&resumed.image)).unwrap();
    assert!(!surfaces.contains_key(&ptr::from_ref(&*storage)));
    assert_eq!(pixel(&resumed), [0, 255, 0, 255]);
    assert_eq!(pixel(&front), [0, 0, 255, 255]);
    for _ in 0..16 {
        assert_eq!(pixel(&draw(tile, Color::GREEN, true)), [0, 255, 0, 255]);
        assert_eq!(pixel(&draw(full, Color::BLUE, true)), [255, 0, 0, 255]);
    }
    assert_eq!(pixel(&front), [0, 0, 255, 255]);
}

#[cfg(test)]
#[test]
fn frames_carry_whether_redact_was_applied_when_they_were_drawn() {
    let output = Rc::new(Output::default());
    let viewport = Viewport::new(64., 64., 1.).unwrap();
    let player = ruffle_core::PlayerBuilder::new()
        .with_boxed_renderer(output.renderer(viewport).unwrap())
        .with_viewport_dimensions(viewport.width(), viewport.height(), viewport.scale())
        .build();
    let mut player = player.lock().unwrap();
    let (send, receive) = async_channel::bounded(1);
    let mut draw = |redacted| {
        assert!(output.render(
            &mut player,
            &send,
            FrameLayout::new(viewport, None),
            true,
            redacted
        ));
        receive_frame(&receive).redacted
    };
    assert!(draw(true));
    assert!(!draw(false));
    assert!(draw(true));
}
