//! The app's preview surface: how it is configured, resized, drawn into and lost (plan §17).
//!
//! The platform hands the core a `CAMetalLayer` (iOS) or an Android `Surface` once, already made
//! into a wgpu surface on the core's own instance. This module chooses everything the surface is
//! configured with, from the platform and from what the surface reports it supports, so a surface
//! that cannot offer a choice answers an error instead of a configuration wgpu would panic on.
//!
//! The surface itself is reached through [`Swapchain`], which the platform modules implement over
//! the surface they made from the app's handle (it is the handle that knows its own size, §17), and
//! the texture it hands over for a frame through `Taken`, which `wgpu::SurfaceTexture` implements,
//! so the rules here — what is configured on a resize, what each way a frame can fail to be
//! acquired answers, how a frame is drawn and shown — run on the desktop without a window.
//!
//! An app whose own compositor reads the frame from memory it holds hands a texture over that memory
//! instead, which no swapchain can stand for: [`PreviewTexture`] draws into it through the same pass
//! and answers once the GPU has written it.
//!
//! No call waits on the platform without a bound: the acquire waits wgpu's own second for a free
//! buffer, and a configure, which the platform may hold for as long as its consumer holds its
//! buffers, is waited for no longer than the engine's own second (`CONFIGURE_BOUND`).

use crate::Result;
use crate::blit::{Blit, Output};
use crate::engine::guarded;
use crate::error::CraftError;
use crate::gpu::{Platform, validated};
use crate::gpu_refusal::{NO_ALPHA_MODE, NO_FIFO, NO_FORMAT, SURFACE_CHANGED, SURFACE_LOST};
use std::mem::ManuallyDrop;
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

/// The formats a platform's surface is configured with, best first: the layer's native one, never
/// sRGB, because the frame's bytes are already the display's colour and an sRGB target would encode
/// them a second time. iOS takes `Bgra8Unorm` (what `CAMetalLayer` draws) and Android `Rgba8Unorm`;
/// a desktop takes either, `Bgra8Unorm` first, as its windowing systems offer it first.
const fn preferred_formats(platform: Platform) -> &'static [wgpu::TextureFormat] {
    match platform {
        Platform::Ios => &[wgpu::TextureFormat::Bgra8Unorm],
        Platform::Android => &[wgpu::TextureFormat::Rgba8Unorm],
        Platform::Host => &[wgpu::TextureFormat::Bgra8Unorm, wgpu::TextureFormat::Rgba8Unorm],
    }
}

/// What an attach asks the preview to write of the composition's alpha. The ask is the app's, made
/// when the surface is attached, because the window's compositor — not the SDK — decides how a
/// surface's alpha is read under `CompositeAlphaMode::Inherit`, so the SDK cannot know it and the app
/// that owns the consumer can: an app that shows the surface in a compositor that reads premultiplied
/// alpha (a Flutter `Texture`, say) asks for [`PreviewAlpha::Premultiplied`] and the surface carries
/// the composition's transparency; every attach that does not ask is written as it always was.
///
/// The ask picks the alpha modes the surface may be configured with, and is never answered with
/// another ask's: a surface that cannot carry what was asked refuses the attach, so an app that asked
/// for the composition's alpha is never handed the frame over black, or straight colour its
/// compositor would read as premultiplied, without being told. Where the surface says itself how its
/// alpha reads — iOS, the host — both asks choose the same mode and the same output, since the window
/// settles nothing there, and refusing one would fail the same app call on one platform and not
/// another for no reason the app can act on. The bars follow the ask on every platform
/// ([`crate::blit::clear_color`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PreviewAlpha {
    /// The default, and what every preview wrote before an attach could ask: the modes every platform
    /// has always chosen from, between opaque black bars. On Android, whose surfaces offer `Inherit`
    /// alone, that is the frame over black with alpha 1.
    #[default]
    Opaque,
    /// The frame's own colour and alpha, premultiplied as the compositor leaves it, between fully
    /// transparent bars, so a compositor that reads premultiplied alpha shows the composition's
    /// transparency and lets what is behind the surface show through the bars. On Android it is
    /// written only through a mode that carries it, and refused where the surface offers none.
    Premultiplied,
}

/// The rows of an attach that did not ask to carry the composition's alpha, the ones every platform
/// has always chosen from: `PostMultiplied` shows a transparent comp over the app's own views, written
/// `translucent`, which is what the platform's translucent surface reads; under `Opaque` and under
/// `Inherit` the pass writes [`Output::Opaque`], the frame over black with alpha 1.
const fn unasked_modes(translucent: Output) -> [(wgpu::CompositeAlphaMode, Output); 3] {
    [
        (wgpu::CompositeAlphaMode::PostMultiplied, translucent),
        (wgpu::CompositeAlphaMode::Opaque, Output::Opaque),
        (wgpu::CompositeAlphaMode::Inherit, Output::Opaque),
    ]
}

/// The alpha modes a surface may be configured with for what its attach asked, best first, each with
/// what the blit pass writes for it (§17). The surface gets the first row it offers and nothing
/// outside the ask's own rows: one that offers none of them refuses the attach.
///
/// An attach that did not ask ([`PreviewAlpha::Opaque`]) chooses from [`unasked_modes`] on every
/// platform. Android's surfaces offer `Inherit` alone, because its window manager, not the swapchain,
/// decides how a window is composited (the platform's Vulkan loader,
/// `frameworks/native/vulkan/libvulkan/swapchain.cpp`, reports `VK_COMPOSITE_ALPHA_INHERIT_BIT_KHR`
/// and nothing else), so there such an attach is written [`Output::Opaque`]: the SDK cannot know how
/// that window reads alpha, and alpha 1 asks nothing of it.
///
/// An Android attach that asked to carry the composition's alpha ([`PreviewAlpha::Premultiplied`])
/// takes `PreMultiplied` where the surface offers it, else `Inherit`, and under either the pass writes
/// [`Output::Premultiplied`], the frame's alpha as it is held. Under `Inherit` that is right only for a
/// window whose compositor reads premultiplied alpha, which the app that asked knows. It never takes
/// `PostMultiplied`, whose straight colour such a compositor would add at full strength, nor `Opaque`,
/// which would hand the frame over black to an app that asked not to have it.
///
/// On iOS the translucent mode is still wgpu's `PostMultiplied`, the one non-opaque mode its Metal
/// backend offers, which only clears the layer's opaque flag. Core Animation then reads the layer as
/// premultiplied, whatever the name says (measured on the simulator, composing a half-transparent red over
/// blue), so the pass writes the frame as it is held, premultiplied: written straight, every translucent
/// pixel would show too bright. iOS and the host choose from the same rows whichever was asked: a
/// `CAMetalLayer` and a desktop window say themselves how their alpha reads, so the ask settles nothing
/// there.
const fn alpha_modes(platform: Platform, alpha: PreviewAlpha) -> &'static [(wgpu::CompositeAlphaMode, Output)] {
    match (platform, alpha) {
        (Platform::Android, PreviewAlpha::Premultiplied) => {
            &[(wgpu::CompositeAlphaMode::PreMultiplied, Output::Premultiplied), (wgpu::CompositeAlphaMode::Inherit, Output::Premultiplied)]
        }
        (Platform::Ios, _) => &const { unasked_modes(Output::Premultiplied) },
        (Platform::Android | Platform::Host, _) => &const { unasked_modes(Output::PostMultiplied) },
    }
}

/// How many frames the surface may hold between acquiring one and showing it: one, as the desktop
/// app's window keeps it (`wgpu_options` in EffectCraft's `apps/effectcraft/src/main.rs`), so a scrub shows each
/// frame one refresh sooner and the surface holds one drawable fewer. The compositor renders into
/// its own texture, not the surface's, so a smaller queue here never holds up the render, only the
/// blit's wait for a drawable.
const FRAME_LATENCY: u32 = 1;

/// How long a call waits for the platform to take a configuration of the surface, counted from when the
/// configure began: the second wgpu's acquire waits for a free buffer before it gives up
/// (`wgpu-core: src/present.rs:32`, `FRAME_TIMEOUT_MS`), so a present waits on the platform no longer to
/// configure the surface than to take a frame from it. wgpu's acquire takes no bound of the caller's, so the
/// two waits share this length, not one deadline. The platform may hold a configure for as long as the
/// surface's consumer holds its buffers — an Android window whose consumer takes no frame, as a view's off
/// screen, holds the configure that follows a resize until it takes one — so a configure runs on a thread of
/// its own, and one the platform has not answered by then goes on there while the surface skips its frames.
const CONFIGURE_BOUND: Duration = Duration::from_secs(1);

/// The name the thread a surface is configured on carries, so a thread listing of the host app shows it.
const CONFIGURE_THREAD: &str = "craftbridge-surface";

/// What a surface is configured with, apart from its size.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Choice {
    /// The surface's texture format.
    pub format: wgpu::TextureFormat,
    /// How the surface is told to composite alpha.
    pub alpha_mode: wgpu::CompositeAlphaMode,
    /// What the blit pass writes, which is what that alpha mode reads.
    pub output: Output,
}

impl Choice {
    /// Choose from what a surface reports it supports for an attach that did not ask to carry the
    /// composition's alpha: [`from_capabilities_with_alpha`][Self::from_capabilities_with_alpha] at the
    /// default. Every attach keeps its ask from its own call, so nothing that ships asks twice; this
    /// asks-with-nothing shape stands for the tests, which weigh a choice made without an ask against
    /// one made with the default and so hold the default to it.
    #[cfg(test)]
    pub(crate) fn from_capabilities(platform: Platform, capabilities: &wgpu::SurfaceCapabilities) -> Result<Self> {
        Self::from_capabilities_with_alpha(platform, capabilities, PreviewAlpha::default())
    }

    /// Choose from what a surface reports it supports, for an attach that asked for `alpha`. The
    /// format is the first of the platform's that the surface lists. The present mode is `Fifo`,
    /// which every surface must offer, checked anyway. The alpha mode is the first row of
    /// [`alpha_modes`] for that ask that the surface lists, and what the pass writes is that row's.
    /// Anything the surface cannot give is [`CraftError::Gpu`] naming what was wanted and what it
    /// offered: for the alpha mode, the modes of the ask's own rows, so an attach that asked to carry
    /// the composition's alpha reads which modes would have carried it and can attach without the ask.
    pub(crate) fn from_capabilities_with_alpha(platform: Platform, capabilities: &wgpu::SurfaceCapabilities, alpha: PreviewAlpha) -> Result<Self> {
        let format = preferred_formats(platform)
            .iter()
            .copied()
            .find(|format| capabilities.formats.contains(format))
            .ok_or_else(|| CraftError::gpu(format!("{NO_FORMAT}{:?}, only {:?}", preferred_formats(platform), capabilities.formats)))?;
        if !capabilities.present_modes.contains(&wgpu::PresentMode::Fifo) {
            return Err(CraftError::gpu(format!("{NO_FIFO}{:?}", capabilities.present_modes)));
        }
        let rows = alpha_modes(platform, alpha);
        let (alpha_mode, output) = rows.iter().copied().find(|(mode, _)| capabilities.alpha_modes.contains(mode)).ok_or_else(|| {
            CraftError::gpu(format!("{NO_ALPHA_MODE}{:?}, only {:?}", rows.iter().map(|(mode, _)| mode).collect::<Vec<_>>(), capabilities.alpha_modes))
        })?;
        Ok(Self { format, alpha_mode, output })
    }

    /// The configuration for a surface `width` by `height`, with the size cut to what the device
    /// takes (`max_side`), or nothing when either side has no pixels: a surface of no size, as a
    /// minimised or not-yet-laid-out view reports, cannot be configured.
    #[must_use]
    pub fn configuration(self, (width, height): (u32, u32), max_side: u32) -> Option<wgpu::SurfaceConfiguration> {
        if width == 0 || height == 0 {
            return None;
        }
        Some(wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format: self.format,
            color_space: wgpu::SurfaceColorSpace::default(),
            width: width.min(max_side),
            height: height.min(max_side),
            present_mode: wgpu::PresentMode::Fifo,
            desired_maximum_frame_latency: FRAME_LATENCY,
            alpha_mode: self.alpha_mode,
            view_formats: Vec::new(),
        })
    }
}

/// What the preview surface needs of a wgpu surface. The platform modules implement this over the
/// wgpu surface they made from the app's layer or window, because only that handle knows the
/// surface's current size: a `wgpu::Surface` on its own can answer nothing about the CAMetalLayer's
/// bounds or the ANativeWindow's size, which is what §17 sizes and resizes by.
pub trait Swapchain {
    /// What the surface supports on this adapter.
    fn capabilities(&self, adapter: &wgpu::Adapter) -> wgpu::SurfaceCapabilities;
    /// Configure the surface; every call replaces the last configuration.
    fn configure(&self, device: &wgpu::Device, configuration: &wgpu::SurfaceConfiguration);
    /// Take the texture to draw the next frame into, or say why there is none.
    fn acquire(&self) -> wgpu::CurrentSurfaceTexture;
    /// The surface's current size in pixels: the app's layer or window as it is now, zero on an
    /// axis with no pixels yet (§17). [`PreviewSurface::present`] compares every present against
    /// this and configures again when it has changed.
    fn current_size(&self) -> (u32, u32);
    /// Whether the object behind the surface is gone, as the platform can tell: a window whose consumer
    /// has let it go. A platform that cannot tell keeps this default, which answers no.
    fn gone(&self) -> bool {
        false
    }
}

/// A platform's surface with its type erased, which is how the engine holds one: the message that
/// attaches a surface is built in the platform module, whose concrete wrapper type no engine code
/// names, and the surface lives on the engine's thread beside the lifecycle that owns it.
impl Swapchain for Box<dyn Swapchain + Send> {
    fn capabilities(&self, adapter: &wgpu::Adapter) -> wgpu::SurfaceCapabilities {
        (**self).capabilities(adapter)
    }

    fn configure(&self, device: &wgpu::Device, configuration: &wgpu::SurfaceConfiguration) {
        (**self).configure(device, configuration);
    }

    fn acquire(&self) -> wgpu::CurrentSurfaceTexture {
        (**self).acquire()
    }

    fn current_size(&self) -> (u32, u32) {
        (**self).current_size()
    }

    fn gone(&self) -> bool {
        (**self).gone()
    }
}

/// Why no frame could be drawn this time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Fault {
    /// The surface changed under its configuration: configure it again, and the next frame draws.
    Outdated,
    /// The surface is gone; only a new one from the platform brings the preview back.
    Lost,
    /// The device reported a validation error acquiring.
    Validation,
}

impl Fault {
    /// The error the call answers, in words the app can show: `Gpu`, the row §14 gives a surface failure,
    /// in the words of its reason ([`crate::GpuRefusal`]): a validation error is the device's.
    fn error(self) -> CraftError {
        CraftError::gpu(match self {
            Self::Outdated => SURFACE_CHANGED,
            Self::Lost => SURFACE_LOST,
            Self::Validation => "the preview surface reported a validation error",
        })
    }
}

/// What acquiring the next frame came to.
enum Acquired {
    /// A texture to draw into, and whether the surface wants configuring again for the next frame.
    Texture { texture: wgpu::SurfaceTexture, reconfigure: bool },
    /// No texture this time, and nothing wrong: the view is covered or the surface is slow. The
    /// frame is skipped and the next present tries again.
    Skipped,
}

/// Sort what wgpu answered into a texture, a skip or a fault.
fn acquire(current: wgpu::CurrentSurfaceTexture) -> std::result::Result<Acquired, Fault> {
    match current {
        wgpu::CurrentSurfaceTexture::Success(texture) => Ok(Acquired::Texture { texture, reconfigure: false }),
        wgpu::CurrentSurfaceTexture::Suboptimal(texture) => Ok(Acquired::Texture { texture, reconfigure: true }),
        wgpu::CurrentSurfaceTexture::Timeout | wgpu::CurrentSurfaceTexture::Occluded => Ok(Acquired::Skipped),
        wgpu::CurrentSurfaceTexture::Outdated => Err(Fault::Outdated),
        wgpu::CurrentSurfaceTexture::Lost => Err(Fault::Lost),
        wgpu::CurrentSurfaceTexture::Validation => Err(Fault::Validation),
    }
}

/// A texture taken from the surface for one frame: drawn into, then shown. One dropped unshown is
/// discarded, and the surface keeps showing its last frame.
trait Taken {
    /// The texture to draw into.
    fn texture(&self) -> &wgpu::Texture;
    /// Show it at the display's next refresh.
    fn show(self, queue: &wgpu::Queue);
}

impl Taken for wgpu::SurfaceTexture {
    fn texture(&self) -> &wgpu::Texture {
        &self.texture
    }

    fn show(self, queue: &wgpu::Queue) {
        queue.present(self);
    }
}

/// What [`PreviewSurface::present`] did with the frame it was given, and the definition every caller
/// of [`crate::engine::Engine::present_shown`] reads. It says what the surface did with the frame,
/// which is as far below the surface as the engine can see: no acknowledgement from the display
/// itself stands behind either answer (plan §16).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Presented {
    /// The surface took the frame: it was drawn and queued for display. Nothing waits behind this
    /// answer for the panel to say it lit. A texture the app owns ([`PreviewTexture`]) answers it
    /// only once the GPU has finished writing the frame into it.
    Shown,
    /// The surface took no frame and the platform keeps showing its last one: the surface has no
    /// size, is covered, or a wait ran out its bound and gave up. A wait on the platform gives up after
    /// a second: the wait for a free buffer, or for the platform to take the surface's new
    /// configuration, which then goes on apart and every present skips until the platform has taken
    /// it. The wait for the GPU to be done with the frames before this one, all or all but the last, gives
    /// up after five, and the frame is not rendered. An app that drew no frame answers so too, having shown nothing either, and that
    /// is the one way a texture the app owns answers it.
    Skipped,
}

/// Where the platform's surface is: in the engine's hand, or with a configure the platform has not
/// answered, on the thread that configure runs on, which hands it back with the configure's answer.
/// Nothing touches a surface while it is being configured, so a call never queues behind the platform
/// on a lock of wgpu's.
enum Holding<S> {
    /// In hand, with no configure out.
    InHand(S),
    /// With a configure for a surface `size` in pixels, which the calls wait for until `until` and only
    /// look at after.
    Configuring { answer: mpsc::Receiver<(S, Result<()>)>, until: Instant, size: (u32, u32) },
    /// Gone with a configure that ended without handing it back, or that could not begin.
    Gone,
}

/// The app's preview surface, configured and ready to blit into. The engine holds one with the
/// platform's wrapper type erased ([`Box<dyn Swapchain + Send>`]); tests hold a script.
pub struct PreviewSurface<S: Swapchain = Box<dyn Swapchain + Send>> {
    swapchain: Holding<S>,
    choice: Choice,
    blit: Blit,
    size: (u32, u32),
    max_side: u32,
    /// The size the surface is configured at: the size of the last configure the platform took, and
    /// none while no configure has, the surface has no size, or one is out. It is kept apart from the
    /// size the surface was last seen at, so a configure that failed, which configured nothing, leaves
    /// the two apart, and the next present configures again.
    configured_at: Option<(u32, u32)>,
    /// Set once the surface is lost, so every later present answers the same without asking wgpu
    /// to use a surface it said is gone.
    lost: bool,
    /// How long a configure is waited for: [`CONFIGURE_BOUND`], which a test lengthens to tell a call
    /// that waits a bound of its own for a configure from one that waits only the configure's.
    configure_bound: Duration,
    /// A configure's failure that a question which does not wait took ([`Self::gone`]), kept for the next
    /// call that waits for the configure, as though that call had taken it.
    unread_failure: Option<CraftError>,
}

impl<S: Swapchain + Send + 'static> PreviewSurface<S> {
    /// Take the platform's surface, choose its configuration from what it supports on the core's
    /// `adapter`, make the blit pass for it, and configure it at the size the surface has now.
    /// This is an attach that did not ask to carry the composition's alpha.
    pub fn attach(swapchain: S, adapter: &wgpu::Adapter, device: &wgpu::Device) -> Result<Self> {
        Self::attach_with_alpha(swapchain, adapter, device, PreviewAlpha::default())
    }

    /// Take the platform's surface as [`PreviewSurface::attach`] does, for an attach that asked for
    /// `alpha`. The ask chooses the surface's alpha mode and what the pass writes for it, and a
    /// surface that offers no mode the ask takes is refused here, as [`CraftError::Gpu`], before it
    /// is configured. The surface keeps the ask in the pass it makes, which clears as
    /// [`crate::blit::clear_color`] says: an attach that asked to carry the composition's alpha
    /// leaves the bars transparent, and one that did not is exactly [`PreviewSurface::attach`].
    pub fn attach_with_alpha(swapchain: S, adapter: &wgpu::Adapter, device: &wgpu::Device, alpha: PreviewAlpha) -> Result<Self> {
        Self::attach_on(Platform::current(), swapchain, adapter, device, alpha)
    }

    /// The attach, choosing by `platform`'s rules: the build's own platform for every attach that
    /// ships, and each platform in turn for the tests, which hold a phone's whole attach — its choice,
    /// its refusal and what it draws — on the machine they run on.
    fn attach_on(platform: Platform, swapchain: S, adapter: &wgpu::Adapter, device: &wgpu::Device, alpha: PreviewAlpha) -> Result<Self> {
        let size = swapchain.current_size();
        let choice = Choice::from_capabilities_with_alpha(platform, &swapchain.capabilities(adapter), alpha)?;
        let blit = Blit::new_with_alpha(device, choice.format, choice.output, alpha)?;
        let max_side = device.limits().max_texture_dimension_2d;
        let mut surface = Self {
            swapchain: Holding::InHand(swapchain),
            choice,
            blit,
            size,
            max_side,
            configured_at: None,
            lost: false,
            configure_bound: CONFIGURE_BOUND,
            unread_failure: None,
        };
        // A configure the platform holds past its bound leaves the surface attached, and its presents
        // skip until the platform answers.
        surface.reconfigure(device)?;
        Ok(surface)
    }

    /// What the surface is configured with, apart from its size.
    #[must_use]
    pub const fn choice(&self) -> Choice {
        self.choice
    }

    /// The size the surface's swapchain last reported, which a present configures the surface at before
    /// it draws; a surface of no pixels is unconfigured until it has some.
    #[must_use]
    pub const fn size(&self) -> (u32, u32) {
        self.size
    }

    /// Configure the surface for its current size, or note it has none, and answer whether the
    /// platform has taken the configuration, as [`Self::settled`] does. The surface goes to a thread of
    /// its own for the configure, which the call waits for until [`Self::configure_bound`] runs out.
    fn reconfigure(&mut self, device: &wgpu::Device) -> Result<bool> {
        // What was configured goes as a configure begins: nothing is configured until this one succeeds.
        self.configured_at = None;
        let Some(configuration) = self.choice.configuration(self.size, self.max_side) else {
            return Ok(true);
        };
        // wgpu's configure first waits for every submission to finish, and fails should one be made
        // meanwhile (`wgpu-core: src/device/resource.rs:5338-5352`). The engine's thread drains the device
        // here, and submits nothing while it waits for the configure's answer, so a configure the platform
        // takes within the bound meets no submission, and a GPU still busy with an earlier frame holds the
        // engine here rather than the thread apart, where the engine's next call could overtake it.
        drained(device)?;
        let swapchain = match std::mem::replace(&mut self.swapchain, Holding::Gone) {
            Holding::InHand(swapchain) => swapchain,
            // Every caller has settled the configure before it, so the surface is in hand; were it not,
            // the configure still out is kept, and the call answers as one still waiting for it.
            out => {
                self.swapchain = out;
                return self.settled();
            }
        };
        let until = Instant::now() + self.configure_bound;
        let (answer, answered) = mpsc::sync_channel(1);
        let device = device.clone();
        let configuring = thread::Builder::new().name(CONFIGURE_THREAD.to_string()).spawn(move || {
            let configured = guarded(|| configure_apart(&swapchain, &device, &configuration)).flatten();
            // The device goes before the surface is handed back, so this thread holds nothing of the GPU
            // once the call has the answer: a device's last hold is what lets go of what a surface was
            // made from.
            drop(device);
            if let Err(mpsc::SendError((unwanted, _))) = answer.send((swapchain, configured)) {
                // The surface was let go while the platform held its configure: it goes here, behind the
                // guard the engine lets a surface go behind.
                let _ = guarded(move || drop(unwanted));
            }
        });
        if configuring.is_err() {
            // The surface went with the thread that never started: nothing is left to preview into, which
            // is what a lost surface answers.
            self.lost = true;
            return Err(Fault::Lost.error());
        }
        self.swapchain = Holding::Configuring { answer: answered, until, size: self.size };
        self.settled()
    }

    /// Whether the surface is in hand: `true` once any configure begun before has answered — its
    /// failure answered here, the surface back in hand either way — and `false` while the platform still
    /// holds it. A configure is waited for until its bound, counted from when it began, has run out, and
    /// only looked at after, so no call waits on the platform for one configure longer than
    /// [`CONFIGURE_BOUND`], and the calls after the one that began it do not wait for it at all.
    fn settled(&mut self) -> Result<bool> {
        if let Some(failed) = self.unread_failure.take() {
            return Err(failed);
        }
        self.answered(|until| until.saturating_duration_since(Instant::now()))
    }

    /// Take a configure's answer once it has come within the wait `wait` gives from its deadline, as
    /// [`Self::settled`] says: a zero wait takes an answer already sent and waits for none.
    fn answered(&mut self, wait: impl FnOnce(Instant) -> Duration) -> Result<bool> {
        let Holding::Configuring { answer, until, size } = &self.swapchain else {
            return if matches!(self.swapchain, Holding::InHand(_)) { Ok(true) } else { Err(Fault::Lost.error()) };
        };
        let size = *size;
        match answer.recv_timeout(wait(*until)) {
            Ok((swapchain, configured)) => {
                self.swapchain = Holding::InHand(swapchain);
                configured?;
                self.configured_at = Some(size);
                Ok(true)
            }
            Err(mpsc::RecvTimeoutError::Timeout) => Ok(false),
            // The thread ended without handing the surface back, which only one that died outside its
            // guard does: nothing is left to preview into.
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                self.swapchain = Holding::Gone;
                self.lost = true;
                Err(Fault::Lost.error())
            }
        }
    }

    /// Whether the object behind the surface is gone: the surface found lost, gone with a configure that
    /// never handed it back, or gone as the platform's swapchain says ([`Swapchain::gone`]). A configure's
    /// answer already sent is taken first, without waiting, and a failure it carries is kept for the next
    /// call that waits for the configure, which answers it. A surface the platform still holds for a
    /// configure is not asked, so the question never waits on the platform, and it reads as not gone.
    pub fn gone(&mut self) -> bool {
        if matches!(self.swapchain, Holding::Configuring { .. })
            && let Err(failed) = self.answered(|_| Duration::ZERO)
        {
            self.unread_failure = Some(failed);
        }
        self.lost
            || match &self.swapchain {
                Holding::InHand(swapchain) => swapchain.gone(),
                Holding::Configuring { .. } => false,
                Holding::Gone => true,
            }
    }

    /// The surface's size now, once it is in hand, or nothing while the platform still holds a configure.
    fn live_size(&mut self) -> Result<Option<(u32, u32)>> {
        Ok(match (self.settled()?, &self.swapchain) {
            (true, Holding::InHand(swapchain)) => Some(swapchain.current_size()),
            _ => None,
        })
    }

    /// Draw `frame` into the surface, aspect-fit, and present it.
    ///
    /// A surface that is outdated is configured again and answers [`CraftError::Gpu`], so the app's
    /// next present works; a lost one answers the same error until the app attaches a new surface.
    /// Any error the device reports while the frame is acquired, drawn or shown answers it too.
    /// A configure the platform has not taken within the engine's second (`CONFIGURE_BOUND`) answers
    /// [`Presented::Skipped`] instead, and so does every present after it until the platform has
    /// taken it, without waiting for it again; the present after that asks the surface for a frame.
    /// A configure that failed configured nothing, and the present after its refusal configures again.
    /// None of these stops the session or panics, and the frame is simply not shown.
    pub fn present(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, frame: &wgpu::Texture) -> Result<Presented> {
        if self.lost {
            return Err(Fault::Lost.error());
        }
        // A configure an earlier call began that the platform still holds: no frame can be taken from a
        // surface being configured, so this one is skipped and the platform keeps showing its last.
        let Some(size) = self.live_size()? else {
            return Ok(Presented::Skipped);
        };
        // §17: a layer or window resized between presents is found here first, from the handle's
        // live size — a CAMetalLayer resized with no error ever reaching wgpu, and a window resized
        // before an acquire could say so: configure again for the new size, answer `Gpu`, and the
        // next present draws. A surface with nothing configured — one that only now has a size, or
        // whose last configure failed, which that configure's own call answered — is no resize: it
        // configures and draws this frame.
        let was_configured = self.configured_at.is_some();
        self.size = size;
        // The size a configure is made at, or none for a size of no pixels, which has no configuration.
        let wanted = self.choice.configuration(size, self.max_side).map(|_| size);
        if self.configured_at != wanted {
            if !self.reconfigure(device)? {
                return Ok(Presented::Skipped);
            }
            if self.configured_at.is_none() {
                // A surface that has no size, whether it never had one or has just lost it: nothing
                // there can show a frame, so this present skips, as any present on it does.
                return Ok(Presented::Skipped);
            }
            if was_configured {
                return Err(Fault::Outdated.error());
            }
        } else if self.configured_at.is_none() {
            return Ok(Presented::Skipped);
        }
        // wgpu reports an acquire that fails validation to the device's error scopes, and panics
        // when none is open.
        let current = match &self.swapchain {
            Holding::InHand(swapchain) => validated(device, "acquiring the preview frame", || swapchain.acquire())?,
            // Settled above, and every configure since has answered, so the surface is in hand.
            Holding::Configuring { .. } | Holding::Gone => return Ok(Presented::Skipped),
        };
        match acquire(current) {
            Ok(Acquired::Texture { texture, reconfigure }) => self.show(device, queue, frame, texture, reconfigure),
            Ok(Acquired::Skipped) => Ok(Presented::Skipped),
            Err(fault) => {
                match fault {
                    Fault::Lost => self.lost = true,
                    // The resize wgpu itself saw: take the live size with it, so the frame the
                    // next present draws goes into a surface configured for the size it has.
                    Fault::Outdated => {
                        if let Some(size) = self.live_size()? {
                            self.size = size;
                        }
                        if !self.reconfigure(device)? {
                            return Ok(Presented::Skipped);
                        }
                    }
                    Fault::Validation => {}
                }
                Err(fault.error())
            }
        }
    }

    /// Draw `frame` into `taken`, aspect-fit, and show it, then configure the surface again when it
    /// asked to be (`reconfigure`): the frame is shown whether or not the platform takes that
    /// configuration within its bound. A frame that fails to draw is not shown: it is discarded, and the
    /// surface keeps its last frame instead of showing one the pass never finished. Showing and
    /// discarding report to the device's error scopes too, so both happen inside one.
    fn show(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, frame: &wgpu::Texture, taken: impl Taken, reconfigure: bool) -> Result<Presented> {
        let blit = &self.blit;
        validated(device, "presenting the preview frame", || {
            let target = taken.texture();
            let drawn = blit.draw(device, queue, frame, &target.create_view(&wgpu::TextureViewDescriptor::default()), (target.width(), target.height()));
            if drawn.is_ok() {
                taken.show(queue);
            }
            drawn
        })??;
        if reconfigure {
            self.reconfigure(device)?;
        }
        Ok(Presented::Shown)
    }
}

/// How long a wait for the GPU lasts at most: a present's for the frames before its own, and for its own
/// write into an app's texture, the one a target makes before it lets the texture's memory go, and those a
/// surface makes before a configure. Each runs behind everything the queue held before it, the
/// composition's own render among them, so the bound is far above any one frame's work: it is there
/// only so that a device that has stopped answering hands the waiting thread back rather than holding
/// it for ever. A frame that does take the GPU longer costs a platform's surface the frame after it, which
/// is skipped, and no error.
pub(crate) const WRITE_BOUND: Duration = Duration::from_secs(5);

/// An app's texture and what keeps its memory alive, held as one from the moment the target takes
/// them, so that the memory is let go only after the texture and only once every write into it has
/// retired: on a refused attach, a detach, another attach, a suspend, a lost device and the engine's
/// end alike.
pub(crate) struct Backing {
    /// Declared before `holder`, so the texture is let go first.
    texture: wgpu::Texture,
    /// What the platform hands in to keep the texture's memory alive, the app's own object behind it.
    holder: Box<dyn Send>,
    /// The last write into the texture not yet seen to retire, with the device to wait on it with: set
    /// by a present until its wait is met, and kept by one whose wait ran out or was refused. The queue
    /// runs in order, so the last write retires after every write before it.
    unretired: Option<(wgpu::Device, wgpu::SubmissionIndex)>,
}

impl Backing {
    /// Hold `texture` and `holder` as one, with no write into the texture yet.
    pub(crate) fn new(texture: wgpu::Texture, holder: Box<dyn Send>) -> Self {
        Self { texture, holder, unretired: None }
    }

    /// Wait, for at most [`WRITE_BOUND`], for the last write into the texture to retire, and forget it
    /// once it has. A write wgpu says is not done is kept, so the next wait asks for it again.
    fn retire(&mut self) -> Result<()> {
        let Some((device, write)) = &self.unretired else { return Ok(()) };
        let waited = wait_for_gpu(device, Some(write.clone()), WRITE_BOUND).and_then(written);
        if waited.is_ok() {
            self.unretired = None;
        }
        waited
    }
}

impl Drop for Backing {
    /// Let the texture go, then the holder, once the last write has retired. While the wait runs the
    /// holder is set aside where nothing drops it, and handed back only once the wait was met: a wait
    /// that runs out its bound, that wgpu refuses or that the device fails in, or one that cannot be made
    /// because the thread is already unwinding (a second panic would abort the process), leaves the app's
    /// memory held for the life of the process rather than let go under a write the GPU may still make. The
    /// bound ends a wait on a device that no longer answers, so a detach is held up by it at most.
    fn drop(&mut self) {
        if self.unretired.is_none() {
            return;
        }
        let holder = ManuallyDrop::new(std::mem::replace(&mut self.holder, Box::new(())));
        if !std::thread::panicking() && self.retire().is_ok() {
            self.holder = ManuallyDrop::into_inner(holder);
        }
    }
}

/// A texture the app owns, made over memory its own compositor reads, which every present draws into
/// on the GPU (§17). Only a surface makes a [`wgpu::SurfaceTexture`], so no [`Swapchain`] can stand for
/// such a texture: it is a target of its own beside [`PreviewSurface`], drawn through the same
/// [`Blit`]. The frame is drawn as an Android attach that asked to carry the composition's alpha draws
/// it: aspect-fit, in its own premultiplied colour and alpha, between transparent bars. A present
/// answers only once the GPU has finished writing the texture, so the app may hand the memory to its
/// compositor as soon as it hears the answer, and the memory is let go only after the texture, once
/// every write into it has retired.
///
/// The texture never changes size: an app that wants another size attaches another texture.
pub struct PreviewTexture {
    backing: Backing,
    blit: Blit,
}

impl PreviewTexture {
    /// The one format the target is drawn in: a 32BGRA pixel buffer's, as Metal reads one, and the
    /// format iOS's layer preview draws in.
    pub const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Bgra8Unorm;

    /// What the target is drawn with, as [`PreviewSurface::choice`] names a surface's: its format, the
    /// premultiplied alpha whatever reads the texture takes it in, and the pass that writes the frame so.
    pub const CHOICE: Choice = Choice { format: Self::FORMAT, alpha_mode: wgpu::CompositeAlphaMode::PreMultiplied, output: Output::Premultiplied };

    /// Take `texture`, made on `device`, as the target every later present draws into, and keep
    /// `holder` until the target is dropped. A texture in another format than [`Self::FORMAT`], or made
    /// without `RENDER_ATTACHMENT`, is refused as [`CraftError::InvalidParams`] naming what it lacks,
    /// before anything is made on the device: the app made it, and only the app can make one the pass
    /// draws into. A refused texture is let go before its holder, as a dropped target's is.
    pub fn attach(texture: wgpu::Texture, holder: Box<dyn Send>, device: &wgpu::Device) -> Result<Self> {
        Self::on(Backing::new(texture, holder), device)
    }

    /// The attach of a texture already held with its holder, so that no way out of it lets them go in
    /// any other order.
    pub(crate) fn on(backing: Backing, device: &wgpu::Device) -> Result<Self> {
        let texture = &backing.texture;
        if texture.format() != Self::FORMAT {
            return Err(CraftError::invalid_params(format!("the preview texture is {:?}; only {:?} is drawn into", texture.format(), Self::FORMAT)));
        }
        if !texture.usage().contains(wgpu::TextureUsages::RENDER_ATTACHMENT) {
            return Err(CraftError::invalid_params("the preview texture was made without RENDER_ATTACHMENT, so it cannot be drawn into"));
        }
        let blit = Blit::new_with_alpha(device, Self::FORMAT, Self::CHOICE.output, PreviewAlpha::Premultiplied)?;
        Ok(Self { backing, blit })
    }

    /// The texture's size in pixels.
    #[must_use]
    pub fn size(&self) -> (u32, u32) {
        (self.backing.texture.width(), self.backing.texture.height())
    }

    /// Draw `frame` into the texture, aspect-fit, and answer [`Presented::Shown`] once the GPU has
    /// finished the draw's own submission, and so everything the queue held before it. A texture or
    /// frame the pass cannot draw with answers [`CraftError::Gpu`] in the device's words, a texture
    /// destroyed through another handle among them, and so does a wait that runs out its bound, that
    /// wgpu refuses or that the device fails in. None leaves the target unusable: the next present draws
    /// again, and a write not seen to retire is waited for again before the texture's memory is let go.
    pub fn present(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, frame: &wgpu::Texture) -> Result<Presented> {
        let (blit, texture, size) = (&self.blit, &self.backing.texture, self.size());
        let write = validated(device, "presenting into the preview texture", || {
            blit.draw(device, queue, frame, &texture.create_view(&wgpu::TextureViewDescriptor::default()), size)
        })??;
        self.backing.unretired = Some((device.clone(), write));
        self.backing.retire().map(|()| Presented::Shown)
    }
}

/// Configure `swapchain` with `configuration` on `device`, on the thread apart that holds it, draining the
/// device again first: once a call has stopped waiting for the configure, the engine goes on to its next
/// calls, an export's threads among them, which submit on the same device, so a thread that starts late
/// would otherwise begin wgpu's own wait behind them and fail it. A submission made between this drain
/// and wgpu's check still fails the configure, as `DeviceError`, and the next present configures again:
/// no submission waits for a configure.
fn configure_apart<S: Swapchain>(swapchain: &S, device: &wgpu::Device, configuration: &wgpu::SurfaceConfiguration) -> Result<()> {
    drained(device)?;
    validated(device, "configuring the preview surface", || swapchain.configure(device, configuration))
}

/// Wait, for at most [`WRITE_BOUND`], for every submission on `device` to finish, before a configure.
fn drained(device: &wgpu::Device) -> Result<()> {
    gpu_waited(wait_for_gpu(device, None, WRITE_BOUND)?, "waiting for the GPU before configuring the preview surface")
}

/// What a wait for the GPU to finish writing an app's texture comes to: nothing when it was met, and
/// otherwise [`CraftError::Gpu`] in wgpu's own words.
fn written(waited: Waited) -> Result<()> {
    gpu_waited(waited, "waiting for the GPU to write the preview texture")
}

/// How a wait for the GPU ended, as wgpu says it: met, out of time, or refused.
pub(crate) type Waited = std::result::Result<wgpu::PollStatus, wgpu::PollError>;

/// Wait, for at most `bound`, for the GPU to finish `submission` and all that went before it, or, with none
/// named, all that was submitted on `device`.
pub(crate) fn wait_for_gpu(device: &wgpu::Device, submission: Option<wgpu::SubmissionIndex>, bound: Duration) -> Result<Waited> {
    unless_the_device_fails(|| device.poll(wgpu::PollType::Wait { submission_index: submission, timeout: Some(bound) }))
}

/// How `wait` ended, or [`CraftError::Gpu`] for a device that failed meanwhile, a lost one above all. wgpu
/// 30's `Device::poll` panics with a device's failure (`wgpu: src/backend/wgpu_core.rs:1916-1926`), which
/// past here would answer as `Internal`, a fault of the engine's, where a caller is to draw again or attach
/// once the GPU is back.
pub(crate) fn unless_the_device_fails(wait: impl FnOnce() -> Waited) -> Result<Waited> {
    guarded(wait).map_err(|failure| CraftError::gpu(format!("the device failed while the GPU was waited for: {failure}")))
}

/// What a wait for the GPU comes to: nothing when it was met, and otherwise [`CraftError::Gpu`] in wgpu's
/// own words, after what was `waiting`.
pub(crate) fn gpu_waited(waited: Waited, waiting: &str) -> Result<()> {
    waited.map(drop).map_err(|failure| CraftError::gpu(format!("{waiting}: {failure}")))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::blit::tests::{assert_matches, frame as texels, ramp_frame, reference, target};
    use crate::gpu::GpuDevice;
    use crate::gpu_refusal::GpuRefusal;
    use crate::testing::{BOTH, EVERYTHING, Gate, MODES, Rig, Scripted, caps, eventually, gpu_and_rig, read_back, refusal, refuse, rig, texture};
    use std::cell::Cell;
    use std::sync::{Arc, Mutex};

    /// §17's formats: `Bgra8Unorm` on iOS, `Rgba8Unorm` on Android, never sRGB, each only when the
    /// surface lists it, whatever order it lists them in.
    #[test]
    fn the_format_is_the_platforms_and_never_srgb() {
        let ios = Choice::from_capabilities(Platform::Ios, &caps(&BOTH, &MODES, &EVERYTHING)).expect("iOS lists Bgra8Unorm");
        assert_eq!(ios.format, wgpu::TextureFormat::Bgra8Unorm);
        let android = Choice::from_capabilities(Platform::Android, &caps(&BOTH, &MODES, &EVERYTHING)).expect("Android lists Rgba8Unorm");
        assert_eq!(android.format, wgpu::TextureFormat::Rgba8Unorm);
        // A desktop takes Bgra8Unorm first and Rgba8Unorm if that is all it has.
        let host = Choice::from_capabilities(Platform::Host, &caps(&BOTH, &MODES, &EVERYTHING)).expect("a host lists both");
        assert_eq!(host.format, wgpu::TextureFormat::Bgra8Unorm);
        let rgba_only = caps(&[wgpu::TextureFormat::Rgba8UnormSrgb, wgpu::TextureFormat::Rgba8Unorm], &MODES, &EVERYTHING);
        assert_eq!(Choice::from_capabilities(Platform::Host, &rgba_only).expect("a host takes Rgba8Unorm").format, wgpu::TextureFormat::Rgba8Unorm);
    }

    /// A surface that offers the platform's format only as sRGB, or not at all, answers `Gpu`
    /// naming both sides, never a configuration it did not offer.
    #[test]
    fn a_format_the_surface_does_not_offer_is_a_gpu_error() {
        let srgb_only = caps(&[wgpu::TextureFormat::Bgra8UnormSrgb], &MODES, &EVERYTHING);
        let error = Choice::from_capabilities(Platform::Ios, &srgb_only).expect_err("sRGB is not the format");
        assert_eq!(error, CraftError::gpu("the preview surface offers none of the formats [Bgra8Unorm], only [Bgra8UnormSrgb]"));
        // The other platform's format is no substitute.
        let error =
            Choice::from_capabilities(Platform::Android, &caps(&[wgpu::TextureFormat::Bgra8Unorm], &MODES, &EVERYTHING)).expect_err("Android wants Rgba8Unorm");
        assert_eq!(error, CraftError::gpu("the preview surface offers none of the formats [Rgba8Unorm], only [Bgra8Unorm]"));
    }

    /// Fifo is what is configured, whatever else the surface offers, and its absence is an error.
    #[test]
    fn the_present_mode_is_fifo_and_checked() {
        let choice = Choice::from_capabilities(Platform::Ios, &caps(&BOTH, &[wgpu::PresentMode::Mailbox, wgpu::PresentMode::Fifo], &EVERYTHING))
            .expect("Fifo is offered");
        let configuration = choice.configuration((100, 50), 16_384).expect("a surface with a size");
        assert_eq!(configuration.present_mode, wgpu::PresentMode::Fifo);
        let error = Choice::from_capabilities(Platform::Ios, &caps(&BOTH, &[wgpu::PresentMode::Mailbox], &EVERYTHING)).expect_err("no Fifo");
        assert_eq!(error, CraftError::gpu("the preview surface does not offer Fifo, only [Mailbox]"));
    }

    /// `PostMultiplied` where offered, else `Opaque`, else `Inherit`, the one mode Android's surfaces
    /// offer, and what is configured is what the pass writes for it: straight colour for
    /// `PostMultiplied`, an opaque picture for the other two, except on iOS, where Core Animation reads
    /// every non-opaque layer as premultiplied and the pass writes the frame as it is held.
    /// `PreMultiplied` alone is refused.
    #[test]
    fn the_alpha_mode_is_post_multiplied_else_opaque_else_inherited() {
        let choose = |alpha: &[wgpu::CompositeAlphaMode]| Choice::from_capabilities(Platform::Android, &caps(&BOTH, &MODES, alpha));
        let configured = |choice: Choice| choice.configuration((8, 8), 64).map(|c| c.alpha_mode);
        let post = choose(&EVERYTHING).expect("post-multiplied is offered");
        assert_eq!((post.alpha_mode, post.output), (wgpu::CompositeAlphaMode::PostMultiplied, Output::PostMultiplied));
        assert_eq!(configured(post), Some(wgpu::CompositeAlphaMode::PostMultiplied));
        let ios = Choice::from_capabilities(Platform::Ios, &caps(&BOTH, &MODES, &EVERYTHING)).expect("post-multiplied is offered");
        assert_eq!((ios.alpha_mode, ios.output), (wgpu::CompositeAlphaMode::PostMultiplied, Output::Premultiplied));
        let ios_opaque = Choice::from_capabilities(Platform::Ios, &caps(&BOTH, &MODES, &[wgpu::CompositeAlphaMode::Opaque])).expect("opaque is offered");
        assert_eq!((ios_opaque.alpha_mode, ios_opaque.output), (wgpu::CompositeAlphaMode::Opaque, Output::Opaque));
        let opaque =
            choose(&[wgpu::CompositeAlphaMode::Inherit, wgpu::CompositeAlphaMode::PreMultiplied, wgpu::CompositeAlphaMode::Opaque]).expect("opaque is offered");
        assert_eq!((opaque.alpha_mode, opaque.output), (wgpu::CompositeAlphaMode::Opaque, Output::Opaque));
        assert_eq!(configured(opaque), Some(wgpu::CompositeAlphaMode::Opaque));
        // What Android's Vulkan loader reports for every surface.
        let android = choose(&[wgpu::CompositeAlphaMode::Inherit]).expect("an Android surface attaches");
        assert_eq!((android.alpha_mode, android.output), (wgpu::CompositeAlphaMode::Inherit, Output::Opaque));
        assert_eq!(configured(android), Some(wgpu::CompositeAlphaMode::Inherit));
        let error = choose(&[wgpu::CompositeAlphaMode::PreMultiplied]).expect_err("none of the three");
        assert_eq!(error, CraftError::gpu("the preview surface offers none of the alpha modes [PostMultiplied, Opaque, Inherit], only [PreMultiplied]"));
    }

    /// What each ask chooses from what a surface may offer, on each platform's rows. An attach that did
    /// not ask chooses what it always did, refusals included, and a choice made with no ask is one made
    /// with the default. An Android attach that asked to carry the composition's alpha takes
    /// `PreMultiplied`, else `Inherit`, written premultiplied under either, whatever order the surface
    /// lists them in; it never takes `PostMultiplied` or `Opaque`, so a surface that offers neither of
    /// its own two modes is refused, naming them. iOS and the host choose the same for either ask.
    #[test]
    fn the_ask_picks_the_alpha_mode_and_never_falls_back() {
        use wgpu::CompositeAlphaMode as Mode;
        let choose = |platform: Platform, offered: &[Mode], alpha: PreviewAlpha| {
            Choice::from_capabilities_with_alpha(platform, &caps(&BOTH, &MODES, offered), alpha).map(|choice| (choice.alpha_mode, choice.output))
        };
        let android = |offered: &[Mode], alpha: PreviewAlpha| choose(Platform::Android, offered, alpha);
        let refused =
            |wanted: &str, offered: &str| Err(CraftError::gpu(format!("the preview surface offers none of the alpha modes {wanted}, only {offered}")));

        // An Android attach that did not ask: the rows, and the order, it always chose by.
        let unasked = "[PostMultiplied, Opaque, Inherit]";
        assert_eq!(android(&[Mode::Inherit], PreviewAlpha::Opaque), Ok((Mode::Inherit, Output::Opaque)));
        assert_eq!(android(&[Mode::PreMultiplied], PreviewAlpha::Opaque), refused(unasked, "[PreMultiplied]"));
        assert_eq!(android(&[Mode::Inherit, Mode::PostMultiplied], PreviewAlpha::Opaque), Ok((Mode::PostMultiplied, Output::PostMultiplied)));
        assert_eq!(android(&[Mode::Opaque], PreviewAlpha::Opaque), Ok((Mode::Opaque, Output::Opaque)));
        assert_eq!(android(&[], PreviewAlpha::Opaque), refused(unasked, "[]"));

        // An Android attach that asked: a mode that carries premultiplied alpha, or no attach at all.
        let asked = "[PreMultiplied, Inherit]";
        assert_eq!(android(&[Mode::Inherit], PreviewAlpha::Premultiplied), Ok((Mode::Inherit, Output::Premultiplied)));
        assert_eq!(android(&[Mode::PreMultiplied], PreviewAlpha::Premultiplied), Ok((Mode::PreMultiplied, Output::Premultiplied)));
        assert_eq!(
            android(&[Mode::Inherit, Mode::PreMultiplied], PreviewAlpha::Premultiplied),
            Ok((Mode::PreMultiplied, Output::Premultiplied)),
            "the surface's own premultiplied mode comes before the window's"
        );
        assert_eq!(
            android(&[Mode::PostMultiplied, Mode::Inherit], PreviewAlpha::Premultiplied),
            Ok((Mode::Inherit, Output::Premultiplied)),
            "a mode that reads straight colour is never taken"
        );
        assert_eq!(android(&EVERYTHING, PreviewAlpha::Premultiplied), Ok((Mode::PreMultiplied, Output::Premultiplied)));
        assert_eq!(
            android(&[Mode::PostMultiplied, Mode::Opaque], PreviewAlpha::Premultiplied),
            refused(asked, "[PostMultiplied, Opaque]"),
            "neither the straight mode nor the opaque one stands in for what was asked"
        );
        assert_eq!(android(&[Mode::Opaque], PreviewAlpha::Premultiplied), refused(asked, "[Opaque]"));
        assert_eq!(android(&[], PreviewAlpha::Premultiplied), refused(asked, "[]"));

        // Whatever a surface offers: no ask is the default ask on every platform, and iOS and the host
        // answer one ask as they answer the other.
        let offers: [&[Mode]; 7] = [
            &[Mode::Inherit],
            &[Mode::PreMultiplied],
            &[Mode::PostMultiplied, Mode::Inherit],
            &[Mode::Opaque],
            &[Mode::PostMultiplied, Mode::Opaque],
            &EVERYTHING,
            &[],
        ];
        for offered in offers {
            for platform in [Platform::Ios, Platform::Android, Platform::Host] {
                let quiet = Choice::from_capabilities(platform, &caps(&BOTH, &MODES, offered)).map(|choice| (choice.alpha_mode, choice.output));
                assert_eq!(quiet, choose(platform, offered, PreviewAlpha::Opaque), "{platform:?} offered {offered:?}: no ask is the default ask");
            }
            for platform in [Platform::Ios, Platform::Host] {
                assert_eq!(
                    choose(platform, offered, PreviewAlpha::Premultiplied),
                    choose(platform, offered, PreviewAlpha::Opaque),
                    "{platform:?} offered {offered:?}: the ask settles nothing here"
                );
            }
        }
        // And what they answer is what they always chose: iOS's translucent layer written premultiplied,
        // the host's straight, `Opaque` and `Inherit` opaque on both, and a refusal in the rows every
        // platform had.
        assert_eq!(choose(Platform::Ios, &EVERYTHING, PreviewAlpha::Premultiplied), Ok((Mode::PostMultiplied, Output::Premultiplied)));
        assert_eq!(choose(Platform::Host, &EVERYTHING, PreviewAlpha::Premultiplied), Ok((Mode::PostMultiplied, Output::PostMultiplied)));
        for platform in [Platform::Ios, Platform::Host] {
            assert_eq!(choose(platform, &[Mode::Opaque], PreviewAlpha::Premultiplied), Ok((Mode::Opaque, Output::Opaque)), "{platform:?}");
            assert_eq!(choose(platform, &[Mode::Inherit], PreviewAlpha::Premultiplied), Ok((Mode::Inherit, Output::Opaque)), "{platform:?}");
            assert_eq!(choose(platform, &[Mode::PreMultiplied], PreviewAlpha::Premultiplied), refused(unasked, "[PreMultiplied]"), "{platform:?}");
        }
    }

    /// The ask an attach makes reaches the surface it attaches, on each platform's rows, from a surface
    /// that offers what Android's do. The choice is the ask's own, and what is drawn is what the ask
    /// says: a frame of another aspect, with soft alpha, reaches an Android attach that asked to carry
    /// the composition's alpha as its own premultiplied bytes between transparent bars, and one that
    /// did not as the frame over black between opaque black bars. iOS and the host write the frame
    /// over black under `Inherit` whichever was asked, and their bars alone follow the ask. The attach
    /// every platform's maker makes is this build's platform with the ask it was handed, and an attach
    /// that names no ask is this build's platform at the default.
    #[test]
    fn the_ask_reaches_the_attached_surface_its_picture_and_its_bars() {
        let rig = rig();
        // Premultiplied (64, 32, 0) at alpha 128, twice as wide as it is tall: bars above and below.
        let source = texels(&rig, 8, 4, |_, _| [64, 32, 0, 128]);
        let inherit_alone = || {
            let scripted = Scripted::new((8, 8), []);
            scripted.set_caps(caps(&BOTH, &MODES, &[wgpu::CompositeAlphaMode::Inherit]));
            scripted
        };
        let drawn = |surface: PreviewSurface<Scripted>| bar_and_picture(&rig, surface, &source);
        let attached = |platform: Platform, alpha: PreviewAlpha| {
            let scripted = inherit_alone();
            let surface = PreviewSurface::attach_on(platform, scripted.clone(), &rig.adapter, &rig.device, alpha).expect("every ask takes Inherit");
            let choice = Choice::from_capabilities_with_alpha(platform, &scripted.capabilities(&rig.adapter), alpha).expect("every ask takes Inherit");
            assert_eq!(surface.choice(), choice, "{platform:?} {alpha:?}: the choice is the ask's");
            drawn(surface)
        };
        let (black_bar, over_black) = (Some([0, 0, 0, 255]), Some([64, 32, 0, 255]));
        let (clear_bar, carried) = (Some([0, 0, 0, 0]), Some([64, 32, 0, 128]));
        assert_eq!(attached(Platform::Android, PreviewAlpha::Premultiplied), (clear_bar, carried), "an Android attach that asked");
        assert_eq!(attached(Platform::Android, PreviewAlpha::Opaque), (black_bar, over_black), "an Android attach that did not ask");
        for platform in [Platform::Ios, Platform::Host] {
            assert_eq!(attached(platform, PreviewAlpha::Premultiplied), (clear_bar, over_black), "{platform:?}: only the bars follow the ask");
            assert_eq!(attached(platform, PreviewAlpha::Opaque), (black_bar, over_black), "{platform:?}");
        }
        for alpha in [PreviewAlpha::Premultiplied, PreviewAlpha::Opaque] {
            let named = PreviewSurface::attach_with_alpha(inherit_alone(), &rig.adapter, &rig.device, alpha).expect("every ask takes Inherit");
            assert_eq!(drawn(named), attached(Platform::current(), alpha), "{alpha:?}: a maker's attach is this build's platform with its ask");
        }
        let quiet = PreviewSurface::attach(inherit_alone(), &rig.adapter, &rig.device).expect("an attach that names no ask takes Inherit");
        assert_eq!(drawn(quiet), attached(Platform::current(), PreviewAlpha::Opaque), "an attach that names no ask is the default ask");
    }

    /// A surface that offers neither mode an Android attach takes to carry the composition's alpha
    /// fails that attach, naming both, and is never configured; the same surface attaches for an
    /// attach that did not ask, as it always did, which is the other way the refusal leaves the app.
    #[test]
    fn attaching_to_carry_alpha_where_no_mode_carries_it_is_a_gpu_error() {
        let rig = rig();
        let scripted = Scripted::new((16, 16), []);
        scripted.set_caps(caps(&BOTH, &MODES, &[wgpu::CompositeAlphaMode::PostMultiplied, wgpu::CompositeAlphaMode::Opaque]));
        let refused = PreviewSurface::attach_on(Platform::Android, scripted.clone(), &rig.adapter, &rig.device, PreviewAlpha::Premultiplied).err();
        assert_eq!(
            refused,
            Some(CraftError::gpu("the preview surface offers none of the alpha modes [PreMultiplied, Inherit], only [PostMultiplied, Opaque]"))
        );
        assert!(scripted.configured().is_empty(), "a refused surface is never configured");
        let unasked = PreviewSurface::attach_on(Platform::Android, scripted.clone(), &rig.adapter, &rig.device, PreviewAlpha::Opaque)
            .expect("an attach that did not ask takes PostMultiplied");
        assert_eq!((unasked.choice().alpha_mode, unasked.choice().output), (wgpu::CompositeAlphaMode::PostMultiplied, Output::PostMultiplied));
        assert_eq!(scripted.configured(), [(16, 16)]);
    }

    /// The whole configuration at a size: the size is the surface's, cut to the device's limit, a
    /// size with no pixels configures nothing, and nothing else about it moves with the size.
    #[test]
    fn the_configuration_follows_the_size_and_nothing_else() {
        let choice = Choice { format: wgpu::TextureFormat::Bgra8Unorm, alpha_mode: wgpu::CompositeAlphaMode::PostMultiplied, output: Output::PostMultiplied };
        let first = choice.configuration((640, 480), 16_384).expect("a size");
        assert_eq!((first.width, first.height), (640, 480));
        let second = choice.configuration((1280, 720), 16_384).expect("a size");
        assert_eq!((second.width, second.height), (1280, 720));
        let same = wgpu::SurfaceConfiguration { width: 640, height: 480, ..second.clone() };
        assert_eq!(same, first, "only the size differs between sizes");
        assert_eq!(first.usage, wgpu::TextureUsages::RENDER_ATTACHMENT);
        assert_eq!(first.format, wgpu::TextureFormat::Bgra8Unorm);
        // One frame in flight, as the desktop app's window keeps it.
        assert_eq!(first.desired_maximum_frame_latency, 1);
        let cut = choice.configuration((40_000, 100), 16_384).expect("a size");
        assert_eq!((cut.width, cut.height), (16_384, 100));
        assert_eq!(choice.configuration((0, 480), 16_384), None);
        assert_eq!(choice.configuration((640, 0), 16_384), None);
    }

    /// A surface texture made offscreen, as a real surface's would be handed over: drawn into and
    /// read back, counting how often it was shown, and raising a device error as it is shown when told to.
    struct Offscreen<'a> {
        texture: wgpu::Texture,
        shown: &'a Cell<u32>,
        refuse: Option<&'a wgpu::Device>,
    }

    impl Taken for Offscreen<'_> {
        fn texture(&self) -> &wgpu::Texture {
            &self.texture
        }

        fn show(self, _: &wgpu::Queue) {
            self.shown.set(self.shown.get() + 1);
            if let Some(device) = self.refuse {
                refuse(device);
            }
        }
    }

    /// The corner and a pixel of the picture of the 8 by 8 texture `surface` hands over, once `frame`, twice
    /// as wide as it is tall, is drawn into it: the corner is a bar, which follows what the attach asked of
    /// the composition's alpha on every platform, so it tells one ask's surface from the other's.
    pub(crate) fn bar_and_picture<S: Swapchain + Send + 'static>(
        rig: &Rig,
        mut surface: PreviewSurface<S>,
        frame: &wgpu::Texture,
    ) -> (Option<[u8; 4]>, Option<[u8; 4]>) {
        let texture = target(rig, surface.choice().format, (8, 8));
        let shown = Cell::new(0);
        let taken = Offscreen { texture: texture.clone(), shown: &shown, refuse: None };
        assert_eq!(surface.show(&rig.device, &rig.queue, frame, taken, false), Ok(Presented::Shown));
        let pixels = read_back(rig, &texture);
        (pixels.first().copied(), pixels.get(4 * 8 + 4).copied())
    }

    /// A display frame for the tests that only need one to be there.
    fn frame(rig: &Rig) -> wgpu::Texture {
        texture(&rig.device, (4, 4), 1, wgpu::TextureFormat::Rgba8Unorm, wgpu::TextureUsages::TEXTURE_BINDING)
    }

    /// Attaching configures at the size the surface has, and the present that finds a new size
    /// configures again for it and answers `Gpu`, so the next frame draws at it (§17).
    #[test]
    fn attach_and_a_resized_surface_configure_the_surface() {
        let rig = rig();
        let scripted = Scripted::new((320, 240), []);
        let mut surface = PreviewSurface::attach(scripted.clone(), &rig.adapter, &rig.device).expect("the scripted surface attaches");
        assert_eq!(surface.size(), (320, 240), "the surface attaches at the size it reports");
        assert_eq!(scripted.configured(), [(320, 240)]);
        let outdated = CraftError::gpu("the preview surface changed size or format; it is configured again, so the next frame draws");
        scripted.set_size((640, 480));
        assert_eq!(surface.present(&rig.device, &rig.queue, &frame(&rig)), Err(outdated.clone()));
        scripted.set_size((240, 320));
        assert_eq!(surface.present(&rig.device, &rig.queue, &frame(&rig)), Err(outdated));
        assert_eq!(scripted.configured(), [(320, 240), (640, 480), (240, 320)], "one configuration per size");
        assert_eq!(scripted.acquired(), 0, "a present that finds a resize does not draw");
        // The platform's own choice from what the script offers, by the rule the attach uses: the
        // tests above pin that rule for each platform, and this one that attaching applies it.
        let choice = Choice::from_capabilities(Platform::current(), &scripted.capabilities(&rig.adapter)).expect("the script offers the platform's format");
        assert_eq!(surface.choice(), choice);
    }

    /// What a present answers once it asks the surface for a frame, from a script whose acquire answers
    /// a validation error: what tells a present that asked for a frame from one that skipped.
    const ASKED: &str = "the preview surface reported a validation error";

    /// Present a frame into `surface` on the rig's device.
    fn present_on(rig: &Rig, surface: &mut PreviewSurface<Scripted>) -> Result<Presented> {
        surface.present(&rig.device, &rig.queue, &frame(rig))
    }

    /// A script that answers its acquisitions from `acquisitions`, attached as a surface, and the platform
    /// that holds every configure of the script's from the attach's own on, when `at_attach`, or from
    /// the first after it.
    fn held(
        rig: &Rig,
        acquisitions: impl IntoIterator<Item = wgpu::CurrentSurfaceTexture>,
        at_attach: bool,
    ) -> (Scripted, Arc<Gate>, PreviewSurface<Scripted>) {
        let (scripted, platform) = (Scripted::new((16, 16), acquisitions), Arc::new(Gate::default()));
        if at_attach {
            scripted.hold_configures(platform.clone());
        }
        let surface = PreviewSurface::attach(scripted.clone(), &rig.adapter, &rig.device).expect("the scripted surface attaches");
        scripted.hold_configures(platform.clone());
        (scripted, platform, surface)
    }

    /// [`held`]'s surface resized, and the present that finds the new size, which answers `Skipped`
    /// while the platform still holds the configure it began.
    fn resized_while_held(rig: &Rig, acquisitions: impl IntoIterator<Item = wgpu::CurrentSurfaceTexture>) -> (Scripted, Arc<Gate>, PreviewSurface<Scripted>) {
        let (scripted, platform, mut surface) = held(rig, acquisitions, false);
        scripted.set_size((32, 16));
        let found = present_on(rig, &mut surface);
        assert_eq!(found, Ok(Presented::Skipped), "the present that found the new size waited for a configure the platform never answers");
        assert_eq!(scripted.configured(), [(16, 16)], "the platform still holds the configure the present began");
        (scripted, platform, surface)
    }

    /// Let the platform answer the configure `platform` holds, and check that the presents skip until
    /// it has, and that the first present after that asks `scripted` for a frame, with the surface
    /// configured as `configured` says.
    fn a_frame_is_asked_once_the_platform_answers(
        rig: &Rig,
        surface: &mut PreviewSurface<Scripted>,
        scripted: &Scripted,
        platform: &Gate,
        configured: &[(u32, u32)],
    ) {
        let acquired = scripted.acquired();
        platform.open();
        let asked = Err(CraftError::gpu(ASKED));
        let drew = eventually(|| {
            let answer = present_on(rig, surface);
            assert!(answer == Ok(Presented::Skipped) || answer == asked, "a present answered {answer:?} as the platform answered the configure");
            answer == asked
        });
        assert!(drew, "no present asked for a frame once the platform had answered the configure");
        assert_eq!((scripted.configured(), scripted.acquired()), (configured.to_vec(), acquired + 1));
    }

    /// The engine's bound on a configure, held with a platform whose configure never returns: the
    /// present that finds the new size answers `Skipped` while the platform still holds the configure
    /// it began; a present after it skips at once, waiting for that configure no longer than its own
    /// bound, though the surface's bound is an hour by then; neither asks the surface for a frame;
    /// and once the platform answers, a present asks for one from the surface it configured.
    #[test]
    fn a_present_answers_within_the_bound_while_the_platform_holds_its_configure() {
        let rig = rig();
        let (scripted, platform, mut surface) = resized_while_held(&rig, [wgpu::CurrentSurfaceTexture::Validation]);
        surface.configure_bound = Duration::from_secs(3600);
        assert_eq!(present_on(&rig, &mut surface), Ok(Presented::Skipped), "a present while the platform holds the configure");
        assert_eq!(scripted.configured(), [(16, 16)], "a present waited for the held configure past the bound it began with");
        assert_eq!(scripted.acquired(), 0, "a frame was asked of a surface the platform was still configuring");
        a_frame_is_asked_once_the_platform_answers(&rig, &mut surface, &scripted, &platform, &[(16, 16), (32, 16)]);
    }

    /// A surface let go while the platform holds its configure goes once the platform answers, on the
    /// configure's own thread: the platform's surface keeps a holder there until then, and none after.
    #[test]
    fn a_surface_let_go_while_the_platform_holds_its_configure_goes_once_the_platform_answers() {
        let (scripted, platform, surface) = resized_while_held(&rig(), []);
        drop(surface);
        assert_eq!(scripted.holders(), 2, "the configure's thread holds the platform's surface while the platform holds the configure");
        platform.open();
        assert!(eventually(|| scripted.holders() == 1), "the platform's surface was never let go once the platform answered");
    }

    /// The GPU's own work is waited for on the engine's thread before a configure is handed over: a
    /// present that configures right behind large draws answers only once they have finished, even with
    /// a bound of nothing, so the engine's next call cannot overtake a configure still waiting on the GPU.
    #[test]
    fn a_configuring_present_answers_once_the_gpus_earlier_work_has_finished() {
        let (mut preview, _gpu, rig) = large_target(&Arc::default());
        let scripted = Scripted::new((16, 16), []);
        let mut surface = PreviewSurface::attach(scripted.clone(), &rig.adapter, &rig.device).expect("the scripted surface attaches");
        surface.configure_bound = Duration::ZERO;
        for _ in 0..8 {
            draw_unwaited(&mut preview, &rig);
        }
        scripted.set_size((32, 16));
        let found = present_on(&rig, &mut surface);
        let idle = rig.device.poll(wgpu::PollType::Poll).is_ok_and(|status| status.is_queue_empty());
        assert!(found == Ok(Presented::Skipped) || found == Err(CraftError::gpu(SURFACE_CHANGED)), "the present that found the new size: {found:?}");
        assert!(idle, "the present answered with the GPU's earlier work still in flight");
    }

    /// The thread apart drains the device again just before it configures, so a configure it begins
    /// behind submissions made since the engine stopped waiting for it — a thread that starts late —
    /// still begins with nothing in flight.
    #[test]
    fn a_configure_apart_begins_once_the_gpus_work_has_finished() {
        let (mut preview, _gpu, rig) = large_target(&Arc::default());
        let scripted = Scripted::new((16, 16), []);
        let choice = Choice::from_capabilities(Platform::current(), &scripted.capabilities(&rig.adapter)).expect("the script offers the platform's format");
        let configuration = choice.configuration((16, 16), rig.device.limits().max_texture_dimension_2d).expect("a surface with a size");
        for _ in 0..8 {
            draw_unwaited(&mut preview, &rig);
        }
        assert_eq!(configure_apart(&scripted, &rig.device, &configuration), Ok(()));
        assert_eq!(scripted.busy_at_configure(), [false], "a configure began with the GPU's work still in flight");
    }

    /// A configure the platform answers only after its bound, and answers with a device error, refuses as
    /// `DeviceError` on the present that finds the answer: the presents before it skip, and the refusal
    /// carries the reason the configure's own words read.
    #[test]
    fn a_configure_the_platform_answers_late_with_an_error_refuses_as_device_error() {
        let rig = rig();
        let (scripted, platform, mut surface) = resized_while_held(&rig, []);
        scripted.refuse_configures(Some(rig.device.clone()));
        platform.open();
        let refused = eventually(|| {
            let answer = present_on(&rig, &mut surface);
            assert!(answer == Ok(Presented::Skipped) || answer.is_err(), "a present answered {answer:?} as the platform answered the configure");
            refusal(answer) == Some(GpuRefusal::DeviceError)
        });
        assert!(refused, "the configure's late failure never refused a present as DeviceError");
    }

    /// The gone question takes a configure's answer already sent, without waiting for one not yet sent: a
    /// configure answered past the bound for an object since gone reads as gone with no present between, and
    /// one answered with a device error still refuses the next present as `DeviceError`.
    #[test]
    fn the_gone_question_reads_a_configure_s_late_answer() {
        let rig = rig();
        let (gone, platform, mut surface) = resized_while_held(&rig, []);
        assert!(!surface.gone(), "a surface the platform holds read as gone");
        gone.set_gone();
        platform.open();
        assert!(eventually(|| surface.gone()), "the configure's answer, sent, was never read");
        let (failing, platform, mut surface) = resized_while_held(&rig, []);
        failing.refuse_configures(Some(rig.device.clone()));
        platform.open();
        let taken = eventually(|| !surface.gone() && matches!(surface.swapchain, Holding::InHand(_)));
        assert!(taken, "the configure's answer, sent, was never read");
        failing.refuse_configures(None);
        assert_eq!(refusal(present_on(&rig, &mut surface)), Some(GpuRefusal::DeviceError), "the gone question lost the configure's failure");
    }

    /// A configure that failed configured nothing, so the next present configures again before it asks for
    /// a frame, once the device takes configures again: for a surface's first size, which the present that
    /// found it answered `DeviceError` for, for a resize from a size it was configured at, and for the
    /// configure at the same size that follows an outdated frame. The present that configures again draws,
    /// as a surface's first configure does: the failure was the resize's answer.
    #[test]
    fn a_present_configures_again_after_a_configure_that_failed() {
        let rig = rig();
        for (attached_at, resized_to) in [((0, 0), (16, 16)), ((16, 16), (32, 16))] {
            let scripted = Scripted::new(attached_at, [wgpu::CurrentSurfaceTexture::Validation]);
            let mut surface = PreviewSurface::attach(scripted.clone(), &rig.adapter, &rig.device).expect("the scripted surface attaches");
            let before = scripted.configured();
            scripted.refuse_configures(Some(rig.device.clone()));
            scripted.set_size(resized_to);
            let failed = present_on(&rig, &mut surface);
            assert_eq!(refusal(failed), Some(GpuRefusal::DeviceError), "{attached_at:?} to {resized_to:?}: the configure that failed");
            scripted.refuse_configures(None);
            let retried = present_on(&rig, &mut surface);
            assert_eq!(retried, Err(CraftError::gpu(ASKED)), "{attached_at:?} to {resized_to:?}: the present after it configured again and asked for a frame");
            assert_eq!(scripted.configured(), [before, vec![resized_to, resized_to]].concat(), "{attached_at:?} to {resized_to:?}: configured again");
        }
        let scripted = Scripted::new((16, 16), [wgpu::CurrentSurfaceTexture::Outdated, wgpu::CurrentSurfaceTexture::Validation]);
        let mut surface = PreviewSurface::attach(scripted.clone(), &rig.adapter, &rig.device).expect("the scripted surface attaches");
        scripted.refuse_configures(Some(rig.device.clone()));
        assert_eq!(refusal(present_on(&rig, &mut surface)), Some(GpuRefusal::DeviceError), "the configure after the outdated frame failed");
        scripted.refuse_configures(None);
        assert_eq!(present_on(&rig, &mut surface), Err(CraftError::gpu(ASKED)), "after an outdated frame: the present after it asked for a frame");
        assert_eq!(scripted.configured(), [(16, 16); 3], "after an outdated frame: configured again at the same size");
    }

    /// An attach whose own configure the platform answers late, with a failure, leaves nothing configured:
    /// the present that finds the failure answers `DeviceError`, and the next configures again and asks
    /// for a frame.
    #[test]
    fn a_present_configures_again_after_an_attachs_late_failure() {
        let rig = rig();
        let (scripted, platform, mut surface) = held(&rig, [wgpu::CurrentSurfaceTexture::Validation], true);
        scripted.refuse_configures(Some(rig.device.clone()));
        platform.open();
        let refused = eventually(|| refusal(present_on(&rig, &mut surface)) == Some(GpuRefusal::DeviceError));
        assert!(refused, "the attach's late failure never refused a present as DeviceError");
        scripted.refuse_configures(None);
        assert_eq!(present_on(&rig, &mut surface), Err(CraftError::gpu(ASKED)), "the present after it configured again and asked for a frame");
        assert_eq!(scripted.configured(), [(16, 16), (16, 16)], "configured again at the size the attach failed at");
    }

    /// Every configure the surface begins is held to the bound, not only a resize's: an attach whose
    /// configure the platform holds attaches, and its presents skip; a frame the surface reports
    /// outdated answers `Skipped`, not the `Gpu` that promises the next frame draws; and a frame the
    /// surface marks suboptimal is shown. In each, no frame is asked of the surface until the platform
    /// answers, and the first present after it asks for one.
    #[test]
    fn a_configure_the_platform_holds_is_bounded_at_an_attach_and_after_an_outdated_or_suboptimal_frame() {
        let rig = rig();
        let (scripted, platform, mut attached) = held(&rig, [wgpu::CurrentSurfaceTexture::Validation], true);
        assert_eq!(present_on(&rig, &mut attached), Ok(Presented::Skipped), "a present into a surface the platform is configuring");
        assert_eq!((scripted.configured(), scripted.acquired()), (vec![], 0), "the attach's configure is still held, and no frame was asked");
        a_frame_is_asked_once_the_platform_answers(&rig, &mut attached, &scripted, &platform, &[(16, 16)]);

        let (scripted, platform, mut outdated) = held(&rig, [wgpu::CurrentSurfaceTexture::Outdated, wgpu::CurrentSurfaceTexture::Validation], false);
        assert_eq!(present_on(&rig, &mut outdated), Ok(Presented::Skipped), "an outdated frame whose configure the platform holds");
        assert_eq!((scripted.configured(), scripted.acquired()), (vec![(16, 16)], 1), "the configure after the outdated frame is still held");
        a_frame_is_asked_once_the_platform_answers(&rig, &mut outdated, &scripted, &platform, &[(16, 16), (16, 16)]);

        let (scripted, platform, mut suboptimal) = held(&rig, [wgpu::CurrentSurfaceTexture::Validation], false);
        let shown = Cell::new(0);
        let taken = Offscreen { texture: target(&rig, suboptimal.choice().format, (16, 16)), shown: &shown, refuse: None };
        let source = ramp_frame(&rig, 4, 4);
        assert_eq!(suboptimal.show(&rig.device, &rig.queue, &source, taken, true), Ok(Presented::Shown), "a suboptimal frame is shown");
        assert_eq!((shown.get(), scripted.configured()), (1, vec![(16, 16)]), "shown once, its configure still held");
        assert_eq!(present_on(&rig, &mut suboptimal), Ok(Presented::Skipped), "a present into a surface the platform is configuring");
        assert_eq!(scripted.acquired(), 0, "no frame was asked of a surface the platform was configuring");
        a_frame_is_asked_once_the_platform_answers(&rig, &mut suboptimal, &scripted, &platform, &[(16, 16), (16, 16)]);
    }

    /// A surface with no size is not configured, presents skip without asking the surface for a
    /// frame, and its first size brings it back.
    #[test]
    fn a_surface_with_no_size_skips_until_it_has_one() {
        let rig = rig();
        let scripted = Scripted::new((0, 0), [wgpu::CurrentSurfaceTexture::Occluded]);
        let mut surface = PreviewSurface::attach(scripted.clone(), &rig.adapter, &rig.device).expect("a surface of no size attaches");
        assert!(scripted.configured().is_empty());
        assert_eq!(surface.present(&rig.device, &rig.queue, &frame(&rig)), Ok(Presented::Skipped));
        assert_eq!(scripted.acquired(), 0);
        scripted.set_size((16, 16));
        assert_eq!(surface.present(&rig.device, &rig.queue, &frame(&rig)), Ok(Presented::Skipped));
        assert_eq!(scripted.configured(), [(16, 16)], "the first size configures the surface");
        // Now it asks, and an occluded surface is a skip, not an error.
        assert_eq!(scripted.acquired(), 1);
        scripted.set_size((0, 16));
        assert_eq!(surface.present(&rig.device, &rig.queue, &frame(&rig)), Ok(Presented::Skipped));
        assert_eq!(scripted.acquired(), 1, "a surface of no size is never asked for a frame");
    }

    /// A timeout skips the frame and the session goes on.
    #[test]
    fn a_timeout_skips_the_frame() {
        let rig = rig();
        let scripted = Scripted::new((16, 16), [wgpu::CurrentSurfaceTexture::Timeout]);
        let mut surface = PreviewSurface::attach(scripted.clone(), &rig.adapter, &rig.device).expect("attached");
        assert_eq!(surface.present(&rig.device, &rig.queue, &frame(&rig)), Ok(Presented::Skipped));
    }

    /// An outdated surface answers the `Gpu` error and is configured again at once, so the next
    /// present is on a fresh configuration; the surface is never marked lost by it.
    #[test]
    fn an_outdated_surface_is_configured_again_and_answers_gpu() {
        let rig = rig();
        let scripted = Scripted::new((16, 16), [wgpu::CurrentSurfaceTexture::Outdated, wgpu::CurrentSurfaceTexture::Outdated]);
        let mut surface = PreviewSurface::attach(scripted.clone(), &rig.adapter, &rig.device).expect("attached");
        let error = surface.present(&rig.device, &rig.queue, &frame(&rig)).expect_err("outdated is an error");
        assert_eq!(error, CraftError::gpu("the preview surface changed size or format; it is configured again, so the next frame draws"));
        assert_eq!(scripted.configured(), [(16, 16), (16, 16)], "configured again after the fault");
        // It asks again on the next present: outdated is not lost.
        assert!(surface.present(&rig.device, &rig.queue, &frame(&rig)).is_err());
        assert_eq!(scripted.acquired(), 2);
        assert_eq!(scripted.configured().len(), 3);
    }

    /// A lost surface answers the `Gpu` error, never a panic, and keeps answering it without asking
    /// the surface for another frame or configuring it, until the app attaches a new one.
    #[test]
    fn a_lost_surface_answers_gpu_and_stays_lost() {
        let rig = rig();
        let scripted = Scripted::new((16, 16), [wgpu::CurrentSurfaceTexture::Lost]);
        let mut surface = PreviewSurface::attach(scripted.clone(), &rig.adapter, &rig.device).expect("attached");
        let lost = CraftError::gpu("the preview surface was lost; attach a new surface to preview again");
        assert_eq!(surface.present(&rig.device, &rig.queue, &frame(&rig)), Err(lost.clone()));
        assert_eq!(surface.present(&rig.device, &rig.queue, &frame(&rig)), Err(lost));
        assert_eq!(scripted.acquired(), 1, "a lost surface is not asked again");
        assert_eq!(scripted.configured(), [(16, 16)], "a lost surface is not configured again");
        // The session is unharmed: a new surface attaches on the same device and presents.
        let fresh = Scripted::new((16, 16), [wgpu::CurrentSurfaceTexture::Timeout]);
        let mut surface = PreviewSurface::attach(fresh.clone(), &rig.adapter, &rig.device).expect("a new surface attaches");
        assert_eq!(surface.present(&rig.device, &rig.queue, &frame(&rig)), Ok(Presented::Skipped));
    }

    /// A validation error acquiring is the `Gpu` error with its own words; the surface is not lost by it.
    #[test]
    fn a_validation_error_answers_gpu_without_losing_the_surface() {
        let rig = rig();
        let scripted = Scripted::new((16, 16), [wgpu::CurrentSurfaceTexture::Validation, wgpu::CurrentSurfaceTexture::Timeout]);
        let mut surface = PreviewSurface::attach(scripted.clone(), &rig.adapter, &rig.device).expect("attached");
        let error = surface.present(&rig.device, &rig.queue, &frame(&rig)).expect_err("a validation error");
        assert_eq!(error, CraftError::gpu("the preview surface reported a validation error"));
        assert_eq!(surface.present(&rig.device, &rig.queue, &frame(&rig)), Ok(Presented::Skipped));
        assert_eq!(scripted.configured(), [(16, 16)]);
    }

    /// The device error wgpu raises when it refuses an acquire is the `Gpu` error with the device's
    /// words: with no error scope open, wgpu's default handler would panic instead.
    #[test]
    fn a_device_error_while_acquiring_is_a_gpu_error_not_a_panic() {
        let rig = rig();
        let scripted = Scripted::new((16, 16), [wgpu::CurrentSurfaceTexture::Validation, wgpu::CurrentSurfaceTexture::Timeout]);
        scripted.refuse(rig.device.clone());
        let mut surface = PreviewSurface::attach(scripted.clone(), &rig.adapter, &rig.device).expect("attached");
        let Err(CraftError::Gpu { message }) = surface.present(&rig.device, &rig.queue, &frame(&rig)) else {
            panic!("a refused acquire must answer a Gpu error");
        };
        assert!(message.starts_with("acquiring the preview frame: "), "{message}");
        // The surface is not lost by it: the next present asks again.
        assert_eq!(surface.present(&rig.device, &rig.queue, &frame(&rig)), Err(CraftError::Gpu { message }));
        assert_eq!(scripted.acquired(), 2);
    }

    /// A resize refuses as `SurfaceChanged` whichever way it is found, from the handle's size before an
    /// acquire or as wgpu's own outdated answer to one, and the present after it asks for a frame again.
    #[test]
    fn a_resize_found_either_way_refuses_as_surface_changed() {
        let rig = rig();
        let scripted = Scripted::new((16, 16), [wgpu::CurrentSurfaceTexture::Outdated, wgpu::CurrentSurfaceTexture::Timeout]);
        let mut surface = PreviewSurface::attach(scripted.clone(), &rig.adapter, &rig.device).expect("attached");
        let mut present = || surface.present(&rig.device, &rig.queue, &frame(&rig));
        scripted.set_size((32, 16));
        assert_eq!(refusal(present()), Some(GpuRefusal::SurfaceChanged), "from the handle's size");
        assert_eq!(scripted.acquired(), 0, "the handle's size refused before any acquire");
        assert_eq!(refusal(present()), Some(GpuRefusal::SurfaceChanged), "from wgpu's answer");
        assert_eq!(present(), Ok(Presented::Skipped), "the next present asks again");
        assert_eq!(scripted.acquired(), 2);
    }

    /// A lost surface refuses as `SurfaceLost`, on the present that finds it lost and on every one after.
    #[test]
    fn a_lost_surface_refuses_as_surface_lost_on_every_present() {
        let rig = rig();
        let scripted = Scripted::new((16, 16), [wgpu::CurrentSurfaceTexture::Lost, wgpu::CurrentSurfaceTexture::Timeout]);
        let mut surface = PreviewSurface::attach(scripted.clone(), &rig.adapter, &rig.device).expect("attached");
        for which in ["the present that finds it lost", "the present after it"] {
            assert_eq!(refusal(surface.present(&rig.device, &rig.queue, &frame(&rig))), Some(GpuRefusal::SurfaceLost), "{which}");
        }
        assert_eq!(scripted.acquired(), 1, "the present after it asked the lost surface for nothing");
    }

    /// A surface that offers no format, no `Fifo` or no alpha mode the attach can take refuses the attach
    /// as `SurfaceRefused`.
    #[test]
    fn a_surface_the_attach_cannot_use_refuses_as_surface_refused() {
        let rig = rig();
        let lacking = [
            ("no format", caps(&[wgpu::TextureFormat::Rgba16Float], &MODES, &EVERYTHING)),
            ("no Fifo", caps(&BOTH, &[wgpu::PresentMode::Mailbox], &EVERYTHING)),
            ("no alpha mode", caps(&BOTH, &MODES, &[wgpu::CompositeAlphaMode::PreMultiplied])),
        ];
        for (what, offered) in lacking {
            let scripted = Scripted::new((16, 16), []);
            scripted.set_caps(offered);
            assert_eq!(refusal(PreviewSurface::attach(scripted, &rig.adapter, &rig.device)), Some(GpuRefusal::SurfaceRefused), "{what}");
        }
    }

    /// A validation error acquiring, and an error the device reports while it acquires, refuse as
    /// `DeviceError`.
    #[test]
    fn a_device_error_refuses_as_device_error() {
        let rig = rig();
        let scripted = Scripted::new((16, 16), [wgpu::CurrentSurfaceTexture::Validation]);
        let mut surface = PreviewSurface::attach(scripted.clone(), &rig.adapter, &rig.device).expect("attached");
        let mut present = || surface.present(&rig.device, &rig.queue, &frame(&rig));
        assert_eq!(refusal(present()), Some(GpuRefusal::DeviceError), "a validation error");
        scripted.refuse(rig.device.clone());
        assert_eq!(refusal(present()), Some(GpuRefusal::DeviceError), "the device's own error");
    }

    /// A texture the surface hands over is drawn into aspect-fit at its own size, matching the
    /// reference, and shown once; a frame the surface marks suboptimal is shown, then the surface is
    /// configured again.
    #[test]
    fn a_frame_is_drawn_aspect_fit_into_the_texture_the_surface_hands_over_and_shown() {
        let rig = rig();
        let scripted = Scripted::new((48, 48), []);
        let mut surface = PreviewSurface::attach(scripted.clone(), &rig.adapter, &rig.device).expect("attached");
        let source = ramp_frame(&rig, 32, 16);
        for (size, suboptimal) in [((48, 48), false), ((24, 48), true)] {
            let drawn = target(&rig, surface.choice().format, size);
            let shown = Cell::new(0);
            let taken = Offscreen { texture: drawn.clone(), shown: &shown, refuse: None };
            assert_eq!(surface.show(&rig.device, &rig.queue, &source, taken, suboptimal), Ok(Presented::Shown));
            assert_eq!(shown.get(), 1, "{size:?}: shown once");
            assert_matches(&read_back(&rig, &drawn), &reference((32, 16), size), size.0, &format!("{size:?}"));
        }
        assert_eq!(scripted.configured(), [(48, 48), (48, 48)], "configured again after the suboptimal frame only");
    }

    /// A frame the pass cannot draw is the `Gpu` error and is not shown, so the surface keeps its last frame.
    #[test]
    fn a_frame_that_fails_to_draw_is_not_shown() {
        let rig = rig();
        let scripted = Scripted::new((16, 16), []);
        let mut surface = PreviewSurface::attach(scripted.clone(), &rig.adapter, &rig.device).expect("attached");
        let unbindable = texture(&rig.device, (4, 4), 1, wgpu::TextureFormat::Rgba8Unorm, wgpu::TextureUsages::COPY_DST);
        let shown = Cell::new(0);
        let taken = Offscreen { texture: target(&rig, surface.choice().format, (16, 16)), shown: &shown, refuse: None };
        let Err(CraftError::Gpu { message }) = surface.show(&rig.device, &rig.queue, &unbindable, taken, true) else {
            panic!("a frame that cannot be bound must answer a Gpu error");
        };
        assert!(message.starts_with("the blit draw: "), "{message}");
        assert_eq!(shown.get(), 0, "an undrawn frame is not shown");
        assert_eq!(scripted.configured(), [(16, 16)], "nothing was shown, so nothing is configured again");
    }

    /// The device error wgpu raises when it refuses to present is the `Gpu` error with the device's
    /// words, not wgpu's default panic.
    #[test]
    fn a_device_error_while_showing_is_a_gpu_error_not_a_panic() {
        let rig = rig();
        let scripted = Scripted::new((16, 16), []);
        let mut surface = PreviewSurface::attach(scripted.clone(), &rig.adapter, &rig.device).expect("attached");
        let shown = Cell::new(0);
        let taken = Offscreen { texture: target(&rig, surface.choice().format, (16, 16)), shown: &shown, refuse: Some(&rig.device) };
        let Err(CraftError::Gpu { message }) = surface.show(&rig.device, &rig.queue, &ramp_frame(&rig, 4, 4), taken, false) else {
            panic!("a refused present must answer a Gpu error");
        };
        assert!(message.starts_with("presenting the preview frame: "), "{message}");
    }

    /// A surface that offers nothing the core can use fails to attach with the `Gpu` error and no
    /// panic, so the app learns at attach and not at its first frame.
    #[test]
    fn attaching_to_a_surface_with_no_usable_format_is_a_gpu_error() {
        let rig = rig();
        let scripted = Scripted::new((16, 16), []);
        scripted.set_caps(caps(&[wgpu::TextureFormat::Rgba16Float], &MODES, &EVERYTHING));
        let Err(CraftError::Gpu { message }) = PreviewSurface::attach(scripted.clone(), &rig.adapter, &rig.device) else {
            panic!("a surface with no usable format must not attach");
        };
        assert!(message.starts_with("the preview surface offers none of the formats"), "{message}");
    }

    /// Each platform's pick is the plan's, by the target names the gate builds.
    #[test]
    fn each_platform_takes_its_own_formats() {
        assert_eq!(preferred_formats(Platform::of("ios")), [wgpu::TextureFormat::Bgra8Unorm]);
        assert_eq!(preferred_formats(Platform::of("android")), [wgpu::TextureFormat::Rgba8Unorm]);
        assert_eq!(preferred_formats(Platform::of("macos")), [wgpu::TextureFormat::Bgra8Unorm, wgpu::TextureFormat::Rgba8Unorm]);
    }

    /// An app's texture the pass cannot draw into is refused at the attach, naming what it lacks: one in
    /// another format, the sRGB spelling of the target's own among them, and one made without
    /// `RENDER_ATTACHMENT`.
    #[test]
    fn a_texture_the_target_cannot_draw_into_is_refused_naming_what_it_lacks() {
        let rig = rig();
        let refusal = |format: wgpu::TextureFormat, usage: wgpu::TextureUsages| {
            PreviewTexture::attach(texture(&rig.device, (4, 4), 1, format, usage), Box::new(()), &rig.device).err()
        };
        let drawable = wgpu::TextureUsages::RENDER_ATTACHMENT;
        for (format, words) in [(wgpu::TextureFormat::Rgba8Unorm, "Rgba8Unorm"), (wgpu::TextureFormat::Bgra8UnormSrgb, "Bgra8UnormSrgb")] {
            let wanted = CraftError::invalid_params(format!("the preview texture is {words}; only Bgra8Unorm is drawn into"));
            assert_eq!(refusal(format, drawable), Some(wanted));
        }
        assert_eq!(
            refusal(PreviewTexture::FORMAT, wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_SRC),
            Some(CraftError::invalid_params("the preview texture was made without RENDER_ATTACHMENT, so it cannot be drawn into"))
        );
        assert_eq!(refusal(PreviewTexture::FORMAT, drawable), None, "the target's own format, drawable, attaches");
    }

    /// What keeps an app's texture alive, in a test: as it is let go it notes how many textures the
    /// instance still holds for the user and whether the device still has work in flight, so a test
    /// reads whether the texture went first and whether every write had retired.
    struct Noting {
        instance: wgpu::Instance,
        device: wgpu::Device,
        noted: Arc<Mutex<Option<(usize, bool)>>>,
    }

    /// A [`Noting`] holder on `gpu`'s instance and device, noting into `noted`.
    fn noting(gpu: &GpuDevice, noted: &Arc<Mutex<Option<(usize, bool)>>>) -> Box<dyn Send> {
        let (instance, (_, device, _)) = (gpu.instance().expect("a device's instance"), gpu.parts().expect("a device"));
        Box::new(Noting { instance: instance.clone(), device: device.clone(), noted: noted.clone() })
    }

    impl Drop for Noting {
        fn drop(&mut self) {
            let idle = self.device.poll(wgpu::PollType::Poll).is_ok_and(|status| status.is_queue_empty());
            *self.noted.lock().unwrap() = Some((textures_held(&self.instance), idle));
        }
    }

    /// How many textures `instance` holds for the user: one fewer once a texture's last handle goes.
    fn textures_held(instance: &wgpu::Instance) -> usize {
        instance.generate_report().expect("a native instance reports").hub_report().textures.num_kept_from_user
    }

    /// A texture the target refuses is let go before its holder, as it is when a target is dropped: the
    /// memory the holder keeps alive outlives every handle to the texture over it, on each refusal of
    /// the target's own and on a surface's refusal for want of a device.
    #[test]
    fn a_refused_texture_is_let_go_before_its_holder() {
        let (gpu, rig) = gpu_and_rig();
        let instance = gpu.instance().expect("a device's instance");
        let drawable = wgpu::TextureUsages::RENDER_ATTACHMENT;
        let cpu = GpuDevice::CpuOnly { reason: "the app chose the CPU".to_string() };
        let refusals: [(&str, wgpu::TextureFormat, wgpu::TextureUsages, &GpuDevice); 3] = [
            ("another format", wgpu::TextureFormat::Rgba8Unorm, drawable, &gpu),
            ("no RENDER_ATTACHMENT", PreviewTexture::FORMAT, wgpu::TextureUsages::TEXTURE_BINDING, &gpu),
            ("no device", PreviewTexture::FORMAT, drawable, &cpu),
        ];
        for (refusal, format, usage, on) in refusals {
            let refused = texture(&rig.device, (4, 4), 1, format, usage);
            let held = textures_held(instance);
            let noted = Arc::default();
            assert!(crate::preview::Surface::new_on_texture(refused, noting(&gpu, &noted), on).is_err(), "{refusal}: refused");
            let textures_at_release = noted.lock().unwrap().map(|(textures, _)| textures);
            assert_eq!(textures_at_release, Some(held - 1), "{refusal}: the texture went before its holder");
        }
    }

    /// A texture destroyed through another handle while it is the target answers its present as `Gpu`
    /// in the device's words. Outside the validation scopes the error would reach the device's handler
    /// for errors nobody caught, whose default panics and whose engine gives up the GPU on it.
    #[test]
    fn a_present_into_a_destroyed_texture_answers_gpu() {
        let rig = rig();
        let texture = target(&rig, PreviewTexture::FORMAT, (8, 8));
        let mut preview = PreviewTexture::attach(texture.clone(), Box::new(()), &rig.device).expect("a drawable texture attaches");
        texture.destroy();
        let Err(CraftError::Gpu { message }) = preview.present(&rig.device, &rig.queue, &ramp_frame(&rig, 4, 4)) else {
            panic!("a present into a destroyed texture must answer Gpu");
        };
        assert!(message.starts_with("presenting into the preview texture: "), "{message}");
    }

    /// A target holding a 2048 by 2048 texture, kept alive by a [`Noting`] holder, and the GPU it is on.
    fn large_target(noted: &Arc<Mutex<Option<(usize, bool)>>>) -> (PreviewTexture, GpuDevice, Rig) {
        let (gpu, rig) = gpu_and_rig();
        let large = target(&rig, PreviewTexture::FORMAT, (2048, 2048));
        let preview = PreviewTexture::attach(large, noting(&gpu, noted), &rig.device).expect("a drawable texture attaches");
        (preview, gpu, rig)
    }

    /// A present into an app's texture answers once the GPU has finished its draw. Right after the
    /// answer, the target holds no write it has not seen retire, and the device, polled without
    /// waiting, has no submission in flight. The target's record is what a present that skips its wait
    /// leaves standing, whatever the GPU's speed. The device's report is exact after a wait, since wgpu
    /// retires every submission up to the fence before it answers, and without one it shows a 2048 by
    /// 2048 draw still running in the microseconds between its submission and the poll.
    #[test]
    fn a_present_into_a_texture_answers_once_the_gpu_has_written_it() {
        let (mut preview, _gpu, rig) = large_target(&Arc::default());
        let source = ramp_frame(&rig, 1024, 512);
        assert_eq!(preview.present(&rig.device, &rig.queue, &source), Ok(Presented::Shown));
        assert!(preview.backing.unretired.is_none(), "the present answered with its write not seen to retire");
        let status = rig.device.poll(wgpu::PollType::Poll).expect("a poll that waits for nothing answers");
        assert!(status.is_queue_empty(), "the present answered with its draw still on the GPU: {status:?}");
    }

    /// Draw a large frame into `preview` and record the write as unretired, without waiting for it:
    /// what a present whose wait ran out leaves behind.
    fn draw_unwaited(preview: &mut PreviewTexture, rig: &Rig) {
        let view = preview.backing.texture.create_view(&wgpu::TextureViewDescriptor::default());
        let write = preview.blit.draw(&rig.device, &rig.queue, &ramp_frame(rig, 1024, 512), &view, preview.size()).expect("the draw is submitted");
        preview.backing.unretired = Some((rig.device.clone(), write));
    }

    /// A target dropped with a write it has not seen retire, as a detach after a present whose wait ran
    /// out drops it, waits for that write before it lets the holder go, and lets the texture go first:
    /// when the holder goes, the texture is gone and the device has nothing in flight.
    #[test]
    fn a_target_lets_its_holder_go_only_once_its_last_write_has_retired() {
        let noted = Arc::default();
        let (mut preview, gpu, rig) = large_target(&noted);
        draw_unwaited(&mut preview, &rig);
        let held = textures_held(gpu.instance().expect("a device's instance"));
        drop(preview);
        assert_eq!(*noted.lock().unwrap(), Some((held - 1, true)), "the texture went first, and the write had retired");
    }

    /// A target that cannot see its last write retire never lets the holder go, and so never hands the
    /// app's memory back under a write the GPU may still make: not when wgpu refuses the wait (here for
    /// an index a second device handed out, past any this device has), and not when the target is
    /// dropped while the thread unwinds, where a wait that panicked would abort the process.
    #[test]
    fn a_target_that_cannot_see_its_last_write_retire_keeps_its_holder() {
        let noted = Arc::default();
        let (mut preview, _gpu, rig) = large_target(&noted);
        let ahead = crate::testing::rig();
        for _ in 0..63 {
            ahead.queue.submit([]);
        }
        let past_any_of_this_device = ahead.queue.submit([]);
        preview.backing.unretired = Some((rig.device.clone(), past_any_of_this_device));
        drop(preview);
        assert_eq!(*noted.lock().unwrap(), None, "a refused wait kept the holder");
        let noted = Arc::default();
        let (mut preview, _gpu, rig) = large_target(&noted);
        let unwound = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            draw_unwaited(&mut preview, &rig);
            let _unwinding_with = preview;
            panic!("the thread unwinds with the target on its stack");
        }));
        assert!(unwound.is_err(), "the thread unwound");
        assert_eq!(*noted.lock().unwrap(), None, "a target dropped while unwinding kept the holder");
    }

    /// A wait for an app's texture that is met answers nothing, and one that ran out its bound, or named
    /// a submission wgpu does not know, answers `Gpu` in wgpu's own words.
    #[test]
    fn a_wait_for_the_texture_that_fails_answers_gpu_in_wgpus_words() {
        assert_eq!(written(Ok(wgpu::PollStatus::WaitSucceeded)), Ok(()));
        assert_eq!(written(Ok(wgpu::PollStatus::QueueEmpty)), Ok(()));
        for failure in [wgpu::PollError::Timeout, wgpu::PollError::WrongSubmissionIndex(3, 2)] {
            let wanted = CraftError::gpu(format!("waiting for the GPU to write the preview texture: {failure}"));
            assert_eq!(written(Err(failure)), Err(wanted));
        }
    }

    /// wgpu panics in a wait the device fails in, and the caller hears of its GPU rather than of a fault of
    /// the engine's.
    #[test]
    fn a_device_that_fails_while_the_gpu_is_waited_for_answers_gpu() {
        let lost = "wgpu error: Validation Error\n\nCaused by:\n  In Device::poll\n    Parent device is lost\n";
        let answer = unless_the_device_fails(|| panic!("{lost}"));
        assert!(matches!(&answer, Err(CraftError::Gpu { message }) if message.ends_with(lost)), "{answer:?}");
        assert_eq!(refusal(answer), Some(GpuRefusal::DeviceError));
    }
}
