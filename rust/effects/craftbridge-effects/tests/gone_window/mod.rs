//! The surface a test hands a `present` where no window is: every test of a present on a machine with no
//! screen of its own draws up to it.

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use craftbridge_core::surface::Swapchain;

/// A preview surface whose window is already gone: it takes a configuration like any, and every frame
/// asked of it is lost, so a `present` that gets as far as drawing fails at the surface and no further.
/// It counts the frames asked of it, which tells a `present` that rendered from one that was refused first.
pub struct GoneWindow(pub Arc<AtomicU32>);

impl Swapchain for GoneWindow {
    fn capabilities(&self, _: &wgpu::Adapter) -> wgpu::SurfaceCapabilities {
        wgpu::SurfaceCapabilities {
            // An iPhone's and a Mac's surface takes the first, an Android phone's the second.
            formats: vec![wgpu::TextureFormat::Bgra8Unorm, wgpu::TextureFormat::Rgba8Unorm],
            present_modes: vec![wgpu::PresentMode::Fifo],
            alpha_modes: vec![wgpu::CompositeAlphaMode::Opaque],
            ..Default::default()
        }
    }

    fn configure(&self, _: &wgpu::Device, _: &wgpu::SurfaceConfiguration) {}

    fn acquire(&self) -> wgpu::CurrentSurfaceTexture {
        self.0.fetch_add(1, Ordering::SeqCst);
        wgpu::CurrentSurfaceTexture::Lost
    }

    fn current_size(&self) -> (u32, u32) {
        (64, 48)
    }
}
