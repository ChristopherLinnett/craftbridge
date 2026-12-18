//! The preview targets on iOS and iPadOS, each an object the app hands us as a pointer: its
//! `CAMetalLayer`, which Core Animation composes on screen (plan §20), or its `CVPixelBuffer`, whose
//! memory the app's own compositor reads.
//!
//! The layer is held for as long as the surface made from it lives (§20 L6). And the surface re-reads the
//! layer's size on every frame: Metal never says a drawable went outdated — a resized layer simply stops
//! matching what the surface was configured at — so reading the live layer is the only way the core's
//! outdated rule (§17) can fire there at all.
//!
//! A pixel buffer is drawn into through a Metal texture over its IOSurface, made on the engine's own
//! device and handed to the core's texture target, which holds the buffer as what keeps the texture's
//! memory alive.

use crate::engine::{Engine, PreviewTurn};
use crate::error::CraftError;
use crate::platform::{Held, OnSurface};
use craftbridge_core::gpu::validated;
use craftbridge_core::gpu_refusal::{BUFFER_UNMADE, LAYER_UNMADE, need_device};
use craftbridge_core::{CraftError as CoreError, GpuDevice, PreviewTexture, Surface, SurfaceMaker};
use objc2::rc::Retained;
use objc2_core_foundation::CFRetained;
use objc2_core_video::{CVPixelBuffer, CVPixelBufferGetIOSurface, CVPixelBufferGetPixelFormatType, kCVPixelFormatType_32BGRA};
use objc2_io_surface::IOSurfaceRef;
use objc2_metal::{MTLDevice, MTLPixelFormat, MTLStorageMode, MTLTextureDescriptor, MTLTextureType, MTLTextureUsage};
use objc2_quartz_core::CAMetalLayer;
use std::os::raw::c_void;
use std::ptr::NonNull;
use wgpu::hal::api::Metal;

/// The app's layer, held across the thread boundary: the pointer arrives on the caller's thread, and the
/// engine thread attaches its surface.
struct AppLayer(Retained<CAMetalLayer>);

// SAFETY: a layer's retain count is atomic, so the retain this holds may be taken and given back on any
// thread, and Core Animation takes a layer changed from any thread: `CATransaction` gives a thread that
// changes the layer tree with no transaction of its own an implicit one. All this does off the thread the
// layer came from is make the surface from it and read its bounds and contents scale; a read that meets
// the app's resize halfway reads a size the next present finds changed and configures again for (§17).
// wgpu's own Metal surface holds the same layer the same way, and is `Send` (`wgpu-hal`'s
// `metal::Surface`).
unsafe impl Send for AppLayer {}

impl Held for AppLayer {
    /// The size, in pixels, the layer is drawing at now: its bounds in points, scaled by its contents
    /// scale — the same product the layer itself sizes its drawables by. A scale or a bound that is not
    /// a positive, finite number is no size yet: it answers zero, which the core previews nothing into.
    fn pixel_size(&self) -> (u32, u32) {
        let scale = self.0.contentsScale();
        let bounds = self.0.bounds();
        let side = |points: f64| -> u32 {
            let pixels = (points * scale).round();
            if pixels.is_finite() && pixels > 0.0 { if pixels >= f64::from(u32::MAX) { u32::MAX } else { pixels as u32 } } else { 0 }
        };
        (side(bounds.size.width), side(bounds.size.height))
    }
}

/// The preview surface on the app's layer: the wgpu surface made from the layer on the engine's device,
/// on top of the layer itself, which the surface holds for as long as it lives.
fn preview(gpu: &GpuDevice, layer: AppLayer) -> craftbridge_core::Result<OnSurface<AppLayer>> {
    let instance = need_device(gpu.instance())?;
    let pointer = std::ptr::from_ref(&*layer.0).cast::<c_void>();
    // SAFETY: wgpu asks for a valid object to make the surface on, and the pointer is the `CAMetalLayer`
    // `layer` holds a retain of, live for the whole call. Past the call wgpu's Metal surface takes a
    // retain of its own (`wgpu-hal`'s `metal::Surface::from_layer`), and the `OnSurface` made here drops
    // the surface before the layer's holder, so the layer outlives every read the surface makes of it.
    let surface = unsafe { instance.create_surface_unsafe(wgpu::SurfaceTargetUnsafe::CoreAnimationLayer(pointer.cast_mut())) }
        .map_err(|failure| CoreError::gpu(format!("{LAYER_UNMADE}{failure}")))?;
    Ok(OnSurface { surface, holder: layer })
}

/// The attach `attach_metal_layer_with_turn` makes on a platform with Core Animation: retain the layer the
/// pointer names, and hand the engine the call that makes its surface on the engine's device, on the turn
/// `turn` takes.
pub(super) async fn attach(engine: &Engine, layer: u64, turn: PreviewTurn) -> Result<(), CraftError> {
    let pointer = layer as *mut CAMetalLayer;
    // SAFETY: `retain` asks for a pointer that is null or names a live object of the type it is read as.
    // The app made this one with `passUnretained` from the `CAMetalLayer` it passes, and keeps that layer
    // alive across the call (§20); `retain` takes a retain of our own from it, which the surface's holder
    // gives back when the preview ends. `passUnretained` hands over no retain, so taking ownership of
    // one (`from_raw`) would release the app's own reference when the preview ends.
    let layer = unsafe { Retained::retain(pointer) }.ok_or_else(|| CraftError::invalid_params("that pointer names no layer"))?;
    let layer = AppLayer(layer);
    let make: SurfaceMaker = Box::new(move |gpu: &GpuDevice| Surface::new(Box::new(preview(gpu, layer)?), gpu));
    engine.attach_surface(make, turn).await
}

/// The app's pixel buffer and the IOSurface behind it, retained once each: checked on the caller's
/// thread, drawn into from the engine thread, and held by the preview target as what keeps the
/// texture's memory alive, so the two retains go back when the target lets the memory go.
struct AppPixelBuffer {
    /// The surface the texture is made over.
    surface: CFRetained<IOSurfaceRef>,
    /// The buffer itself, never read once it is checked: the retain is the point, since the app's buffer,
    /// which may go back to a pool the app draws its next one from, must not be let go while the GPU
    /// may still write into its memory.
    _buffer: CFRetained<CVPixelBuffer>,
}

// SAFETY: Core Foundation's retain counts are atomic, so either retain may be given back on any thread.
// Off the thread the buffer came from only the surface is used: its size and row length are read, which
// are fixed for the life of a surface, and a Metal texture is made over it, which IOSurface allows from
// any thread, since a surface is made to be shared between threads and even processes. The buffer itself
// is only held.
unsafe impl Send for AppPixelBuffer {}

impl AppPixelBuffer {
    /// Retain the pixel buffer the address names and take its IOSurface, refusing as `InvalidParams` a
    /// null address, a buffer in another format than the one the target draws, and one with no IOSurface
    /// for the GPU to draw into. A refused buffer's retain goes back as the refusal answers.
    fn retained(address: u64) -> Result<Self, CraftError> {
        let pointer = NonNull::new(address as *mut CVPixelBuffer).ok_or_else(|| CraftError::invalid_params("that pointer names no pixel buffer"))?;
        // SAFETY: `retain` asks for a pointer to a live object of the type it is read as. The app made this
        // one with `passUnretained` from the `CVPixelBuffer` it passes, and keeps that buffer alive across
        // the call, as it keeps its layer (§20); the retain taken here is our own, given back when the
        // buffer is let go. Taking ownership of one instead (`from_raw`) would release the app's own
        // reference, since `passUnretained` hands over none.
        let buffer = unsafe { CFRetained::retain(pointer) };
        let format = CVPixelBufferGetPixelFormatType(&buffer);
        if format != kCVPixelFormatType_32BGRA {
            return Err(CraftError::invalid_params(format!(
                "the pixel buffer is in format {format:#010x}, not kCVPixelFormatType_32BGRA, the one the preview draws"
            )));
        }
        let surface = CVPixelBufferGetIOSurface(Some(&buffer)).ok_or_else(|| {
            CraftError::invalid_params("the pixel buffer has no IOSurface for the GPU to draw into: make it with kCVPixelBufferIOSurfacePropertiesKey")
        })?;
        Ok(Self { surface, _buffer: buffer })
    }
}

/// The preview target on the app's pixel buffer: a texture over its IOSurface, on the `gpu`'s device,
/// with the buffer as the holder the target keeps until it lets the texture's memory go.
fn on_buffer(gpu: &GpuDevice, buffer: AppPixelBuffer) -> craftbridge_core::Result<Surface> {
    let (_, device, _) = need_device(gpu.parts())?;
    let texture = texture_over(device, &buffer.surface)?;
    Surface::new_on_texture(texture, Box::new(buffer), gpu)
}

/// A `PreviewTexture::FORMAT` texture over the whole of `surface`, made by `device`'s own Metal device
/// and taken into wgpu as a render target. A surface Metal cannot draw into is refused as `Gpu`, with
/// the `SurfaceRefused` reason, naming why, before Metal is asked: Metal's own answer to a side longer
/// than it draws, or to rows it cannot address, is to stop the process. The refusal is the engine's, made
/// as it runs the attach, so it comes once the engine has let go of the surface it held, as every refusal
/// of an attach the engine runs does: `Gpu` says so, where `InvalidParams` is kept for what the boundary
/// refuses before it asks the engine.
fn texture_over(device: &wgpu::Device, surface: &IOSurfaceRef) -> craftbridge_core::Result<wgpu::Texture> {
    let (width, height, row) = (surface.width(), surface.height(), surface.bytes_per_row());
    let longest = device.limits().max_texture_dimension_2d;
    let size = match (u32::try_from(width), u32::try_from(height)) {
        (Ok(across), Ok(down)) if across <= longest && down <= longest => wgpu::Extent3d { width: across, height: down, depth_or_array_layers: 1 },
        _ => {
            return Err(CoreError::gpu(format!("{BUFFER_UNMADE}it is {width} by {height} pixels, and the device draws into no side longer than {longest}")));
        }
    };
    // SAFETY: `as_hal` asks that nothing be destroyed through the device it hands out; the device is
    // only asked for its alignment and for a texture.
    let metal = unsafe { device.as_hal::<Metal>() }
        .map(|hal| hal.raw_device().clone())
        .ok_or_else(|| CoreError::gpu("the engine's device is not a Metal device, so it cannot draw into a pixel buffer"))?;
    // The Metal name of `PreviewTexture::FORMAT`.
    let format = MTLPixelFormat::BGRA8Unorm;
    let alignment = metal.minimumLinearTextureAlignmentForPixelFormat(format);
    if row.checked_rem(alignment) != Some(0) {
        return Err(CoreError::gpu(format!(
            "{BUFFER_UNMADE}its rows are {row} bytes apart, and Metal draws only into rows a multiple of {alignment} bytes apart"
        )));
    }
    let described = MTLTextureDescriptor::new();
    described.setTextureType(MTLTextureType::Type2D);
    described.setPixelFormat(format);
    // Shared, so the GPU's write lands in the surface's own memory, where the app's compositor reads it.
    described.setStorageMode(MTLStorageMode::Shared);
    described.setUsage(MTLTextureUsage::RenderTarget);
    // SAFETY: Metal reads the sizes as it makes the texture. They are the surface's own, so the texture
    // lies within its memory, at least one pixel each, since Core Video makes no pixel buffer with a side
    // of none, and checked above against the longest side the device draws, which is no longer than Metal's.
    unsafe {
        described.setWidth(width);
        described.setHeight(height);
    }
    let raw = metal
        .newTextureWithDescriptor_iosurface_plane(&described, surface, 0)
        .ok_or_else(|| CoreError::gpu(format!("{BUFFER_UNMADE}Metal made no bgra8Unorm render target over its IOSurface")))?;
    let extent = wgpu::hal::CopyExtent { width: size.width, height: size.height, depth: 1 };
    // SAFETY: wgpu asks that the raw texture be what the arguments say, and it is: the two-dimensional
    // `PreviewTexture::FORMAT` texture of one mip level and one layer just made, of the surface's size.
    let hal = unsafe { wgpu::hal::metal::Device::texture_from_raw(raw, PreviewTexture::FORMAT, MTLTextureType::Type2D, 1, 1, extent, None) };
    let descriptor = wgpu::TextureDescriptor {
        label: Some("craftbridge preview pixel buffer"),
        size,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: PreviewTexture::FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
    };
    validated(device, "taking the pixel buffer's texture into wgpu", || {
        // SAFETY: wgpu asks that the texture come from this device and match the descriptor, and it does:
        // made by this device's own Metal device, as described above. Its contents are the app's, and
        // `UNINITIALIZED` tells wgpu they may be discarded, which every present does by clearing first.
        unsafe { device.create_texture_from_hal::<Metal>(hal, &descriptor, wgpu::TextureUses::UNINITIALIZED) }
    })
}

/// The attach `attach_pixel_buffer_with_turn` makes on a platform with Core Video: retain and check the
/// buffer the pointer names, and hand the engine the call that makes its target on the engine's device,
/// on the turn `turn` takes.
pub(super) async fn attach_buffer(engine: &Engine, buffer: u64, turn: PreviewTurn) -> Result<(), CraftError> {
    let buffer = AppPixelBuffer::retained(buffer)?;
    let make: SurfaceMaker = Box::new(move |gpu: &GpuDevice| on_buffer(gpu, buffer));
    engine.attach_surface(make, turn).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::CancelToken;
    use crate::error::{GpuRefusal, craft_error_gpu_refusal};
    use crate::platform::{attach_metal_layer, attach_pixel_buffer, attach_pixel_buffer_with_turn};
    use crate::surface_tests::{
        Heard, SOFT_FRAME, SOFT_FRAME_SIZE, a_preview_follows_the_gpu, empty_preview_keeps_the_session, engine, engine_on_a_device,
        engine_on_a_device_exporting_held, first_poll,
    };
    use craftbridge_core::GpuChoice;
    use craftbridge_core::frames::swizzle_and_premultiply_to_bgra;
    use objc2::runtime::NSObjectProtocol;
    use objc2_core_foundation::{CFDictionary, CFNumber, CFString, CFType, CGPoint, CGRect, CGSize};
    use objc2_core_video::{
        CVPixelBufferCreate, CVPixelBufferCreateWithIOSurface, CVPixelBufferGetBaseAddress, CVPixelBufferGetBytesPerRow, CVPixelBufferGetHeight,
        CVPixelBufferGetWidth, CVPixelBufferLockBaseAddress, CVPixelBufferLockFlags, CVPixelBufferUnlockBaseAddress, kCVPixelBufferIOSurfacePropertiesKey,
        kCVPixelFormatType_32ARGB, kCVReturnSuccess,
    };
    use objc2_io_surface::{kIOSurfaceBytesPerElement, kIOSurfaceBytesPerRow, kIOSurfaceHeight, kIOSurfacePixelFormat, kIOSurfaceWidth};
    use std::cell::Cell;
    use std::sync::{Arc, Mutex};

    /// A layer the size the test asks for, at a contents scale where points and pixels differ: that way
    /// a change of the layer is visible only through a fresh read of it, which is exactly what the
    /// outdated rule depends on Metal never reporting for itself.
    fn layer_of_side(points: f64) -> Retained<CAMetalLayer> {
        let layer = CAMetalLayer::new();
        layer.setContentsScale(2.0);
        layer.setBounds(CGRect { origin: CGPoint { x: 0.0, y: 0.0 }, size: CGSize { width: points, height: points } });
        layer
    }

    /// The iOS attach test (plan §20), against a real Metal device and a real layer: the attached layer
    /// hands a real texture to a present, resizing it answers the outdated `Gpu` whose words promise the
    /// next frame draws, the next frame does draw, and after the detach the present is the empty answer
    /// with the session kept. The layer's pointer is handed over as Swift's `passUnretained` hands it,
    /// with no retain of its own.
    #[test]
    fn a_layer_draws_and_a_resized_one_answers_gpu_until_the_next_frame_draws() {
        let engine = engine_on_a_device();
        let layer = layer_of_side(32.0);
        let attached = pollster::block_on(attach_metal_layer(engine.clone(), Retained::as_ptr(&layer) as u64));
        assert_eq!(attached, Ok(()), "the app's layer attached as the preview surface");
        assert_eq!(pollster::block_on(engine.present("null".into())), Ok(()), "a real texture was drawn and shown");
        layer.setBounds(CGRect { origin: CGPoint { x: 0.0, y: 0.0 }, size: CGSize { width: 24.0, height: 24.0 } });
        assert_eq!(
            pollster::block_on(engine.present("null".into())),
            Err(CraftError::gpu("the preview surface changed size or format; it is configured again, so the next frame draws")),
            "a resized layer is what outdated means on Metal"
        );
        assert_eq!(pollster::block_on(engine.present("null".into())), Ok(()), "and the next frame draws");
        pollster::block_on(engine.detach_preview()).expect("the detach answers");
        empty_preview_keeps_the_session(&engine);
    }

    /// The layer's preview through the GPU's life: dropped on `suspend_gpu` and drawn again once the app
    /// attaches its layer again after `resume_gpu`, which the same layer allows since the surface made
    /// from it went with the GPU.
    #[test]
    fn a_layer_is_dropped_on_suspend_and_draws_again_once_attached_after_resume() {
        let engine = engine_on_a_device();
        let layer = layer_of_side(32.0);
        // Metal never reports a resize, so a present that answers the outdated `Gpu` after the layer changed
        // size is one that read the live layer: the frame went through a real surface.
        let side = Cell::new(32.0);
        let drew = || {
            side.set(if side.get() > 28.0 { 24.0 } else { 32.0 });
            layer.setBounds(CGRect { origin: CGPoint { x: 0.0, y: 0.0 }, size: CGSize { width: side.get(), height: side.get() } });
            let outdated = CraftError::gpu("the preview surface changed size or format; it is configured again, so the next frame draws");
            assert_eq!(pollster::block_on(engine.present("null".into())), Err(outdated), "the present read the layer's live size");
            assert_eq!(pollster::block_on(engine.present("null".into())), Ok(()), "and the next frame draws");
        };
        a_preview_follows_the_gpu(&engine, || pollster::block_on(attach_metal_layer(engine.clone(), Retained::as_ptr(&layer) as u64)), drew);
    }

    /// The layer arrives as Swift's `passUnretained` hands it, with no retain of its own (§20): the attach
    /// takes one for as long as the layer is attached, and once the preview and the engine have ended,
    /// every retain the attach took is given back and none of the app's, so the app's own references are
    /// the ones left. Releasing a retain the attach never took would free the app's layer under it. The
    /// count is read after the engine stops, because wgpu lets go of its own hold on the layer only
    /// as the device that configured it goes.
    #[test]
    fn an_unretained_layer_is_held_while_attached_and_all_its_retains_come_back() {
        let engine = engine_on_a_device();
        let layer = layer_of_side(16.0);
        let before = layer.retainCount();
        let attached = pollster::block_on(attach_metal_layer(engine.clone(), Retained::as_ptr(&layer) as u64));
        assert_eq!(attached, Ok(()), "the app's layer attached as the preview surface");
        assert!(layer.retainCount() > before, "the attached layer is held by the engine, not only by the app");
        pollster::block_on(engine.detach_preview()).expect("the detach answers");
        pollster::block_on(engine.shut_down()).expect("the engine stops");
        assert_eq!(layer.retainCount(), before, "the preview gave back every retain it took, and none of the app's");
    }

    /// A holder that notes, as it lets go of its layer, how many surfaces its instance still holds.
    struct Noting {
        layer: AppLayer,
        instance: wgpu::Instance,
        surfaces_at_drop: Arc<Mutex<Option<usize>>>,
    }

    impl Held for Noting {
        fn pixel_size(&self) -> (u32, u32) {
            self.layer.pixel_size()
        }
    }

    impl Drop for Noting {
        fn drop(&mut self) {
            *self.surfaces_at_drop.lock().unwrap() = self.instance.generate_report().map(|report| report.surfaces().num_kept_from_user);
        }
    }

    /// wgpu asks that what a surface was made from stay valid until after the surface is dropped: the
    /// preview's surface goes first, so when the holder lets go of the layer no surface made from it is
    /// left.
    #[test]
    fn the_surface_is_dropped_before_the_layer_it_was_made_from() {
        let instance = wgpu::Instance::default();
        let layer = layer_of_side(8.0);
        let pointer = Retained::as_ptr(&layer).cast::<c_void>().cast_mut();
        // SAFETY: the test's own `layer` keeps the layer live across the call and past the surface's end.
        let surface = unsafe { instance.create_surface_unsafe(wgpu::SurfaceTargetUnsafe::CoreAnimationLayer(pointer)) }.unwrap();
        let noted = Arc::new(Mutex::new(None));
        let held = OnSurface { surface, holder: Noting { layer: AppLayer(layer.clone()), instance: instance.clone(), surfaces_at_drop: noted.clone() } };
        assert_eq!(instance.generate_report().map(|report| report.surfaces().num_kept_from_user), Some(1), "the surface is live");
        drop(held);
        assert_eq!(*noted.lock().unwrap(), Some(0), "no surface made from the layer was left when its holder let go");
    }

    /// A null pointer is the caller's mistake, answered `InvalidParams` with the engine answering on: a
    /// null layer is a call the app should not have made, not an engine in trouble.
    #[test]
    fn a_layer_that_is_nothing_is_refused() {
        let engine = engine();
        assert_eq!(pollster::block_on(attach_metal_layer(engine.clone(), 0)), Err(CraftError::invalid_params("that pointer names no layer")));
        assert_eq!(pollster::block_on(engine.request("echo".into(), "2".into())), Ok("2".to_string()));
    }

    /// A pixel buffer `width` by `height` pixels in `format`, made as an app makes one: over an IOSurface
    /// when `on_a_surface`, and in memory of its own otherwise.
    fn pixel_buffer(width: usize, height: usize, format: u32, on_a_surface: bool) -> CFRetained<CVPixelBuffer> {
        // SAFETY: reading a framework constant, which is never written.
        let key: &CFString = unsafe { kCVPixelBufferIOSurfacePropertiesKey };
        let none = CFDictionary::<CFString, CFType>::from_slices(&[], &[]);
        let attributes = CFDictionary::<CFString, CFType>::from_slices(&[key], &[none.as_ref()]);
        let mut made: *mut CVPixelBuffer = std::ptr::null_mut();
        // SAFETY: the sizes and format are valid, the attributes hold only the IOSurface key with the empty
        // dictionary Core Video asks for, and the new buffer is written to `made`.
        let status = unsafe { CVPixelBufferCreate(None, width, height, format, on_a_surface.then_some(attributes.as_ref()), NonNull::from(&mut made)) };
        assert_eq!(status, kCVReturnSuccess, "the pixel buffer is made");
        // SAFETY: a `Create` function returns its object retained once, and `CFRetained` takes that over.
        unsafe { CFRetained::from_raw(NonNull::new(made).unwrap()) }
    }

    /// A 32BGRA pixel buffer `width` pixels across and one down, over an IOSurface whose rows are `row`
    /// bytes apart: Core Video takes any row length that holds the row, whether Metal can address it or not.
    fn pixel_buffer_over_rows(width: usize, row: usize) -> CFRetained<CVPixelBuffer> {
        // SAFETY: reading framework constants, which are never written.
        let keys: [&CFString; 5] = unsafe { [kIOSurfaceWidth, kIOSurfaceHeight, kIOSurfaceBytesPerElement, kIOSurfaceBytesPerRow, kIOSurfacePixelFormat] };
        let values = [width, 1, 4, row, kCVPixelFormatType_32BGRA as usize].map(|value| CFNumber::new_i64(i64::try_from(value).unwrap()));
        let properties = CFDictionary::<CFString, CFNumber>::from_slices(&keys, &values.each_ref().map(|value| &**value));
        // SAFETY: the properties are numbers under IOSurface's own keys, as `IOSurfaceCreate` reads them.
        let surface = unsafe { IOSurfaceRef::new(properties.as_ref()) }.expect("the IOSurface is made");
        let mut made: *mut CVPixelBuffer = std::ptr::null_mut();
        // SAFETY: the surface is live for the call, no attributes are given, and the new buffer is written to `made`.
        let status = unsafe { CVPixelBufferCreateWithIOSurface(None, &surface, None, NonNull::from(&mut made)) };
        assert_eq!(status, kCVReturnSuccess, "the pixel buffer is made over the surface");
        // SAFETY: a `Create` function returns its object retained once, and `CFRetained` takes that over.
        unsafe { CFRetained::from_raw(NonNull::new(made).unwrap()) }
    }

    /// Run `with` on the buffer's memory, locked with `flags`: its bytes, how many lie between the starts
    /// of two rows, and its width in pixels.
    fn locked<T>(buffer: &CVPixelBuffer, flags: CVPixelBufferLockFlags, with: impl FnOnce(&mut [u8], usize, usize) -> T) -> T {
        // SAFETY: the buffer is live, and the lock is undone below with the same flags.
        assert_eq!(unsafe { CVPixelBufferLockBaseAddress(buffer, flags) }, kCVReturnSuccess, "the buffer's memory is locked");
        let (stride, height) = (CVPixelBufferGetBytesPerRow(buffer), CVPixelBufferGetHeight(buffer));
        // SAFETY: while the buffer is locked, Core Video maps `stride * height` bytes from its base address,
        // and nothing else in the test reaches them until the lock is undone.
        let bytes = unsafe { std::slice::from_raw_parts_mut(CVPixelBufferGetBaseAddress(buffer).cast::<u8>(), stride * height) };
        let answer = with(bytes, stride, CVPixelBufferGetWidth(buffer));
        // SAFETY: the lock taken above, with its flags.
        assert_eq!(unsafe { CVPixelBufferUnlockBaseAddress(buffer, flags) }, kCVReturnSuccess, "the buffer's memory is unlocked");
        answer
    }

    /// The buffer's pixels row by row, read through its own memory as the app's compositor reads them:
    /// four bytes to a pixel, in the buffer's BGRA order.
    fn rows(buffer: &CVPixelBuffer) -> Vec<Vec<u8>> {
        locked(buffer, CVPixelBufferLockFlags::ReadOnly, |bytes, stride, width| bytes.chunks(stride).map(|row| row[..width * 4].to_vec()).collect())
    }

    /// The address Swift hands over for a buffer: `passUnretained`'s, with no retain of its own.
    fn address(buffer: &CVPixelBuffer) -> u64 {
        std::ptr::from_ref(buffer) as u64
    }

    /// Attach `buffer` as the engine's preview target, through the export.
    fn attached(engine: &Arc<Engine>, buffer: &CVPixelBuffer) -> Result<(), CraftError> {
        pollster::block_on(attach_pixel_buffer(engine.clone(), address(buffer)))
    }

    /// A pixel buffer of another aspect than the frames takes every present, read through its own memory
    /// right after the present answers, with no wait of the test's own: an opaque frame first, which lands
    /// on rows 1 to 4, then the probe's soft one, which lands on rows 2 and 3 as the premultiplied
    /// conversion of its straight bytes in the buffer's BGRA order, every other pixel cleared. The buffer
    /// is filled beforehand, so a pixel no present wrote shows, and the soft frame's clear pixel carries
    /// colour, so a picture written straight shows.
    #[test]
    fn an_attached_pixel_buffer_holds_each_present_premultiplied_between_clear_bars_once_it_answers() {
        let engine = engine_on_a_device();
        let buffer = pixel_buffer(4, 6, kCVPixelFormatType_32BGRA, true);
        locked(&buffer, CVPixelBufferLockFlags(0), |bytes, _, _| bytes.fill(9));
        assert_eq!(attached(&engine, &buffer), Ok(()), "the app's pixel buffer attached as the preview target");
        let (clear, red) = ([0; 4].repeat(4), [0, 0, 255, 255].repeat(4));
        let picture = |rows: [&[u8]; 6]| rows.map(<[u8]>::to_vec);
        assert_eq!(pollster::block_on(engine.present("null".into())), Ok(()), "the opaque frame was drawn");
        assert_eq!(rows(&buffer), picture([&clear, &red, &red, &red, &red, &clear]));
        assert_eq!(pollster::block_on(engine.present("\"soft\"".into())), Ok(()), "the soft frame was drawn");
        let mut soft = SOFT_FRAME.concat();
        swizzle_and_premultiply_to_bgra(&mut soft).unwrap();
        let (top, bottom) = soft.split_at(usize::try_from(SOFT_FRAME_SIZE.0 * 4).unwrap());
        assert_eq!(rows(&buffer), picture([&clear, &clear, top, bottom, &clear, &clear]));
    }

    /// The buffer arrives as Swift's `passUnretained` hands it, with no retain of its own: the attach
    /// takes one, and only one, for as long as the target holds the buffer, and gives it back as the target
    /// lets it go — on a detach, on another attach and on `suspend_gpu` alike — each after a present wrote
    /// into it. Releasing a retain the attach never took would free the app's buffer under it.
    #[test]
    fn an_unretained_pixel_buffer_is_held_once_while_attached_and_let_go_on_a_detach_another_attach_and_a_suspend() {
        let engine = engine_on_a_device();
        let [detached, replaced, suspended] = [(4, 6), (6, 4), (5, 7)].map(|(width, height)| pixel_buffer(width, height, kCVPixelFormatType_32BGRA, true));
        let counts = || [&detached, &replaced, &suspended].map(|buffer| buffer.retain_count());
        let before = counts();
        let attach_and_draw = |buffer: &CVPixelBuffer| {
            assert_eq!(attached(&engine, buffer), Ok(()), "the buffer attached");
            assert_eq!(pollster::block_on(engine.present("null".into())), Ok(()), "a frame was drawn into it");
        };
        attach_and_draw(&detached);
        assert_eq!(counts(), [before[0] + 1, before[1], before[2]], "the attached buffer is held once by the engine");
        pollster::block_on(engine.detach_preview()).expect("the detach answers");
        assert_eq!(counts(), before, "the detach gave the retain back");
        attach_and_draw(&replaced);
        assert_eq!(counts(), [before[0], before[1] + 1, before[2]], "the attached buffer is held once by the engine");
        attach_and_draw(&suspended);
        assert_eq!(counts(), [before[0], before[1], before[2] + 1], "another attach gave the first one's retain back");
        assert_eq!(pollster::block_on(engine.suspend_gpu()), Ok(()));
        assert_eq!(counts(), before, "the suspend gave the retain back");
    }

    /// An attach that asks not to wait, made while an export runs, is answered `Busy` at the export's next
    /// beat, and the buffer's retain is back by the time the answer comes: the engine lets go of the call
    /// that would have made the target, unrun. While the attach waits for that beat its call holds the
    /// buffer, once. The export then ends as it would have, with nothing attached.
    #[test]
    fn a_pixel_buffer_attach_that_does_not_wait_is_answered_busy_during_an_export_and_gives_its_retain_back() {
        let (engine, has_started, let_go) = engine_on_a_device_exporting_held();
        let buffer = pixel_buffer(4, 6, kCVPixelFormatType_32BGRA, true);
        let before = buffer.retain_count();
        let export = first_poll(Box::pin(engine.request_with_progress("export".into(), "{}".into(), Arc::new(Heard::default()), CancelToken::new())))
            .expect_err("the export runs until its first report");
        has_started.recv_timeout(std::time::Duration::from_secs(10)).expect("the engine is inside the export");
        let attach = first_poll(Box::pin(attach_pixel_buffer_with_turn(engine.clone(), address(&buffer), PreviewTurn::UnlessBusy)))
            .expect_err("the attach waits for the export's next beat");
        assert_eq!(buffer.retain_count(), before + 1, "the waiting attach holds the buffer once");
        let_go.send(()).expect("the export hears it may report");
        let busy = CraftError::busy("the engine is running `export`, and this call asked not to wait behind it");
        assert_eq!(pollster::block_on(attach), Err(busy));
        assert_eq!(buffer.retain_count(), before, "the busy attach gave its retain back by the time it was answered");
        assert!(pollster::block_on(export).is_ok(), "the export ended as it would have");
        assert_eq!(pollster::block_on(engine.has_preview_surface()), Ok(false), "the busy attach attached nothing");
    }

    /// An engine with no device refuses the attach in the core's words, gives the buffer's retain back,
    /// and answers on.
    #[test]
    fn a_pixel_buffer_on_an_engine_with_no_device_is_refused_in_the_cores_words() {
        let engine = engine();
        let buffer = pixel_buffer(4, 6, kCVPixelFormatType_32BGRA, true);
        let before = buffer.retain_count();
        assert_eq!(attached(&engine, &buffer), Err(CraftError::gpu("there is no device to preview on")));
        assert_eq!(buffer.retain_count(), before, "the refused attach gave its retain back");
        assert_eq!(pollster::block_on(engine.request("echo".into(), "5".into())), Ok("5".to_string()));
    }

    /// A buffer the target cannot draw into is the caller's mistake, refused as `InvalidParams` naming what
    /// it lacks before the engine is asked — this engine has no device, so the engine would have answered
    /// `Gpu` — with the check's retain given back and the engine answering on.
    #[test]
    fn a_pixel_buffer_the_target_cannot_draw_into_is_refused_naming_what_it_lacks() {
        let engine = engine();
        assert_eq!(pollster::block_on(attach_pixel_buffer(engine.clone(), 0)), Err(CraftError::invalid_params("that pointer names no pixel buffer")));
        let refused = [
            (
                pixel_buffer(4, 6, kCVPixelFormatType_32ARGB, true),
                "the pixel buffer is in format 0x00000020, not kCVPixelFormatType_32BGRA, the one the preview draws",
            ),
            (
                pixel_buffer(4, 6, kCVPixelFormatType_32BGRA, false),
                "the pixel buffer has no IOSurface for the GPU to draw into: make it with kCVPixelBufferIOSurfacePropertiesKey",
            ),
        ];
        for (buffer, refusal) in refused {
            let before = buffer.retain_count();
            assert_eq!(attached(&engine, &buffer), Err(CraftError::invalid_params(refusal)));
            assert_eq!(buffer.retain_count(), before, "{refusal}: the check gave its retain back");
        }
        assert_eq!(pollster::block_on(engine.request("echo".into(), "6".into())), Ok("6".to_string()));
    }

    /// A surface Metal cannot draw into is refused as `Gpu` with the `SurfaceRefused` reason, naming why,
    /// where Metal itself would stop the process: a side longer than the device draws, across or down, and
    /// rows a length Metal cannot address. The limits are the engine's device's own, read from the same request the engine
    /// makes. Each refused buffer's retain goes back. After them, buffers whose rows are longer than the
    /// row needs attach whenever the length is a multiple of the alignment, as Metal's own textures over
    /// such a surface take them: the guard refuses only the rows Metal would stop on.
    #[test]
    fn a_pixel_buffer_metal_cannot_draw_into_is_refused_naming_why() {
        let engine = engine_on_a_device();
        let gpu = GpuDevice::request(GpuChoice::Preferred);
        let (_, device, _) = gpu.parts().expect("the host has a device");
        let longest = device.limits().max_texture_dimension_2d;
        let past = usize::try_from(longest).unwrap() + 1;
        // SAFETY: nothing is destroyed through the device; it is only asked for its alignment.
        let alignment = unsafe { device.as_hal::<Metal>() }.unwrap().raw_device().minimumLinearTextureAlignmentForPixelFormat(MTLPixelFormat::BGRA8Unorm);
        let row = alignment + 4;
        let refused = [
            (
                pixel_buffer(past, 1, kCVPixelFormatType_32BGRA, true),
                format!("{BUFFER_UNMADE}it is {past} by 1 pixels, and the device draws into no side longer than {longest}"),
            ),
            (
                pixel_buffer(1, past, kCVPixelFormatType_32BGRA, true),
                format!("{BUFFER_UNMADE}it is 1 by {past} pixels, and the device draws into no side longer than {longest}"),
            ),
            (
                pixel_buffer_over_rows(row / 4, row),
                format!("{BUFFER_UNMADE}its rows are {row} bytes apart, and Metal draws only into rows a multiple of {alignment} bytes apart"),
            ),
        ];
        for (buffer, refusal) in refused {
            let before = buffer.retain_count();
            let refused = attached(&engine, &buffer);
            assert_eq!(refused, Err(CraftError::gpu(&refusal)));
            assert_eq!(refused.map_err(craft_error_gpu_refusal), Err(Some(GpuRefusal::SurfaceRefused)), "{refusal}");
            assert_eq!(buffer.retain_count(), before, "{refusal}: the refused attach gave its retain back");
        }
        for padded in [alignment * 4, alignment * 16] {
            assert_eq!(attached(&engine, &pixel_buffer_over_rows(4, padded)), Ok(()), "a buffer whose rows are {padded} bytes apart attaches");
        }
    }
}
