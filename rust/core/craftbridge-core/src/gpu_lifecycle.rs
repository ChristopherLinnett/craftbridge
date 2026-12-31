//! The engine's GPU lifecycle (plan §14, §16, §17, L7): the device the engine asked for at its
//! start, dropped on the first failure its notice reports, and given up and asked for again as the
//! app goes to the background and comes back.
//!
//! It lives on the engine thread beside the session, and changes the GPU before work of the app or
//! after it, never while the app runs: between two calls, while an export waits for the GPU, and once a
//! present has waited for the frames before it. That is what lets the app's `attach_gpu` and `drop_gpu`
//! assume no render is running.

use crate::Result;
use crate::app::CraftApp;
use crate::engine::{dispose, guarded};
use crate::error::CraftError;
use crate::gpu::{GIVEN_UP, GpuChoice, GpuDevice, Retirement};
use crate::gpu_refusal::{need_device, need_surface};
use crate::gpu_start::{GPU_STARTING, GpuBuild, GpuStart};
use crate::platform::memory::give_back_freed_memory;
use crate::preview::{Attaching, FramesBefore, Surface, SurfaceMaker};
use crate::surface::Presented;
use serde_json::Value;
use std::collections::HashMap;
use std::io;
use std::time::Duration;

/// Which of the engine's preview slots a call acts on: the default slot, which every call that names no
/// handle acts on, or the handled slot of a number an attach answered ([`crate::engine::PreviewHandle`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Slot {
    /// The slot an engine has from its start, which an attach that names no handle fills.
    Default,
    /// The handled slot of this number, which only an attach of its own fills.
    Handled(u64),
}

/// What the engine holds of the GPU: the device it asked for last, and the preview surfaces made on
/// that device, one in each slot that holds one. None is held with no device: a surface outlives its
/// device by nothing but a background submission, which iOS ends an app for.
pub(crate) struct GpuLifecycle {
    /// What the app asked for when it started the engine, which every later request for a device
    /// asks again, so an engine that chose `CpuOnly` never gets one by resuming (plan §14).
    choice: GpuChoice,
    /// The default slot. Declared before `gpu`, so the surface is dropped before the device it was
    /// configured on.
    preview: Option<Surface>,
    /// The handled slots that hold a surface, by number, declared before `gpu` for the same reason. A
    /// slot let go leaves the map, so a number the map lacks is a slot that holds nothing.
    slots: HashMap<u64, Surface>,
    /// The number the next handled slot takes. It only grows, so no slot takes the number of one let go
    /// before it, and a handle of that slot never names a later surface; it wraps only after 2^64
    /// attaches of one engine, which no app makes.
    next_slot: u64,
    /// The device the surfaces are made on, and what else the engine does with it.
    gpu: Gpu,
    /// The word that the engine is to use its GPU no more, which any thread says: it is told which device is held.
    retirement: Retirement,
    /// The frames the presents left on that device.
    frames: FramesBefore,
}

/// What the engine has of the GPU.
enum Gpu {
    /// No device: the engine is on the CPU by choice, found no adapter, or gave its device up or lost it.
    None,
    /// No device, since the one the GPU started on ended as it did. The next preview has another
    /// ([`GpuLifecycle::show_on_another`]), where no word has been said past the `asked` that had been when that one
    /// was asked for.
    EndedStarting { asked: u64 },
    /// A device, asked for when `asked` words that the engine is to use its GPU no more had been said. It is kept for
    /// its failure notice and for the surfaces made on it.
    Held { device: GpuDevice, asked: u64, by: By },
}

/// Who uses the device the engine holds, beside the surfaces on it.
enum By {
    /// The app, which renders on it.
    App,
    /// What the app builds on it beside the engine, until the app takes it. Every render runs on the CPU meanwhile.
    Starting(GpuStart),
    /// Nobody: the surfaces show what the app draws on the CPU. The app could not take the device once it had built
    /// for it, though it works all the same, or it followed one that failed then.
    Nobody,
}

impl Gpu {
    /// The device the engine holds.
    const fn device(&self) -> Option<&GpuDevice> {
        match self {
            Gpu::Held { device, .. } => Some(device),
            Gpu::None | Gpu::EndedStarting { .. } => None,
        }
    }
}

impl GpuLifecycle {
    /// Ask for the device `choice` allows and hand it to `app`. The answer a start wants is an
    /// engine, so a device that cannot be had, or an app that cannot take it, leaves the engine on
    /// the CPU with `info.gpu` saying why: no GPU with `Preferred` is not a failure to start (plan
    /// §16). The start asks for its device before anyone could tell the engine to use none, so a word `retirement`
    /// has by now is for this device too.
    pub(crate) fn start(app: &mut dyn CraftApp, choice: GpuChoice, retirement: Retirement) -> Self {
        let mut lifecycle = Self { choice, preview: None, slots: HashMap::new(), next_slot: 0, gpu: Gpu::None, retirement, frames: FramesBefore::default() };
        if let Err(refused) = guarded(|| lifecycle.attach(app, 0)).flatten() {
            say_not_taken(app, &refused);
        }
        lifecycle
    }

    /// Whether the GPU is still starting: the app has yet to take the device the engine holds.
    pub(crate) const fn starting(&self) -> bool {
        matches!(self.gpu, Gpu::Held { by: By::Starting(_), .. })
    }

    /// Make the preview surface `make` builds on the device the engine holds, in the default slot in
    /// place of the one attached there: that one is given up first, since Vulkan makes one surface of an
    /// Android window at a time and an app may attach the window it already attached, so an attach that
    /// fails leaves no surface and every present answers so until one succeeds. With no device, whether
    /// the engine chose the CPU, found no adapter or gave its device up for the background, there is
    /// nothing to preview on and `make` never runs: the app attaches again once it holds a device.
    pub(crate) fn attach_preview(&mut self, make: SurfaceMaker) -> Result<()> {
        let replaced = self.preview.take();
        if let Err(failed) = dispose(Ok(()), move || drop(replaced)) {
            return dispose(Err(failed), move || drop(make));
        }
        self.show_on_another(GpuDevice::request);
        self.preview = Some(surface_on(self.gpu.device(), make)?);
        Ok(())
    }

    /// The default slot's attach of `attaching`: refused before its maker runs while another slot holds
    /// its object ([`Attaching`]), and otherwise made as [`GpuLifecycle::attach_preview`] makes it, of that
    /// object.
    pub(crate) fn attach_default(&mut self, attaching: Attaching) -> Result<()> {
        let Attaching { make, identity } = attaching;
        if let Err(refused) = self.make_room(identity, Slot::Default) {
            return dispose(Err(refused), move || drop(make));
        }
        self.attach_preview(make)?;
        if let Some(surface) = self.preview.as_mut() {
            surface.identify(identity);
        }
        Ok(())
    }

    /// Make the preview surface `attaching` builds in a new handled slot, and answer the slot's number. It
    /// is made and refused as [`GpuLifecycle::attach_preview`] makes and refuses the default slot's, and a
    /// refused attach makes no slot. Every other slot keeps its surface.
    pub(crate) fn attach_slot(&mut self, attaching: Attaching) -> Result<u64> {
        let Attaching { make, identity } = attaching;
        let number = self.next_slot;
        if let Err(refused) = self.make_room(identity, Slot::Handled(number)) {
            return dispose(Err(refused), move || drop(make));
        }
        self.show_on_another(GpuDevice::request);
        let mut surface = surface_on(self.gpu.device(), make)?;
        surface.identify(identity);
        self.next_slot = number.wrapping_add(1);
        self.slots.insert(number, surface);
        Ok(number)
    }

    /// Run one `present` call on the app: the app takes the frame for its `params` and draws it
    /// through the surface `slot` holds. With no device — the engine on the CPU, or the GPU gone, and
    /// every surface with it — the call is refused as an attach would be; with a device and no surface
    /// in the slot — never attached, after an attach that failed or a detach — it answers
    /// `Gpu { "no surface" }` (`gpu_refusal::need_surface` says which). Either way the session is
    /// untouched (plan §17).
    pub(crate) fn present_preview(&mut self, slot: Slot, app: &mut dyn CraftApp, params: Value) -> Result<()> {
        self.present_shown(slot, app, params).map(|_| ())
    }

    /// The same call as [`GpuLifecycle::present_preview`], answered with what the surface did with
    /// the frame (plan §16, §17): [`Presented`] says what the two answers mean and how far they
    /// reach. The answer is the surface's own, taken back before the app runs and read after it, so
    /// a present is never answered with the answer of a present before it, and one that failed
    /// leaves none to read. Every answer of [`GpuLifecycle::present_preview`] is here too, and means
    /// the same: the app, the surface and the session are touched in no other way. The app is asked for
    /// its frame only once the GPU has at most one before it left to finish ([`Surface::caught_up`]), and on
    /// no device lost by then: such a present answers as every one after it does.
    pub(crate) fn present_shown(&mut self, slot: Slot, app: &mut dyn CraftApp, params: Value) -> Result<Presented> {
        let mut frames = std::mem::take(&mut self.frames);
        let caught_up = self.surface(slot).and_then(|surface| {
            let _ = surface.take_answer();
            surface.caught_up(&mut frames)
        });
        self.frames = frames;
        // wgpu may tell of a lost device only in that wait, and answers the wait as met all the same.
        self.settle(app);
        let surface = self.surface(slot)?;
        if caught_up? {
            app.present(params, surface)?;
        }
        Ok(surface.take_answer().unwrap_or(Presented::Skipped))
    }

    /// The surface `slot` holds, or the refusal of a present that has no device or no surface there.
    fn surface(&mut self, slot: Slot) -> Result<&mut Surface> {
        self.show_on_another(GpuDevice::request);
        let held = match slot {
            Slot::Default => self.preview.as_mut(),
            Slot::Handled(number) => self.slots.get_mut(&number),
        };
        need_surface(self.gpu.device(), held)
    }

    /// Hold another device where the last one failed while the GPU started on it, for the preview call that needs one
    /// now. That one may have failed by what the app built there, as every device of Vulkan does whose driver
    /// refuses a program, and not by showing. The surfaces went with it, so the app attaches each again. An app that
    /// has left meanwhile gets no device: a word said since the first was asked for is for this one too. It is
    /// asked for once, and one that fails as well is followed by none, until a resume has the app try again on
    /// whichever device there is. `ask` asks the platform for it.
    fn show_on_another(&mut self, ask: impl FnOnce(GpuChoice) -> GpuDevice) {
        let Gpu::EndedStarting { asked } = self.gpu else { return };
        let device = self.request(asked, ask);
        device.report_failures();
        if device.parts().is_none() || device.device_failure_notifier().ended() {
            self.retirement.let_go();
            return;
        }
        self.gpu = Gpu::Held { device, asked, by: By::Nobody };
    }

    /// Drop the default slot's surface, and the platform handle and frame upload it holds. A detach
    /// with nothing attached changes nothing.
    pub(crate) fn detach_preview(&mut self) {
        self.preview = None;
    }

    /// Drop the surface `slot` holds, as [`GpuLifecycle::detach_preview`] drops the default slot's.
    /// A handled slot that held one is let go for good: no later attach takes its number.
    pub(crate) fn detach(&mut self, slot: Slot) {
        match slot {
            Slot::Default => self.detach_preview(),
            Slot::Handled(number) => drop(self.slots.remove(&number)),
        }
    }

    /// Whether a surface is attached to preview into in the default slot: whether a `present` that
    /// names no handle has something to draw on. The engine is the one holder of that answer — a device
    /// lost or a [`GpuLifecycle::suspend`] takes the surface with no notice to anyone else — so a
    /// preview that attaches only when it must asks here rather than keeping a copy of the fact of its
    /// own.
    pub(crate) const fn holds_preview(&self) -> bool {
        self.preview.is_some()
    }

    /// Whether `slot` holds a surface, as [`GpuLifecycle::holds_preview`] answers for the default slot. A
    /// handled slot holds one only while its object is live ([`Liveness`]): gone, or not known, it can
    /// promise no surface, and the answer is made without throwing, whatever the platform's query does.
    pub(crate) fn holds(&mut self, slot: Slot) -> bool {
        match slot {
            Slot::Default => self.holds_preview(),
            Slot::Handled(number) => self.slots.get_mut(&number).is_some_and(|surface| liveness(surface) == Liveness::Live),
        }
    }

    /// Make room for an attach of the object `identity` names into `into`, as [`Attaching`] says. It is
    /// refused while another slot's surface of that object is live, or not known to be gone, since then the
    /// object cannot be promised free; otherwise every other slot's surface of it, gone or lost, is let go
    /// first, through the disposer, as a detach lets it go, so the engine never admits an object while it
    /// still owns a surface on it. A slot attached into is not counted against itself.
    fn make_room(&mut self, identity: Option<u64>, into: Slot) -> Result<()> {
        let Some(identity) = identity else { return Ok(()) };
        let default = self.preview.iter_mut().map(|surface| (Slot::Default, surface));
        let every = default.chain(self.slots.iter_mut().map(|(number, surface)| (Slot::Handled(*number), surface)));
        let holders: Vec<(Slot, Liveness)> =
            every.filter(|(slot, surface)| *slot != into && surface.identity() == Some(identity)).map(|(slot, surface)| (slot, liveness(surface))).collect();
        match holders.iter().find(|(_, liveness)| *liveness != Liveness::Gone) {
            Some((Slot::Default, _)) => return Err(CraftError::invalid_params(format!("{ATTACHED_ALREADY}the default slot"))),
            Some((Slot::Handled(number), _)) => return Err(CraftError::invalid_params(format!("{ATTACHED_ALREADY}handled slot {number}"))),
            None => {}
        }
        let mut let_go = Ok(());
        for (holder, _) in holders {
            let surface = match holder {
                Slot::Default => self.preview.take(),
                Slot::Handled(number) => self.slots.remove(&number),
            };
            let_go = dispose(let_go, move || drop(surface));
        }
        let_go
    }

    /// Drop the GPU if the notice of the device the engine holds has a report: the first device-lost
    /// or uncaptured error, which the app's own callbacks wrote there, or the word that the engine is to use its
    /// GPU no more ([`crate::Engine::retire_gpu`]). It runs before every call and
    /// every tick the engine makes on the app (the engine's `entered`), so no work of the app runs on
    /// a device that already failed, and the render goes to the CPU from then on (plan §17, L7). The
    /// GPU goes as [`GpuLifecycle::release`] lets it go, and a panic there has no caller to answer: it
    /// is caught, the GPU is gone either way, and the work that follows runs on the session as the
    /// panic left it.
    ///
    /// Here too the app takes the device once what it builds for it is there ([`CraftApp::prepare_gpu`]),
    /// so the work that follows renders on the GPU and nothing changes compositor while the app runs. A
    /// build that failed or panicked, or an app that refuses the device after all, leaves the app on the CPU
    /// as a start without a device does, `info.gpu` saying why. The device has not failed by that, and
    /// previews may show on it since its start, so the engine keeps it for them ([`By::Nobody`]). A
    /// device that failed by then goes as any other, and the next preview has another
    /// ([`GpuLifecycle::show_on_another`]).
    pub(crate) fn settle(&mut self, app: &mut dyn CraftApp) {
        self.settle_within(app, Duration::ZERO);
    }

    /// The same, waiting for a GPU that is starting at most `wait`.
    pub(crate) fn settle_within(&mut self, app: &mut dyn CraftApp, wait: Duration) {
        let Gpu::Held { device, asked, by } = &mut self.gpu else { return };
        let built = if let By::Starting(starting) = by { starting.ended(wait) } else { None };
        if device.device_failure_notifier().ended() {
            let after = if matches!(by, By::Starting(_)) { Gpu::EndedStarting { asked: *asked } } else { Gpu::None };
            let _ = guarded(|| self.release(app));
            self.gpu = after;
            return;
        }
        let Some(built) = built else { return };
        // Nobody's until the app has taken it: the app lets go of whatever it kept of a device it could not take, so
        // it renders on the CPU, and the next resume has it try again.
        if let By::Starting(starting) = std::mem::replace(by, By::Nobody) {
            starting.join();
        }
        match built.and_then(|()| guarded(|| app.attach_gpu(device)).flatten()) {
            Ok(()) => *by = By::App,
            Err(refused) => {
                let _ = guarded(|| app.drop_gpu());
                say_not_taken(app, &refused);
            }
        }
    }

    /// Give up the GPU for the background, as [`GpuLifecycle::release`] does, so nothing of the engine
    /// holds a device that could take a submission. Every render answers on the CPU until
    /// [`GpuLifecycle::resume`]. Suspending twice is not an error. The memory the app has freed goes back as
    /// well: the system ends the apps in the background that hold the most of it first.
    ///
    /// # Errors
    ///
    /// What [`GpuLifecycle::release`] answers.
    pub(crate) fn suspend(&mut self, app: &mut dyn CraftApp) -> Result<()> {
        let released = self.release(app);
        give_back_freed_memory();
        released
    }

    /// Ask for a device again and hand it to `app`, as the start does, answering `None` once the engine
    /// holds a device, whether the app has taken it or it is starting, and the CPU note when none came. An
    /// engine that holds a device keeps it: a resume without a suspend, which an app that never left the
    /// foreground still makes, must not replace a working device with a second one. An app that could not take
    /// that device tries again on it, under the surfaces that show on it. A request that answers
    /// no device is handed over all the same, as the CPU note `info.gpu` reports, and the engine stays on
    /// the CPU. So is one made when `asked` words that the engine is to use its GPU no more had been said, with
    /// another said since: the app is away again, and no device is asked for.
    ///
    /// # Errors
    ///
    /// What the app answers [`CraftApp::attach_gpu`] when it cannot take the device: the engine
    /// stays on the CPU, and a later resume asks again.
    pub(crate) fn resume(&mut self, app: &mut dyn CraftApp, asked: u64) -> Result<Option<String>> {
        let Gpu::Held { device, by, .. } = &mut self.gpu else { return self.attach(app, asked) };
        if matches!(by, By::Nobody) {
            *by = hand_over(app, device, GpuStart::begin).inspect_err(|_| drop(guarded(|| app.drop_gpu())))?;
        }
        Ok(None)
    }

    /// Give the GPU up: the one way it goes, on a suspend, a device loss and the engine's end. Every
    /// surface, the default slot's and each handled one's, and the device leave the lifecycle first, so
    /// nothing that fails below leaves one held. The device ends in the same step ([`Retirement::let_go`]), so work of
    /// the app that outlives its call, as a render does whose call panicked, takes nothing more from it however long
    /// the rest takes. Then each surface goes through the disposer, a surface
    /// being configured on the device, and then the app takes its own device out of the session through
    /// it too, whatever the surfaces did. A build for a GPU still starting is ended then
    /// ([`GpuStart::stop`]), so no thread makes anything more on the device, and the engine's handle goes last, so
    /// the device lives until the app is done with it.
    ///
    /// # Errors
    ///
    /// The first panic as `Internal`, a surface's before the app's, once all of the above has run.
    pub(crate) fn release(&mut self, app: &mut dyn CraftApp) -> Result<()> {
        let surfaces: Vec<Surface> = self.preview.take().into_iter().chain(self.slots.drain().map(|(_, surface)| surface)).collect();
        let gpu = std::mem::replace(&mut self.gpu, Gpu::None);
        self.retirement.let_go();
        self.frames = FramesBefore::default();
        let mut released = Ok(());
        for surface in surfaces {
            released = dispose(released, move || drop(surface));
        }
        released = dispose(released, || app.drop_gpu());
        // After the app's drop, which reads why the GPU goes: ending the build destroys the device, which the
        // app would name as the failure that took it.
        if let Gpu::Held { device, by: By::Starting(starting), .. } = gpu {
            starting.stop(&device);
        }
        released
    }

    /// Ask for a device and hand it over, answering the CPU note when no device came. The engine
    /// keeps the device only when the app took a real one, or is being prepared for it, so a refusal
    /// leaves it on the CPU.
    fn attach(&mut self, app: &mut dyn CraftApp, asked: u64) -> Result<Option<String>> {
        self.attach_beside(app, asked, GpuStart::begin)
    }

    /// The same, `begin` starting what the app builds for the device on a thread of its own ([`hand_over`]). A device
    /// the app refuses here, or panics over, is given up, since the app may have kept some of it, and nothing shows
    /// on it yet.
    pub(crate) fn attach_beside(&mut self, app: &mut dyn CraftApp, asked: u64, begin: impl FnOnce(GpuBuild) -> io::Result<GpuStart>) -> Result<Option<String>> {
        let device = self.request(asked, GpuDevice::request);
        if device.parts().is_none() {
            app.attach_gpu(&device)?;
            return Ok(Some(device.summary()));
        }
        let by = hand_over(app, &device, begin).inspect_err(|_| self.retirement.let_go())?;
        self.gpu = Gpu::Held { device, asked, by };
        Ok(None)
    }

    /// What `ask` brings for a request made when `asked` words that the engine is to use its GPU no more had been
    /// said: a device, or the reason there is none. One asked for before the last such word is not asked of the
    /// platform. A word said while it is asked for gives it up here, and any later one finds it, before anyone
    /// works on it ([`Retirement::holds`]).
    fn request(&mut self, asked: u64, ask: impl FnOnce(GpuChoice) -> GpuDevice) -> GpuDevice {
        // Asking spends the wait for another device, not the answer it brings: a device asked for and not had is
        // asked for no second time, so the next preview call finds none rather than asking the platform again.
        // The device that does come carries `asked` with it, which the caller puts beside it.
        self.gpu = Gpu::None;
        // An engine on the CPU by choice had no device to give up, so it hears its own reason whatever was said.
        if self.choice != GpuChoice::CpuOnly && self.retirement.said() != asked {
            return GpuDevice::CpuOnly { reason: GIVEN_UP.to_string() };
        }
        // The request is the one place the core's own wgpu work runs; a panic in it is a device that
        // could not be had, not an engine that stops.
        let device = guarded(|| ask(self.choice)).unwrap_or_else(|error| GpuDevice::CpuOnly { reason: format!("the GPU request failed: {error}") });
        if device.parts().is_some() {
            self.retirement.holds(device.device_failure_notifier(), asked);
        }
        device
    }
}

/// Hand `device` to `app`, `begin` starting what it builds for it on a thread of its own, and answer who uses it now.
/// Meanwhile the app is on the CPU by a note that says so, and takes the device once it is built
/// ([`GpuLifecycle::settle`]). An app with nothing to build takes the device here, and so does one that no thread
/// could be had for, which then builds it in place.
fn hand_over(app: &mut dyn CraftApp, device: &GpuDevice, begin: impl FnOnce(GpuBuild) -> io::Result<GpuStart>) -> Result<By> {
    guarded(|| match app.prepare_gpu(device).map(begin) {
        Some(Ok(starting)) => {
            let _ = guarded(|| app.attach_gpu(&GpuDevice::CpuOnly { reason: GPU_STARTING.to_string() }));
            Ok(By::Starting(starting))
        }
        Some(Err(_)) | None => app.attach_gpu(device).map(|()| By::App),
    })
    .flatten()
}

/// Tell `app` that its engine stays on the CPU because the app `refused` the device. Nobody waits for an
/// answer to throw the refusal to, at a start or once a build has ended, so the app is handed it as its CPU
/// note and `info.gpu` names it, rather than a note that says nothing of why.
fn say_not_taken(app: &mut dyn CraftApp, refused: &CraftError) {
    let note = GpuDevice::CpuOnly { reason: format!("the app could not take the GPU: {refused}") };
    let _ = guarded(|| app.attach_gpu(&note));
}

/// How the refusal of an attach of an object another slot holds begins; the slot that holds it follows.
pub(crate) const ATTACHED_ALREADY: &str = "the object is attached already, in ";

/// What the engine can say of the object behind a surface, each question it answers reading it on the safe
/// side: a slot holds a surface only while it is live, and an object is free for another slot only once it
/// is gone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Liveness {
    Live,
    Gone,
    /// The platform's query panicked, so the surface can be vouched for neither way.
    Unknown,
}

/// Ask whether the object behind `surface` is gone ([`Surface::gone`]), under a guard, so the question never
/// throws.
fn liveness(surface: &mut Surface) -> Liveness {
    match guarded(|| surface.gone()) {
        Ok(false) => Liveness::Live,
        Ok(true) => Liveness::Gone,
        Err(_) => Liveness::Unknown,
    }
}

/// The surface `make` builds on `device`, or, with no device, the refusal, `make` let go unrun through
/// the disposer.
fn surface_on(device: Option<&GpuDevice>, make: SurfaceMaker) -> Result<Surface> {
    match need_device(device) {
        Ok(device) => make(device),
        Err(refused) => dispose(Err(refused), move || drop(make)),
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::cancel::CancelToken;
    use crate::engine::{Answer, Engine, PreviewHandle, PreviewTurn};
    use crate::error::CraftError;
    use crate::frames::{FrameBytes, PixelFormat};
    use crate::gpu::GpuFailure;
    use crate::gpu_refusal::{GpuRefusal, NO_DEVICE};
    use crate::gpu_start::tests::HeldBuild;
    use crate::surface::{PreviewTexture, Swapchain};
    use crate::testing::{Gate, Scripted, eventually, maker_that_panics_as_it_goes, recv, refusal, rig, texture};
    use serde_json::{Value, json};
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex, mpsc};
    use std::time::Duration;

    /// What the test and its probe app share: the calls the app saw in the order it saw them, the GPU
    /// work it submitted (a counting wrapper over its queue), the failure notice of each device it was
    /// handed, and the gates an export held by `hold_export` waits at.
    #[derive(Default)]
    pub(crate) struct Shared {
        events: Mutex<Vec<String>>,
        pub(crate) submissions: AtomicUsize,
        notices: Mutex<Vec<GpuFailure>>,
        devices: Mutex<Vec<wgpu::Device>>,
        keep_devices: AtomicBool,
        pub(crate) refuse: AtomicBool,
        /// How what the app builds for a device before it takes it goes, while it builds anything: held until
        /// the test lets it end.
        pub(crate) build: Mutex<Option<HeldBuild>>,
        /// Opened by the test to let a `hold` call end.
        pub(crate) hold: Gate,
        panic_on_attach: AtomicBool,
        /// What the app does the next time it drops its GPU, once it has let go of it: nothing, unless a test says.
        dropping_gpu: Mutex<Option<Box<dyn FnOnce() + Send>>>,
        /// While set, each tick renders where the app is, as a call does, and logs where it rendered.
        log_ticks: AtomicBool,
        /// While set, each present submits a frame the GPU is slow to finish, and notes first in
        /// `left_at_present` how many of those before it the GPU had not finished, and whether the surface
        /// says it had finished them all.
        slow_frames: AtomicBool,
        left_at_present: Mutex<Vec<(usize, bool)>>,
        slow_frames_done: Arc<AtomicUsize>,
        /// What each tick answers: whether work runs, so that the engine ticks again at its next beat.
        running: AtomicBool,
        /// While set, an export stops after its first beat until the test opens `release`, and after
        /// its second until the test opens `finish`, so a test can hand the engine calls mid-export.
        hold_export: AtomicBool,
        /// Opened by the export once its first beat is done and it waits for `release`.
        held: Gate,
        release: Gate,
        /// Opened by the export once its second beat, which took every call made while it was held
        /// out of the inbox, is done and it waits for `finish`.
        drained: Gate,
        finish: Gate,
    }

    impl Shared {
        fn log(&self, event: String) {
            self.events.lock().unwrap().push(event);
        }

        pub(crate) fn events(&self) -> Vec<String> {
            self.events.lock().unwrap().clone()
        }

        /// The notice of the last device the app was handed or prepared for.
        pub(crate) fn last_notice(&self) -> GpuFailure {
            self.notices.lock().unwrap().last().cloned().expect("the app was handed a device")
        }

        pub(crate) fn notice(&self, attached: usize) -> GpuFailure {
            self.notices.lock().unwrap().get(attached).cloned().expect("the app was handed that many devices")
        }
    }

    /// An app that does what the EffectCraft app does with a device: takes its queue, installs both
    /// failure callbacks into the device's notice, and renders on it while it holds it and until the notice
    /// says the device is to be used no more, submitting
    /// one batch of GPU work per render and per beat of an export. It answers where it rendered. Its
    /// `fail` call has the device report a failure while the call runs.
    pub(crate) struct Probe {
        shared: Arc<Shared>,
        queue: Option<wgpu::Queue>,
        /// Whether the notice of the device whose queue this is has said so.
        retired: Arc<AtomicBool>,
    }

    impl Probe {
        pub(crate) fn new() -> (Probe, Arc<Shared>) {
            let shared = Arc::new(Shared::default());
            (Probe { shared: shared.clone(), queue: None, retired: Arc::default() }, shared)
        }

        /// Have the failures of `gpu` reach its notice, as a real app does.
        fn listen(&self, gpu: &GpuDevice) {
            self.shared.notices.lock().unwrap().push(gpu.device_failure_notifier());
            gpu.report_failures();
        }

        /// Render once where the app is: on the GPU, counted, while it holds the queue of a device to be used.
        fn render(&self) -> Value {
            match self.queue.as_ref().filter(|_| !self.retired.load(Ordering::SeqCst)) {
                Some(queue) => {
                    queue.submit([]);
                    self.shared.submissions.fetch_add(1, Ordering::SeqCst);
                    json!("gpu")
                }
                None => json!("cpu"),
            }
        }
    }

    /// Submit a frame that takes the GPU far longer than the call that submits it: a large texture
    /// cleared over and over.
    fn slow_frame(device: &wgpu::Device, queue: &wgpu::Queue) {
        let large = texture(device, (4096, 4096), 1, wgpu::TextureFormat::Rgba8Unorm, wgpu::TextureUsages::RENDER_ATTACHMENT);
        let view = large.create_view(&wgpu::TextureViewDescriptor::default());
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        for _ in 0..64 {
            encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::WHITE), store: wgpu::StoreOp::Store },
                })],
                ..Default::default()
            });
        }
        queue.submit([encoder.finish()]);
    }

    impl CraftApp for Probe {
        fn request(&mut self, method: &str, _params: Value) -> Result<Value> {
            self.shared.log(format!("call {method}"));
            if method == "fail" {
                assert!(self.shared.notice(0).report("reported while a call runs".to_string()));
            }
            if method == "hold" {
                assert!(self.shared.hold.wait(), "the test never let the call end");
            }
            if method == "end_build" {
                let build = self.shared.build.lock().unwrap().clone().expect("a build is held");
                build.end.open();
                assert!(build.over.wait(), "the build never ended");
            }
            Ok(if ["render", "end_build"].contains(&method) { self.render() } else { Value::Null })
        }

        fn tick(&mut self, _told: &mut dyn FnMut(crate::TaskEvent)) -> bool {
            if self.shared.log_ticks.load(Ordering::SeqCst) {
                let rendered = self.render();
                self.shared.log(format!("tick {}", rendered.as_str().unwrap_or_default()));
            }
            self.shared.running.load(Ordering::SeqCst)
        }

        fn request_with_progress(
            &mut self,
            method: &str,
            _params: Value,
            on_progress: &mut dyn FnMut(u64, u64, Option<f64>) -> bool,
            _list_outputs: &mut dyn FnMut(&[PathBuf]) -> Result<()>,
        ) -> Result<Value> {
            self.shared.log(format!("call {method} with progress"));
            let held = self.shared.hold_export.load(Ordering::SeqCst);
            let mut rendered = self.render();
            on_progress(1, 2, None);
            if held {
                self.shared.held.open();
                assert!(self.shared.release.wait(), "the test never released the export");
            }
            on_progress(2, 2, None);
            if held {
                rendered = self.render();
                self.shared.drained.open();
                assert!(self.shared.finish.wait(), "the test never let the export finish");
            }
            Ok(rendered)
        }

        fn frame(&mut self, _params: Value, format: PixelFormat) -> Result<FrameBytes> {
            self.shared.log("call frame".to_string());
            FrameBytes::new(1, 1, format, vec![0, 0, 0, 255])
        }

        fn mcp(&mut self, _line: &str) -> Option<String> {
            self.shared.log("call mcp".to_string());
            None
        }

        fn present(&mut self, _params: Value, surface: &mut Surface) -> Result<()> {
            self.shared.log("present".to_string());
            if self.shared.slow_frames.load(Ordering::SeqCst) {
                let device = self.shared.devices.lock().unwrap().last().cloned().expect("the test keeps the device");
                // A poll calls back the work that is done.
                device.poll(wgpu::PollType::Poll).expect("the device answers");
                let mut left = self.shared.left_at_present.lock().unwrap();
                let before = left.len();
                left.push((before - self.shared.slow_frames_done.load(Ordering::SeqCst), surface.gpu_idle()));
                drop(left);
                let queue = self.queue.as_ref().expect("the app holds the device's queue");
                slow_frame(&device, queue);
                let done = self.shared.slow_frames_done.clone();
                queue.on_submitted_work_done(move || {
                    done.fetch_add(1, Ordering::SeqCst);
                });
            }
            surface.present_frame(&FrameBytes::new(1, 1, PixelFormat::Rgba8Straight, vec![0, 0, 0, 255])?).map(drop)
        }

        fn prepare_gpu(&mut self, gpu: &GpuDevice) -> Option<GpuBuild> {
            let build = self.shared.build.lock().unwrap().clone()?;
            self.shared.log(format!("prepare {}", gpu.summary()));
            let (_, device, _) = gpu.parts().expect("an app is prepared for a real device");
            self.listen(gpu);
            Some(build.on(device.clone(), gpu.device_failure_notifier()))
        }

        fn attach_gpu(&mut self, gpu: &GpuDevice) -> Result<()> {
            self.shared.log(format!("attach {}", gpu.summary()));
            if self.shared.panic_on_attach.load(Ordering::SeqCst) {
                panic!("the app panicked taking the device");
            }
            // A real app refuses a device it cannot render on, never the note that it has none.
            if self.shared.refuse.load(Ordering::SeqCst) && gpu.parts().is_some() {
                return Err(CraftError::gpu("the app cannot take this device"));
            }
            let Some((_, device, queue)) = gpu.parts() else { return Ok(()) };
            self.listen(gpu);
            if self.shared.keep_devices.load(Ordering::SeqCst) {
                self.shared.devices.lock().unwrap().push(device.clone());
            }
            self.queue = Some(queue.clone());
            self.retired = Arc::default();
            let retired = self.retired.clone();
            gpu.device_failure_notifier().tell(move |_| retired.store(true, Ordering::SeqCst));
            Ok(())
        }

        fn drop_gpu(&mut self) {
            self.shared.log("drop_gpu".to_string());
            self.queue = None;
            let then = self.shared.dropping_gpu.lock().unwrap().take();
            if let Some(then) = then {
                then();
            }
        }
    }

    pub(crate) fn rendered(engine: &Engine) -> Value {
        engine.request("render", json!({})).expect("the render answers")
    }

    fn exported(engine: &Engine) -> Result<Value> {
        engine.request_with_progress("export", json!({}), |_, _, _| {}, &CancelToken::new())
    }

    /// The adapter this machine's own request names: what `info.gpu` must say of an attached device.
    pub(crate) fn host_adapter() -> String {
        GpuDevice::request(GpuChoice::Preferred).summary()
    }

    pub(crate) fn attached_host() -> String {
        format!("attach {}", host_adapter())
    }

    /// What an engine on the host's device logs once one render ran on it: the app's start and that call.
    fn after_one_render() -> Vec<String> {
        vec![attached_host(), "call render".to_string()]
    }

    #[test]
    fn an_engine_started_with_a_gpu_hands_it_to_the_app_before_its_first_call() {
        let (app, shared) = Probe::new();
        let engine = Engine::start(app, GpuChoice::Preferred).expect("the engine starts");
        assert_eq!(rendered(&engine), json!("gpu"), "the first call already runs on the device");
        assert_eq!(shared.events(), after_one_render());
    }

    #[test]
    fn an_engine_that_asks_for_no_gpu_hands_the_app_the_cpu_note() {
        let (app, shared) = Probe::new();
        let engine = Engine::start(app, GpuChoice::CpuOnly).expect("the engine starts");
        assert_eq!(rendered(&engine), json!("cpu"));
        assert_eq!(shared.events(), ["attach the app asked for CPU-only rendering", "call render"]);
    }

    /// A start has no caller to throw to, so an app that refuses the device is handed the refusal as
    /// its CPU note, which `info.gpu` reports, and the engine answers on the CPU until a resume.
    #[test]
    fn an_app_that_cannot_take_the_device_starts_on_the_cpu_and_is_told_why() {
        let (app, shared) = Probe::new();
        shared.refuse.store(true, Ordering::SeqCst);
        let engine = Engine::start(app, GpuChoice::Preferred).expect("a refused device is no failure to start");
        assert_eq!(rendered(&engine), json!("cpu"));
        let note = "attach the app could not take the GPU: the app cannot take this device".to_string();
        assert_eq!(shared.events(), [attached_host(), note, "call render".into()], "the refusal is the app's CPU note");
        shared.refuse.store(false, Ordering::SeqCst);
        assert_eq!(engine.resume_gpu(), Ok(None), "a later resume asks again and the app takes it");
        assert_eq!(rendered(&engine), json!("gpu"));
    }

    #[test]
    fn an_app_that_panics_taking_the_device_starts_and_answers_on_the_cpu() {
        let (app, shared) = Probe::new();
        shared.panic_on_attach.store(true, Ordering::SeqCst);
        let engine = Engine::start(app, GpuChoice::Preferred).expect("the engine starts");
        assert_eq!(rendered(&engine), json!("cpu"));
        let note = "attach the app could not take the GPU: the app panicked taking the device".to_string();
        assert_eq!(shared.events(), [attached_host(), note, "call render".into()], "the panic is the app's CPU note");
    }

    /// The first failure a notice reports, planted or raised by the device itself, drops the GPU
    /// before the next call: the drop is in the app's log between the last call and the next, the
    /// render is on the CPU from then on, and a second report changes nothing.
    #[test]
    fn the_first_failure_drops_the_gpu_before_the_next_call() {
        let causes: [(&str, fn(&Shared)); 2] = [
            ("a planted report", |shared| {
                assert!(shared.notice(0).report("planted device loss".to_string()));
            }),
            ("a destroyed device", |shared| {
                let device = shared.devices.lock().unwrap().first().cloned().expect("the app kept the device");
                device.destroy();
                let _ = device.poll(wgpu::PollType::wait_indefinitely());
                assert!(shared.notice(0).ended(), "the device-lost callback reached the notice");
            }),
        ];
        for (name, cause) in causes {
            let (app, shared) = Probe::new();
            shared.keep_devices.store(true, Ordering::SeqCst);
            let engine = Engine::start(app, GpuChoice::Preferred).expect("the engine starts");
            assert_eq!(rendered(&engine), json!("gpu"), "{name}: before the failure the render is on the GPU");
            cause(&shared);
            let before = shared.submissions.load(Ordering::SeqCst);
            assert_eq!(rendered(&engine), json!("cpu"), "{name}: the call after the failure renders on the CPU");
            assert_eq!(rendered(&engine), json!("cpu"));
            let mut expected = after_one_render();
            expected.extend(["drop_gpu", "call render", "call render"].map(String::from));
            assert_eq!(shared.events(), expected, "{name}: the GPU is dropped once, between the call before the failure and the one after");
            assert_eq!(shared.submissions.load(Ordering::SeqCst), before, "{name}: no GPU work after the failure");
            shared.notice(0).report("a later report".to_string());
            assert_eq!(rendered(&engine), json!("cpu"));
            assert_eq!(shared.events().iter().filter(|event| *event == "drop_gpu").count(), 1, "{name}: a second report drops nothing again");
        }
    }

    /// One kind of call the engine makes, and what the app logs of it.
    type Call = (&'static str, Box<dyn Fn(&Engine)>, Vec<String>);

    /// The GPU is dropped before the call after a failure whatever that call is: every way into the
    /// app, an export (which asks `info` first) included, and the engine's own GPU calls, so none of
    /// them starts on the failed device.
    #[test]
    fn a_failure_drops_the_gpu_before_every_kind_of_call() {
        let calls: [Call; 6] = [
            ("request", Box::new(|engine| drop(rendered(engine))), vec!["call render".into()]),
            ("request_with_progress", Box::new(|engine| drop(exported(engine))), vec!["call info".into(), "call export with progress".into()]),
            ("frame", Box::new(|engine| drop(engine.frame(json!({}), PixelFormat::Rgba8Straight))), vec!["call frame".into()]),
            ("mcp", Box::new(|engine| drop(engine.mcp("ping"))), vec!["call mcp".into()]),
            ("suspend_gpu", Box::new(|engine| drop(engine.suspend_gpu())), vec!["drop_gpu".into()]),
            ("resume_gpu", Box::new(|engine| drop(engine.resume_gpu())), vec![attached_host()]),
        ];
        for (name, call, logged) in calls {
            let (app, shared) = Probe::new();
            let engine = Engine::start(app, GpuChoice::Preferred).expect("the engine starts");
            assert_eq!(rendered(&engine), json!("gpu"));
            assert!(shared.notice(0).report("planted".to_string()));
            call(&engine);
            let mut expected = after_one_render();
            expected.push("drop_gpu".into());
            expected.extend(logged);
            assert_eq!(shared.events(), expected, "{name}: the GPU is dropped before the call runs");
        }
    }

    /// A tick enters the app as a call does, so it too never starts on a device that failed: a failure
    /// reported while a call runs, after the GPU was settled for that call, drops the GPU before the tick
    /// that follows the call, and one reported while the engine waits for its next beat drops it before
    /// that beat's tick. Each tick after the drop renders on the CPU.
    #[test]
    fn a_failure_drops_the_gpu_before_every_tick() {
        let (app, shared) = Probe::new();
        let engine = Engine::start(app, GpuChoice::Preferred).expect("the engine starts");
        shared.log_ticks.store(true, Ordering::SeqCst);
        engine.request("fail", json!({})).expect("the call answers");
        assert_eq!(rendered(&engine), json!("cpu"));
        let mut expected = vec![attached_host()];
        expected.extend(["call fail", "drop_gpu", "tick cpu", "call render"].map(String::from));
        assert_eq!(shared.events().get(..expected.len()), Some(expected.as_slice()), "the tick after the call ran on the failed device");

        let (app, shared) = Probe::new();
        let engine = Engine::start(app, GpuChoice::Preferred).expect("the engine starts");
        shared.log_ticks.store(true, Ordering::SeqCst);
        shared.running.store(true, Ordering::SeqCst);
        assert_eq!(rendered(&engine), json!("gpu"));
        let on_the_gpu = |events: &[String]| events.iter().filter(|event| *event == "tick gpu").count();
        assert!(eventually(|| on_the_gpu(&shared.events()) >= 2), "the engine never ticked on its beat");
        assert!(shared.notice(0).report("reported between beats".to_string()));
        // What the app logged from the drop on, once it has dropped the GPU.
        let since_the_drop = || {
            let events = shared.events();
            events.iter().position(|event| event == "drop_gpu").map(|at| events[at..].to_vec())
        };
        let ticked_on_the_cpu = || since_the_drop().is_some_and(|after| after.contains(&"tick cpu".to_string()));
        assert!(eventually(ticked_on_the_cpu), "the beat's tick ran on without the GPU dropped: {:?}", shared.events());
        shared.running.store(false, Ordering::SeqCst);
        let after = since_the_drop().unwrap_or_default();
        assert_eq!(on_the_gpu(&after), 0, "a tick ran on the failed device: {:?}", shared.events());
        drop(engine);
    }

    /// What a test does to the engine while its export is held mid-way, answering the suspend it
    /// made, if it made one, and where the export renders from then on.
    type WhileHeld = (&'static str, fn(&Engine, &Shared) -> Option<Answer<()>>, &'static str);

    /// A suspend made while an export runs waits for it (plan §16 behaviour 3), since the engine
    /// cannot reach the session inside the export: the export goes on rendering on its device to its
    /// end, by the app's own count, and the suspend runs after it and before the call made after it,
    /// which answers on the CPU. A failure reported mid-export, and the word that the engine is to use its GPU no
    /// more, reach the app inside the export through the notice, and the export renders on the CPU from then on: the
    /// word is given here with the engine's thread held inside the export, so a call that waited for it would wait
    /// until the export had given the test up. The GPU itself is dropped before the first call after the export: no
    /// report is lost between two calls.
    #[test]
    fn what_arrives_during_an_export_drops_the_gpu_before_the_next_call() {
        let arrivals: [WhileHeld; 3] = [
            ("a suspend", |engine, _| Some(engine.send_suspend_gpu().expect("the suspend is handed over")), "gpu"),
            (
                "a failure",
                |_, shared| {
                    assert!(shared.notice(0).report("planted mid-export".to_string()));
                    None
                },
                "cpu",
            ),
            (
                "the word to use the GPU no more",
                |engine, _| {
                    engine.retire_gpu();
                    None
                },
                "cpu",
            ),
        ];
        for (name, arrive, rest) in arrivals {
            let (app, shared) = Probe::new();
            shared.hold_export.store(true, Ordering::SeqCst);
            let engine = Engine::start(app, GpuChoice::Preferred).expect("the engine starts");
            let export = engine.send_request_with_progress("export", json!({}), |_, _, _| {}, &CancelToken::new()).expect("the export is handed over");
            assert!(shared.held.wait(), "{name}: the export reached its first beat");
            let suspend = arrive(&engine, &shared);
            let render = engine.send_request("render", json!({}), PreviewTurn::InOrder).expect("the render is handed over");
            shared.release.open();
            assert!(shared.drained.wait(), "{name}: the export's next beat took the calls in");
            assert!(!shared.events().contains(&"drop_gpu".to_string()), "{name}: nothing drops the GPU inside the export");
            let submitted = if rest == "gpu" { 2 } else { 1 };
            assert_eq!(shared.submissions.load(Ordering::SeqCst), submitted, "{name}: the export rendered on the {rest} after the arrival");
            shared.finish.open();
            assert_eq!(export.wait(), Ok(json!(rest)), "{name}");
            if let Some(suspend) = suspend {
                assert_eq!(suspend.wait(), Ok(()), "{name}");
            }
            assert_eq!(render.wait(), Ok(json!("cpu")), "{name}: the call made after it renders on the CPU");
            assert_eq!(shared.submissions.load(Ordering::SeqCst), submitted, "{name}: no GPU work after the export");
            let mut expected = vec![attached_host()];
            expected.extend(["call info", "call export with progress", "drop_gpu", "call render"].map(String::from));
            assert_eq!(shared.events(), expected, "{name}: the GPU goes between the export and the next call");
        }
    }

    #[test]
    fn suspending_submits_no_gpu_work_and_every_render_answers_on_the_cpu() {
        let (app, shared) = Probe::new();
        let engine = Engine::start(app, GpuChoice::Preferred).expect("the engine starts");
        assert_eq!(rendered(&engine), json!("gpu"));
        assert_eq!(shared.submissions.load(Ordering::SeqCst), 1, "the counter counts the GPU's work");
        engine.suspend_gpu().expect("the engine suspends");
        for _ in 0..3 {
            assert_eq!(rendered(&engine), json!("cpu"));
        }
        assert_eq!(shared.submissions.load(Ordering::SeqCst), 1, "no GPU work was submitted after the suspend");
        engine.suspend_gpu().expect("suspending twice is not an error");
        assert_eq!(rendered(&engine), json!("cpu"));
    }

    /// An app in the background has no picture to make, so no freed buffer waits for the next of its size there.
    #[cfg(all(target_vendor = "apple", target_arch = "aarch64"))]
    #[test]
    fn suspending_gives_back_the_freed_memory_that_waits() {
        let engine = Engine::start(Probe::new().0, GpuChoice::CpuOnly).expect("the engine starts");
        // A size no other test of this crate frees.
        crate::platform::allocator::gives_back_what_waits(14 << 20, || engine.suspend_gpu().expect("the engine suspends"));
    }

    #[test]
    fn resuming_asks_for_a_device_again_and_hands_it_over() {
        let (app, shared) = Probe::new();
        let engine = Engine::start(app, GpuChoice::Preferred).expect("the engine starts");
        engine.suspend_gpu().expect("the engine suspends");
        assert_eq!(engine.resume_gpu(), Ok(None), "a resume that got a device answers no CPU note");
        assert_eq!(rendered(&engine), json!("gpu"), "the app holds a device again");
        assert_eq!(shared.submissions.load(Ordering::SeqCst), 1);
        assert_eq!(shared.events(), [attached_host(), "drop_gpu".into(), attached_host(), "call render".into()]);
    }

    /// An engine told to use its GPU no more lets go of the device and of the surface on it before its next call, and a
    /// resume brings it a new one, which the word said before says nothing of. The word is one engine's own: another
    /// goes on rendering on its GPU.
    #[test]
    fn a_gpu_retired_at_once_goes_before_the_next_call_and_a_resume_brings_another() {
        let (engine, shared, dropped) = engine_with_preview();
        let other = Engine::start(Probe::new().0, GpuChoice::Preferred).expect("the engine starts");
        assert_eq!((rendered(&engine), rendered(&other)), (json!("gpu"), json!("gpu")));
        engine.retire_gpu();
        engine.retire_gpu();
        assert_eq!(rendered(&engine), json!("cpu"));
        assert!(dropped.load(Ordering::SeqCst), "the surface went with its device");
        assert_eq!(shared.notice(0).reason(), None, "a device given up has not failed");
        assert_eq!(rendered(&other), json!("gpu"), "another engine keeps its own");
        assert_eq!(engine.resume_gpu(), Ok(None));
        assert_eq!(rendered(&engine), json!("gpu"));
        assert_eq!(shared.events(), [&after_one_render()[..], &["drop_gpu".into(), "call render".into()], &after_one_render()[..]].concat());
    }

    /// The word reaches a request for a device wherever it stands: one that waits its turn when the word is said, as a
    /// return to the foreground does behind a long call when the app leaves again, brings no device and is answered the
    /// CPU note, and the next one, made after the word, brings one.
    #[test]
    fn a_resume_made_before_the_gpu_was_retired_brings_no_device() {
        let (app, shared) = Probe::new();
        let engine = Engine::start(app, GpuChoice::Preferred).expect("the engine starts");
        engine.suspend_gpu().expect("the engine suspends");
        let held = engine.send_request("hold", json!({}), PreviewTurn::InOrder).expect("the call is handed over");
        let resumed = engine.send_resume_gpu().expect("the resume is handed over");
        engine.retire_gpu();
        shared.hold.open();
        assert_eq!((held.wait(), resumed.wait()), (Ok(Value::Null), Ok(Some(GIVEN_UP.to_string()))));
        assert_eq!(rendered(&engine), json!("cpu"));
        assert_eq!(engine.resume_gpu(), Ok(None), "the app is back");
        assert_eq!(rendered(&engine), json!("gpu"));
    }

    /// An engine told before its thread has asked for a device asks for none, and one told while the app takes the
    /// device lets go of it before the first call.
    #[test]
    fn a_gpu_retired_as_the_engine_starts_is_not_kept() {
        let retirement = Retirement::default();
        retirement.say();
        let (mut app, shared) = Probe::new();
        let mut lifecycle = GpuLifecycle::start(&mut app, GpuChoice::Preferred, retirement.clone());
        assert_eq!(shared.events(), [format!("attach {GIVEN_UP}")], "no device was asked for");

        *shared.build.lock().unwrap() = Some(HeldBuild::ending(|| Ok(())));
        let during = |_| {
            retirement.say();
            assert!(shared.notice(0).ended(), "the word answered with the device on its way to the app");
            Err(io::Error::other("no thread to be had"))
        };
        assert_eq!(lifecycle.attach_beside(&mut app, retirement.said(), during), Ok(None));
        assert_eq!(app.render(), json!("cpu"), "the app hears of it as soon as the device is held");
        lifecycle.settle(&mut app);
        assert_eq!(shared.events()[1..], [format!("prepare {}", host_adapter()), attached_host(), "drop_gpu".into()]);
    }

    /// The device to show on after one that failed under the build is asked for once, by the first preview call that
    /// needs it. A word said while the platform is asked for it finds it before anything is made on it, and a
    /// platform that has none is not asked again.
    #[test]
    fn a_device_to_show_on_is_asked_for_once_and_goes_by_a_word_said_meanwhile() {
        let asked_for = |answer: &dyn Fn(&Retirement) -> GpuDevice| {
            let (mut app, shared) = Probe::new();
            *shared.build.lock().unwrap() = Some(HeldBuild::ending(|| Ok(())));
            let retirement = Retirement::default();
            let mut lifecycle = GpuLifecycle::start(&mut app, GpuChoice::Preferred, retirement.clone());
            let mut answered = Vec::new();
            let mut ask = |lifecycle: &mut GpuLifecycle| {
                lifecycle.show_on_another(|_| {
                    let device = answer(&retirement);
                    answered.push(device.device_failure_notifier());
                    device
                });
            };
            ask(&mut lifecycle);
            assert!(shared.notice(0).report("the driver refused a program".to_string()));
            ask(&mut lifecycle);
            lifecycle.settle(&mut app);
            ask(&mut lifecycle);
            ask(&mut lifecycle);
            assert_eq!(answered.len(), 1, "the platform is asked once, and not while a device is held");
            (lifecycle, answered.remove(0))
        };
        let (mut lifecycle, notice) = asked_for(&|_| GpuDevice::request(GpuChoice::Preferred));
        assert_eq!(lifecycle.attach_preview(on_texture(Arc::default())), Ok(()));
        assert!(!notice.ended());

        let none = |_: &Retirement| GpuDevice::CpuOnly { reason: "no adapter".to_string() };
        let (mut lifecycle, _) = asked_for(&none);
        assert_eq!(refusal(lifecycle.attach_preview(on_texture(Arc::default()))), Some(GpuRefusal::NoDevice));

        let left_meanwhile = |retirement: &Retirement| {
            let device = GpuDevice::request(GpuChoice::Preferred);
            retirement.say();
            device
        };
        let (mut lifecycle, notice) = asked_for(&left_meanwhile);
        assert!(notice.ended(), "the word did not reach the device");
        assert_eq!(refusal(lifecycle.attach_preview(on_texture(Arc::default()))), Some(GpuRefusal::NoDevice), "no device stands after it");
    }

    /// An engine on the CPU by choice was given no GPU up: its note stays its own at its start and on a resume, whatever
    /// was said meanwhile.
    #[test]
    fn an_engine_on_the_cpu_by_choice_keeps_its_note_whatever_it_is_told() {
        let retirement = Retirement::default();
        retirement.say();
        let (mut app, shared) = Probe::new();
        let mut lifecycle = GpuLifecycle::start(&mut app, GpuChoice::CpuOnly, retirement);
        let note = GpuDevice::request(GpuChoice::CpuOnly).summary();
        assert_eq!(lifecycle.resume(&mut app, 0), Ok(Some(note.clone())));
        assert_eq!(shared.events(), [format!("attach {note}"), format!("attach {note}")]);
    }

    /// The word needs no turn: said from inside one of the engine's own calls, which could never answer a call made
    /// there, it holds from the next render on, and an engine that is closed takes it as one with no GPU does.
    #[test]
    fn a_gpu_is_retired_from_inside_a_call_and_after_the_close() {
        let (app, _) = Probe::new();
        let engine = Arc::new(Engine::start(app, GpuChoice::Preferred).expect("the engine starts"));
        let inside = Arc::downgrade(&engine);
        let retire = move |_, _, _| inside.upgrade().expect("the test holds the engine").retire_gpu();
        assert_eq!(engine.request_with_progress("export", json!({}), retire, &CancelToken::new()), Ok(json!("gpu")), "the one render came before the word");
        assert_eq!(rendered(&engine), json!("cpu"));
        engine.close().expect("the engine closes");
        engine.retire_gpu();
    }

    /// Work that outlives its call may hold a device longer than the engine does: it is told as the engine lets go,
    /// once, and a word said afterwards adds nothing.
    #[test]
    fn work_that_outlives_the_engines_hold_on_a_device_is_told_as_it_ends() {
        let (app, shared) = Probe::new();
        let engine = Engine::start(app, GpuChoice::Preferred).expect("the engine starts");
        assert_eq!(rendered(&engine), json!("gpu"));
        let told = Arc::new(Mutex::new(Vec::new()));
        let hears = told.clone();
        shared.notice(0).tell(move |why| hears.lock().unwrap().push(why));
        engine.suspend_gpu().expect("the engine suspends");
        engine.retire_gpu();
        assert_eq!(*told.lock().unwrap(), [GIVEN_UP]);
        assert_eq!(shared.notice(0).reason(), None, "it did not fail");
    }

    /// A word that comes while the engine lets go of its GPU, here as the app drops it on a suspend and on the engine's
    /// end, has ended the device by the time it answers, as at any other moment: work that outlives its call may hold
    /// the device then too.
    #[test]
    fn a_word_said_as_the_engine_lets_go_of_a_device_ends_it_before_it_answers() {
        let ways: [(&str, fn(&Engine) -> Result<()>); 2] = [("a suspend", Engine::suspend_gpu), ("the engine's end", Engine::close)];
        for (way, go) in ways {
            let (app, shared) = Probe::new();
            let engine = Arc::new(Engine::start(app, GpuChoice::Preferred).expect("the engine starts"));
            assert_eq!(rendered(&engine), json!("gpu"), "{way}");
            let (telling, notice, (answers, answered)) = (Arc::downgrade(&engine), shared.notice(0), mpsc::channel());
            *shared.dropping_gpu.lock().unwrap() = Some(Box::new(move || {
                let (says, said) = mpsc::channel();
                std::thread::spawn(move || {
                    telling.upgrade().expect("the test holds the engine").retire_gpu();
                    let _ = says.send((notice.ended(), notice.reason()));
                });
                answers.send(recv(&said)).expect("the test listens");
            }));
            assert_eq!(go(&engine), Ok(()), "{way}");
            assert_eq!(answered.try_recv(), Ok((true, None)), "{way}: the word answered with the device still in use");
        }
    }

    #[test]
    fn a_resume_that_holds_a_device_keeps_it() {
        let (app, shared) = Probe::new();
        let engine = Engine::start(app, GpuChoice::Preferred).expect("the engine starts");
        assert_eq!(engine.resume_gpu(), Ok(None), "a resume with no suspend");
        assert_eq!(engine.resume_gpu(), Ok(None), "and again");
        assert_eq!(shared.events(), [attached_host()], "a working device is never replaced");
    }

    #[test]
    fn a_resume_with_no_device_answers_the_cpu_note() {
        let (app, shared) = Probe::new();
        let engine = Engine::start(app, GpuChoice::CpuOnly).expect("the engine starts");
        engine.suspend_gpu().expect("the engine suspends");
        let reason = "the app asked for CPU-only rendering".to_string();
        assert_eq!(engine.resume_gpu(), Ok(Some(reason.clone())), "no device is no failure, and the caller hears why");
        assert_eq!(rendered(&engine), json!("cpu"));
        let note = format!("attach {reason}");
        assert_eq!(shared.events(), [note.clone(), "drop_gpu".into(), note, "call render".into()], "a CpuOnly engine asks for no device on resume either");
        assert_eq!(shared.submissions.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn a_resume_after_a_failure_brings_a_fresh_device() {
        let (app, shared) = Probe::new();
        let engine = Engine::start(app, GpuChoice::Preferred).expect("the engine starts");
        assert_eq!(rendered(&engine), json!("gpu"));
        shared.notice(0).report("planted".to_string());
        assert_eq!(rendered(&engine), json!("cpu"));
        assert_eq!(engine.resume_gpu(), Ok(None), "the engine resumes on a device");
        assert_eq!(rendered(&engine), json!("gpu"));
        assert!(!shared.notice(1).ended(), "the new device has a notice of its own");
    }

    #[test]
    fn a_resume_the_app_cannot_take_throws_and_the_next_asks_again() {
        let (app, shared) = Probe::new();
        let engine = Engine::start(app, GpuChoice::Preferred).expect("the engine starts");
        engine.suspend_gpu().expect("the engine suspends");
        shared.refuse.store(true, Ordering::SeqCst);
        assert_eq!(engine.resume_gpu(), Err(CraftError::gpu("the app cannot take this device")));
        assert_eq!(rendered(&engine), json!("cpu"));
        shared.refuse.store(false, Ordering::SeqCst);
        assert_eq!(engine.resume_gpu(), Ok(None), "the next resume asks again");
        assert_eq!(rendered(&engine), json!("gpu"));
    }

    #[test]
    fn the_calls_are_refused_after_close() {
        let (app, _) = Probe::new();
        let engine = Engine::start(app, GpuChoice::Preferred).expect("the engine starts");
        engine.close().expect("the engine closes");
        assert_eq!(engine.suspend_gpu(), Err(CraftError::internal("engine is closed")));
        assert_eq!(engine.resume_gpu(), Err(CraftError::internal("engine is closed")));
    }

    /// A surface that offers what the platform asks and shows nothing, which says when it is dropped
    /// and which of its calls it was handed.
    struct Flagged(Arc<AtomicBool>, Arc<Mutex<Vec<&'static str>>>);

    impl Drop for Flagged {
        fn drop(&mut self) {
            self.0.store(true, Ordering::SeqCst);
        }
    }

    impl Swapchain for Flagged {
        fn capabilities(&self, _adapter: &wgpu::Adapter) -> wgpu::SurfaceCapabilities {
            wgpu::SurfaceCapabilities {
                formats: vec![wgpu::TextureFormat::Bgra8Unorm, wgpu::TextureFormat::Rgba8Unorm],
                present_modes: vec![wgpu::PresentMode::Fifo],
                alpha_modes: vec![wgpu::CompositeAlphaMode::Opaque],
                ..Default::default()
            }
        }

        fn configure(&self, _device: &wgpu::Device, _configuration: &wgpu::SurfaceConfiguration) {
            self.1.lock().unwrap().push("configure");
        }

        fn acquire(&self) -> wgpu::CurrentSurfaceTexture {
            self.1.lock().unwrap().push("acquire");
            wgpu::CurrentSurfaceTexture::Timeout
        }

        fn current_size(&self) -> (u32, u32) {
            self.1.lock().unwrap().push("current_size");
            (4, 4)
        }
    }

    /// The engine holds the app's surface as a boxed swapchain, so the box must hand each call to the
    /// surface inside it, or the platform's surface is never configured or drawn on.
    #[test]
    fn a_boxed_swapchain_hands_every_call_to_the_surface_inside() {
        let calls = Arc::new(Mutex::new(Vec::new()));
        let swapchain: Box<dyn Swapchain + Send> = Box::new(Flagged(Arc::default(), calls.clone()));
        let rig = rig();
        assert_eq!(swapchain.capabilities(&rig.adapter).present_modes, [wgpu::PresentMode::Fifo]);
        let configuration = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format: wgpu::TextureFormat::Bgra8Unorm,
            width: 4,
            height: 4,
            present_mode: wgpu::PresentMode::Fifo,
            desired_maximum_frame_latency: 1,
            alpha_mode: wgpu::CompositeAlphaMode::Opaque,
            view_formats: vec![],
            color_space: wgpu::SurfaceColorSpace::default(),
        };
        swapchain.configure(&rig.device, &configuration);
        assert!(matches!(swapchain.acquire(), wgpu::CurrentSurfaceTexture::Timeout));
        assert_eq!(swapchain.current_size(), (4, 4));
        assert_eq!(*calls.lock().unwrap(), ["configure", "acquire", "current_size"]);
    }

    /// A platform's call that makes no surface and flips `made` if it is ever run.
    fn noting_maker(made: &Arc<AtomicBool>) -> SurfaceMaker {
        let made = made.clone();
        Box::new(move |_| {
            made.store(true, Ordering::SeqCst);
            Err(CraftError::gpu("made"))
        })
    }

    /// A platform's call that makes a [`Flagged`] surface that flips `dropped` when it goes.
    fn flagged(dropped: Arc<AtomicBool>) -> SurfaceMaker {
        Box::new(move |gpu| Surface::new(Box::new(Flagged(dropped, Arc::default())), gpu))
    }

    /// A platform's call that makes a target of a texture the app owns on the engine's device, kept
    /// alive by a [`Flagged`] holder that flips `dropped` when the target lets it go.
    pub(crate) fn on_texture(dropped: Arc<AtomicBool>) -> SurfaceMaker {
        on_texture_held_by(Box::new(Flagged(dropped, Arc::default())))
    }

    /// A platform's call that makes a target of a texture the app owns on the engine's device, kept
    /// alive by `holder`, which the target lets go when it goes.
    fn on_texture_held_by(holder: Box<dyn Send>) -> SurfaceMaker {
        Box::new(move |gpu| {
            let (_, device, _) = gpu.parts().expect("a maker runs only on a device");
            let texture = texture(device, (4, 4), 1, PreviewTexture::FORMAT, wgpu::TextureUsages::RENDER_ATTACHMENT);
            Surface::new_on_texture(texture, holder, gpu)
        })
    }

    /// A lifecycle on a device, holding a preview surface that flips `dropped` when it goes.
    fn with_preview() -> (GpuLifecycle, Probe, Arc<Shared>, Arc<AtomicBool>) {
        with_preview_from(flagged)
    }

    /// A lifecycle on a device, holding the preview `make` makes, which flips `dropped` when it goes.
    fn with_preview_from(make: fn(Arc<AtomicBool>) -> SurfaceMaker) -> (GpuLifecycle, Probe, Arc<Shared>, Arc<AtomicBool>) {
        let (mut app, shared) = Probe::new();
        let mut lifecycle = GpuLifecycle::start(&mut app, GpuChoice::Preferred, Retirement::default());
        let dropped = Arc::new(AtomicBool::new(false));
        lifecycle.attach_preview(make(dropped.clone())).expect("the surface attaches");
        (lifecycle, app, shared, dropped)
    }

    /// An engine on a device, previewing into a surface that flips `dropped` when it goes.
    fn engine_with_preview() -> (Engine, Arc<Shared>, Arc<AtomicBool>) {
        let (app, shared) = Probe::new();
        let engine = Engine::start(app, GpuChoice::Preferred).expect("the engine starts");
        let dropped = Arc::new(AtomicBool::new(false));
        engine.attach_preview(flagged(dropped.clone())).expect("the surface attaches on the engine's device");
        (engine, shared, dropped)
    }

    #[test]
    fn suspending_drops_the_preview_surface() {
        let (mut lifecycle, mut app, _, dropped) = with_preview();
        lifecycle.settle(&mut app);
        assert!(!dropped.load(Ordering::SeqCst), "a healthy device keeps its surface");
        assert!(lifecycle.gpu.device().is_some(), "the engine holds the device it handed over");
        assert_eq!(lifecycle.suspend(&mut app), Ok(()));
        assert!(dropped.load(Ordering::SeqCst), "the surface is dropped with the device");
        assert!(lifecycle.preview.is_none());
        assert!(lifecycle.gpu.device().is_none(), "the engine's own handle to the device is dropped, so nothing of it can submit work");
    }

    #[test]
    fn a_failure_drops_the_preview_surface_with_the_gpu() {
        let (mut lifecycle, mut app, shared, dropped) = with_preview();
        shared.notice(0).report("planted".to_string());
        lifecycle.settle(&mut app);
        assert!(dropped.load(Ordering::SeqCst));
        assert_eq!(shared.events().last().map(String::as_str), Some("drop_gpu"));
    }

    /// The engine's report of its preview surface is settled as every call is: a device whose notice
    /// reported a failure since the last call is dropped, and its surface with it, before the report is
    /// read, so a surface lost with its GPU never reads as held, though no call reached the app since.
    #[test]
    fn a_device_lost_since_the_last_call_takes_the_reported_surface_with_it() {
        let (engine, shared, dropped) = engine_with_preview();
        assert_eq!(engine.has_preview_surface(), Ok(true), "the attached surface is held");
        assert!(shared.notice(0).report("planted device loss".to_string()));
        assert_eq!(engine.has_preview_surface(), Ok(false), "the surface went with the lost device before the report was read");
        assert!(dropped.load(Ordering::SeqCst), "the surface itself was dropped");
        assert_eq!(shared.events(), [attached_host(), "drop_gpu".to_string()], "the report's own settle dropped the GPU, once");
    }

    /// A preview attached, presented, dropped with the GPU on a suspend and attached again after a
    /// resume: the engine's one device carries it, nothing brings it back but the app's own attach,
    /// and while there is no device every attach and present answers so and makes nothing.
    #[test]
    fn a_preview_is_dropped_on_suspend_and_attaches_again_after_resume() {
        let (engine, shared, dropped) = engine_with_preview();
        assert_eq!(engine.present(json!({})), Ok(()));
        engine.suspend_gpu().expect("the GPU is given up");
        assert!(dropped.load(Ordering::SeqCst), "the surface goes with the device");
        let no_device = Err(CraftError::gpu(NO_DEVICE));
        assert_eq!(engine.present(json!({})), no_device, "no device, so the present is refused for it first");
        let made = Arc::new(AtomicBool::new(false));
        let refused = engine.attach_preview(noting_maker(&made));
        assert_eq!(refused, no_device, "no device, nothing to preview on");
        assert!(!made.load(Ordering::SeqCst), "no surface is made without a device");
        assert_eq!(engine.resume_gpu(), Ok(None));
        assert_eq!(engine.present(json!({})), Err(CraftError::gpu("no surface")), "a resume does not bring the surface back");
        let again = Arc::new(AtomicBool::new(false));
        engine.attach_preview(flagged(again.clone())).expect("the app attaches its surface again");
        assert_eq!(engine.present(json!({})), Ok(()));
        assert!(!again.load(Ordering::SeqCst));
        // Only the two with a surface ran the app's present.
        let presents = shared.events().iter().filter(|event| *event == "present").count();
        assert_eq!(presents, 2, "a present with no surface never reaches the app");
    }

    /// An engine on the CPU has no device to make a surface on: the attach answers why and the
    /// platform's call to make one never runs.
    #[test]
    fn an_attach_without_a_device_answers_why_and_makes_nothing() {
        let (app, _) = Probe::new();
        let engine = Engine::start(app, GpuChoice::CpuOnly).expect("the engine starts");
        let made = Arc::new(AtomicBool::new(false));
        let refused = engine.attach_preview(noting_maker(&made));
        assert_eq!(refused, Err(CraftError::gpu(NO_DEVICE)));
        assert!(!made.load(Ordering::SeqCst), "no surface is made without a device");
    }

    /// An attach gives up the surface attached before it makes its own, so one that fails leaves no
    /// surface rather than the old one showing, and a detach, twice over, empties the slot.
    #[test]
    fn an_attach_gives_up_the_surface_attached_before_it_makes_its_own() {
        let (mut app, _) = Probe::new();
        let mut lifecycle = GpuLifecycle::start(&mut app, GpuChoice::Preferred, Retirement::default());
        let first = Scripted::new((8, 8), []);
        let watch = first.clone();
        lifecycle.attach_preview(first.maker()).expect("the first surface attaches");
        assert_eq!(watch.holders(), 2, "the lifecycle holds the first surface");
        let held_when_made = Arc::new(Mutex::new(None));
        let noted = held_when_made.clone();
        let refused = lifecycle.attach_preview(Box::new(move |_| {
            *noted.lock().unwrap() = Some(watch.holders());
            Err(CraftError::gpu("the platform's handle cannot become a surface"))
        }));
        assert_eq!(*held_when_made.lock().unwrap(), Some(1), "the first surface was given up before the second was made");
        assert_eq!(refused, Err(CraftError::gpu("the platform's handle cannot become a surface")));
        assert!(lifecycle.preview.is_none(), "a failed attach leaves no surface, the old one included");
        lifecycle.attach_preview(flagged(Arc::default())).expect("a new surface attaches");
        lifecycle.detach_preview();
        lifecycle.detach_preview();
        assert!(lifecycle.preview.is_none(), "a detach drops the surface and a second changes nothing");
    }

    /// A target of a texture the app owns goes, and what keeps the texture's memory alive with it, every
    /// way a surface goes: a detach, another attach, a suspend, and a device loss its notice reported.
    #[test]
    fn a_texture_target_lets_its_holder_go_on_a_detach_another_attach_a_suspend_and_a_device_loss() {
        let ways: [(&str, fn(&mut GpuLifecycle, &mut Probe, &Shared)); 4] = [
            ("a detach", |lifecycle, _, _| lifecycle.detach_preview()),
            ("another attach", |lifecycle, _, _| lifecycle.attach_preview(flagged(Arc::default())).expect("another surface attaches")),
            ("a suspend", |lifecycle, app, _| lifecycle.suspend(app).expect("the surface goes")),
            ("a device loss", |lifecycle, app, shared| {
                assert!(shared.notice(0).report("planted device loss".to_string()));
                lifecycle.settle(app);
            }),
        ];
        for (way, go) in ways {
            let (mut lifecycle, mut app, shared, dropped) = with_preview_from(on_texture);
            assert!(lifecycle.holds_preview() && !dropped.load(Ordering::SeqCst), "{way}: the attached target holds its holder");
            go(&mut lifecycle, &mut app, &shared);
            assert!(dropped.load(Ordering::SeqCst), "{way}: the holder went with the target");
        }
    }

    /// The two ways an engine holding a preview loses its device, and the surface with it: the app gives the
    /// GPU up, or the device's notice reports it lost.
    const DEVICE_GOES: [(&str, fn(&Engine, &Shared)); 2] = [
        ("a suspend", |engine, _| engine.suspend_gpu().expect("the GPU is given up")),
        ("a device loss", |_, shared| assert!(shared.notice(0).report("planted device loss".to_string()))),
    ];

    /// A present on an engine that holds a device and no surface refuses as `NoSurface`: it never attached
    /// one, the app detached it, or a resume brought the device back, which brings no surface back with it.
    #[test]
    fn a_present_with_a_device_and_no_surface_refuses_as_no_surface() {
        let (app, _) = Probe::new();
        let never = Engine::start(app, GpuChoice::Preferred).expect("the engine starts");
        assert_eq!(refusal(never.present(json!({}))), Some(GpuRefusal::NoSurface), "nothing was ever attached");
        let (detached, _, _) = engine_with_preview();
        detached.detach_preview().expect("the detach answers");
        assert_eq!(refusal(detached.present(json!({}))), Some(GpuRefusal::NoSurface), "a detach");
        for (way, go) in DEVICE_GOES {
            let (engine, shared, _) = engine_with_preview();
            go(&engine, &shared);
            assert_eq!(engine.resume_gpu(), Ok(None), "{way}: a resume takes a device again");
            assert_eq!(refusal(engine.present(json!({}))), Some(GpuRefusal::NoSurface), "{way}, then a resume");
        }
    }

    /// With no device, an attach and a present both refuse as `NoDevice`, the first of a preview's
    /// prerequisites they lack, whether or not a surface was attached before the device went: on an engine
    /// started on the CPU, and on one that gave its device up or lost it, until a resume holds one again.
    #[test]
    fn with_no_device_an_attach_and_a_present_refuse_as_no_device() {
        let (app, _) = Probe::new();
        let cpu = Engine::start(app, GpuChoice::CpuOnly).expect("the engine starts");
        assert_eq!(refusal(cpu.present(json!({}))), Some(GpuRefusal::NoDevice), "a present on an engine started on the CPU");
        assert_eq!(refusal(cpu.attach_preview(flagged(Arc::default()))), Some(GpuRefusal::NoDevice), "an attach there");
        for (way, go) in DEVICE_GOES {
            let (engine, shared, _) = engine_with_preview();
            go(&engine, &shared);
            assert_eq!(refusal(engine.present(json!({}))), Some(GpuRefusal::NoDevice), "{way}: the present of the surface that went");
            assert_eq!(refusal(engine.attach_preview(flagged(Arc::default()))), Some(GpuRefusal::NoDevice), "{way}: an attach");
            assert_eq!(engine.resume_gpu(), Ok(None), "{way}: a resume takes a device again");
            assert_eq!(engine.attach_preview(flagged(Arc::default())), Ok(()), "{way}: and the attach after it is made");
        }
    }

    /// An engine with no device refuses a target of a texture the app owns in the words every attach
    /// without one answers, and a surface made on a texture with no device to draw on answers the same.
    #[test]
    fn a_texture_target_without_a_device_is_refused() {
        let no_device = Err(CraftError::gpu("there is no device to preview on"));
        let (app, _) = Probe::new();
        let engine = Engine::start(app, GpuChoice::CpuOnly).expect("the engine starts");
        assert_eq!(engine.attach_preview(on_texture(Arc::default())), no_device.clone());
        let rig = rig();
        let texture = texture(&rig.device, (4, 4), 1, PreviewTexture::FORMAT, wgpu::TextureUsages::RENDER_ATTACHMENT);
        let cpu = GpuDevice::CpuOnly { reason: "the app chose the CPU".to_string() };
        assert_eq!(Surface::new_on_texture(texture, Box::new(()), &cpu).map(drop), no_device);
    }

    /// Acquisitions that each time out, as a surface whose frame is not ready answers: each present that
    /// reaches the surface takes one and answers `Skipped`.
    fn timeouts(count: usize) -> impl Iterator<Item = wgpu::CurrentSurfaceTexture> {
        std::iter::repeat_with(|| wgpu::CurrentSurfaceTexture::Timeout).take(count)
    }

    /// An engine on the host's device, whose app draws each present through the surface it is handed.
    fn engine_on_device() -> Engine {
        Engine::start(Probe::new().0, GpuChoice::Preferred).expect("the engine starts")
    }

    /// Attach the surface `make` builds in a new slot of `engine`, and take the slot's handle.
    fn attach_slot(engine: &Engine, make: impl Into<Attaching>) -> PreviewHandle {
        engine.send_attach_preview_slot_of(make.into(), PreviewTurn::InOrder).and_then(Answer::wait).expect("the surface attaches in a slot of its own")
    }

    /// Attach `script` in a new slot of `engine`, as a platform attaches its surface, keeping the script
    /// to read, and take the slot's handle.
    fn attach_script_slot(engine: &Engine, script: &Scripted) -> PreviewHandle {
        attach_slot(engine, script.clone().maker())
    }

    /// Attach `attaching` in `engine`'s default slot, of the object it names, and wait for the answer.
    fn attach_default(engine: &Engine, attaching: Attaching) -> Result<()> {
        engine.send_attach_preview_of(attaching, PreviewTurn::InOrder).and_then(Answer::wait)
    }

    /// Present into the slot `handle` names, answered with what the surface did with the frame.
    fn present_into(engine: &Engine, handle: PreviewHandle) -> Result<Presented> {
        engine.send_present_shown_slot(handle, json!({}), PreviewTurn::InOrder).and_then(Answer::wait)
    }

    /// Ask whether the slot `handle` names holds a surface.
    fn holds(engine: &Engine, handle: PreviewHandle) -> Result<bool> {
        engine.send_has_preview_surface_slot(handle, PreviewTurn::InOrder).and_then(Answer::wait)
    }

    /// Detach the slot `handle` names.
    fn detach(engine: &Engine, handle: PreviewHandle) -> Result<()> {
        engine.send_detach_preview_slot(handle, PreviewTurn::InOrder).and_then(Answer::wait)
    }

    /// Two surfaces attached by handle are both held, and presents alternating between the handles, in
    /// both forms, each reach their own surface alone: each script counts only its own presents'
    /// acquisitions, and neither is configured again past its own attach. No attach runs between them.
    #[test]
    fn presents_alternating_between_two_handles_each_reach_their_own_surface() {
        let engine = engine_on_device();
        let (first, second) = (Scripted::new((8, 8), timeouts(4)), Scripted::new((16, 12), timeouts(4)));
        let (one, two) = (attach_script_slot(&engine, &first), attach_script_slot(&engine, &second));
        assert_ne!(one, two, "each attach answers a slot of its own");
        assert_eq!((holds(&engine, one), holds(&engine, two)), (Ok(true), Ok(true)), "the second attach left the first surface attached");
        for round in 1..=2 {
            for (handle, expected) in [(one, (2 * round, 2 * round - 2)), (two, (2 * round, 2 * round))] {
                assert_eq!(present_into(&engine, handle), Ok(Presented::Skipped), "round {round}: {handle:?} answers its own script");
                assert_eq!(engine.send_present_slot(handle, json!({}), PreviewTurn::InOrder).and_then(Answer::wait), Ok(()), "round {round}: {handle:?}");
                assert_eq!((first.acquired(), second.acquired()), expected, "round {round}: the presents into {handle:?} reached its own surface alone");
            }
        }
        assert_eq!((first.configured(), second.configured()), (vec![(8, 8)], vec![(16, 12)]), "a surface was configured past its attach");
    }

    /// An engine on the host's device whose app draws every present's frame slowly ([`slow_frame`]).
    fn engine_of_slow_frames() -> (Engine, Arc<Shared>) {
        let (app, shared) = Probe::new();
        shared.keep_devices.store(true, Ordering::SeqCst);
        shared.slow_frames.store(true, Ordering::SeqCst);
        (Engine::start(app, GpuChoice::Preferred).expect("the engine starts"), shared)
    }

    /// The maker of a surface with no size, which takes no frame and so holds a caller back in no way.
    fn of_no_size() -> SurfaceMaker {
        Scripted::new((0, 0), []).maker()
    }

    /// The maker of the surface `make` builds, with `change` made to it.
    fn changed(make: SurfaceMaker, change: impl FnOnce(&mut Surface) + Send + 'static) -> SurfaceMaker {
        Box::new(move |gpu: &GpuDevice| {
            let mut surface = make(gpu)?;
            change(&mut surface);
            Ok(surface)
        })
    }

    /// A phone's memory with room for any frame, and one with none for another.
    const PLENTY: fn() -> std::result::Result<u64, String> = || Ok(8 << 30);
    const SHORT: fn() -> std::result::Result<u64, String> = || Ok(1 << 30);

    /// The app is asked for a frame with at most one before it left on the GPU, whichever surface took it: one
    /// that takes no frame holds the caller back in no way, and several in turn have one frame on the GPU
    /// between them and not one each. That one is really left there while the memory has room for another, so the
    /// GPU draws as the CPU renders, and with less memory, or none known of, the GPU has finished every frame. The
    /// surface says that it has, and never while one is left.
    #[test]
    fn a_present_renders_with_at_most_one_frame_left_on_the_gpu_and_with_none_where_memory_is_short() {
        type Makers = fn() -> Vec<SurfaceMaker>;
        const PRESENTS: usize = 6;
        const ROUNDS: usize = 20;
        const TIMING_OUT: fn() -> SurfaceMaker = || Scripted::new((8, 8), timeouts(PRESENTS * ROUNDS)).maker();
        let shown: [(&str, Makers); 4] = [
            ("a surface with no size", || vec![of_no_size()]),
            ("a surface whose frames time out", || vec![TIMING_OUT()]),
            ("three surfaces in turn", || vec![of_no_size(), TIMING_OUT(), of_no_size()]),
            ("a surface and an app's texture in turn", || vec![of_no_size(), on_texture_held_by(Box::new(()))]),
        ];
        for (what, makers) in shown {
            for (memory, memory_left, beside) in
                [("plenty of memory", PLENTY, true), ("memory short", SHORT, false), ("memory unknown", || Err("no figure".to_string()), false)]
            {
                let (engine, shared) = engine_of_slow_frames();
                let slots: Vec<_> =
                    makers().into_iter().map(|make| attach_slot(&engine, changed(make, move |surface| surface.memory_left = memory_left))).collect();
                let mut turns = slots.iter().cycle();
                let mut one_was_left = |round: usize| {
                    for slot in turns.by_ref().take(PRESENTS) {
                        present_into(&engine, *slot).expect(what);
                    }
                    let left = shared.left_at_present.lock().unwrap();
                    let kept = left.iter().all(|left| if beside { left.0 == 0 || *left == (1, false) } else { *left == (0, true) });
                    assert!(
                        kept && left.len() == PRESENTS * round,
                        "{what}, {memory}: the frames left at each present, and whether the GPU was idle: {left:?}"
                    );
                    left.iter().any(|left| left.0 == 1)
                };
                // On a loaded machine the GPU may be done with every frame of a round before the next present asks.
                let one = (1..=if beside { ROUNDS } else { 1 }).any(&mut one_was_left);
                assert_eq!(one, beside, "{what}, {memory}: whether a present rendered with a frame still on the GPU");
            }
        }
    }

    /// A present whose wait for the frames before it runs out renders nothing, so none piles up behind them.
    /// It is no error on a platform's surface, which goes on showing its last frame, and one on an app's
    /// texture, which the app would otherwise show with nothing drawn into it. Either way the present that
    /// waits for the GPU after it renders again.
    #[test]
    fn a_present_whose_wait_for_the_frames_before_it_runs_out_renders_nothing() {
        let out_of_time = CraftError::gpu(format!("waiting for the GPU before rendering the next preview: {}", wgpu::PollError::Timeout));
        for (what, make, wanted) in
            [("a surface", of_no_size(), Ok(Presented::Skipped)), ("an app's texture", on_texture_held_by(Box::new(())), Err(out_of_time))]
        {
            let (engine, shared) = engine_of_slow_frames();
            let rendered = || shared.left_at_present.lock().unwrap().len();
            let patient = attach_slot(&engine, of_no_size());
            // Short of memory, so that it waits for the frame just submitted.
            let impatient = attach_slot(
                &engine,
                changed(make, |surface| {
                    surface.frames_bound = Duration::ZERO;
                    surface.memory_left = SHORT;
                }),
            );
            // On a loaded machine the GPU may be done before the next present asks, which then renders.
            let ran_out = eventually(|| {
                assert_eq!(present_into(&engine, patient), Ok(Presented::Skipped), "{what}: the frame left on the GPU");
                let before = rendered();
                let answer = present_into(&engine, impatient);
                let waited_in_vain = rendered() == before;
                assert!(!waited_in_vain || answer == wanted, "{what}: {answer:?}");
                waited_in_vain
            });
            assert!(ran_out, "{what}: every present rendered, with a frame still on the GPU");
            let before = rendered();
            assert_eq!(present_into(&engine, patient), Ok(Presented::Skipped), "{what}: the present after");
            assert_eq!(rendered(), before + 1, "{what}: the present after renders");
        }
    }

    /// A device lost after a present, whose frame a surface leaves on it, is told of only once the GPU is done
    /// with that frame, in a wait which wgpu answers as met. The next present makes that wait even where the
    /// memory has room for another frame, and the GPU is given up there and then: that present renders nothing,
    /// and is refused as every one after it is.
    #[test]
    fn a_device_lost_after_a_present_goes_before_the_app_renders_the_next() {
        for (what, make) in [("a surface", of_no_size()), ("an app's texture", on_texture_held_by(Box::new(())))] {
            let (engine, shared) = engine_of_slow_frames();
            let surface = attach_slot(&engine, changed(make, |surface| surface.memory_left = PLENTY));
            present_into(&engine, surface).expect(what);
            shared.devices.lock().unwrap().last().expect("the test keeps the device").destroy();
            assert!(!shared.notice(0).ended(), "{what}: the loss was told of before the wait");
            let answers = [(); 2].map(|()| refusal(present_into(&engine, surface)));
            assert_eq!(shared.events(), [attached_host(), "present".to_string(), "drop_gpu".to_string()], "{what}: the app rendered on the lost device");
            assert_eq!(answers, [Some(GpuRefusal::NoDevice); 2], "{what}: the present whose wait hears of the loss, and the one after");
        }
    }

    /// The GPU given up right after a present, with its frame still on it, goes with nothing left to wait
    /// for, and the engine previews again on the device it is given back, busy with other work as its first
    /// preview is asked for: that one waits for no frame of the device before, which had many more submissions.
    #[test]
    fn a_suspend_right_after_a_present_leaves_the_next_device_nothing_to_wait_for() {
        let (engine, _shared) = engine_of_slow_frames();
        let surface = attach_slot(&engine, changed(of_no_size(), |surface| surface.memory_left = PLENTY));
        for _ in 0..12 {
            assert_eq!(present_into(&engine, surface), Ok(Presented::Skipped));
        }
        assert_eq!(engine.suspend_gpu(), Ok(()));
        assert_eq!(refusal(present_into(&engine, surface)), Some(GpuRefusal::NoDevice));
        assert_eq!(engine.resume_gpu(), Ok(None));
        let busy: SurfaceMaker = Box::new(|gpu: &GpuDevice| {
            let (_, device, queue) = gpu.parts().expect("a maker runs only on a device");
            slow_frame(device, queue);
            of_no_size()(gpu)
        });
        let surface = attach_slot(&engine, changed(busy, |surface| surface.memory_left = PLENTY));
        for _ in 0..2 {
            assert_eq!(present_into(&engine, surface), Ok(Presented::Skipped));
        }
    }

    /// One of two surfaces attached by handle is resized: its next present answers the resize and
    /// configures that surface alone again, at its new size, and the present after it draws; a present
    /// into the other answers its own script and configures nothing. A scripted swapchain answers its
    /// script and never `Shown`, since wgpu hands out a frame to draw into only from a real surface, so a
    /// texture target in a third slot is the one that shows its frame, beside the resize.
    #[test]
    fn a_resize_of_one_handled_surface_configures_that_surface_alone() {
        let engine = engine_on_device();
        let (resized, other) = (Scripted::new((8, 8), timeouts(1)), Scripted::new((16, 12), timeouts(1)));
        let (one, two) = (attach_script_slot(&engine, &resized), attach_script_slot(&engine, &other));
        let texture = attach_slot(&engine, on_texture(Arc::default()));
        resized.set_size((10, 6));
        assert_eq!(refusal(present_into(&engine, one)), Some(GpuRefusal::SurfaceChanged), "the resized surface's present answers the resize");
        assert_eq!(resized.configured(), [(8, 8), (10, 6)], "the resized surface was configured again, at its new size");
        assert_eq!(present_into(&engine, two), Ok(Presented::Skipped), "the other surface answers its own script");
        assert_eq!(present_into(&engine, texture), Ok(Presented::Shown), "the texture target shows its frame");
        assert_eq!(other.configured(), [(16, 12)], "the other surface was configured by its attach alone");
        assert_eq!(present_into(&engine, one), Ok(Presented::Skipped), "the resized surface draws at the present after the resize");
        assert_eq!((resized.acquired(), other.acquired()), (1, 1), "each surface was acquired by its own present alone");
    }

    /// Detaching one handle lets its surface go and leaves the other drawing. Detaching it again answers
    /// `Ok`, its holding check answers no, and a present into it answers as the empty default slot's does.
    #[test]
    fn detaching_one_handle_leaves_the_other_drawing() {
        let engine = engine_on_device();
        let (first, second) = (Scripted::new((8, 8), timeouts(1)), Scripted::new((16, 12), timeouts(1)));
        let (one, two) = (attach_script_slot(&engine, &first), attach_script_slot(&engine, &second));
        assert_eq!(detach(&engine, one), Ok(()));
        assert_eq!((first.holders(), second.holders()), (1, 2), "the detach let its own surface go, and only that one");
        assert_eq!(present_into(&engine, two), Ok(Presented::Skipped), "the other handle still draws");
        assert_eq!(second.acquired(), 1);
        assert_eq!(detach(&engine, one), Ok(()), "a second detach answers Ok, as it does on the default slot");
        assert_eq!(holds(&engine, one), Ok(false));
        assert_eq!(refusal(present_into(&engine, one)), Some(GpuRefusal::NoSurface), "the empty default slot's answer");
        assert_eq!(first.acquired(), 0, "no present reached the surface let go");
        assert_eq!(holds(&engine, two), Ok(true));
    }

    /// A suspend and a reported device loss each let every handled surface go: each handle answers not
    /// held and its present no device. After a resume they still hold nothing and present into no
    /// surface, while a new attach of each surface answers a new handle, which draws. The engine's end
    /// lets every slot's surface go as well.
    #[test]
    fn every_way_the_device_goes_lets_every_handled_surface_go() {
        for (way, go) in DEVICE_GOES {
            let (app, shared) = Probe::new();
            let engine = Engine::start(app, GpuChoice::Preferred).expect("the engine starts");
            let (first, second) = (Scripted::new((8, 8), timeouts(1)), Scripted::new((16, 12), timeouts(1)));
            let before = [attach_script_slot(&engine, &first), attach_script_slot(&engine, &second)];
            go(&engine, &shared);
            for handle in before {
                assert_eq!(holds(&engine, handle), Ok(false), "{way}: {handle:?} holds its surface");
                assert_eq!(refusal(present_into(&engine, handle)), Some(GpuRefusal::NoDevice), "{way}: {handle:?}");
            }
            assert_eq!((first.holders(), second.holders()), (1, 1), "{way}: a surface was kept");
            assert_eq!(engine.resume_gpu(), Ok(None), "{way}: a resume takes a device again");
            for handle in before {
                assert_eq!(holds(&engine, handle), Ok(false), "{way}: the resume brought {handle:?}'s surface back");
                assert_eq!(refusal(present_into(&engine, handle)), Some(GpuRefusal::NoSurface), "{way}: {handle:?} after the resume");
            }
            let after = [attach_script_slot(&engine, &first), attach_script_slot(&engine, &second)];
            assert!(after.iter().all(|handle| !before.contains(handle)), "{way}: an attach answered a handle let go: {before:?}, {after:?}");
            for handle in after {
                assert_eq!(present_into(&engine, handle), Ok(Presented::Skipped), "{way}: {handle:?} draws");
            }
            assert_eq!((first.acquired(), second.acquired()), (1, 1), "{way}: each new handle drew into its own surface");
            engine.close().expect("the engine closes");
            assert_eq!((first.holders(), second.holders()), (1, 1), "{way}: the engine's end kept a surface");
        }
    }

    /// Every handled call refuses a handle of another engine, in the engine's words, whose slot of the
    /// same number it leaves alone, as it leaves the slot the handle names on its own engine; after
    /// close, every handled call is refused as every call after close is, whoever's handle it names.
    #[test]
    fn a_handle_of_another_engine_is_refused_and_after_close_every_handle_is() {
        let (theirs_engine, ours_engine) = (engine_on_device(), engine_on_device());
        let (their_script, our_script) = (Scripted::new((8, 8), []), Scripted::new((8, 8), []));
        let (theirs, ours) = (attach_script_slot(&theirs_engine, &their_script), attach_script_slot(&ours_engine, &our_script));
        assert_eq!(theirs.slot, ours.slot, "the two slots share a number, so only the engine tells the handles apart");
        let calls: [(&str, fn(&Engine, PreviewHandle) -> Option<CraftError>); 4] = [
            ("present", |engine, handle| engine.send_present_slot(handle, json!({}), PreviewTurn::InOrder).and_then(Answer::wait).err()),
            ("present_shown", |engine, handle| present_into(engine, handle).err()),
            ("detach", |engine, handle| detach(engine, handle).err()),
            ("holding check", |engine, handle| holds(engine, handle).err()),
        ];
        let foreign = CraftError::invalid_params("the preview handle names a slot of another engine");
        for (name, call) in calls {
            assert_eq!(call(&ours_engine, theirs), Some(foreign.clone()), "{name}");
        }
        assert_eq!((holds(&ours_engine, ours), holds(&theirs_engine, theirs)), (Ok(true), Ok(true)), "a refused call touched a slot");
        assert_eq!((our_script.acquired(), their_script.acquired()), (0, 0), "a refused present reached a surface");
        ours_engine.close().expect("the engine closes");
        for (name, call) in calls {
            for handle in [ours, theirs] {
                assert_eq!(call(&ours_engine, handle), Some(CraftError::internal("engine is closed")), "{name} of {handle:?} after close");
            }
        }
    }

    /// The calls that name no handle act on the default slot alone: with a surface held by handle and
    /// none in the default slot, `has_preview_surface` answers no and a present answers no surface; a
    /// present into the default slot reaches its surface alone; the default slot's detach leaves the
    /// handled surface held, and a handled detach leaves the default slot's.
    #[test]
    fn the_calls_that_name_no_handle_act_on_the_default_slot_alone() {
        let engine = engine_on_device();
        let (handled, default) = (Scripted::new((8, 8), timeouts(1)), Scripted::new((16, 12), timeouts(1)));
        let handle = attach_script_slot(&engine, &handled);
        assert_eq!(engine.has_preview_surface(), Ok(false), "a handled slot is no default slot");
        assert_eq!(refusal(engine.present_shown(json!({}))), Some(GpuRefusal::NoSurface), "the default present with only a handled surface");
        engine.attach_preview(default.clone().maker()).expect("the default slot attaches");
        assert_eq!(engine.present_shown(json!({})), Ok(Presented::Skipped));
        assert_eq!((default.acquired(), handled.acquired()), (1, 0), "the default present reached the default slot's surface alone");
        engine.detach_preview().expect("the default slot detaches");
        assert_eq!((holds(&engine, handle), handled.holders()), (Ok(true), 2), "the default slot's detach let the handled surface go");
        engine.attach_preview(default.clone().maker()).expect("the default slot attaches again");
        assert_eq!(detach(&engine, handle), Ok(()));
        assert_eq!((engine.has_preview_surface(), default.holders()), (Ok(true), 2), "the handled detach let the default slot's surface go");
    }

    /// What a surface that panics as it is let go panics with.
    const LET_GO_PANIC: &str = "a surface panicked as it was let go";

    /// What keeps a texture target's memory alive, here a holder that logs in the app's log that it was let
    /// go, and then panics, as a platform's handle that fails as it goes.
    struct PanicsWhenLetGo(Arc<Shared>);

    impl Drop for PanicsWhenLetGo {
        fn drop(&mut self) {
            self.0.log("surface let go".to_string());
            panic!("{LET_GO_PANIC}");
        }
    }

    /// One way the GPU goes, with what the call that makes it go answers, and what a resume then answers.
    type Going = (&'static str, fn(&Engine, &Shared) -> Result<()>, Result<()>, Result<Option<String>>);

    /// Every way the GPU goes — a suspend, a reported device loss and the engine's end — lets the default
    /// slot's surface and every handled one go, though each panics as it goes: none aborts the process or
    /// keeps another, the app then drops its GPU, and the engine lets its device go, so a resume takes a
    /// device again. A suspend and the engine's end answer the first surface's panic; a device loss has no
    /// caller to answer it to, and the call it was settled before answers as it would have.
    #[test]
    fn surfaces_that_panic_as_they_go_keep_neither_a_surface_nor_the_device() {
        let panicked = Err(CraftError::internal(LET_GO_PANIC));
        let ways: [Going; 3] = [
            ("a suspend", |engine, _| engine.suspend_gpu(), panicked.clone(), Ok(None)),
            (
                "a device loss",
                |engine, shared| {
                    assert!(shared.notice(0).report("planted device loss".to_string()));
                    engine.has_preview_surface().map(drop)
                },
                Ok(()),
                Ok(None),
            ),
            ("the engine's end", |engine, _| engine.close(), panicked, Err(CraftError::internal("engine is closed"))),
        ];
        for (way, go, answer, resumed) in ways {
            let (app, shared) = Probe::new();
            let engine = Engine::start(app, GpuChoice::Preferred).expect("the engine starts");
            let panicking = || on_texture_held_by(Box::new(PanicsWhenLetGo(shared.clone())));
            engine.attach_preview(panicking()).expect("the default slot attaches");
            let handles = [attach_slot(&engine, panicking()), attach_slot(&engine, panicking())];
            assert_eq!(go(&engine, &shared), answer, "{way}");
            let mut gone = vec![attached_host()];
            gone.extend(["surface let go", "surface let go", "surface let go", "drop_gpu"].map(String::from));
            assert_eq!(shared.events(), gone, "{way}: every surface went, each before the app dropped its GPU");
            assert_eq!(engine.resume_gpu(), resumed, "{way}: the resume after it");
            if resumed.is_ok() {
                assert_eq!(shared.events().last(), Some(&attached_host()), "{way}: the resume took no device, so the engine still held one");
                assert!(handles.into_iter().all(|handle| holds(&engine, handle) == Ok(false)), "{way}: a handle holds a surface again");
            }
        }
    }

    /// What the probe app panics with as it drops its GPU, when told to.
    const DROP_GPU_PANIC: &str = "the app panicked dropping its GPU";

    /// An app whose `drop_gpu` panics keeps nothing held either: a suspend answers its panic, or, when a
    /// surface panicked as it went before it, the surface's, and the device is let go all the same, so a
    /// resume hands the app a device again.
    #[test]
    fn an_app_that_panics_dropping_its_gpu_keeps_nothing_held() {
        for (surface_panics, first) in [(false, DROP_GPU_PANIC), (true, LET_GO_PANIC)] {
            let (app, shared) = Probe::new();
            let engine = Engine::start(app, GpuChoice::Preferred).expect("the engine starts");
            *shared.dropping_gpu.lock().unwrap() = Some(Box::new(|| panic!("{DROP_GPU_PANIC}")));
            if surface_panics {
                attach_slot(&engine, on_texture_held_by(Box::new(PanicsWhenLetGo(shared.clone()))));
            }
            assert_eq!(engine.suspend_gpu(), Err(CraftError::internal(first)), "a surface panicked: {surface_panics}");
            assert_eq!(engine.resume_gpu(), Ok(None), "a surface panicked: {surface_panics}");
            let mut gone = vec![attached_host()];
            gone.extend(surface_panics.then(|| "surface let go".to_string()));
            gone.extend(["drop_gpu".to_string(), attached_host()]);
            assert_eq!(shared.events(), gone, "a surface panicked: {surface_panics}: the device was kept, or the app's GPU never dropped");
        }
    }

    /// A default attach whose surface before it panics as it is given up answers that panic, and lets its
    /// own maker go unrun through the disposer, so a maker that panics too aborts nothing; the slot is left
    /// empty.
    #[test]
    fn a_default_attach_whose_old_surface_panics_answers_that_panic_and_lets_its_maker_go() {
        let (app, shared) = Probe::new();
        let engine = Engine::start(app, GpuChoice::Preferred).expect("the engine starts");
        engine.attach_preview(on_texture_held_by(Box::new(PanicsWhenLetGo(shared.clone())))).expect("the first surface attaches");
        assert_eq!(engine.attach_preview(maker_that_panics_as_it_goes()), Err(CraftError::internal(LET_GO_PANIC)));
        assert_eq!(engine.has_preview_surface(), Ok(false), "a surface was left in the default slot");
    }

    /// An attach refused for want of a device lets its maker go unrun through the disposer, so a maker that
    /// panics as it goes changes nothing of the refusal, the default attach's or a handled one's.
    #[test]
    fn an_attach_with_no_device_answers_no_device_whatever_its_maker_does_as_it_goes() {
        let (app, _) = Probe::new();
        let engine = Engine::start(app, GpuChoice::CpuOnly).expect("the engine starts");
        assert_eq!(refusal(engine.attach_preview(maker_that_panics_as_it_goes())), Some(GpuRefusal::NoDevice), "the default attach");
        let handled = engine.send_attach_preview_slot(maker_that_panics_as_it_goes(), PreviewTurn::InOrder).and_then(Answer::wait);
        assert_eq!(refusal(handled), Some(GpuRefusal::NoDevice), "a handled attach");
    }

    /// The refusal of an attach of an object the slot `holder` names holds, in the engine's words.
    fn attached_already(holder: &str) -> CraftError {
        CraftError::invalid_params(format!("the object is attached already, in {holder}"))
    }

    /// A second handled attach of an object a handled slot holds is refused, naming that slot, before its
    /// maker runs, which goes unrun through the disposer whatever it does as it goes; the first slot still
    /// draws, and another object attaches beside it.
    #[test]
    fn a_second_handled_attach_of_an_object_a_slot_holds_is_refused_naming_the_slot() {
        let engine = engine_on_device();
        let (first, second, other) = (Scripted::new((8, 8), timeouts(1)), Scripted::new((16, 12), []), Scripted::new((4, 6), []));
        let held = attach_slot(&engine, first.clone().maker_of(7));
        let refusal_words = attached_already(&format!("handled slot {}", held.slot));
        let refused = engine.send_attach_preview_slot_of(second.clone().maker_of(7), PreviewTurn::InOrder).and_then(Answer::wait);
        assert_eq!(refused.err(), Some(refusal_words.clone()), "a second attach of the slot's object");
        assert_eq!((second.configured(), second.holders()), (vec![], 1), "the refused attach's maker ran, or was kept");
        let panicking = engine.send_attach_preview_slot_of(Attaching::of(7, maker_that_panics_as_it_goes()), PreviewTurn::InOrder).and_then(Answer::wait);
        assert_eq!(panicking.err(), Some(refusal_words), "a refused maker that panics as it goes");
        assert_eq!((present_into(&engine, held), first.acquired()), (Ok(Presented::Skipped), 1), "the first slot stopped drawing");
        let beside = attach_slot(&engine, other.clone().maker_of(8));
        assert_eq!(holds(&engine, beside), Ok(true), "another object was refused");
    }

    /// The default slot and a handled slot refuse each other's object, either way round, naming the slot
    /// that holds it, and a refused attach changes nothing; the default slot attached again with its own
    /// object attaches, giving its old surface up, as it does when no object is named.
    #[test]
    fn the_default_slot_and_a_handled_slot_refuse_each_other_s_object() {
        let engine = engine_on_device();
        let script = || Scripted::new((8, 8), []);
        let (default, refused_handled, again, handled, refused_default) = (script(), script(), script(), script(), script());
        attach_default(&engine, default.clone().maker_of(7)).expect("the default slot attaches");
        let refused = engine.send_attach_preview_slot_of(refused_handled.clone().maker_of(7), PreviewTurn::InOrder).and_then(Answer::wait);
        assert_eq!(refused.err(), Some(attached_already("the default slot")), "a handled attach of the default slot's object");
        assert_eq!(attach_default(&engine, again.clone().maker_of(7)), Ok(()), "the default slot attached again with its own object");
        assert_eq!((default.holders(), again.holders()), (1, 2), "the default slot kept its old surface");
        let slot = attach_slot(&engine, handled.clone().maker_of(9));
        let refused = attach_default(&engine, refused_default.clone().maker_of(9));
        assert_eq!(refused, Err(attached_already(&format!("handled slot {}", slot.slot))), "a default attach of a handled slot's object");
        assert_eq!((engine.has_preview_surface(), again.holders()), (Ok(true), 2), "the refused default attach gave the old surface up");
        let untouched = [&refused_handled, &refused_default].map(|script| (script.configured(), script.holders()));
        assert_eq!(untouched, [(vec![], 1), (vec![], 1)], "a refused attach's maker ran, or was kept");
    }

    /// A handled slot whose object the platform says is gone, or whose surface was found lost, answers not
    /// held, without throwing even when the platform's query panics, and its object attaches again; the
    /// default slot's holding check answers as it always has.
    #[test]
    fn a_handled_slot_whose_object_is_gone_answers_not_held() {
        let engine = engine_on_device();
        let (gone, lost, panics, default) =
            (Scripted::new((8, 8), []), Scripted::new((8, 8), [wgpu::CurrentSurfaceTexture::Lost]), Scripted::new((8, 8), []), Scripted::new((8, 8), []));
        let handles =
            [attach_slot(&engine, gone.clone().maker_of(3)), attach_slot(&engine, lost.clone().maker()), attach_slot(&engine, panics.clone().maker())];
        engine.attach_preview(default.clone().maker()).expect("the default slot attaches");
        assert_eq!(handles.map(|handle| holds(&engine, handle)), [Ok(true), Ok(true), Ok(true)], "before anything went");
        gone.set_gone();
        panics.panic_when_asked_gone();
        default.set_gone();
        assert_eq!(refusal(present_into(&engine, handles[1])), Some(GpuRefusal::SurfaceLost), "the lost surface's present");
        assert_eq!(handles.map(|handle| holds(&engine, handle)), [Ok(false), Ok(false), Ok(false)], "gone, lost, and a query that panics");
        assert_eq!(engine.has_preview_surface(), Ok(true), "the default slot's holding check changed");
        let again = engine.send_attach_preview_slot_of(Scripted::new((8, 8), []).maker_of(3), PreviewTurn::InOrder).and_then(Answer::wait);
        assert_eq!(again.map(drop), Ok(()), "a gone object still held its slot");
    }

    /// A slot whose platform query panics can be vouched for neither way: its holding check answers no, as
    /// it can promise no surface, while an attach of its object stays refused, as the object cannot be
    /// promised free, and the slot keeps its surface.
    #[test]
    fn a_slot_whose_query_panics_is_not_held_and_still_holds_its_object() {
        let engine = engine_on_device();
        let (unknown, second) = (Scripted::new((8, 8), []), Scripted::new((16, 12), []));
        let handle = attach_slot(&engine, unknown.clone().maker_of(5));
        unknown.panic_when_asked_gone();
        assert_eq!(holds(&engine, handle), Ok(false), "a slot that cannot be vouched for answered held");
        let refused = engine.send_attach_preview_slot_of(second.clone().maker_of(5), PreviewTurn::InOrder).and_then(Answer::wait);
        assert_eq!(refused.err(), Some(attached_already(&format!("handled slot {}", handle.slot))), "a second attach of its object");
        assert_eq!((second.configured(), second.holders(), unknown.holders()), (vec![], 1, 2), "the refused attach ran, or the slot let its surface go");
    }

    /// An attach of an object whose slot's surface is gone, or was found lost, lets that surface go before its
    /// own maker runs, as a detach would, and the old handle then answers as one let go: not held, and its
    /// present the empty slot's refusal.
    #[test]
    fn an_attach_of_an_object_whose_surface_went_lets_that_surface_go_first() {
        for way in ["gone", "lost"] {
            let engine = engine_on_device();
            let old = Scripted::new((8, 8), [wgpu::CurrentSurfaceTexture::Lost]);
            let handle = attach_slot(&engine, old.clone().maker_of(4));
            if way == "gone" {
                old.set_gone();
            } else {
                assert_eq!(refusal(present_into(&engine, handle)), Some(GpuRefusal::SurfaceLost), "the surface found lost");
            }
            let (watch, held_when_made) = (old.clone(), Arc::new(Mutex::new(None)));
            let (noted, maker) = (held_when_made.clone(), Scripted::new((8, 8), []).maker());
            let make: SurfaceMaker = Box::new(move |gpu| {
                *noted.lock().unwrap() = Some(watch.holders());
                maker(gpu)
            });
            let fresh = attach_slot(&engine, Attaching::of(4, make));
            // The test's `old` and the maker's `watch` are the only holders left once the engine let go.
            assert_eq!(*held_when_made.lock().unwrap(), Some(2), "{way}: the old surface was still held as the new one was made");
            assert_eq!((holds(&engine, handle), holds(&engine, fresh)), (Ok(false), Ok(true)), "{way}");
            assert_eq!(refusal(present_into(&engine, handle)), Some(GpuRefusal::NoSurface), "{way}: the old handle answers as one let go");
        }
    }
}
