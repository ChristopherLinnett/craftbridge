//! The interface a Craft app's session shows the universal runtime.

use crate::Result;
use crate::error::CraftError;
use crate::frames::{FrameBytes, PixelFormat};
use crate::preview::Surface;
use crate::tasks::TaskEvent;
use serde_json::Value;
use std::path::PathBuf;

/// A hosted Craft app's session. The app plugin implements this against its own app's engine; the
/// runtime never knows which app it hosts, only this interface (plan §16).
///
/// A session is `Send` because the runtime moves it onto the engine thread it spawns, and is reached
/// only there: everything that happens to it is a [`crate::Engine`] call, answered in the order the
/// app made it (plan §16, L1). It is dropped there too, behind the same guard as a call, when the
/// engine is closed or its handle dropped.
pub trait CraftApp: Send {
    /// Run one named request with its JSON parameters and answer with the result JSON. A failed
    /// request is an error, never a panic of the caller's: the runtime already guards this call, so
    /// a panic the app itself did not catch becomes [`crate::CraftError::Internal`] and the session
    /// stays.
    fn request(&mut self, method: &str, params: Value) -> Result<Value>;

    /// Run one named request that runs long enough to show progress — an export — reporting its
    /// progress to `on_progress`, stopping when that answers `false`, and listing every file it is
    /// about to write with `list_outputs` before it writes any of them (plan §16, §19, D-17).
    ///
    /// An app with no such request keeps this default, which answers every method
    /// [`crate::CraftError::Unsupported`], as [`CraftApp::request`] answers a method its table does
    /// not hold: the refusal is the same for every such app, so it is written once, here.
    ///
    /// An implementation that runs the request:
    ///
    /// * calls `on_progress(done, total, seconds_left)` from the start of the work to its end, once
    ///   every [`crate::PROGRESS_INTERVAL`] (the CLI's interval, waited between one report and the
    ///   next), in the work's own units, with `seconds_left` `None` while it has no estimate. The
    ///   engine answers progress, cancel, `info` and a preview call that asked not to wait only inside
    ///   these calls and reaches the session through no other call until this one returns (plan §13,
    ///   L3), so their spacing is how late a cancel, or that call's answer, is seen;
    /// * on the first `false`, stops the work straight away, winding it off as the app's own cancel
    ///   does — for an export, stopping the render so the exporter removes the files it opened for
    ///   that output (L4) — and returns. A `false` means the caller's `CancelToken` was set or the
    ///   engine is closing (plan §16 behaviour 4), and every later call answers `false` again;
    /// * otherwise runs the request to its end and answers as [`CraftApp::request`] does;
    /// * hands `list_outputs` every file the request may write, as the paths its own writer will
    ///   open, once it knows them and before it writes the first: for a render, once its items are
    ///   queued and before the render starts, each output of each item (every file of an image
    ///   sequence, every segment, the render log), since a file the export writes is not always the
    ///   name it was given (a PNG sequence asked for at `card.png` writes `card_00000.png` on).
    ///   `list_outputs` may be called more than once; each call adds to the export's list. It
    ///   answers an error, which the implementation returns without writing those files, when a
    ///   path lies outside the container or in another export's own folder
    ///   ([`crate::export::own_folders`]), is a folder or a link, is one another export of the app
    ///   has listed and not ended, or the list cannot be written;
    /// * when it has finished files that must outlive a call that does not succeed, because the caller
    ///   is told of them another way, as a queue tells of its finished items through each item's status,
    ///   or because the project reads them by then, as a fill's layer reads its frames, lists those
    ///   files again before it answers, its success included, since a success can still be answered
    ///   `Cancelled` (below). Listing a file again says it is finished, so it is done for nothing else;
    /// * when work it started may still write the listed files after the call ends, because a stop gave
    ///   up waiting for that work, as one made while a panic unwinds out of the call does, says so with
    ///   [`crate::export::work_outlives_the_call`] before the call ends.
    ///
    /// The list is the engine's pending-export journal: when the app is killed mid-export, the next
    /// start deletes each listed file the export wrote, leaving any it never reached as they were and
    /// any that took an earlier file's place whole ([`crate::export::own_folders`]), then removes each
    /// folder of those files' paths that was not there when they were listed, once it holds nothing;
    /// the engine clears the list when this call returns, whatever its outcome, and unless the call
    /// succeeded it first deletes what it lists in the same way, all but the files listed again as
    /// finished (none after a panic), so a file at an output path means a finished render and an
    /// implementation need not remove its own files. A call that says its work outlives it is settled
    /// as [`crate::export::work_outlives_the_call`] says instead. An engine started without folders
    /// keeps no journal, and its `list_outputs` lists nothing.
    ///
    /// Once `on_progress` has answered `false`, the call answers [`crate::CraftError::Cancelled`]
    /// whatever the implementation returns, an error included: the caller asked to stop and the
    /// work stopped. Only a listed file the engine cannot delete then is answered instead, as
    /// [`crate::CraftError::Io`] naming it, since a caller told that no file was made must find
    /// none. Work that ends between two reports makes no report that could answer `false`, so the
    /// engine looks for the stop once more as the call returns, and answers a success that arrives
    /// behind one `Cancelled` too, its files deleted. Only a failure keeps its own answer then, as it
    /// does with no stop at all, for no `false` caused it, with a listed file the engine cannot delete
    /// named after its message. A panic is answered as one in
    /// [`CraftApp::request`] is, and the file named after its message in the same way.
    fn request_with_progress(
        &mut self,
        method: &str,
        params: Value,
        on_progress: &mut dyn FnMut(u64, u64, Option<f64>) -> bool,
        list_outputs: &mut dyn FnMut(&[PathBuf]) -> Result<()>,
    ) -> Result<Value> {
        let _ = (params, on_progress, list_outputs);
        Err(CraftError::unsupported(format!("`{method}` does not run with progress in this app")))
    }

    /// Render one frame as `format` (plan §14, §16, §17). Binary pixels cannot come back through
    /// [`CraftApp::request`]'s JSON, so a frame has this call of its own, which the engine makes on
    /// its own thread in the order the calls were made, as it makes every call.
    ///
    /// The implementation builds its answer with [`FrameBytes::new`], handing it the bytes its
    /// render produced, so the format's size check and the premultiplied conversion are the core's
    /// one copy of them and no frame is copied on the way.
    ///
    /// An app with no frames keeps this default, which answers [`crate::CraftError::Unsupported`]:
    /// the refusal is the same for every such app, so it is written once, here.
    fn frame(&mut self, params: Value, format: PixelFormat) -> Result<FrameBytes> {
        let _ = (params, format);
        Err(CraftError::unsupported("this app renders no frames"))
    }

    /// Draw one preview frame into `surface` (plan §16, §17).
    ///
    /// What the frame is is the app's: `params` is the present call's own (§17's `{comp, time}`
    /// for EffectCraft's preview), and the app renders for it and draws the result through the
    /// surface — a composited texture through [`Surface::present`], a CPU-rendered one whole
    /// through [`Surface::present_frame`]. The surface is the engine's: choosing what it is
    /// configured with, acquiring a frame, drawing and showing it, and every way a surface is
    /// outdated, lost or fails answers [`crate::CraftError::Gpu`] with the session kept, so the
    /// app never sees a driver's panic, and an app that just wants a picture asks nothing else of
    /// it.
    ///
    /// An app that previews nothing keeps this default, which answers
    /// [`crate::CraftError::Unsupported`]: the refusal is the same for every such app, so it is
    /// written once, here.
    fn present(&mut self, params: Value, surface: &mut Surface) -> Result<()> {
        let _ = (params, surface);
        Err(CraftError::unsupported("this app previews no frames"))
    }

    /// Answer one line of the app's MCP transport (a JSON-RPC message) with the one line it replies
    /// with, or `None` when the line needs no reply, as a notification does. It acts on the same
    /// session [`CraftApp::request`] does, so an agent driving the session through MCP and the app
    /// calling it directly see one document. The default is an app with no MCP endpoint, which
    /// replies to nothing.
    fn mcp(&mut self, _line: &str) -> Option<String> {
        None
    }

    /// What the app must build before it can render on `gpu`, a device it is about to be handed (plan §16,
    /// §17), so its engine answers calls while that is built. The engine asks for it on its own thread at
    /// its start and on a [`crate::Engine::resume_gpu`], and runs it on a thread of its own, behind the guard
    /// it runs every call behind. Meanwhile the app has no GPU: the engine hands it a `CpuOnly` note
    /// ([`crate::GPU_STARTING`]) and calls it as ever, and once the build has succeeded hands it `gpu` itself
    /// through [`CraftApp::attach_gpu`], between two calls.
    ///
    /// The build only makes objects on the device and submits no work to its queue: the app may leave for the
    /// background while it runs, where an engine submits none. From here on the app has the device's
    /// failures reach its notice ([`crate::gpu::GpuDevice::report_failures`]), so a device that fails under the build is
    /// dropped as any other is. A preview may then show on another device, which the app is not handed: it draws the
    /// CPU's frames there through [`CraftApp::present`]. A build
    /// whose GPU is given up first has the device destroyed under it, so what it has left to make comes at
    /// once and is worth nothing, and nobody takes it, whether the build then answers that it failed or not.
    ///
    /// An app that takes a device at once keeps this default, which builds nothing.
    fn prepare_gpu(&mut self, gpu: &crate::gpu::GpuDevice) -> Option<crate::GpuBuild> {
        let _ = gpu;
        None
    }

    /// Hand the app the engine's GPU, as [`crate::gpu::GpuDevice::request`] answered it (plan §16,
    /// §17): a device to render on, or `CpuOnly` with the reason every render runs on the CPU (L7),
    /// which the app reports in `info.gpu`. The engine calls it on its own thread between two calls,
    /// at its start (again with a `CpuOnly` note naming the refusal, when this answered an error for
    /// the device) and on every [`crate::Engine::resume_gpu`] that finds no device held, or one the app
    /// could not take before, and the app installs the device's failure callbacks
    /// ([`crate::gpu::GpuDevice::report_failures`]) so the device's notice
    /// ([`crate::gpu::GpuDevice::device_failure_notifier`]) gets the first failure. An app whose render waits for
    /// the GPU has the notice tell that render too ([`crate::GpuFailure::tell`]), before anything can be drawn on the
    /// device: the engine drops the GPU between two calls, and the notice says in the middle of one that the device
    /// failed, or that the engine was told to use it no more ([`crate::Engine::retire_gpu`]). A device the app was
    /// prepared for ([`CraftApp::prepare_gpu`]) comes once the build has succeeded, or, where the system gave
    /// no thread to build on, at once with nothing built: the app builds it here then. An answer of
    /// [`CraftError::Gpu`] says the device could not be taken, and the app keeps rendering on the CPU. A device whose
    /// build beside the engine failed, or that was refused after it, is not the app's any more, but the engine keeps it
    /// for the preview surfaces on it, into which [`CraftApp::present`] draws the CPU's frames. So it does with one the
    /// app refuses on a resume that found it held. One refused at once, as nothing was built beside the engine, never had
    /// a surface and is given up.
    ///
    /// An app that renders on no GPU keeps this default, which answers
    /// [`CraftError::Unsupported`]: the refusal is the same for every such app, so it is written
    /// once, here.
    fn attach_gpu(&mut self, gpu: &crate::gpu::GpuDevice) -> Result<()> {
        let _ = gpu;
        Err(CraftError::unsupported("this app attaches no GPU device"))
    }

    /// Take the GPU away: every render runs on the CPU again and `info.gpu` says why (plan §17). The
    /// engine calls it between two calls once the device's failure notice has its first report
    /// ([`crate::Engine::retire_gpu`] makes one), on
    /// [`crate::Engine::suspend_gpu`], and as the engine ends, before the session is dropped, so the app
    /// never checks the notice itself. Each time, it runs once the engine has let go of every preview
    /// surface it holds. It calls it too, with the surfaces kept, when the app could not take a device it was
    /// prepared for ([`CraftApp::attach_gpu`]). A swapchain whose configure the platform still holds past the engine's bound is
    /// not the engine's to let go ([`crate::preview`]): it keeps its target until the platform returns
    /// it, and the engine does not wait for that, so on Android a new attach of that window can be
    /// refused until then. Dropping a GPU the app does not hold is not a failure, so an app with
    /// nothing to drop keeps this default, which does nothing.
    fn drop_gpu(&mut self) {}

    /// Apply the background work that has finished, tell `told` of each task that landed since the last
    /// tick, once, as the app's own record of it ([`TaskEvent::Landed`]), and answer whether work still runs
    /// (plan §16). An app whose record of its tasks keeps only its newest tells [`TaskEvent::Missed`] first,
    /// once, when that record has passed the last one told before this tick could read what came after it.
    ///
    /// The engine ticks on its own thread after every call it answers, a long job included once it has ended,
    /// and, while the last tick answered `true`, at every [`crate::PROGRESS_INTERVAL`] that passes with no
    /// call; never while a call is being answered. So work that finishes lands within one beat with no call
    /// from the app, and with none running the engine blocks between calls and ticks nothing. A tick enters
    /// the app as a call does: a device that failed is dropped before it, and a panic is caught as a call's
    /// is, the engine ticking again at its next beat. What `told` is told goes to the listener of
    /// [`crate::Engine::listen_for_tasks`]. An app with no background work keeps this default, which tells of
    /// nothing and answers that nothing runs.
    fn tick(&mut self, told: &mut dyn FnMut(TaskEvent)) -> bool {
        let _ = told;
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gpu::{GpuChoice, GpuDevice};

    struct NoGpu;

    impl CraftApp for NoGpu {
        fn request(&mut self, _method: &str, _params: Value) -> Result<Value> {
            Ok(Value::Null)
        }
    }

    /// The trait's default, pinned to its words: an app that attaches no device says so, and a
    /// drop it holds nothing for stays the silence the default is.
    #[test]
    fn an_app_that_attaches_no_device_refuses_with_the_default() {
        let mut app = NoGpu;
        let error = app.attach_gpu(&GpuDevice::request(GpuChoice::CpuOnly)).expect_err("an app with no GPU says so");
        match error {
            CraftError::Unsupported { message } => assert_eq!(message, "this app attaches no GPU device", "the refusal's words are pinned"),
            other => panic!("the default refusal must be `Unsupported`, got {other:?}"),
        }
        app.drop_gpu();
        assert!(app.prepare_gpu(&GpuDevice::request(GpuChoice::CpuOnly)).is_none(), "an app that says nothing has nothing to build");
    }
}
