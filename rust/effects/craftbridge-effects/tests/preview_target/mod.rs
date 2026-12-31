//! A texture of a test's own that a preview draws into. The crate's own tests take it from here too
//! (`src/lib.rs`), so it names nothing of the crate.

use craftbridge_core::{CraftError, GpuDevice, PreviewTexture, Result, Surface};

/// A texture of `width` by `height` pixels on the device of `gpu`, which a test can read back, and the surface whose
/// presents draw into it.
pub fn preview_target(gpu: &GpuDevice, width: u32, height: u32) -> Result<(wgpu::Texture, Surface)> {
    let (_, device, _) = gpu.parts().ok_or_else(|| CraftError::gpu("no device to make the texture on"))?;
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("craftbridge preview target"),
        size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: PreviewTexture::FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    Ok((texture.clone(), Surface::new_on_texture(texture, Box::new(()), gpu)?))
}
