use std::{borrow::Cow, num::NonZeroU32};

use ruffle_render::{
    backend::{
        BitmapCacheEntry, Context3D, Context3DProfile, PixelBenderOutput, PixelBenderTarget,
        RenderBackend, RendererId, ShapeHandle, ViewportDimensions, null::NullRenderer,
    },
    bitmap::{Bitmap, BitmapHandle, BitmapSource, PixelRegion, RgbaBufRead, SyncHandle},
    commands::CommandList,
    error::Error,
    pixel_bender::{PixelBenderShader, PixelBenderShaderHandle},
    pixel_bender_support::PixelBenderShaderArgument,
    quality::StageQuality,
    shape_utils::DistilledShape,
};

// Ruffle's NullRenderer can't render offscreen, which makes `BitmapData.draw` throw. Here an
// offscreen draw succeeds and leaves the target's pixels unchanged.
pub(in crate::ruffle) struct Headless(NullRenderer);

impl Headless {
    pub(in crate::ruffle) fn new(dimensions: ViewportDimensions) -> Self {
        Self(NullRenderer::new(dimensions))
    }
}

#[derive(Debug)]
struct Undrawn;

impl SyncHandle for Undrawn {}

impl RenderBackend for Headless {
    fn render_offscreen(
        &mut self,
        _handle: BitmapHandle,
        _commands: CommandList,
        _cache_entries: Vec<BitmapCacheEntry>,
        _quality: StageQuality,
        _bounds: PixelRegion,
    ) -> Option<Box<dyn SyncHandle>> {
        Some(Box::new(Undrawn))
    }

    fn resolve_sync_handle(
        &mut self,
        _handle: Box<dyn SyncHandle>,
        _with_rgba: RgbaBufRead,
    ) -> Result<(), Error> {
        Ok(())
    }

    fn id(&self) -> RendererId {
        self.0.id()
    }

    fn viewport_dimensions(&self) -> ViewportDimensions {
        self.0.viewport_dimensions()
    }

    fn set_viewport_dimensions(&mut self, dimensions: ViewportDimensions) {
        self.0.set_viewport_dimensions(dimensions)
    }

    fn register_shape(
        &mut self,
        shape: DistilledShape,
        bitmap_source: &dyn BitmapSource,
    ) -> ShapeHandle {
        self.0.register_shape(shape, bitmap_source)
    }

    fn submit_frame(
        &mut self,
        clear: ruffle_core::Color,
        commands: CommandList,
        cache_entries: Vec<BitmapCacheEntry>,
    ) {
        self.0.submit_frame(clear, commands, cache_entries)
    }

    fn create_empty_texture(
        &mut self,
        width: NonZeroU32,
        height: NonZeroU32,
    ) -> Result<BitmapHandle, Error> {
        self.0.create_empty_texture(width, height)
    }

    fn register_bitmap(&mut self, bitmap: Bitmap<'_>) -> Result<BitmapHandle, Error> {
        self.0.register_bitmap(bitmap)
    }

    fn update_texture(
        &mut self,
        handle: &BitmapHandle,
        bitmap: Bitmap<'_>,
        region: PixelRegion,
    ) -> Result<(), Error> {
        self.0.update_texture(handle, bitmap, region)
    }

    fn create_context3d(&mut self, profile: Context3DProfile) -> Result<Box<dyn Context3D>, Error> {
        self.0.create_context3d(profile)
    }

    fn debug_info(&self) -> Cow<'static, str> {
        self.0.debug_info()
    }

    fn name(&self) -> &'static str {
        self.0.name()
    }

    fn set_quality(&mut self, quality: StageQuality) {
        self.0.set_quality(quality)
    }

    fn compile_pixelbender_shader(
        &mut self,
        shader: PixelBenderShader,
    ) -> Result<PixelBenderShaderHandle, Error> {
        self.0.compile_pixelbender_shader(shader)
    }

    fn run_pixelbender_shader(
        &mut self,
        handle: PixelBenderShaderHandle,
        arguments: &[PixelBenderShaderArgument],
        target: &PixelBenderTarget,
    ) -> Result<PixelBenderOutput, Error> {
        self.0.run_pixelbender_shader(handle, arguments, target)
    }
}

#[cfg(test)]
mod tests {
    use ruffle_core::{
        PlayerBuilder,
        bitmap::{
            bitmap_data::{BitmapData, IBitmapDrawable},
            operations,
        },
    };
    use ruffle_render::{
        backend::ViewportDimensions, matrix::Matrix, quality::StageQuality, transform::Transform,
    };
    use swf::BlendMode;

    use super::Headless;

    #[test]
    fn bitmap_data_draw_succeeds_and_leaves_the_pixels_unchanged() {
        let dimensions = ViewportDimensions {
            width: 64,
            height: 64,
            scale_factor: 1.0,
        };
        let player = PlayerBuilder::new()
            .with_boxed_renderer(Box::new(Headless::new(dimensions)))
            .build();
        let (drawn, pixel) = player
            .lock()
            .unwrap()
            .mutate_with_update_context(|context| {
                let source = BitmapData::new(context.gc(), 4, 4, true, 0xffff0000);
                let target = BitmapData::new(context.gc(), 8, 8, true, 0xff0000ff);
                let drawn = operations::draw(
                    context,
                    target,
                    IBitmapDrawable::BitmapData(source),
                    Transform {
                        matrix: Matrix::scale(2.0, 2.0),
                        ..Default::default()
                    },
                    false,
                    BlendMode::Normal,
                    None,
                    StageQuality::High,
                )
                .is_ok();
                let pixel = target.sync(context.renderer).borrow().get_pixel32_raw(3, 3);
                (drawn, pixel)
            });
        assert!(drawn);
        assert_eq!(
            pixel,
            ruffle_core::bitmap::bitmap_data::Color::from(0xff0000ffu32)
        );
    }
}
