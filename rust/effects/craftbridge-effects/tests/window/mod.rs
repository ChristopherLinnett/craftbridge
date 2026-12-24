//! The preview surface a test's `present` draws into, with no window behind it.

use craftbridge_core::surface::Swapchain;
use craftbridge_core::{GpuDevice, Surface};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

/// A preview surface whose window is already gone: it takes a configuration like any, and every frame
/// asked of it is lost, so a `present` that gets as far as drawing fails at the surface and no further.
/// It counts the frames asked of it, which tells a `present` that rendered from one that was refused first.
struct GoneWindow(Arc<AtomicU32>);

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

/// A surface of a window that is gone, on `device`, and the count of frames that reached it.
pub fn gone(device: &GpuDevice) -> Result<(Surface, Arc<AtomicU32>), String> {
    let acquired = Arc::new(AtomicU32::new(0));
    let surface = Surface::new(Box::new(GoneWindow(acquired.clone())), device).map_err(|e| format!("a surface attaches on the desktop device: {e}"))?;
    Ok((surface, acquired))
}
