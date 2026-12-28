#![expect(
    clippy::new_without_default,
    clippy::needless_late_init,
    reason = "GPUI's dispatcher and texture atlas are compiled directly from the pinned checkout"
)]
#![cfg_attr(
    feature = "font-kit",
    expect(
        clippy::chunks_exact_to_as_chunks,
        reason = "GPUI's text system is compiled directly from the pinned checkout"
    )
)]

use anyhow::{Context as _, Result};
use objc2::{rc::Retained, runtime::ProtocolObject};
use objc2_core_video::{
    CVPixelBuffer, CVPixelBufferGetHeight, CVPixelBufferGetIOSurface, CVPixelBufferGetWidth,
};
use objc2_metal::{
    MTLDevice, MTLPixelFormat, MTLStorageMode, MTLTexture, MTLTextureDescriptor, MTLTextureUsage,
};

// Map the same IOSurface for the producer and the GPUI scene. Going through
// CVMetalTextureCache here keeps every intermediate resize alive for a second.
pub fn bgra_texture(
    device: &ProtocolObject<dyn MTLDevice>,
    image: &CVPixelBuffer,
    usage: MTLTextureUsage,
) -> Result<Retained<ProtocolObject<dyn MTLTexture>>> {
    let storage = CVPixelBufferGetIOSurface(Some(image)).context("missing BGRA IOSurface")?;
    let descriptor = MTLTextureDescriptor::new();
    // SAFETY: The dimensions come from the buffer that owns this storage.
    unsafe {
        descriptor.setWidth(CVPixelBufferGetWidth(image));
        descriptor.setHeight(CVPixelBufferGetHeight(image));
    }
    descriptor.setPixelFormat(MTLPixelFormat::BGRA8Unorm);
    descriptor.setStorageMode(MTLStorageMode::Shared);
    descriptor.setUsage(usage);
    device
        .newTextureWithDescriptor_iosurface_plane(&descriptor, &storage, 0)
        .context("mapping BGRA IOSurface")
}

include!(concat!(env!("OUT_DIR"), "/apple.rs"));
