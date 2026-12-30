//! The preview a `present` draws into: the surface the engine hands the app (plan §16, §17).
//!
//! The platform module builds the surface from the app's layer or window — it is the one that
//! knows the handle's live size — or from a texture over memory the app owns, and hands the engine a
//! call that makes it on the engine's own thread, on the device the engine's GPU lifecycle holds. The
//! lifecycle keeps the surface with that device: every `present` call runs the app's
//! [`crate::app::CraftApp::present`] with it, and it is dropped, with the swapchain or texture and the
//! platform handle it holds, on the engine thread behind the same guard as a call, by `detach_preview`
//! and wherever the device goes. A swapchain the platform is still configuring past the engine's bound
//! is the configure's thread's until the platform answers: it goes there, behind the same guard, once
//! the platform has.

use crate::Result;
use crate::error::CraftError;
use crate::frames::{FrameBytes, PixelFormat, check_raw_length, premultiply_rgba};
use crate::gpu::{GpuDevice, validated};
use crate::gpu_refusal::need_device;
use crate::platform::memory::available_memory;
use crate::surface::{
    Backing, Choice, Presented, PreviewAlpha, PreviewSurface, PreviewTexture, Swapchain, WRITE_BOUND, gpu_waited, unless_the_device_fails, wait_for_gpu,
};
use std::time::Duration;

/// A platform's call to make its preview surface on the engine's device. It is built on the
/// caller's thread from the app's handle, runs on the engine thread where the device is, and
/// answers the surface to preview into, or the reason there is none.
pub type SurfaceMaker = Box<dyn FnOnce(&GpuDevice) -> Result<Surface> + Send>;

/// What an attach hands the engine ([`crate::Engine::send_attach_preview_of`] and
/// [`crate::Engine::send_attach_preview_slot_of`]): the platform's call that makes the surface and, when the
/// platform names it, the identity of the object the surface is made of, such as the address of the
/// window, the layer or the pixel buffer. One object previews into one slot at a time, as Vulkan makes one
/// surface of an Android window at a time. An attach of an object another slot's surface of the engine
/// was made of, the default slot's counted, is refused as [`CraftError::InvalidParams`], naming that slot,
/// before its maker runs, while that surface is live or its liveness cannot be told (the platform's
/// [`Swapchain::gone`] panicked). A surface found lost, or whose object the platform says is gone, is let
/// go first instead, as a detach lets it go, so the new surface is made with no other on its object, and
/// that slot's handle answers as one let go. A slot attached into is not counted against itself, so the
/// default slot attached again with its own object attaches. A maker on its own names no object, and
/// attaches as it always has.
pub struct Attaching {
    pub(crate) make: SurfaceMaker,
    pub(crate) identity: Option<u64>,
}

impl Attaching {
    /// The attach of the surface `make` builds, made of the object `identity` names.
    #[must_use]
    pub fn of(identity: u64, make: SurfaceMaker) -> Self {
        Self { make, identity: Some(identity) }
    }
}

impl From<SurfaceMaker> for Attaching {
    fn from(make: SurfaceMaker) -> Self {
        Self { make, identity: None }
    }
}

/// The preview surface an app's [`crate::app::CraftApp::present`] draws into (§16).
///
/// A frame already on the GPU goes in through [`Surface::present`]; a CPU-rendered one through
/// [`Surface::present_frame`], which uploads it to a reusable texture before the same blit
/// (§17). Either way what the surface does with the frame is its target's: for the platform's
/// swapchain, [`PreviewSurface`]'s — acquire, aspect-fit blit, show, and every way a frame fails to
/// be acquired or shown answers [`CraftError::Gpu`] with the session kept, a surface resized or lost
/// between presents answered there — and for a texture the app owns, [`PreviewTexture`]'s.
pub struct Surface {
    target: Target,
    device: wgpu::Device,
    queue: wgpu::Queue,
    /// The upload of the CPU frame presented last, kept for the next one of the same size (§17).
    upload: Option<wgpu::Texture>,
    /// What the present that drew through this surface last came to, and nothing after one that
    /// failed or that the engine took back: [`crate::engine::Engine::present_shown`] answers what it
    /// reads here, so a caller hears the surface's own answer for that call's frame and never one a
    /// present before it left (§16).
    answer: Option<Presented>,
    /// The identity of the object the surface was made of, as its attach named it ([`Attaching`]).
    identity: Option<u64>,
    /// How long a present waits for the frames before its own ([`Surface::caught_up`]): [`WRITE_BOUND`], and
    /// less in a test that has the wait run out.
    pub(crate) frames_bound: Duration,
    /// The memory the app may still take: [`available_memory`], and a figure of its own in a test.
    pub(crate) memory_left: fn() -> std::result::Result<u64, String>,
    /// What [`Surface::gpu_idle`] answers, as the last [`Surface::caught_up`] found it.
    gpu_idle: bool,
}

/// What the engine keeps of the frames before a present, into whichever slot: it belongs to the device they
/// were submitted on, and goes with it.
#[derive(Debug, Default)]
pub(crate) struct FramesBefore {
    /// The end of the frames before the last one, as the last present marked it.
    ended: Option<wgpu::SubmissionIndex>,
    /// The memory left when the GPU last held no frame.
    free: Option<u64>,
}

/// The memory a frame rendered beside the last is to leave the app: 1 GiB for the app's own work, and half of
/// that again, since the frame may be larger than the last, and has to take new textures where the last had those
/// its compositor kept.
const MEMORY_KEPT: u64 = 3 << 29;

impl FramesBefore {
    /// Whether another frame as large as the last fits beside it with [`MEMORY_KEPT`] to spare, when `left` is
    /// what the last leaves. What is missing since the GPU held none is what the last took, or more. Without both
    /// figures none is known to fit.
    fn leave_room(&self, left: Option<u64>) -> bool {
        left.zip(self.free).is_some_and(|(left, free)| left >= MEMORY_KEPT.saturating_add(free.saturating_sub(left)))
    }
}

/// What a [`Surface`] draws its frames into, each through the same blit: the swapchain the platform
/// made from the app's layer or window, or a texture the app owns.
enum Target {
    Swapchain(PreviewSurface<Box<dyn Swapchain + Send>>),
    Texture(PreviewTexture),
}

impl Surface {
    /// Draw a frame that is already on the device, aspect-fit, and show it.
    pub fn present(&mut self, frame: &wgpu::Texture) -> Result<Presented> {
        let answer = match &mut self.target {
            Target::Swapchain(surface) => surface.present(&self.device, &self.queue, frame),
            Target::Texture(texture) => texture.present(&self.device, &self.queue, frame),
        };
        self.answer = answer.as_ref().ok().copied();
        answer
    }

    /// Take what the last present through this surface came to, leaving nothing answered. The engine
    /// takes it before it runs the app's present and reads it again after, so a present is answered
    /// with its own frame: an app that drew nothing, and so showed nothing, answers
    /// [`Presented::Skipped`] rather than the answer of a present before it.
    pub(crate) fn take_answer(&mut self) -> Option<Presented> {
        self.answer.take()
    }

    /// Wait until the GPU has at most one frame left to finish, or none where the memory left is short of another,
    /// and answer whether it came to that. An app submits a frame and does not wait for it, and wgpu holds every
    /// texture the frame used until the GPU is done with it, hundreds of megabytes for a 4K one. Nothing else holds
    /// a caller back: a swapchain hands out its next image while the GPU still works on the last, and a surface
    /// that takes no frame hands out none, so without this wait the frames of a caller faster than the GPU pile up
    /// until the system ends the app.
    ///
    /// The frame that may be left lets the GPU draw it while the CPU makes the next: with none, each waits for the
    /// other, and a preview takes as long as both. What decides is the memory left ([`FramesBefore::leave_room`]),
    /// which costs a present about a tenth of a millisecond to read.
    ///
    /// The wait is for all that was submitted on the device before that frame, which is the previews' own work,
    /// into whichever slot: an export has the engine to itself until it ends, and another engine has a device of
    /// its own. Whatever else were submitted would run before the next frame in any case, on the device's one queue.
    ///
    /// A wait that runs out answers `false` for a platform's surface, which goes on showing its last frame: a
    /// frame the GPU takes long over is no fault, and the present after it waits again. An app's texture has
    /// no last frame to show, so its present answers [`CraftError::Gpu`], as it does when its own write is not
    /// done in time, and the app does not hand its compositor a texture nothing was drawn into.
    ///
    /// The empty submission marks the end of the frames before this present, for the next one to wait for, and
    /// takes with it the upload of a frame the surface did not take, which wgpu otherwise keeps for a submission
    /// that never comes.
    pub(crate) fn caught_up(&mut self, frames: &mut FramesBefore) -> Result<bool> {
        // Read before the poll, which lets go of what the GPU is done with, so that the last frame counts whole.
        let left = (self.memory_left)().ok();
        let polled = unless_the_device_fails(|| self.device.poll(wgpu::PollType::Poll))?;
        self.gpu_idle = polled.is_ok_and(|status| status.is_queue_empty());
        let before = validated(&self.device, "submitting the preview's last upload", || frames.ended.replace(self.queue.submit([])))?;
        if !self.gpu_idle {
            // A lost device refuses a submission in silence and tells of its loss once it has nothing left to do,
            // so there the wait is for everything, and the engine hears of it before the app renders.
            let marked = wait_for_gpu(&self.device, frames.ended.clone(), Duration::ZERO)?;
            let lost = matches!(marked, Err(wgpu::PollError::WrongSubmissionIndex(..)));
            let beside = !lost && frames.leave_room(left);
            match (wait_for_gpu(&self.device, before.filter(|_| beside), self.frames_bound)?, &self.target) {
                (Err(wgpu::PollError::Timeout), Target::Swapchain(_)) => return Ok(false),
                (waited, _) => gpu_waited(waited, "waiting for the GPU before rendering the next preview")?,
            }
            self.gpu_idle = !beside;
        }
        if self.gpu_idle {
            frames.free = (self.memory_left)().ok();
        }
        Ok(true)
    }

    /// Whether the GPU had finished every frame before the one a present asks the app for. What waits for the
    /// GPU, as a compositor's upkeep between two frames may, costs nothing then, and otherwise the time the
    /// frame still on the GPU takes.
    #[must_use]
    pub const fn gpu_idle(&self) -> bool {
        self.gpu_idle
    }

    /// Upload a CPU-rendered frame and present it as [`Surface::present`] does (§17's CPU step).
    ///
    /// The frame is straight RGBA — the format a CPU render gives — and it is premultiplied as it
    /// is uploaded, since the blit pass reads every frame as the premultiplied display frame a GPU
    /// render leaves. The upload reuses one texture until the frame changes size. Any other format
    /// answers [`CraftError::Unsupported`]: the conversion belongs to the caller's own colour work,
    /// and the core uploads the one shape a CPU render hands over whole.
    pub fn present_frame(&mut self, frame: &FrameBytes) -> Result<Presented> {
        if frame.format != PixelFormat::Rgba8Straight {
            return Err(CraftError::unsupported("the preview uploads straight RGBA frames"));
        }
        let upload = self.upload(frame.width, frame.height, &frame.data)?;
        self.present(&upload)
    }

    /// The device the surface shows its frames with: the one the frame textures are made on.
    #[must_use]
    pub fn device(&self) -> &wgpu::Device {
        &self.device
    }

    /// The queue that carries the device's work.
    #[must_use]
    pub fn queue(&self) -> &wgpu::Queue {
        &self.queue
    }

    /// What the surface is configured with, apart from its size: the app renders its frame for
    /// the format and alpha this names. A texture the app owns answers [`PreviewTexture::CHOICE`].
    #[must_use]
    pub const fn choice(&self) -> Choice {
        match &self.target {
            Target::Swapchain(surface) => surface.choice(),
            Target::Texture(_) => PreviewTexture::CHOICE,
        }
    }

    /// The size the surface is configured at, as its layer or window last reported it, or the size
    /// of the texture the app owns.
    #[must_use]
    pub fn size(&self) -> (u32, u32) {
        match &self.target {
            Target::Swapchain(surface) => surface.size(),
            Target::Texture(texture) => texture.size(),
        }
    }

    /// Make the preview surface on the `gpu`'s device from a platform's swapchain: the one device
    /// the surface and every frame it shows are made on (§20). A CPU-only engine has no device,
    /// and answers why ([`need_device`]); a surface the engine cannot configure answers at this call, not at the
    /// first frame. This is an attach that did not ask to carry the composition's alpha.
    pub fn new(swapchain: Box<dyn Swapchain + Send>, gpu: &GpuDevice) -> Result<Self> {
        Self::new_with_alpha(swapchain, gpu, PreviewAlpha::default())
    }

    /// Make the preview surface as [`Surface::new`] does, for an attach that asked for `alpha`: the
    /// surface keeps the ask in the pass it draws frames with, which writes and clears as the ask says
    /// (§17). One that asked nothing is what [`Surface::new`] makes.
    pub fn new_with_alpha(swapchain: Box<dyn Swapchain + Send>, gpu: &GpuDevice, alpha: PreviewAlpha) -> Result<Self> {
        Self::on_device(gpu, |adapter, device| PreviewSurface::attach_with_alpha(swapchain, adapter, device, alpha).map(Target::Swapchain))
    }

    /// Make the preview surface on the `gpu`'s device from a texture the app owns, made on that same
    /// device, which every present draws into as [`PreviewTexture`] says. The surface keeps `holder`,
    /// what keeps the texture's memory alive, until it is dropped: by a detach, another attach, or the
    /// device going. A CPU-only engine answers why ([`need_device`]), as [`Surface::new`] does, and a
    /// texture the pass cannot draw into is refused as [`PreviewTexture::attach`] says.
    pub fn new_on_texture(texture: wgpu::Texture, holder: Box<dyn Send>, gpu: &GpuDevice) -> Result<Self> {
        // Held as one before anything can refuse them, so the texture goes before its holder on every
        // way out, an engine with no device among them.
        let backing = Backing::new(texture, holder);
        Self::on_device(gpu, |_, device| PreviewTexture::on(backing, device).map(Target::Texture))
    }

    /// Make the surface whose target `make` builds on the `gpu`'s device, or, when the engine has none,
    /// answer [`need_device`]'s refusal with nothing made.
    fn on_device(gpu: &GpuDevice, make: impl FnOnce(&wgpu::Adapter, &wgpu::Device) -> Result<Target>) -> Result<Self> {
        let (adapter, device, queue) = need_device(gpu.parts())?;
        Ok(Self::with_target(make(adapter, device)?, device.clone(), queue.clone()))
    }

    /// Take a surface the platform made, with the device its frames show with.
    #[cfg(test)]
    pub(crate) fn from_parts(surface: PreviewSurface<Box<dyn Swapchain + Send>>, device: wgpu::Device, queue: wgpu::Queue) -> Self {
        Self::with_target(Target::Swapchain(surface), device, queue)
    }

    /// The surface over `target`, on the device and queue its frames show with, before any present.
    /// Note the object the surface is made of, as its attach named it ([`Attaching`]).
    pub(crate) fn identify(&mut self, identity: Option<u64>) {
        self.identity = identity;
    }

    /// The identity of the object the surface was made of, as its attach named it.
    pub(crate) const fn identity(&self) -> Option<u64> {
        self.identity
    }

    /// Whether the object behind the surface is gone, as [`PreviewSurface::gone`] answers for a
    /// swapchain. A texture the app owns is never gone to the engine, which holds what keeps its memory.
    pub(crate) fn gone(&mut self) -> bool {
        match &mut self.target {
            Target::Swapchain(surface) => surface.gone(),
            Target::Texture(_) => false,
        }
    }

    fn with_target(target: Target, device: wgpu::Device, queue: wgpu::Queue) -> Self {
        Self { target, device, queue, upload: None, answer: None, identity: None, frames_bound: WRITE_BOUND, memory_left: available_memory, gpu_idle: false }
    }

    /// Upload straight-RGBA `data`, premultiplied, to the reusable texture sized for a `width` by
    /// `height` frame, and answer that texture. The texture is replaced only when the frame changed
    /// size. Rows go in as they come, tightly packed: `Queue::write_texture`, unlike a copy from a
    /// buffer, asks no alignment of a row's bytes.
    fn upload(&mut self, width: u32, height: u32, data: &[u8]) -> Result<wgpu::Texture> {
        // A frame's fields are public, so its length is checked against its size here rather than
        // trusted to have come through `FrameBytes::new`.
        check_raw_length(width, height, data)?;
        let reusable = self.upload.as_ref().filter(|upload| upload.width() == width && upload.height() == height).cloned();
        let upload = match reusable {
            Some(upload) => upload,
            None => {
                // Made inside the device's error scopes, as all the core's work on a device is: a frame
                // past the device's texture limit, or one the device has no memory for, answers `Gpu`
                // here, where wgpu would otherwise panic.
                let device = &self.device;
                let upload = validated(device, "making the preview upload", || {
                    device.create_texture(&wgpu::TextureDescriptor {
                        label: Some("craftbridge preview upload"),
                        size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
                        mip_level_count: 1,
                        sample_count: 1,
                        dimension: wgpu::TextureDimension::D2,
                        format: wgpu::TextureFormat::Rgba8Unorm,
                        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                        view_formats: &[],
                    })
                })?;
                self.upload = Some(upload.clone());
                upload
            }
        };
        // The device made a texture this wide, so a row's bytes fit a u32.
        let bytes_per_row = width.checked_mul(4).ok_or_else(|| CraftError::internal("a preview frame's row cannot be measured"))?;
        let mut bytes = data.to_vec();
        premultiply_rgba(&mut bytes)?;
        let queue = self.queue.clone();
        validated(&self.device, "uploading the preview frame", || {
            queue.write_texture(
                upload.as_image_copy(),
                &bytes,
                wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(bytes_per_row), rows_per_image: None },
                wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
            );
        })?;
        Ok(upload)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::blit::Output;
    use crate::blit::tests::{frame, render, target};
    use crate::surface::tests::bar_and_picture;
    use crate::testing::{Scripted, gpu_and_rig, read_back, rig};

    /// A CPU frame the width and height say, every pixel the colour `rgba`.
    fn cpu_frame(width: u32, height: u32, rgba: [u8; 4]) -> FrameBytes {
        let pixels = usize::try_from(width).unwrap() * usize::try_from(height).unwrap();
        FrameBytes::new(width, height, PixelFormat::Rgba8Straight, rgba.repeat(pixels)).unwrap()
    }

    /// A surface on the engine's device, made the way a platform maker makes one.
    fn surface(device: &wgpu::Device, queue: &wgpu::Queue, scripted: Scripted) -> Surface {
        let swapchain: Box<dyn Swapchain + Send> = Box::new(scripted);
        Surface::from_parts(PreviewSurface::attach(swapchain, &rig().adapter, device).unwrap(), device.clone(), queue.clone())
    }

    /// A straight-RGBA frame uploads and presents whatever it is, whatever its width, an odd
    /// one included, and one size reuses one texture until the frame changes size, in either side.
    #[test]
    fn a_cpu_frame_uploads_at_any_size_and_reuses_its_texture() {
        let rig = rig();
        let scripted = Scripted::new((16, 16), (0..5).map(|_| wgpu::CurrentSurfaceTexture::Timeout));
        let mut preview = surface(&rig.device, &rig.queue, scripted);
        let upload = |preview: &Surface| preview.upload.clone().unwrap();
        // A frame of an odd width: a row of 12 bytes, no validation error.
        assert_eq!(preview.present_frame(&cpu_frame(3, 3, [255, 0, 0, 255])), Ok(Presented::Skipped));
        let first = upload(&preview);
        // The same size: the same texture, written again.
        assert_eq!(preview.present_frame(&cpu_frame(3, 3, [0, 255, 0, 255])), Ok(Presented::Skipped));
        assert_eq!(upload(&preview), first, "one size reuses one texture");
        // Another height alone replaces it, and so does another width alone.
        assert_eq!(preview.present_frame(&cpu_frame(3, 5, [0, 0, 255, 255])), Ok(Presented::Skipped));
        let taller = upload(&preview);
        assert_ne!(taller, first, "a new height is a new texture");
        assert_eq!((taller.width(), taller.height()), (3, 5));
        assert_eq!(preview.present_frame(&cpu_frame(4, 5, [0, 0, 255, 255])), Ok(Presented::Skipped));
        let wider = upload(&preview);
        assert_ne!(wider, taller, "a new width is a new texture");
        assert_eq!((wider.width(), wider.height()), (4, 5));
    }

    /// Another frame has room beside the last while one as large would leave [`MEMORY_KEPT`]: not on the memory
    /// left alone, which a large frame may take whole. Memory that others have given back since the GPU was
    /// last idle is no frame's.
    #[test]
    fn a_frame_has_room_beside_the_last_while_one_as_large_would_leave_the_memory_kept() {
        const MIB: u64 = 1 << 20;
        for (what, free, left, room) in [
            ("a frame of 500 MiB, of 3,050", Some(3050), Some(2550), true),
            ("a frame of 1,350 MiB, of 3,050", Some(3050), Some(1700), false),
            ("one as large, of 6,150", Some(6150), Some(4800), true),
            ("just room", Some(2536), Some(2036), true),
            ("a MiB less than room", Some(2535), Some(2035), false),
            ("more left than when the GPU was idle", Some(1000), Some(1536), true),
            ("little left, and more than when the GPU was idle", Some(1000), Some(1535), false),
            ("what the GPU leaves idle not known", None, Some(8000), false),
            ("what is left not known", Some(8000), None, false),
        ] {
            let frames = FramesBefore { ended: None, free: free.map(|free| free * MIB) };
            assert_eq!(frames.leave_room(left.map(|left| left * MIB)), room, "{what}");
        }
    }

    /// wgpu keeps a frame's upload until something is submitted, and a surface that takes no frame has nothing
    /// submitted for it, so the wait before the next frame lets the last one's go. What a process holds is
    /// the work of every test in it, so a process of its own holds the frames.
    #[cfg(target_os = "macos")]
    #[test]
    fn the_upload_of_a_frame_no_surface_took_goes_before_the_next_frame() {
        craftbridge_process::rerun("preview::tests::child_whose_surface_takes_no_frame", &[], "the uploads of frames no surface took stayed").unwrap();
    }

    #[cfg(target_os = "macos")]
    #[test]
    #[ignore = "run by the_upload_of_a_frame_no_surface_took_goes_before_the_next_frame, which gives it a process of its own"]
    fn child_whose_surface_takes_no_frame() {
        const SIDE: u32 = 2048;
        const FRAMES: u64 = 40;
        let rig = rig();
        let mut preview = surface(&rig.device, &rig.queue, Scripted::new((0, 0), []));
        let frame = cpu_frame(SIDE, SIDE, [255, 0, 0, 255]);
        let mut before = FramesBefore::default();
        let mut held_after = |frames| {
            for _ in 0..frames {
                assert_eq!(preview.caught_up(&mut before), Ok(true));
                assert_eq!(preview.present_frame(&frame), Ok(Presented::Skipped));
            }
            crate::platform::memory::app_memory().unwrap().0
        };
        let held = held_after(4);
        let grown = held_after(FRAMES).saturating_sub(held);
        let one = u64::try_from(frame.data.len()).unwrap();
        assert!(grown < 8 * one, "{FRAMES} frames of {} MiB each left {} MiB more held", one >> 20, grown >> 20);
    }

    /// A CPU frame reaches the blit pass as the pass reads every frame: premultiplied, and row by row
    /// as the frame lays its pixels out. The frame is three wide, a row of 12 bytes, no multiple of
    /// any copy alignment, and each pixel is its own, so a row shifted, padded or premultiplied
    /// wrong shows. Drawn opaque at its own size, each pixel is its premultiplied colour exactly.
    #[test]
    fn a_cpu_frame_is_uploaded_premultiplied_row_by_row() {
        let rig = rig();
        let mut preview = surface(&rig.device, &rig.queue, Scripted::new((16, 16), [wgpu::CurrentSurfaceTexture::Timeout]));
        let straight: [[u8; 4]; 6] = [[255, 0, 0, 255], [0, 255, 0, 255], [0, 0, 255, 255], [200, 100, 50, 128], [10, 20, 30, 0], [255, 255, 255, 255]];
        let frame = FrameBytes::new(3, 2, PixelFormat::Rgba8Straight, straight.concat()).unwrap();
        assert_eq!(preview.present_frame(&frame), Ok(Presented::Skipped));
        let shown = render(&rig, wgpu::TextureFormat::Rgba8Unorm, Output::Opaque, preview.upload.as_ref().unwrap(), (3, 2));
        // (200, 100, 50) at alpha 128 is (100, 50, 25) premultiplied, and any colour at alpha 0 is black.
        let premultiplied = [[255, 0, 0, 255], [0, 255, 0, 255], [0, 0, 255, 255], [100, 50, 25, 255], [0, 0, 0, 255], [255, 255, 255, 255]];
        assert_eq!(shown, premultiplied);
    }

    /// A frame whose bytes are not its size times four is refused before a byte is written: a
    /// frame's fields are public, so its length is not taken on trust.
    #[test]
    fn a_frame_whose_bytes_do_not_match_its_size_is_refused() {
        let rig = rig();
        let mut preview = surface(&rig.device, &rig.queue, Scripted::new((16, 16), []));
        let short = FrameBytes { width: 2, height: 2, format: PixelFormat::Rgba8Straight, data: vec![0; 12] };
        assert!(matches!(preview.present_frame(&short), Err(CraftError::InvalidParams { .. })));
        assert!(preview.upload.is_none(), "a refused frame writes nothing");
    }

    /// A frame wider than the device's texture limit is refused as `Gpu`, naming the upload the device
    /// refused, and writes nothing: wgpu would raise its validation error as a panic were the
    /// texture made outside the device's error scopes.
    #[test]
    fn a_cpu_frame_past_the_texture_limit_is_refused() {
        let rig = rig();
        let mut preview = surface(&rig.device, &rig.queue, Scripted::new((16, 16), []));
        let width = rig.device.limits().max_texture_dimension_2d + 1;
        let Err(CraftError::Gpu { message }) = preview.present_frame(&cpu_frame(width, 1, [1, 2, 3, 255])) else {
            panic!("a frame past the texture limit must answer Gpu");
        };
        assert!(message.starts_with("making the preview upload: "), "{message}");
        assert!(message.contains(&width.to_string()), "the refusal names the width: {message}");
        assert!(preview.upload.is_none(), "a refused frame writes nothing");
    }

    /// A frame in a format the preview does not upload is refused before a byte is written.
    #[test]
    fn only_straight_rgba_uploads() {
        let rig = rig();
        let scripted = Scripted::new((16, 16), []);
        let mut preview = surface(&rig.device, &rig.queue, scripted);
        let premultiplied = FrameBytes::new(2, 1, PixelFormat::Bgra8Premultiplied, vec![0u8; 8]).unwrap();
        let Err(CraftError::Unsupported { message }) = preview.present_frame(&premultiplied) else {
            panic!("a premultiplied frame must not upload");
        };
        assert_eq!(message, "the preview uploads straight RGBA frames");
        assert!(preview.upload.is_none(), "a refused frame writes nothing");
    }

    /// What the surface did with a frame is the surface's own to answer until the engine takes the
    /// answer back: a surface with no size answers skipped, an acquire that timed out answers skipped,
    /// a present that failed answers nothing at all, and taking the answer leaves none — so a present
    /// answers its own frame and never the frame before it (§16, §17).
    #[test]
    fn a_surface_answers_what_its_last_present_did() {
        let rig = rig();
        let mut quiet = surface(&rig.device, &rig.queue, Scripted::new((0, 0), []));
        assert_eq!(quiet.take_answer(), None, "a surface that has shown nothing answers nothing");
        assert_eq!(quiet.present_frame(&cpu_frame(2, 2, [255, 0, 0, 255])), Ok(Presented::Skipped));
        assert_eq!(quiet.take_answer(), Some(Presented::Skipped), "the frame of a surface with no size was not shown");
        assert_eq!(quiet.take_answer(), None, "the answer is taken, so the next present answers its own frame");
        let mut slow = surface(&rig.device, &rig.queue, Scripted::new((16, 16), [wgpu::CurrentSurfaceTexture::Timeout]));
        assert_eq!(slow.present_frame(&cpu_frame(2, 2, [255, 0, 0, 255])), Ok(Presented::Skipped));
        assert_eq!(slow.take_answer(), Some(Presented::Skipped), "the frame of an acquire that timed out was not shown");
        // A present that failed leaves no answer: what the frame before it came to is no answer for it,
        // and an answer nobody had read yet is no answer for it either.
        let mut lost = surface(&rig.device, &rig.queue, Scripted::new((16, 16), [wgpu::CurrentSurfaceTexture::Timeout, wgpu::CurrentSurfaceTexture::Lost]));
        assert_eq!(lost.present_frame(&cpu_frame(2, 2, [255, 0, 0, 255])), Ok(Presented::Skipped));
        assert!(lost.present_frame(&cpu_frame(2, 2, [255, 0, 0, 255])).is_err(), "a lost surface answers its present as a fault");
        assert_eq!(lost.take_answer(), None, "a present that failed leaves no answer, not the one the present before it left");
    }

    /// What a platform's maker asks of the composition's alpha reaches the surface it makes: made with
    /// an ask, the surface draws as the attach with that ask draws, and made with none, as the default
    /// does. The bars follow the ask on every platform, so the two asks draw apart wherever this runs
    /// and a maker that dropped its ask would draw the other's.
    #[test]
    fn a_surface_is_made_with_what_its_maker_asked() {
        let (gpu, rig) = gpu_and_rig();
        let source = frame(&rig, 8, 4, |_, _| [64, 32, 0, 128]);
        let swapchain = || -> Box<dyn Swapchain + Send> { Box::new(Scripted::new((8, 8), [])) };
        let attached = |alpha: PreviewAlpha| {
            let surface = PreviewSurface::attach_with_alpha(swapchain(), &rig.adapter, &rig.device, alpha).expect("the scripted surface attaches");
            bar_and_picture(&rig, surface, &source)
        };
        assert_ne!(attached(PreviewAlpha::Premultiplied), attached(PreviewAlpha::Opaque), "the bars tell the two asks apart");
        for alpha in [PreviewAlpha::Premultiplied, PreviewAlpha::Opaque] {
            let made = Surface::new_with_alpha(swapchain(), &gpu, alpha).expect("the scripted surface is made");
            assert_eq!(bar_and_picture(&rig, swapchain_of(made), &source), attached(alpha), "{alpha:?}: the maker's ask is the attach's");
        }
        let quiet = Surface::new(swapchain(), &gpu).expect("the scripted surface is made");
        assert_eq!(bar_and_picture(&rig, swapchain_of(quiet), &source), attached(PreviewAlpha::default()), "a maker that asks nothing makes the default");
    }

    /// The swapchain a surface made from one draws through.
    fn swapchain_of(surface: Surface) -> PreviewSurface<Box<dyn Swapchain + Send>> {
        match surface.target {
            Target::Swapchain(swapchain) => swapchain,
            Target::Texture(_) => panic!("a surface made from a swapchain draws through it"),
        }
    }

    /// A surface made on a texture the app owns draws each present into it and answers that the frame
    /// was shown. A frame of another aspect, each pixel its own — clear, soft and opaque, premultiplied
    /// as the compositor leaves a frame — lands as its own bytes where `fit` places it, rows 1 and 2 of
    /// four, and every bar pixel is clear, so a picture shifted, made opaque or written straight, and
    /// bars cleared any other way, all show. The surface names the texture's size and the target's
    /// choice.
    #[test]
    fn a_surface_on_an_apps_texture_draws_the_frame_premultiplied_between_clear_bars() {
        let (gpu, rig) = gpu_and_rig();
        let pixels: [[u8; 4]; 8] =
            [[0, 0, 0, 0], [64, 32, 0, 128], [255, 0, 0, 255], [10, 20, 30, 40], [0, 128, 0, 128], [0, 0, 0, 0], [0, 0, 255, 255], [128, 96, 64, 255]];
        let source = frame(&rig, 4, 2, |x, y| pixels[(y * 4 + x) as usize]);
        let texture = target(&rig, PreviewTexture::FORMAT, (4, 4));
        let mut surface = Surface::new_on_texture(texture.clone(), Box::new(()), &gpu).expect("the app's texture is a target");
        assert_eq!((surface.size(), surface.choice()), ((4, 4), PreviewTexture::CHOICE));
        assert_eq!(surface.present(&source), Ok(Presented::Shown));
        let bar = [[0, 0, 0, 0]; 4];
        assert_eq!(read_back(&rig, &texture), [bar.as_slice(), &pixels, &bar].concat());
    }
}
