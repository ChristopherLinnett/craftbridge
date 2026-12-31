//! [`EffectCraftApp`]: the construction of plan §19 and the dispatch of the §14 method table.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use craftbridge_core::folders::Folders;
use craftbridge_core::former_roots::FormerRoots;
use craftbridge_core::{
    CraftApp, CraftError, FrameBytes, GpuBuild, GpuDevice, GpuFailure, PixelFormat, Platform, Result, Surface, TaskEvent, give_back_freed_memory,
};
// The core and the engine both call their type `Confinement`: the core's carries the roots the app's
// folders make, the engine's checks every access against those same roots. They meet in this file
// alone, so the engine's is renamed here to keep the two apart.
use effectcraft_automation::confine::Confinement as EngineConfinement;
use effectcraft_automation::{Backend, McpServer};
use effectcraft_engine::render::ExprHost;
use effectcraft_engine::render_queue::Exporter;
use effectcraft_engine::{CommandGate, Session};
use effectcraft_render::memory::Accountant;
use serde_json::Value;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver};

use crate::gate::OnSession;
use crate::hardware::HardwareChoice;
use crate::previews::Previews;
use crate::requests::{self, RenderRequest};
use crate::runner::{self, ListOutputs, Progress};
use crate::shape::{Contract, Described, Door, Shape, Takes};
use crate::{files, fill, info, mcp, methods, open_check, orphans, plugins, properties, replay, session, templates, timings};

/// How many records the session's job log keeps: `finish_task` drops the oldest past this many
/// (`crates/engine/src/background/jobs.rs`).
const JOB_LOG_KEEPS: usize = 50;

/// A hosted EffectCraft session: the MCP server built at construction, which owns the headless
/// [`Backend`] and the confined session behind it (plan §19).
///
/// The core moves the app onto the engine thread and reaches it only through its [`CraftApp`]
/// calls, so nothing here needs a lock: one call at a time is what the engine thread already gives
/// it.
pub struct EffectCraftApp {
    /// Every method reaches the session through this server's backend, so the app keeps the server
    /// itself rather than the backend inside it: the `mcp` call answers its lines from here, and an
    /// app that wired the line transport around a copy of the backend would fork the session.
    server: McpServer,
    /// The notice of the device last handed to [`CraftApp::prepare_gpu`] or [`CraftApp::attach_gpu`],
    /// kept so [`Self::drop_gpu`] can name in `info.gpu` the failure that ended it (§17). The engine
    /// reads the same notice and calls `drop_gpu` between two calls once it has a report; the app never
    /// polls it.
    gpu_failure: Option<GpuFailure>,
    /// The compositor on the device last handed to [`CraftApp::attach_gpu`]: what `present` leaves a
    /// display frame on, which the preview surface blits without a copy through the CPU (§17). It is the
    /// same device the session's `accel` renders on, a cheap clone of it, and goes where that goes.
    display: Option<effectcraft_gpu::Gpu>,
    /// Where the compositor being built beside the engine for the next [`CraftApp::attach_gpu`] arrives
    /// ([`CraftApp::prepare_gpu`]).
    built: Option<Receiver<effectcraft_gpu::Gpu>>,
    /// What the calls it answers need of the app's folders.
    kept: Kept,
    /// The app among those of the process, whose sessions share one memory accountant.
    sharer: session::Sharer,
    /// When it draws a preview on the GPU, for the exports of the process's other engines.
    previews: Previews,
    /// Whether the export being answered chose hardware encoding, which the session's exporter reads.
    hardware: HardwareChoice,
    /// The app's place in the iOS plug-in gate's folder list, held while the app lives (§19).
    _admission: plugins::Admission,
    /// The id of the newest record of the session's job log [`CraftApp::tick`] has told of, so each is told
    /// once: a task's id is the session's own count, never given twice.
    last_told: Option<String>,
}

/// What the app keeps of its folders for the calls it answers, handed to each door as a parameter of the
/// call ([`Method::Commands`], [`mcp::answer`]).
pub(crate) struct Kept {
    /// The app's staged folder, inside the container, where a source the session may not write beside
    /// is copied to be read ([`crate::staging`]). Not the cache: a saved project names these copies,
    /// and the system may empty the cache while the app is not running.
    pub(crate) staged: PathBuf,
    /// The places the container and the bundle have had, from which an opening follows the media a
    /// project saved before they moved names ([`crate::open_check`]).
    pub(crate) former: FormerRoots,
    /// The gigabytes of the memory the session keeps out of its caches' reach until an app says otherwise
    /// ([`session::keep_back_own_share`]).
    kept_back_gb: u32,
}

/// Run `call`, one call of an app that runs commands the app names, on `host`, as every door runs one, asking `gate`
/// of each command it reaches: the project it leaves open has its footage checked ([`open_check::watching`]), and
/// wherever the settings stand at EffectCraft's own share of the memory, as each command is reached and as the call
/// ends, the session has its own ([`session::keep_back_own_share`]). `kept` is what the app keeps, which a server no
/// app holds has none of.
///
/// An app that purges the caches wants the memory, so once a call that did has ended, whether or not a later command of
/// it failed, what they held goes back to the phone and does not wait in the allocator for the next buffers of its size.
/// Only such a call gives it back: an edit empties caches as well, and the next picture takes the same buffers again.
pub(crate) fn watching<H: OnSession, T>(host: &mut H, kept: Option<&Kept>, gate: Option<CommandGate>, call: impl FnOnce(&mut H) -> T) -> T {
    let Some(kept) = kept else { return open_check::watching(host, None, gate, call) };
    let own_share = kept.kept_back_gb;
    let purged = Arc::new(AtomicBool::new(false));
    let noted = Arc::clone(&purged);
    let keeping: CommandGate = Arc::new(move |session: &mut Session, command: &str, params: &Value| {
        session::keep_back_own_share(session, own_share);
        noted.fetch_or(methods::purges(command, params), Ordering::Relaxed);
        gate.as_ref().map_or(Ok(()), |gate| gate(session, command, params))
    });
    let answered = open_check::watching(host, Some(&kept.former), Some(keeping), call);
    if let Some(session) = host.on_session() {
        session::keep_back_own_share(session, own_share);
    }
    if purged.load(Ordering::Relaxed) {
        give_back_freed_memory();
    }
    answered
}

impl EffectCraftApp {
    /// Build the app from the folders the app named (plan §19, steps 1 to 4): prepare the folders
    /// and make the confinement they derive, build the session, run it headless and confined, and
    /// serve it through the MCP server every method reaches it by.
    ///
    /// The folders are prepared first because the engine's confinement resolves its roots on disk,
    /// and a root that is not there yet would be refused before the folder that would be it exists.
    pub fn new(folders: &Folders) -> Result<Self> {
        Self::for_platform(Platform::current(), folders)
    }

    /// [`Self::new`], with the session's exporter handed to `exporter` and its expression engine to
    /// `expressions`, and what each answers used in its place. A host tool that has to decide when an export
    /// may finish, or how long a background task stays under way (a conformance runner, whatever the machine's
    /// speed), can only do that from inside them: the exporter is the one place a render's progress is answered
    /// while the render is running, and the expression engine is what a task asks, on its own threads, for each
    /// frame it takes.
    pub fn wrapping(
        folders: &Folders,
        exporter: impl FnOnce(Arc<dyn Exporter>) -> Arc<dyn Exporter>,
        expressions: impl FnOnce(Arc<dyn ExprHost>) -> Arc<dyn ExprHost>,
    ) -> Result<Self> {
        Self::assemble(Platform::current(), folders, exporter, expressions)
    }

    /// The app as `platform` builds it: [`Self::new`] for this build's own platform, and for the
    /// tests the same construction with another platform's plug-in policy (§19), so the policy of
    /// each platform is pinned on the host through the app's own door and confinement.
    pub(crate) fn for_platform(platform: Platform, folders: &Folders) -> Result<Self> {
        Self::assemble(platform, folders, |exporter| exporter, |expressions| expressions)
    }

    /// The construction of [`Self::for_platform`], with the session's exporter passed through `exporter` and its
    /// expression engine through `expressions`.
    fn assemble(
        platform: Platform,
        folders: &Folders,
        exporter: impl FnOnce(Arc<dyn Exporter>) -> Arc<dyn Exporter>,
        expressions: impl FnOnce(Arc<dyn ExprHost>) -> Arc<dyn ExprHost>,
    ) -> Result<Self> {
        let roots = folders.prepare()?;
        // A long write the system killed leaves its temporary file beside the file it was writing,
        // and no journal could list that file: its name is drawn as the write starts, later than
        // any listing of it could be. The start takes those back here, in the one path an engine
        // of this app starts by — the core deals with the files the pending-export journal still
        // lists one step on, in `Engine::start_in` — and takes nothing else (AD21).
        orphans::sweep(folders);
        // The iOS plug-in gate reads the app's plug-in folder from where the loader function can
        // reach it, since a loader is a plain function pointer (§19); the folder is resolved on
        // disk, so it is handed over once the folders are prepared.
        let admission = plugins::admit(platform, folders);
        // The session's exporter reads this choice while an export is being answered; the app starts
        // it with nothing chosen, and `request_with_progress` sets it for the length of one call.
        let hardware = HardwareChoice::default();
        let mut session = session::build(platform, folders, &hardware);
        let kept_back_gb = session.prefs.memory.ram_reserved_gb;
        session.exporter = session.exporter.map(exporter);
        session.expr = session.expr.map(expressions);
        let mut backend = Backend::headless(session);
        let confinement = EngineConfinement::new(roots.read_roots(), &[roots.write_root().to_path_buf()]).map_err(|error| CraftError::io(error.to_string()))?;
        session::confine(&mut backend, confinement);
        Ok(Self {
            server: McpServer::new(backend),
            gpu_failure: None,
            display: None,
            built: None,
            kept: Kept { staged: folders.staged.clone(), former: FormerRoots::remember(folders), kept_back_gb },
            sharer: session::Sharer::new(),
            previews: Previews::beside(Accountant::global()),
            hardware,
            _admission: admission,
            last_told: None,
        })
    }

    /// The parameters of a call this app answers, with a template the session may not write beside
    /// replaced by a copy inside the container ([`templates::staged`]): the one place every call that
    /// names a template passes through, once it is known to answer the method.
    fn staged(&mut self, method: &str, params: Value) -> Result<Value> {
        templates::staged(self.server.backend(), &self.kept.staged, method, params)
    }
}

/// One method's answer, by what it is handed. Every method is handed the backend the session sits
/// behind and the parameters the call carried; a method that runs the commands the app names, or a project
/// file's, is handed what the app keeps of its folders too: the staged one, where the door puts the copy a
/// command that writes beside its source reads ([`crate::imports`]), and the former places of its roots,
/// which an opening follows ([`crate::open_check`]). Each row of [`METHODS`] says which kind its method is,
/// so both reach a method as a parameter of the call answering it, and by no other way.
enum Method {
    /// A method that runs only commands of the plugin's own choosing, none of which the door copies for
    /// and none of which opens a project file.
    Own(fn(&mut Backend, &Value) -> Result<Value>),
    /// A method that runs the commands the app names, or a project file's.
    Commands(fn(&mut Backend, &Kept, &Value) -> Result<Value>),
}

/// The methods of the plan's §14 table `request` answers, by name. It is the one list of them: the
/// dispatch reads it, and the refusal of every other name recites it, so the refusal names what
/// `request` answers truly whatever a build adds to it.
const METHODS: [(&str, Method, Shape); 16] = [
    ("info", Method::Own(info::info), Shape::reads(Takes::Own(&methods::NONE))),
    ("commands", Method::Own(methods::commands), Shape::reads(Takes::Own(&methods::COMMANDS))),
    ("exec", Method::Commands(methods::exec), Shape::changes(Takes::Own(&methods::STEP))),
    ("run", Method::Commands(methods::run), Shape::changes(Takes::Own(&methods::RUN))),
    ("props", Method::Own(properties::props), Shape::reads(Takes::Own(&properties::PROPS)).by(Contract::Tool("get_layer"))),
    ("get", Method::Own(properties::get), Shape::reads(Takes::Own(&properties::GET)).by(Contract::Tool("get_property"))),
    ("set", Method::Own(properties::set), Shape::changes(Takes::Own(&properties::SET)).by(Contract::Tool("set_property"))),
    ("open", Method::Commands(files::open), Shape::changes(Takes::Own(&files::OPEN_PARAMS)).by(Contract::Command("file.open"))),
    ("save", Method::Commands(files::save), Shape::changes(Takes::Own(&files::SAVE_PARAMS)).by(Contract::Command("file.save"))),
    ("saveAs", Method::Commands(files::save_as), Shape::changes(Takes::Own(&files::SAVE_AS_PARAMS)).by(Contract::Command("file.saveAs"))),
    ("new", Method::Commands(files::new), Shape::changes(Takes::Own(&methods::NONE)).by(Contract::Command("file.newProject"))),
    (replay::METHOD, Method::Commands(replay::replay), Shape::changes(Takes::Own(&replay::REPLAY))),
    ("timings", Method::Own(timings::timings), Shape::reads(Takes::Own(&timings::TIMINGS))),
    ("template.open", Method::Own(templates::open), Shape::changes(Takes::Own(&templates::OPEN_PARAMS))),
    ("template.setMedia", Method::Own(templates::set_media), Shape::changes(Takes::Own(&templates::SET_MEDIA_PARAMS))),
    ("previewRequest", Method::Own(requests::preview_request), Shape::reads(Takes::Own(&requests::PREVIEW_REQUEST_FIELDS))),
];

/// One method that runs long enough to report progress: the backend, the parameters, the listener
/// that answers `false` to stop it, and the lister of the files it may write.
type ProgressMethod = for<'a> fn(&mut Backend, &Value, Progress<'a>, ListOutputs<'a>) -> Result<Value>;

/// Where a progress method's render request sits in its parameters, which is what the session's hardware
/// choice is read from.
type RequestOf = fn(&Value) -> Option<&Value>;

/// The methods `request_with_progress` answers, by name, the one list of them as [`METHODS`] is of
/// `request`'s: the dispatch reads it and so does its refusal. Each names where its render request sits,
/// so a method added here cannot render without its hardware choice being read.
const PROGRESS_METHODS: [(&str, ProgressMethod, RequestOf, Shape); 3] = [
    ("export", runner::export, runner::export_request, Shape::changes(Takes::Own(&requests::FIELDS))),
    ("template.render", templates::render, templates::render_request, Shape::changes(Takes::Own(&templates::RENDER_PARAMS))),
    (
        methods::FILL,
        fill::generate,
        fill::render_request,
        Shape::changes(Takes::Command(methods::FILL, &fill::EXTRA_PARAMS)).by(Contract::Command(methods::FILL)),
    ),
];

/// The requests with keys that reach the app through a call of its own ([`CraftApp::frame`] and
/// [`CraftApp::present`]), each with the list its parser refuses every other key by. A `frame` call is two
/// of them, since one that names a `template` takes other keys. The core's other calls are not here because
/// none reads a key: `mcp` takes a line of its transport, whose tools state their own input, and the rest
/// take a device or nothing.
pub(crate) const DOORS: [Door; 3] = [
    Door { name: "frame", call: "frame", changes_document: false, keys: &requests::FRAME_FIELDS },
    Door { name: "present", call: "present", changes_document: false, keys: &requests::FRAME_FIELDS },
    // The template is brought into the project as a new instance, whose frame is then rendered.
    Door { name: "template.frame", call: "frame", changes_document: true, keys: &templates::FRAME_PARAMS },
];

/// Every row of the two tables as the API surface describes it, `request`'s first.
pub(crate) fn described() -> Vec<Described> {
    let own = METHODS.iter().map(|(name, _, shape)| (name, false, shape));
    let reporting = PROGRESS_METHODS.iter().map(|(name, .., shape)| (name, true, shape));
    own.chain(reporting)
        .map(|(name, progress, shape)| Described { name, progress, changes_document: shape.changes_document, takes: shape.takes, contract: shape.contract })
        .collect()
}

impl CraftApp for EffectCraftApp {
    /// Answer one method of the plan's §14 table through the function [`METHODS`] names for it.
    /// Every other name — a §14 method `request` does not answer, or no method at all — answers
    /// `Unsupported`, the row of a capability this build lacks, naming what was asked and the
    /// methods `request` does answer: a newer app asking an older build for a method it lacks is
    /// the case the refusal is for. It speaks of `request` alone because the core reaches the app
    /// through calls of its own for the binary `frame`, the line `mcp` and a call with progress
    /// (plan §16), so a name refused here can be one the app answers through another call.
    fn request(&mut self, method: &str, params: Value) -> Result<Value> {
        let _call = self.sharer.call_begins(self.server.backend());
        match METHODS.iter().find(|(name, ..)| *name == method) {
            Some((_, answer, _)) => {
                let params = self.staged(method, params)?;
                match answer {
                    Method::Own(answer) => answer(self.server.backend(), &params),
                    Method::Commands(answer) => answer(self.server.backend(), &self.kept, &params),
                }
            }
            None => Err(CraftError::unsupported(not_answered(method, "request", METHODS.iter().map(|(name, ..)| *name)))),
        }
    }

    /// Answer one method of the plan's §14 table that reports progress through the function
    /// [`PROGRESS_METHODS`] names for it. Every other name answers `Unsupported`, as the core's
    /// default for an app with no such call does, naming the methods this call does answer. The
    /// method lists the files it may write through `list_outputs` before it writes any.
    fn request_with_progress(
        &mut self,
        method: &str,
        params: Value,
        on_progress: &mut dyn FnMut(u64, u64, Option<f64>) -> bool,
        list_outputs: &mut dyn FnMut(&[PathBuf]) -> Result<()>,
    ) -> Result<Value> {
        let _call = self.sharer.call_begins(self.server.backend());
        match PROGRESS_METHODS.iter().find(|(name, ..)| *name == method) {
            Some((_, answer, request_of, _)) => {
                let params = self.staged(method, params)?;
                let _chosen = self.hardware.scope(request_of(&params).is_some_and(RenderRequest::chooses_hardware));
                let _exports = self.previews.rest();
                answer(self.server.backend(), &params, on_progress, list_outputs)
            }
            None => Err(CraftError::unsupported(not_answered(method, "request_with_progress", PROGRESS_METHODS.iter().map(|(name, ..)| *name)))),
        }
    }

    /// Render one frame (plan §14's binary `frame`): the request is resolved as `render-frame`
    /// resolves its flags, and when it names a `template` the frame is that template's instance, as
    /// `render-frame --template` renders it. It has no row in [`METHODS`], so `request` keeps refusing
    /// the name.
    fn frame(&mut self, params: Value, format: PixelFormat) -> Result<FrameBytes> {
        let _call = self.sharer.call_begins(self.server.backend());
        let params = self.staged(templates::FRAME, params)?;
        templates::frame(self.server.backend(), &self.previews, &params, format)
    }

    /// Draw one preview frame (plan §14's `present`): the request is a `frame` call's, resolved as a
    /// `frame` resolves it, and the frame is drawn into the surface the core hands over, on the GPU
    /// where the app holds one and the project asks for GPU acceleration, and from the CPU's pixels
    /// otherwise, the same picture either way ([`requests::picture`], §17).
    fn present(&mut self, params: Value, surface: &mut Surface) -> Result<()> {
        let _call = self.sharer.call_begins(self.server.backend());
        requests::present(self.server.backend(), &self.previews, self.display.as_ref(), &params, surface)
    }

    /// Answer one line of the MCP transport through the server built at construction, which owns the
    /// session every method reaches. It is not a row of [`METHODS`]: a line is not a method call, so
    /// `request` keeps refusing the name `mcp`.
    fn mcp(&mut self, line: &str) -> Option<String> {
        let _call = self.sharer.call_begins(self.server.backend());
        mcp::answer(&mut self.server, &self.kept, line)
    }

    /// Build the compositor for the device beside the engine (§17), as EffectCraft's desktop app builds its
    /// own beside its window (`crates/ui-egui/src/app/gpu.rs`, `spawn_gpu_build`): `Gpu::new` compiles the
    /// compositor's programs, which takes a phone seconds, makes objects on the device and submits nothing.
    /// The device's failures reach the notice from here on, so one that comes while the programs compile
    /// drops the GPU as a later one does.
    ///
    /// Not on a software adapter, as an Android emulator's, which draws nothing while it compiles: a preview
    /// made beside the build would wait for all of it, and be skipped where that takes more than the second a
    /// present waits. The compositor is built there as the device is taken, before any call is answered.
    fn prepare_gpu(&mut self, gpu: &GpuDevice) -> Option<GpuBuild> {
        let (adapter, device, queue) = gpu.parts().map(|(adapter, device, queue)| (adapter.clone(), device.clone(), queue.clone()))?;
        if adapter.get_info().device_type == wgpu::DeviceType::Cpu {
            return None;
        }
        gpu.report_failures();
        let (hand_over, built) = mpsc::sync_channel(1);
        self.built = Some(built);
        self.gpu_failure = Some(gpu.device_failure_notifier());
        Some(Box::new(move || {
            let compositor = effectcraft_gpu::Gpu::new(&adapter, device, queue).map_err(CraftError::gpu)?;
            // Nobody takes it once the GPU was given up.
            let _ = hand_over.send(compositor);
            Ok(())
        }))
    }

    /// Take the device the core built (§17). A device is handed to EffectCraft's own
    /// `Gpu::new(adapter, device, queue)` — the hand-over EffectCraft's desktop app makes of its
    /// window's device — beforehand ([`CraftApp::prepare_gpu`]) or, where nothing was built, here, and
    /// the session renders on the result: `Session.accel` carries it, the CPU note goes away, and
    /// `info.gpu` names the adapter (§19 step 5). A `CpuOnly` answer is not a failure: its reason
    /// becomes the session's note, and every render runs on the CPU (L7).
    ///
    /// The device's failures then go to the core's notice for this device ([`GpuDevice::report_failures`]), and the notice
    /// tells the compositor's shared-device notifier, which a borrowed device's owner must forward to so pending
    /// readbacks settle the moment the device is gone (`crates/gpu/src/context.rs`, `GpuContext::new` and
    /// `GpuContext::device_failure_notifier`). An engine told to use its GPU no more reports there too
    /// ([`craftbridge_core::Engine::retire_gpu`]), so an export under way draws the picture it was waiting for, and
    /// each one after it, on the CPU, as EffectCraft's renderer does when its device is gone
    /// (`crates/render/src/pipeline.rs`, `Renderer::comp_frame_with`). The first report is the one the notice keeps, and
    /// the engine drops the GPU before the next call (§17).
    fn attach_gpu(&mut self, gpu: &GpuDevice) -> Result<()> {
        let Some((adapter, device, queue)) = gpu.parts() else {
            let Some(session) = self.server.backend().session() else {
                return Err(CraftError::gpu("this app's session sits behind a bridge, which holds no GPU to note"));
            };
            session.accel = None;
            session.accel_note = Some(gpu.summary());
            self.display = None;
            if self.built.is_some() {
                self.previews.starts()
            } else {
                self.previews.end()
            }
            return Ok(());
        };
        // Both failure callbacks go in before anything is built on the device: as `prepare_gpu` does for a
        // compositor built beside the engine, so that building the compositor here in place on a driver that
        // refuses one of its programs reaches the notice instead of losing the device unreported.
        gpu.report_failures();
        let accel = match self.built.take().and_then(|built| built.try_recv().ok()) {
            Some(built) => built,
            None => effectcraft_gpu::Gpu::new(adapter, device.clone(), queue.clone()).map_err(CraftError::gpu)?,
        };
        let notice = gpu.device_failure_notifier();
        notice.tell(accel.context().device_failure_notifier());
        let Some(session) = self.server.backend().session() else {
            return Err(CraftError::gpu("this app's session sits behind a bridge, which holds no GPU to attach"));
        };
        self.display = Some(accel.clone());
        let compositor = accel.clone();
        self.previews.begin(move || {
            compositor.context().clear_uploads();
            // The memory goes back once the GPU is through with the last frame.
            compositor.wait();
        });
        session.accel = Some(Arc::new(accel));
        session.accel_note = None;
        self.gpu_failure = Some(notice);
        Ok(())
    }

    /// Put the session back on the CPU: the device goes out of the session, and the note takes the
    /// first failure's words when a failure is why (§17), as EffectCraft's desktop app notes a
    /// retired device (`crates/ui-egui/src/app/gpu.rs`, `apply_gpu_failure`), so `info.gpu` names it afterwards.
    /// Nothing was attached: nothing to drop — the app keeps answering what it answered before.
    fn drop_gpu(&mut self) {
        self.display = None;
        self.previews.end();
        let starting = self.built.take().is_some();
        let Some(session) = self.server.backend().session() else {
            return;
        };
        if session.accel.take().is_none() && !starting {
            return;
        }
        session.accel_note = Some(match self.gpu_failure.as_ref().and_then(GpuFailure::reason) {
            Some(why) => format!("GPU preview retired: {why}"),
            None => "the GPU was detached; renders run on the CPU".to_string(),
        });
    }

    /// Do on the engine thread what EffectCraft asks of its frontend while a background task runs, which no
    /// event loop of a phone's does (AD27): apply the tasks that have finished, as `jobs.list` does before it
    /// answers; tell `told` of each record the job log gained since the last tick, as `jobs.list` lists it
    /// under `finished`, whatever applied it (this poll, a call such as `jobs.list` or `jobs.wait`, a command
    /// that waited for its task, the fill's own watch), after telling it once that tasks may have been missed
    /// when the log passed the last record told; and answer whether a task still runs.
    fn tick(&mut self, told: &mut dyn FnMut(TaskEvent)) -> bool {
        let Some(session) = self.server.backend().session() else { return false };
        session.poll_jobs();
        // The log keeps only its newest records, so the last one told is found by its id; once it has left the
        // log, every record there is newer. If the log is full then, records may have left it before any tick
        // read them, and EffectCraft keeps no other: the listener is told so rather than hearing fewer.
        let log = &session.job_log;
        let told_at = self.last_told.as_ref().and_then(|last| log.iter().rposition(|record| &record.id == last));
        if told_at.is_none() && log.len() >= JOB_LOG_KEEPS {
            told(TaskEvent::Missed);
        }
        // A record holds text, numbers and the apply's own JSON, all of which serde writes, so none is skipped.
        let new = log.iter().skip(told_at.map_or(0, |at| at + 1));
        new.filter_map(|record| serde_json::to_value(record).ok()).map(TaskEvent::Landed).for_each(&mut *told);
        if let Some(last) = log.last() {
            self.last_told = Some(last.id.clone());
        }
        !session.tasks.is_empty()
    }
}

/// The refusal of a name one entry point does not answer: true of any name in any build, since it says
/// only that the entry point lacks it and which methods it has, read from its table.
fn not_answered<'a>(method: &str, entry: &str, answered: impl Iterator<Item = &'a str>) -> String {
    let names: Vec<String> = answered.map(|name| format!("`{name}`")).collect();
    let answered = match names.split_last() {
        Some((last, rest)) if !rest.is_empty() => format!("{} and {last}", rest.join(", ")),
        Some((last, _)) => last.clone(),
        None => "nothing".to_string(),
    };
    format!("`{method}` is not answered by `{entry}` in this build, which answers {answered}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::exporter::BYTES_PER_PIXEL;
    use crate::exporter::tests::{Cache, HANGS_AFTER, ITEM, let_in, phone};
    use crate::frame_need::kept_by_the_gpu;
    use crate::preview_target::preview_target;
    use crate::previews;
    use crate::session::tests::Scratch;
    use craftbridge_core::{Engine, GpuChoice};
    use effectcraft_engine::Session;
    use effectcraft_engine::keyframe::Value as Evaluated;
    use effectcraft_engine::project::{Layer, Property};
    use effectcraft_engine::render::EvalCtx;
    use effectcraft_engine::time::Tick;
    use effectcraft_render::memory::MemoryHolder;
    use serde_json::json;
    use std::collections::BTreeMap;
    use std::path::Path;
    use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
    use std::sync::mpsc;
    use std::sync::{Mutex, OnceLock};
    use std::time::{Duration, Instant};

    /// Every progress method's render request is found where the method reads it, so the hardware choice
    /// is read from the request the method renders and from nothing else in its parameters.
    #[test]
    fn each_progress_method_names_where_its_render_request_sits() {
        let request = json!({"output": "/c/x.mp4", "hardware": true});
        let calls = [("export", request.clone()), ("template.render", json!({"template": "/c/t.ectemplate", "output": request.clone(), "hardware": false}))];
        for (method, params) in calls {
            let (_, _, request_of, _) = PROGRESS_METHODS.iter().find(|(name, ..)| *name == method).expect("a progress method");
            assert_eq!(request_of(&params), Some(&request), "{method}");
        }
        let (_, _, request_of, _) = PROGRESS_METHODS.iter().find(|(name, ..)| *name == "template.render").expect("a progress method");
        assert_eq!(request_of(&json!({"template": "/c/t.ectemplate"})), None, "a render without its request chooses nothing");
        let (_, _, request_of, _) = PROGRESS_METHODS.iter().find(|(name, ..)| *name == methods::FILL).expect("a progress method");
        assert_eq!(request_of(&json!({"layer": 1, "outputDir": "/c/fill"})), None, "a fill renders no movie, so it holds no render request");
    }

    /// The app as the host builds it, but for its previews: no export of another test is beside them.
    fn alone(scratch: &Scratch) -> EffectCraftApp {
        let previews = previews::tests::on(Box::leak(Box::new(Accountant::new(usize::MAX))), || Ok(u64::MAX));
        EffectCraftApp { previews, ..scratch.app(Platform::Host) }
    }

    /// The same, handed the desktop's own device, and that device.
    fn on_the_desktop_gpu(scratch: &Scratch) -> (EffectCraftApp, GpuDevice) {
        let mut app = alone(scratch);
        let gpu = GpuDevice::request(GpuChoice::Preferred);
        assert!(gpu.parts().is_some(), "a desktop with no adapter: {}", gpu.summary());
        app.attach_gpu(&gpu).expect("the desktop device attaches");
        (app, gpu)
    }

    /// Every way an app draws a frame, for an export of another engine would have the caches let go of what it draws from.
    #[test]
    fn an_apps_frames_are_a_preview_on_the_gpu_alone_and_none_as_it_exports() {
        static CACHES: Accountant = Accountant::new(usize::MAX);
        static LEFT: AtomicU64 = AtomicU64::new(u64::MAX);
        let scratch = Scratch::new(false, None);
        assert!(previews::tests::beside(&scratch.app(Platform::Host).previews, Accountant::global()), "the exports of the process's engines are told");
        let (mut app, gpu) = on_the_desktop_gpu(&scratch);
        app.previews = previews::tests::on(&CACHES, || Ok(LEFT.load(Ordering::SeqCst)));
        assert!(!previews::may_play(&CACHES), "it has no compositor");
        app.attach_gpu(&gpu).expect("the device attaches again");
        assert!(previews::may_play(&CACHES));
        app.request("exec", json!({"command": "comp.new", "params": {"name": "C", "width": 64, "height": 64, "duration": 1, "frameRate": 10}}))
            .expect("the comp is made");
        let drawn = |app: &mut EffectCraftApp, params: &Value, format| {
            drop(app.previews.rest());
            match format {
                Some(format) => drop(app.frame(params.clone(), format).expect("a frame")),
                None => drop(requests::picture(app.server.backend(), &app.previews, app.display.as_ref(), params, 4096).expect("a picture")),
            }
            previews::go_on_with(&CACHES).is_some()
        };
        let ways = [Some(PixelFormat::Rgba8Straight), Some(PixelFormat::Png), None];
        assert_eq!(ways.map(|format| drawn(&mut app, &json!({}), format)), [true; 3]);

        let mut heard = Vec::new();
        let mut hook = |_, _, _: Option<f64>| {
            heard.push(previews::go_on_as_one_is_weighed(&CACHES).is_some() || previews::may_play(&CACHES));
            true
        };
        let one_frame = json!({"output": scratch.folders.container.join("C.png"), "format": "png", "start": 0, "end": 0.1});
        app.request_with_progress("export", one_frame, &mut hook, &mut |_| Ok(())).expect("the app exports");
        assert!(!heard.is_empty() && !heard.contains(&true), "{heard:?}: the app's own previews go on as it exports");

        assert!(previews::may_play(&CACHES), "it has exported");
        assert_eq!(ways.map(|format| drawn(&mut app, &json!({}), format)), [true; 3], "previews begin again once it has exported");
        // A frame that names a template is the instance the call opens, and it is a preview like every other frame the
        // app draws: what it takes is counted, and where the GPU has no room it is not drawn there.
        let card = scratch.folders.container.join("card.ectemplate");
        app.request(
            "run",
            json!({"steps": [
                {"command": "comp.new", "params": {"name": "Card", "width": 64, "height": 64, "duration": 1, "frameRate": 10}},
                {"command": "layer.newSolid", "params": {"comp": "Card", "name": "Sq", "color": "#4080ff", "width": 32, "height": 32}},
                {"command": "essential.addProperty", "params": {"comp": "Card", "layer": "Sq", "path": "transform/opacity", "name": "Opacity"}},
                {"command": "essential.exportTemplate", "params": {"comp": "Card", "path": card.display().to_string()}},
            ]}),
        )
        .expect("a comp with a control is written as a template");
        let of_the_instance = json!({"template": card.display().to_string()});
        let forms = [Some(PixelFormat::Rgba8Straight), Some(PixelFormat::Png)];
        assert_eq!(forms.map(|format| drawn(&mut app, &of_the_instance, format)), [true; 2], "the frame of an instance is a preview too");
        LEFT.store(0, Ordering::SeqCst);
        assert_eq!(ways.map(|format| drawn(&mut app, &json!({}), format)), [false; 3], "a frame with no room on the GPU was not drawn on the CPU");
        assert!(previews::go_on_as_one_is_weighed(&CACHES).is_some_and(|takes| takes > 0), "an export would be let in on what it takes there");
        assert_eq!(forms.map(|format| drawn(&mut app, &of_the_instance, format)), [false; 2], "nor is the instance's frame on the GPU");
        let comp = app.server.backend().session().and_then(|session| session.active_comp_id()).expect("a comp");
        let shown = previews::Shown { comp, at: Tick(0), max_side: 0, pixels: true };
        let failing = std::panic::AssertUnwindSafe(|| app.previews.drawn(app.server.backend(), shown, |_| panic!("a frame that fails")));
        std::panic::catch_unwind(failing).expect_err("it panics");
        LEFT.store(u64::MAX, Ordering::SeqCst);
        assert_eq!(ways.map(|format| drawn(&mut app, &json!({}), format)), [true; 3], "the session has its GPU again, also after a frame that failed");

        app.attach_gpu(&gpu).expect("the device attaches again");
        assert!(previews::may_play(&CACHES));
        app.drop_gpu();
        assert_eq!(ways.map(|format| drawn(&mut app, &json!({}), format)), [false; 3], "on the CPU");
        assert_eq!(previews::go_on_as_one_is_weighed(&CACHES), None, "an engine with no compositor is told to no export");
        assert!(!previews::may_play(&CACHES), "its compositor is gone");

        app.attach_gpu(&gpu).expect("the device attaches again");
        app.attach_gpu(&GpuDevice::request(GpuChoice::CpuOnly)).expect("no device takes its place");
        assert!(!previews::may_play(&CACHES), "its compositor has gone for a device there is none of");

        let on_none_yet = GpuDevice::request(GpuChoice::CpuOnly);
        for taken in [true, false] {
            let build = app.prepare_gpu(&gpu).expect("a compositor to build");
            app.attach_gpu(&on_none_yet).expect("the CPU draws until it is there");
            assert!(!drawn(&mut app, &json!({}), None), "it is drawn on the CPU");
            assert!(previews::may_play(&CACHES), "an export that begins now leaves the compositor on its way no room");
            build().expect("the compositor");
            if taken {
                app.attach_gpu(&gpu).expect("the device attaches")
            } else {
                app.drop_gpu()
            }
            assert_eq!(previews::may_play(&CACHES), taken, "taken: {taken}");
        }
    }

    /// What has the blur of the layer of [`Blurs`] change with every frame.
    fn moving_blur() -> [(&'static str, Value); 2] {
        [(0, 30), (1, 40)].map(|(time, value)| ("prop.addKey", json!({"layer": "Box", "path": "effects/#1/blurriness", "time": time, "value": value})))
    }

    /// An app with a comp of one moving layer, which has a large blur, on the desktop's GPU.
    struct Blurs {
        app: EffectCraftApp,
        _gpu: GpuDevice,
        _scratch: Scratch,
    }

    impl Blurs {
        /// The comp after `more` commands, its previews on the memory `memory` reports.
        fn new(caches: &'static Accountant, memory: fn() -> std::result::Result<u64, String>, more: &[(&str, Value)]) -> Self {
            let made = [
                ("comp.new", json!({"name": "C", "width": 256, "height": 256, "duration": 1, "frameRate": 10})),
                ("layer.newSolid", json!({"name": "Box", "color": "#ff8040", "width": 128, "height": 128})),
                ("effect.apply", json!({"layers": ["Box"], "effect": "ec.blur.gaussian"})),
                ("prop.set", json!({"layer": "Box", "path": "effects/#1/blurriness", "value": 40})),
                ("prop.addKey", json!({"layer": "Box", "path": "transform/position", "time": 0, "value": [100, 100]})),
                ("prop.addKey", json!({"layer": "Box", "path": "transform/position", "time": 1, "value": [150, 150]})),
            ];
            let steps: Vec<Value> = made.iter().chain(more).map(|(command, params)| json!({"command": command, "params": params})).collect();
            let scratch = Scratch::new(false, None);
            let (mut app, gpu) = on_the_desktop_gpu(&scratch);
            app.previews = previews::tests::on(caches, memory);
            app.attach_gpu(&gpu).expect("the device attaches again, for these previews to know of");
            app.request("run", json!({"steps": steps})).expect("the comp is made");
            Self { app, _gpu: gpu, _scratch: scratch }
        }

        /// The same, whose layers stand still but for their place, and what a preview takes on the GPU with those made.
        fn still(caches: &'static Accountant, memory: fn() -> std::result::Result<u64, String>, more: &[(&str, Value)]) -> (Self, u64) {
            let mut blurs = Self::new(caches, memory, more);
            let together = blurs.needs(false).1.expect("a picture that stands still");
            (blurs, together)
        }

        /// What a preview takes on the GPU, whole and with its layers made, and on the CPU, where the app has its `pixels` or not.
        fn needs(&mut self, pixels: bool) -> (u64, Option<u64>, u64) {
            let shown = self.shown(pixels);
            previews::tests::needs(shown, self.session())
        }

        fn session(&mut self) -> &mut Session {
            self.app.server.backend().session().expect("a session")
        }

        fn does(&mut self, command: &str, params: Value) {
            self.app.request("run", json!({"steps": [{"command": command, "params": params}]})).expect("it is done");
        }

        fn shown(&mut self, pixels: bool) -> previews::Shown {
            let comp = self.session().active_comp_id().expect("a comp");
            previews::Shown { comp, at: Tick::from_seconds_f64(0.5), max_side: 0, pixels }
        }

        /// A preview with no layer in the caches and how often the GPU read back what an effect made of one, or `None` where
        /// the CPU drew it.
        fn preview(&mut self) -> Option<(u64, Vec<u8>)> {
            self.preview_of("C")
        }

        fn preview_of(&mut self, comp: &str) -> Option<(u64, Vec<u8>)> {
            self.session().layer_cache.clear();
            self.next_of(comp)
        }

        /// The same with what the caches have.
        fn next_of(&mut self, comp: &str) -> Option<(u64, Vec<u8>)> {
            let gpu = self.app.display.clone().expect("the compositor");
            let before = gpu.context().transfer_stats().readbacks;
            match requests::picture(self.app.server.backend(), &self.app.previews, Some(&gpu), &json!({"comp": comp, "time": 0.5}), 4096).expect("a picture") {
                requests::Picture::Display(display) => {
                    let read_back = gpu.context().transfer_stats().readbacks - before;
                    Some((read_back, gpu.read_display(&display).expect("the display frame reads back")))
                }
                requests::Picture::Pixels(_) => None,
            }
        }
    }

    #[test]
    fn the_cpu_makes_the_layers_whose_effects_have_no_room_on_the_gpu_and_the_gpu_draws_the_frame() {
        static CACHES: Accountant = Accountant::new(usize::MAX);
        static LEFT: AtomicU64 = AtomicU64::new(u64::MAX);
        let blurs = |more: &[(&str, Value)]| Blurs::new(&CACHES, || Ok(LEFT.load(Ordering::SeqCst)), more);
        let first_on = |blurs: &mut Blurs, left: u64| {
            LEFT.store(left, Ordering::SeqCst);
            blurs.app.previews.end();
            blurs.preview()
        };

        let mut still = blurs(&[]);
        let (whole, Some(together), by_the_cpu) = still.needs(false) else { panic!("the layer stands still but for its place") };
        assert!(together < whole, "{together} bytes with the layer made and {whole} without");
        assert_eq!(still.needs(true), (whole, Some(together), by_the_cpu), "a picture that stands still takes the same where the app has its pixels");
        let [Some((1, on_the_gpu)), Some((0, put_together)), Some((0, _)), None] =
            [whole, whole - 1, together, together - 1].map(|left| first_on(&mut still, left))
        else {
            panic!("the GPU works on the layer where it has room, puts it together where the CPU made it, and leaves the rest to the CPU");
        };
        let apart = on_the_gpu.iter().zip(&put_together).map(|(whole, together)| whole.abs_diff(*together)).max();
        assert!(apart <= Some(1), "the two pictures differ by {apart:?}");
        // What the CPU drew it in is kept from the others for as long as it goes on.
        drop(still);

        // What the caches keep of these serves no other frame, or there is nothing they keep.
        let changes: [&[(&str, Value)]; 3] = [
            &moving_blur(),
            &[("layer.setSwitch", json!({"layers": ["Box"], "switch": "adjustment", "value": true}))],
            &[("layer.precompose", json!({"layers": ["Box"], "name": "Nested"}))],
        ];
        for more in changes {
            let mut moves = blurs(more);
            let (whole, together, all_by_the_cpu) = moves.needs(false);
            let drawn = [whole, whole - 1].map(|left| first_on(&mut moves, left).is_some());
            assert_eq!((together, drawn), (None, [true, false]), "{more:?}: the GPU works on the layer itself on every frame");
            assert!(all_by_the_cpu > by_the_cpu, "{more:?}: {all_by_the_cpu} bytes, and {by_the_cpu} once the layers are made");
            assert_eq!(moves.needs(true).0, whole + 3 * 256 * 256 * BYTES_PER_PIXEL, "{more:?}: the frame before is there still where the app has its pixels");
        }
    }

    /// The buffers of a blur that moves serve no frame but their own, and those of one that stands still over a layer that
    /// changes serve the next.
    #[test]
    fn a_picture_that_changes_is_counted_with_what_the_frame_before_it_left_on_the_gpu() {
        static CACHES: Accountant = Accountant::new(usize::MAX);
        let mixed = |(time, value)| ("prop.addKey", json!({"layer": "Box", "path": "effects/#2/blend", "time": time, "value": value}));
        let changes = [("effect.apply", json!({"layers": ["Box"], "effect": "ec.channel.invert"})), mixed((0, 0)), mixed((1, 100))];
        // Half a second in the one that moves is as large.
        let stands = [("prop.set", json!({"layer": "Box", "path": "effects/#1/blurriness", "value": 35}))];
        let [moves, stands] = [&moving_blur()[..], &stands].map(|blur| Blurs::new(&CACHES, || Ok(u64::MAX), &[&changes, blur].concat()).needs(false).0);
        assert!(moves > stands, "{moves} bytes, and {stands} where the blur stands still");

        let ends_before = [
            ("layer.newSolid", json!({"name": "Over", "color": "#336699", "width": 128, "height": 128})),
            ("effect.apply", json!({"layers": ["Over"], "effect": "ec.blur.gaussian"})),
            ("prop.set", json!({"layer": "Over", "path": "effects/#1/blurriness", "value": 100})),
            ("layer.timing", json!({"layers": ["Over"], "out": 0.5})),
        ];
        let [after, alone] = [&ends_before[..], &[]].map(|more| Blurs::new(&CACHES, || Ok(u64::MAX), more).needs(false));
        assert_eq!(after, alone, "one that stands still is counted without the frame before, whatever that showed");
    }

    /// The blur grows from nothing to 200 pixels from one frame to the next.
    #[test]
    fn a_preview_between_two_frames_is_counted_at_its_own_time() {
        static CACHES: Accountant = Accountant::new(usize::MAX);
        let grows =
            [(0.0, 0), (0.1, 200)].map(|(time, value)| ("prop.addKey", json!({"layer": "Box", "path": "effects/#1/blurriness", "time": time, "value": value})));
        let mut blurs = Blurs::new(&CACHES, || Ok(u64::MAX), &grows);
        let [first, between, next] = [0.0, 0.05, 0.1].map(|at| {
            let shown = previews::Shown { at: Tick::from_seconds_f64(at), ..blurs.shown(false) };
            let (on_the_gpu, _, by_the_cpu) = previews::tests::needs(shown, blurs.session());
            [on_the_gpu, by_the_cpu]
        });
        for (compositor, ((first, between), next)) in ["the GPU", "the CPU"].into_iter().zip(first.into_iter().zip(between).zip(next)) {
            assert!(first < between && between < next, "{compositor}: {first}, {between} and {next} bytes");
        }
    }

    /// The figure may leave out all that the last frame took, a third of which the compositor keeps for the next one of its
    /// picture. It lacks three quarters here.
    #[test]
    fn a_frame_that_has_no_use_for_what_the_compositor_keeps_has_room_beside_it_or_once_it_let_go() {
        static CACHES: Accountant = Accountant::new(usize::MAX);
        static LEFT: AtomicU64 = AtomicU64::new(u64::MAX);
        static LET_GO: AtomicU64 = AtomicU64::new(0);
        let another = [
            ("comp.new", json!({"name": "D", "width": 128, "height": 128, "duration": 1, "frameRate": 10})),
            ("layer.newSolid", json!({"name": "Plain", "color": "#336699", "width": 128, "height": 128})),
        ];
        let mut blurs = Blurs::new(&CACHES, || Ok(LEFT.load(Ordering::SeqCst)), &another);
        let plain = blurs.needs(false).0;
        blurs.does("comp.open", json!({"comp": "C"}));
        let whole = blurs.needs(false).0;
        assert!(blurs.preview().is_some());
        let kept = previews::kept(&CACHES);
        let lacks = plain / 4 * 3;
        for (left, times) in [(whole, 0), (whole - lacks, 1)] {
            LET_GO.store(0, Ordering::SeqCst);
            LEFT.store(u64::MAX, Ordering::SeqCst);
            blurs.app.previews.begin(move || {
                LET_GO.fetch_add(1, Ordering::SeqCst);
                LEFT.fetch_add(lacks, Ordering::SeqCst);
            });
            assert!(blurs.preview_of("D").is_some());
            LEFT.store(left, Ordering::SeqCst);
            assert_eq!(blurs.preview().map(|(read_back, _)| read_back), Some(1), "the GPU makes the layer");
            assert_eq!(LET_GO.load(Ordering::SeqCst), times, "{left} bytes left of {whole}");
            assert_eq!(previews::kept(&CACHES), kept, "what it found is no part of what the compositor keeps of it");
            LEFT.store(whole - lacks, Ordering::SeqCst);
            assert!(blurs.preview().is_some());
            assert_eq!(LET_GO.load(Ordering::SeqCst), times, "the next frame of it finds what this one worked in");
        }
    }

    /// An export that looks as it is drawn sees it, whichever of the two draws it.
    #[test]
    fn a_frame_is_under_way_until_it_is_drawn_on_the_gpu_and_on_the_cpu() {
        static CACHES: Accountant = Accountant::new(usize::MAX);
        static LEFT: AtomicU64 = AtomicU64::new(0);
        let mut blurs = Blurs::new(&CACHES, || Ok(LEFT.load(Ordering::SeqCst)), &moving_blur());
        let shown = blurs.shown(false);
        let app = &mut blurs.app;
        let under_way = [u64::MAX, 0].map(|left| {
            LEFT.store(left, Ordering::SeqCst);
            app.previews.end();
            let meanwhile = app.previews.drawn(app.server.backend(), shown, |backend| {
                (backend.session().is_some_and(|session| session.accel.is_some()), previews::tests::draws(&app.previews))
            });
            (meanwhile, previews::tests::draws(&app.previews))
        });
        assert_eq!(under_way, [((true, true), false), ((false, true), false)], "on which it was drawn, whether it was under way, and is after");
    }

    /// It keeps whole buffers, so what it has a place for goes by their size.
    #[test]
    fn what_the_compositor_may_keep_of_a_frame_goes_by_the_size_it_is_drawn_at() {
        static CACHES: Accountant = Accountant::new(usize::MAX);
        let Blurs { mut app, _gpu, _scratch } = Blurs::new(&CACHES, || Ok(u64::MAX), &[]);
        let fits = [256, 100].map(|max_side| {
            app.frame(json!({"time": 0.5, "maxSide": max_side}), PixelFormat::Rgba8Straight).expect("a frame");
            previews::tests::fits(&app.previews)
        });
        assert_eq!(fits, [256 * 256, 100 * 100].map(|pixels| Some(kept_by_the_gpu(pixels))));
    }

    /// What the CPU makes of a picture that stands still the GPU puts together, and one that moves the CPU draws whole.
    #[test]
    fn the_compositor_keeps_its_textures_for_a_frame_it_has_room_for_and_none_as_the_cpu_works() {
        static CACHES: Accountant = Accountant::new(usize::MAX);
        static LEFT: AtomicU64 = AtomicU64::new(0);
        // Two blurs take more than the third of a frame which the compositor keeps past what it takes without them.
        let another_blur = [
            ("effect.apply", json!({"layers": ["Box"], "effect": "ec.blur.gaussian"})),
            ("prop.set", json!({"layer": "Box", "path": "effects/#2/blurriness", "value": 40})),
        ];
        for (more, on_the_gpu) in [(another_blur, true), (moving_blur(), false)] {
            let mut blurs = Blurs::new(&CACHES, || Ok(LEFT.load(Ordering::SeqCst)), &more);
            let (whole, together, _) = blurs.needs(false);
            let drawn_on = |blurs: &mut Blurs, left: u64| {
                LEFT.store(left, Ordering::SeqCst);
                let on_the_gpu = blurs.preview().is_some();
                (on_the_gpu, blurs.app.display.as_ref().expect("the compositor").context().pool_retained_bytes())
            };
            let [first, next] = [whole; 2].map(|left| drawn_on(&mut blurs, left));
            assert!(first.0 && next.0 && (1..=next.1).contains(&first.1), "{more:?}: {first:?} and {next:?} with room for both");
            drop(blurs.app.previews.rest());
            // An export is let in as the preview rests, and leaves less than the whole, a third of which the compositor keeps still.
            let left = together.map_or(whole / 2, |together| (together + whole) / 2);
            LEFT.store(left - whole / 3, Ordering::SeqCst);
            let _export = let_in(&CACHES, || Ok(LEFT.load(Ordering::SeqCst)), 1, &mut |_, _| true).expect("there is memory for it");
            let (put_together, kept) = drawn_on(&mut blurs, left);
            assert_eq!((put_together, kept > 0), (on_the_gpu, on_the_gpu), "{more:?}: it keeps {kept} bytes of what it draws itself");
            assert!(kept < first.1, "{more:?}: {kept} bytes are kept, and {} before", first.1);
            if on_the_gpu {
                let made = |blurs: &mut Blurs| {
                    drawn_on(blurs, 0);
                    blurs.app.display.as_ref().expect("the compositor").context().pool_stats().1
                };
                let [_, before, after] = [(); 3].map(|()| made(&mut blurs));
                assert_eq!(after, before, "they serve again on each frame that has its place");
            }
        }
    }

    /// The memory an export has beside a preview that plays is what frames leave whose layers the caches have.
    #[test]
    fn a_preview_that_plays_has_the_cpu_make_its_layers_once_an_export_was_weighed_beside_it() {
        static CACHES: Accountant = Accountant::new(usize::MAX);
        static LEFT: AtomicU64 = AtomicU64::new(u64::MAX);
        let mut blurs = Blurs::new(&CACHES, || Ok(LEFT.load(Ordering::SeqCst)), &[]);
        let made_on_the_gpu = |blurs: &mut Blurs| blurs.preview().map(|(read_back, _)| read_back);
        assert_eq!(made_on_the_gpu(&mut blurs), Some(1));
        LEFT.store(0, Ordering::SeqCst);
        assert_eq!(made_on_the_gpu(&mut blurs), Some(1), "it has its place");
        assert!(previews::go_on_as_one_is_weighed(&CACHES).is_some());
        assert_eq!([(); 2].map(|()| made_on_the_gpu(&mut blurs)), [Some(0); 2], "the export has the memory the effects of a layer work in");

        LEFT.store(u64::MAX, Ordering::SeqCst);
        drop(let_in(&CACHES, || Ok(u64::MAX), 1, &mut |_, _| true).expect("there is memory for it"));
        let place = previews::places(&CACHES, None);
        assert_eq!(blurs.next_of("C").map(|(read_back, _)| read_back), Some(0), "the caches have the layer");
        assert_eq!(previews::places(&CACHES, None), place, "it has room to make a layer that is there");
        drop(let_in(&CACHES, || Ok(u64::MAX), 1, &mut |_, _| true).expect("there is memory for it"));
        assert_eq!(made_on_the_gpu(&mut blurs), Some(1), "they have none, and the GPU has the room");
    }

    /// The blur's value is asked for as the CPU makes the layer, and by whoever draws the frame to look for it in the caches.
    #[test]
    fn what_the_cpu_makes_for_a_preview_is_noted_before_it_begins_and_only_where_the_caches_do_not_have_it() {
        static CACHES: Accountant = Accountant::new(usize::MAX);
        static LEFT: AtomicU64 = AtomicU64::new(0);
        static HEARD: Mutex<Vec<Option<(u64, bool)>>> = Mutex::new(Vec::new());
        struct Listening(Arc<dyn ExprHost>);
        impl ExprHost for Listening {
            fn eval(&self, ctx: &EvalCtx, layer: &Layer, prop: &Property, value: &Evaluated) -> std::result::Result<Evaluated, String> {
                HEARD.lock().expect("nobody fails with it").push(previews::tests::under_way(&CACHES));
                self.0.eval(ctx, layer, prop, value)
            }
        }
        let more = [
            ("prop.setExpression", json!({"layer": "Box", "path": "effects/#1/blurriness", "expression": "40"})),
            ("effect.apply", json!({"layers": ["Box"], "effect": "ec.channel.invert"})),
        ];
        let figure = || {
            assert!(!previews::tests::locked(&CACHES), "the platform may take a while, and whoever is weighed then waits");
            Ok(LEFT.load(Ordering::SeqCst))
        };
        let (mut blurs, together) = Blurs::still(&CACHES, figure, &more);
        let session = blurs.session();
        session.expr = session.expr.take().map(|inner| Arc::new(Listening(inner)) as Arc<dyn ExprHost>);
        let (.., once_made) = blurs.needs(false);
        let shown = blurs.shown(false);
        let makes = (previews::tests::makes(shown, blurs.session()), true);

        let heard = |blurs: &mut Blurs, afresh: bool| {
            let before = previews::tests::frames(&blurs.app.previews);
            if afresh {
                blurs.session().layer_cache.clear();
            }
            HEARD.lock().expect("nobody fails with it").clear();
            let on_the_gpu = blurs.next_of("C").is_some();
            assert_eq!(previews::tests::frames(&blurs.app.previews), before + 1, "the layers are made as a part of the frame");
            let mut heard = std::mem::take(&mut *HEARD.lock().expect("nobody fails with it"));
            heard.dedup();
            // It is counted before it begins, and goes on from then until it has ended.
            let heard: Option<Vec<_>> = heard.into_iter().skip_while(Option::is_none).collect();
            (on_the_gpu, heard.expect("something is under way for it"))
        };
        let puts_together = (previews::tests::puts_together(shown, blurs.session()), false);
        let ways = [("gpu", together, puts_together), ("gpu", 0, (once_made, true)), ("software", u64::MAX, (once_made, true))];
        for (blend, (renderer, left, draws)) in (10..).zip(ways) {
            blurs.does("file.projectSettings", json!({"renderer": renderer}));
            LEFT.store(left, Ordering::SeqCst);
            blurs.app.previews.end();
            let named = format!("{renderer} with {left} bytes left");
            let on_the_gpu = draws == puts_together;
            assert_eq!(heard(&mut blurs, true), (on_the_gpu, vec![makes, draws]), "{named}: nothing is there");
            assert_eq!(heard(&mut blurs, false), (on_the_gpu, vec![draws]), "{named}: the layer is there");
            assert_eq!(heard(&mut blurs, true), (on_the_gpu, vec![makes, draws]), "{named}: the caches let go of it");
            blurs.does("prop.set", json!({"layer": "Box", "path": "effects/#2/blend", "value": blend}));
            assert_eq!(heard(&mut blurs, false), (on_the_gpu, vec![makes, draws]), "{named}: it is another layer");
        }

        // The GPU makes it itself, and finds it in the caches from the next frame on.
        blurs.does("file.projectSettings", json!({"renderer": "gpu"}));
        LEFT.store(u64::MAX, Ordering::SeqCst);
        blurs.app.previews.end();
        assert_eq!([true, false].map(|afresh| heard(&mut blurs, afresh).0), [true; 2]);
        assert!(previews::go_on_as_one_is_weighed(&CACHES).is_some());
        assert_eq!(heard(&mut blurs, false), (true, vec![puts_together]), "it is there as the GPU left it");
    }

    /// The CPU takes more to make the layer than the GPU to put it together.
    #[test]
    fn beside_an_export_the_gpu_has_the_place_it_takes_and_none_for_what_the_cpu_took_to_make_the_layers() {
        static CACHES: Accountant = Accountant::new(usize::MAX);
        static LEFT: AtomicU64 = AtomicU64::new(u64::MAX);
        let figure = || Ok(LEFT.load(Ordering::SeqCst));
        let glows = [
            ("effect.apply", json!({"layers": ["Box"], "effect": "ec.stylize.glow"})),
            ("prop.set", json!({"layer": "Box", "path": "effects/#2/radius", "value": 100})),
        ];
        let (mut blurs, together) = Blurs::still(&CACHES, figure, &glows);
        let shown = blurs.shown(false);
        let makes = previews::tests::makes(shown, blurs.session());
        assert!(makes > together, "{makes} bytes to make the layer, and {together} once it is there");
        LEFT.store(makes + ITEM as u64, Ordering::SeqCst);
        let _export = let_in(&CACHES, figure, 1, &mut |_, _| true).expect("there is memory for both");
        assert!(blurs.preview().is_some(), "the GPU puts it together");
        assert_eq!(previews::places(&CACHES, None).0, previews::tests::puts_together(shown, blurs.session()));
    }

    #[test]
    fn nobody_makes_a_layer_of_which_the_picture_shows_nothing_or_the_outline() {
        static CACHES: Accountant = Accountant::new(usize::MAX);
        static LEFT: AtomicU64 = AtomicU64::new(u64::MAX);
        let shows_none = [
            ("prop.set", json!({"layer": "Box", "path": "transform/opacity", "value": 0})),
            ("layer.quality", json!({"layers": ["Box"], "quality": "wireframe"})),
        ];
        for one in shows_none {
            LEFT.store(u64::MAX, Ordering::SeqCst);
            let (mut blurs, together) = Blurs::still(&CACHES, || Ok(LEFT.load(Ordering::SeqCst)), std::slice::from_ref(&one));
            for left in [u64::MAX, together, 0] {
                LEFT.store(left, Ordering::SeqCst);
                blurs.app.previews.end();
                let before = blurs.session().layer_cache.stats().misses;
                let on_the_gpu = [blurs.preview(), blurs.next_of("C")].map(|drawn| drawn.is_some());
                assert_eq!((on_the_gpu, blurs.session().layer_cache.stats().misses), ([left > 0; 2], before), "{one:?} with {left} bytes left");
            }
        }
    }

    /// The GPU makes a track matte whatever that shows of itself, which is nothing where it is off or transparent.
    #[test]
    fn the_matte_of_a_layer_is_a_layer_of_the_picture() {
        static CACHES: Accountant = Accountant::new(usize::MAX);
        static LEFT: AtomicU64 = AtomicU64::new(u64::MAX);
        let matte = [
            ("layer.newSolid", json!({"name": "Matte", "color": "#336699", "width": 128, "height": 128})),
            ("effect.apply", json!({"layers": ["Matte"], "effect": "ec.blur.gaussian"})),
            ("prop.set", json!({"layer": "Matte", "path": "effects/#1/blurriness", "value": 30})),
            ("layer.setTrackMatte", json!({"layer": "Box", "matte": "Matte", "kind": "luma"})),
        ];
        let transparent = [
            ("layer.setSwitch", json!({"layers": ["Matte"], "switch": "video", "value": true})),
            ("prop.set", json!({"layer": "Matte", "path": "transform/opacity", "value": 0})),
        ];
        for (what, more) in [("off", &[][..]), ("transparent", &transparent[..])] {
            LEFT.store(u64::MAX, Ordering::SeqCst);
            let (mut blurs, together) = Blurs::still(&CACHES, || Ok(LEFT.load(Ordering::SeqCst)), &[&matte[..], more].concat());
            LEFT.store(together, Ordering::SeqCst);
            assert_eq!(blurs.preview().map(|(read_back, _)| read_back), Some(0), "the GPU has no room to make one that is {what}");
        }
        let grows = [0, 1].map(|time| ("prop.addKey", json!({"layer": "Matte", "path": "effects/#1/blurriness", "time": time, "value": 10 + 50 * time})));
        let mut blurs = Blurs::new(&CACHES, || Ok(u64::MAX), &[&matte[..], &grows[..]].concat());
        assert_eq!(blurs.needs(false).1, None, "the picture changes with its matte");
    }

    /// What the effects grew a layer by stands on the GPU twice over while it is uploaded: the buffer it is uploaded
    /// through, and the texture it is uploaded into. Neither waits for the other, so both are there at once.
    #[test]
    fn two_copies_of_a_layer_stand_on_the_gpu_while_it_is_uploaded() {
        static CACHES: Accountant = Accountant::new(usize::MAX);
        let mut blurs = Blurs::new(&CACHES, || Ok(u64::MAX), &[]);
        let shown = blurs.shown(false);
        let session = blurs.session();
        let (_, layers) = previews::tests::whole(shown, session);
        let (without_effects, plain) = previews::tests::without_effects(shown, session);
        assert!(layers > plain, "the blur grows the layer: {layers} bytes of it, {plain} plain");
        assert_eq!(
            previews::tests::puts_together(shown, session),
            without_effects + (layers - plain) * 2,
            "the frame without effects, and the grown part twice: the buffer it is uploaded through and its texture"
        );
    }

    #[test]
    fn a_layer_the_cpu_made_is_told_from_another_by_all_that_shows_in_it() {
        static CACHES: Accountant = Accountant::new(usize::MAX);
        let more = [("layer.style.add", json!({"layer": "Box", "style": "dropShadow"}))];
        let mut blurs = Blurs::new(&CACHES, || Ok(u64::MAX), &more);
        let shown = blurs.shown(false);
        let keys = |blurs: &mut Blurs| previews::tests::keys(shown, blurs.session());
        let mut last = keys(&mut blurs);
        assert_eq!(last.len(), 1);
        let plain = json!({"name": "Plain", "color": "#336699", "width": 128, "height": 128});
        let changes = [
            ("prop.set", json!({"layer": "Box", "path": "transform/opacity", "value": 50}), false),
            ("layer.newSolid", plain, false),
            ("prop.set", json!({"layer": "Box", "path": "effects/#1/blurriness", "value": 41}), true),
            ("prop.set", json!({"layer": "Box", "path": "layerStyles/dropShadow/distance", "value": 50}), true),
            ("prefs.set", json!({"key": "general.switchesAffectNestedComps", "value": false}), true),
        ];
        for (command, params, another) in changes {
            blurs.does(command, params.clone());
            let now = keys(&mut blurs);
            assert_eq!(now != last, another, "{command} {params}");
            last = now;
        }
    }

    /// They keep no buffer of more than a quarter of their budget.
    #[test]
    fn a_layer_the_caches_do_not_keep_is_drawn_by_the_cpu_and_not_made_ahead_of_every_frame() {
        static CACHES: Accountant = Accountant::new(usize::MAX);
        static LEFT: AtomicU64 = AtomicU64::new(0);
        let (mut blurs, together) = Blurs::still(&CACHES, || Ok(LEFT.load(Ordering::SeqCst)), &[]);
        LEFT.store(together, Ordering::SeqCst);
        assert_eq!(blurs.preview().map(|(read_back, _)| read_back), Some(0));
        let layer = blurs.session().layer_cache.stats().bytes;
        let made = |blurs: &mut Blurs, budget: usize| {
            blurs.session().layer_cache.set_budget(budget);
            let before = blurs.session().layer_cache.stats().misses;
            let on_the_gpu = blurs.preview().is_some();
            (on_the_gpu, blurs.session().layer_cache.stats().misses - before)
        };
        assert_eq!(made(&mut blurs, 4 * layer), (true, 1));
        let small = 4 * layer - 1;
        assert_eq!([(); 2].map(|()| made(&mut blurs, small)), [(false, 2), (false, 1)]);
        let shown = blurs.shown(false);
        let makes = previews::tests::makes(shown, blurs.session());
        assert_eq!(previews::go_on_as_one_is_weighed(&CACHES), Some(makes), "whoever draws it makes it again");

        // They may keep it by now.
        drop(blurs.app.previews.rest());
        assert_eq!([(); 2].map(|()| made(&mut blurs, small)), [(false, 2), (false, 1)]);
        drop(let_in(&CACHES, || Ok(u64::MAX), 1, &mut |_, _| true).expect("there is memory for it"));
        assert_eq!(made(&mut blurs, 4 * layer), (true, 1));
    }

    /// The accountant has the caches let go of a layer at any moment for whoever asks. A project that blends in a linear
    /// space has the caches keep a buffer of each layer beside the made one, and of that the frame is drawn holding all.
    #[test]
    fn the_caches_keep_the_layers_of_a_frame_until_it_is_drawn() {
        static CACHES: Accountant = Accountant::new(usize::MAX);
        static LEFT: AtomicU64 = AtomicU64::new(0);
        let linear = [("file.projectSettings", json!({"blendLinear": true}))];
        for more in [&[][..], &linear[..]] {
            let (mut blurs, together) = Blurs::still(&CACHES, || Ok(LEFT.load(Ordering::SeqCst)), more);
            let shown = blurs.shown(false);
            let lets_go = |session: &mut Session| MemoryHolder::drop_oldest(&*session.layer_cache);
            for left in [together, 0] {
                LEFT.store(left, Ordering::SeqCst);
                for frame in ["the first", "the next"] {
                    let app = &mut blurs.app;
                    let let_go = app.previews.drawn(app.server.backend(), shown, |backend| backend.session().map(lets_go));
                    assert_eq!(let_go, Some(0), "{frame} with {left} bytes left");
                }
                assert!(lets_go(blurs.session()) > 0, "it is drawn");
            }
        }
    }

    /// The project may leave the GPU between two frames.
    #[test]
    fn a_preview_of_a_project_on_software_alone_is_one_the_cpu_draws_once_the_compositor_has_let_go() {
        static CACHES: Accountant = Accountant::new(usize::MAX);
        let mut blurs = Blurs::new(&CACHES, || Ok(u64::MAX), &moving_blur());
        for _ in 0..2 {
            blurs.does("file.projectSettings", json!({"renderer": "gpu"}));
            assert!(blurs.preview().is_some());
            assert!(previews::kept(&CACHES) > 0);
            blurs.does("file.projectSettings", json!({"renderer": "software"}));
            assert!(blurs.preview().is_none());
            let retained = blurs.app.display.as_ref().expect("the compositor").context().pool_retained_bytes();
            assert_eq!((previews::kept(&CACHES), retained), (0, 0));
            let (.., by_the_cpu) = blurs.needs(false);
            assert_eq!(previews::go_on_as_one_is_weighed(&CACHES), Some(by_the_cpu));
        }
    }

    /// The phone has 40 items, 14 of which an export takes.
    #[test]
    fn the_caches_keep_nothing_of_what_a_preview_the_cpu_draws_beside_an_export_takes() {
        static CACHES: Accountant = Accountant::new(40 * ITEM);
        let mut blurs = Blurs::new(&CACHES, || Ok(0), &[]);
        let kept = || Cache::of(0, &CACHES).most(&CACHES);
        let _export = let_in(&CACHES, || phone(40, &CACHES), 14, &mut |_, _| true).expect("there is memory for it");
        assert_eq!(kept(), 26);
        assert!(blurs.preview().is_none(), "the GPU has no room for it");
        assert!(kept() < 26, "{} items", kept());
    }

    /// The failure path tells the compositor as well as the core, whichever of wgpu's two callbacks
    /// reports: after the failure, and before any request has dropped the GPU, the compositor's own
    /// context on that device is already retired (`Accelerator::available`, which is its health
    /// check), so its pending readbacks settle at once rather than waiting out their deadlines
    /// (§17).
    #[test]
    fn a_failure_retires_the_compositor_before_the_gpu_is_dropped() {
        let causes: [(&str, fn(&wgpu::Device)); 2] = [
            ("an uncaptured error", |device| {
                let oversized = wgpu::BufferDescriptor {
                    label: Some("craftbridge compositor-retire probe"),
                    size: device.limits().max_buffer_size + 4096,
                    usage: wgpu::BufferUsages::UNIFORM,
                    mapped_at_creation: false,
                };
                let _ = device.create_buffer(&oversized);
            }),
            ("a lost device", |device| {
                device.destroy();
                let _ = device.poll(wgpu::PollType::wait_indefinitely());
            }),
        ];
        for (name, cause) in causes {
            let scratch = Scratch::new(false, None);
            let (mut app, gpu) = on_the_desktop_gpu(&scratch);
            let (_, device, _) = gpu.parts().expect("the desktop device");
            let available = |app: &mut EffectCraftApp| app.server.backend().session().and_then(|session| session.accel.as_ref().map(|accel| accel.available()));
            assert_eq!(available(&mut app), Some(true), "the compositor starts healthy");
            cause(device);
            assert_eq!(available(&mut app), Some(false), "{name}: the failure path retired the compositor's context");
        }
    }

    /// A preview is one picture whichever compositor draws it: the compositor's display frame while the
    /// project asks for GPU acceleration, and the CPU's frame once it is on Mercury Software Only, as its
    /// frames render, and the two hold the same premultiplied pixels — the comp's own alpha, never its
    /// background colour, which the display frame does not carry (plan §17).
    #[test]
    fn a_preview_is_one_picture_on_the_gpu_and_on_the_cpu_and_follows_the_projects_renderer() {
        let scratch = Scratch::new(false, None);
        let (mut app, gpu) = on_the_desktop_gpu(&scratch);
        let max_side = gpu.parts().expect("the desktop device").1.limits().max_texture_dimension_2d;
        let steps = json!({"steps": [
            {"command": "comp.new", "params": {"name": "C", "width": 8, "height": 6, "background": "#ffffff"}},
            {"command": "layer.newSolid", "params": {"comp": 1, "name": "Box", "color": "#ff8040", "width": 4, "height": 2}},
            {"command": "prop.set", "params": {"layer": "Box", "path": "transform/opacity", "value": 50}}
        ]});
        app.request("run", steps).expect("the comp is made");
        let picture =
            |app: &mut EffectCraftApp| requests::picture(app.server.backend(), &app.previews, app.display.as_ref(), &json!({}), max_side).expect("a picture");

        let requests::Picture::Display(display) = picture(&mut app) else {
            panic!("a project on GPU acceleration previews the compositor's display frame");
        };
        let on_gpu = app.display.as_ref().and_then(|gpu| gpu.read_display(&display)).expect("the display frame reads back");

        app.request("run", json!({"steps": [{"command": "file.projectSettings", "params": {"renderer": "software"}}]})).expect("the project goes to the CPU");
        let requests::Picture::Pixels(frame) = picture(&mut app) else {
            panic!("a project on Mercury Software Only previews from the CPU, as its frames render");
        };
        assert_eq!((frame.width, frame.height), (display.width, display.height), "the same size of picture");
        // The core's own conversion, which the preview's upload makes of the straight pixels, red and blue
        // exchanged back to the display frame's order.
        let premultiplied = FrameBytes::new(frame.width, frame.height, PixelFormat::Bgra8Premultiplied, frame.data).expect("the frame converts");
        let on_cpu: Vec<u8> = premultiplied.data.as_chunks::<4>().0.iter().flat_map(|&[blue, green, red, alpha]| [red, green, blue, alpha]).collect();
        assert_eq!(on_cpu.get(..4), Some(&[0, 0, 0, 0][..]), "a corner the box leaves is transparent, not the comp's white background");
        assert_eq!(on_gpu.len(), on_cpu.len());
        let apart = on_gpu.iter().zip(&on_cpu).map(|(gpu, cpu)| gpu.abs_diff(*cpu)).max();
        assert!(apart <= Some(1), "the GPU's and the CPU's pictures differ by {apart:?}: {on_gpu:?} against {on_cpu:?}");
    }

    /// The app in an engine's hands, with its compositor shown to the test as the app takes the device.
    struct Shown {
        app: EffectCraftApp,
        compositor: Arc<OnceLock<effectcraft_gpu::Gpu>>,
    }

    impl CraftApp for Shown {
        fn request(&mut self, method: &str, params: Value) -> Result<Value> {
            self.app.request(method, params)
        }

        fn present(&mut self, params: Value, surface: &mut Surface) -> Result<()> {
            self.app.present(params, surface)
        }

        fn attach_gpu(&mut self, gpu: &GpuDevice) -> Result<()> {
            self.app.attach_gpu(gpu)?;
            self.app.display.iter().for_each(|compositor| drop(self.compositor.set(compositor.clone())));
            Ok(())
        }
    }

    /// The textures `compositor` reused and those it made in the later previews of a comp, once `preview` has
    /// drawn enough earlier ones: of a comp of one size, and then of a comp of another.
    fn later_textures(app: &mut dyn FnMut(&str, Value), mut preview: impl FnMut(&str, u32), compositor: impl Fn() -> effectcraft_gpu::Gpu) -> [(u64, u64); 2] {
        [("First", 2500), ("Second", 2400)].map(|(name, side)| {
            // Another opacity in every frame, so each is rendered, and one blur, so each asks for the same sizes.
            let steps = json!({"steps": [
                {"command": "comp.new", "params": {"name": name, "width": side, "height": side, "duration": 4, "frameRate": 10}},
                {"command": "layer.newSolid", "params": {"comp": name, "name": "Box", "color": "#ff8040", "width": side / 2, "height": side / 2}},
                {"command": "effect.apply", "params": {"comp": name, "layers": ["Box"], "effect": "ec.blur.gaussian"}},
                {"command": "prop.set", "params": {"comp": name, "layer": "Box", "path": "effects/#1/blurriness", "value": 20}},
                {"command": "prop.addKey", "params": {"comp": name, "layer": "Box", "path": "transform/opacity", "time": 0, "value": 20}},
                {"command": "prop.addKey", "params": {"comp": name, "layer": "Box", "path": "transform/opacity", "time": 4, "value": 90}}
            ]});
            app("run", steps);
            (0..8).for_each(|frame| preview(name, frame));
            let (reused, made) = compositor().context().pool_stats();
            (8..16).for_each(|frame| preview(name, frame));
            let (reused_since, made_since) = compositor().context().pool_stats();
            (reused_since - reused, made_since - made)
        })
    }

    /// Previews of one size and then of another come to make no texture anew in either: each preview's end, told
    /// to the compositor as the next begins, ages the sizes it keeps, so the first size's make room for the
    /// second's.
    #[test]
    fn previews_of_a_second_size_come_to_reuse_the_compositors_textures() {
        let scratch = Scratch::new(false, None);
        let compositor = Arc::new(OnceLock::new());
        let engine = Engine::start(Shown { app: alone(&scratch), compositor: compositor.clone() }, GpuChoice::Preferred).expect("the engine starts");
        engine.attach_preview(Box::new(|gpu: &GpuDevice| Ok(preview_target(gpu, 64, 64)?.1))).expect("the texture attaches");
        let compositor = || compositor.get().expect("the compositor").clone();
        let later = later_textures(
            &mut |method, params| drop(engine.request(method, params).expect("the comp is made")),
            |comp, frame| {
                engine.present(json!({"comp": comp, "frame": frame})).expect("a preview is drawn");
                // As an app that shows its previews at a pace the GPU keeps: it is done with each before the next.
                compositor().wait();
            },
            compositor,
        );
        for (size, (reused, made)) in ["the first size", "the second size"].into_iter().zip(later) {
            assert_eq!(made, 0, "{size}: the later previews had textures made anew");
            assert!(reused > 0, "{size}: the later previews were not rendered");
        }
    }

    /// The compositor is told of no end while the GPU still has a preview to draw, since it would wait there for
    /// the GPU: a surface no engine has found the GPU idle for tells it of none, so the first size's textures
    /// keep their place and the second's are made anew.
    #[test]
    fn the_compositor_is_told_of_no_end_while_the_gpu_still_draws() {
        let scratch = Scratch::new(false, None);
        let (app, gpu) = on_the_desktop_gpu(&scratch);
        let (_, mut surface) = preview_target(&gpu, 64, 64).expect("the texture attaches");
        assert!(!surface.gpu_idle(), "no engine has looked");
        let app = std::cell::RefCell::new(app);
        let [(_, first), (_, second)] = later_textures(
            &mut |method, params| drop(app.borrow_mut().request(method, params).expect("the comp is made")),
            |comp, frame| app.borrow_mut().present(json!({"comp": comp, "frame": frame}), &mut surface).expect("a preview is drawn"),
            || app.borrow().display.clone().expect("the compositor"),
        );
        assert_eq!(first, 0, "the first size's textures were not kept");
        assert!(second > 0, "the first size's textures were let go: the compositor was told of an end");
    }

    /// An app's `memory.ramReservedGb` is obeyed until a `prefs.reset`, which gives the session back what it kept
    /// back of the memory as it was built and not EffectCraft's default, whichever door the reset comes through;
    /// and a value set after a reset is obeyed again.
    #[test]
    fn a_reset_of_the_settings_gives_the_session_back_what_it_kept_of_the_phones_memory() {
        let line = |name: &str, arguments: Value| {
            json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": name, "arguments": arguments}}).to_string()
        };
        let mcp = |app: &mut EffectCraftApp, line: String| {
            let reply: Value = serde_json::from_str(&app.mcp(&line).expect("a reply")).expect("JSON");
            assert_eq!(reply.pointer("/result/isError"), Some(&json!(false)), "{reply}");
        };
        type Door<'a> = (&'a str, &'a dyn Fn(&mut EffectCraftApp));
        let doors: [Door; 10] = [
            ("exec", &|app| drop(app.request("exec", json!({"command": "prefs.reset"})).expect("the reset"))),
            ("exec of the page", &|app| drop(app.request("exec", json!({"command": "prefs.reset", "params": {"page": "memory"}})).expect("the reset"))),
            ("exec of a batch", &|app| {
                drop(app.request("exec", json!({"command": "engine.batch", "params": {"steps": [{"command": "prefs.reset"}]}})).expect("the batch's reset"))
            }),
            // EffectCraft puts back the project of a batch that fails, and no setting.
            ("a batch that fails after it", &|app| {
                let steps = json!([{"command": "prefs.reset"}, {"command": "none"}]);
                drop(app.request("exec", json!({"command": "engine.batch", "params": {"steps": steps}})).expect_err("no such command"))
            }),
            ("run", &|app| drop(app.request("run", json!({"steps": [{"command": "prefs.reset"}]})).expect("the reset"))),
            ("a run that fails after it", &|app| {
                drop(app.request("run", json!({"steps": [{"command": "prefs.reset"}, {"command": "none"}]})).expect_err("no such command"))
            }),
            ("replay", &|app| drop(app.request("replay", json!({"script": r#"{"command": "prefs.reset"}"#})).expect("the reset"))),
            ("mcp", &|app| mcp(app, line("command_run", json!({"id": "prefs.reset"})))),
            ("an mcp batch", &|app| mcp(app, line("command_batch", json!({"steps": [{"id": "prefs.reset"}]})))),
            ("an mcp tool batch", &|app| mcp(app, line("batch", json!({"steps": [{"command": "prefs.reset"}]})))),
        ];
        let scratch = Scratch::new(false, None);
        let mut app = scratch.app(Platform::current());
        let kept_back = |app: &mut EffectCraftApp| {
            let session = app.server.backend().session().expect("a session");
            assert_eq!(session.layer_cache.budget(), session.memory_budget().bytes, "the caches follow the setting");
            session.prefs.memory.ram_reserved_gb
        };
        assert_eq!(kept_back(&mut app), app.kept.kept_back_gb, "the app keeps what its session was built with");
        // As on an iPhone, which this machine is not.
        app.kept.kept_back_gb = 1;
        let set = |app: &mut EffectCraftApp, gigabytes: u32| {
            app.request("exec", json!({"command": "prefs.set", "params": {"key": "memory.ramReservedGb", "value": gigabytes}})).expect("the setting is taken")
        };
        for (door, reset) in doors {
            set(&mut app, 2);
            app.request("exec", json!({"command": "prefs.reset", "params": {"page": "general"}})).expect("another page's reset");
            assert_eq!(kept_back(&mut app), 2, "an app's own value, before {door}");
            reset(&mut app);
            assert_eq!(kept_back(&mut app), 1, "{door}");
        }
        set(&mut app, 6);
        assert_eq!(kept_back(&mut app), 1, "EffectCraft's own default stands for the session's share, whoever sets it");
        // A value the app set stays where a reset did not run, or ran before it.
        let steps = |steps: Value| json!({"command": "engine.batch", "params": {"steps": steps}});
        for (method, request) in [
            ("run", json!({"steps": [{"command": "none"}, {"command": "prefs.reset"}]})),
            ("exec", steps(json!([{"command": "none"}, {"command": "prefs.reset"}]))),
            ("exec", steps(json!([{"command": "prefs.reset"}, {"command": "script.run", "params": {"code": "1"}}]))),
        ] {
            set(&mut app, 2);
            app.request(method, request.clone()).expect_err("a step that fails or is refused");
            assert_eq!(kept_back(&mut app), 2, "{method} {request}");
        }
        app.request("run", json!({"steps": [{"command": "prefs.reset"}, {"command": "prefs.set", "params": {"key": "memory.ramReservedGb", "value": 2}}]}))
            .expect("both run");
        assert_eq!(kept_back(&mut app), 2, "a value set after the reset");
    }

    /// The next command of the same call reads what the session keeps back, as the next call does. The steps of one
    /// `engine.batch` are one command to the session, so a step after a reset reads what the reset left.
    #[test]
    fn a_command_after_a_reset_reads_the_sessions_own_share() {
        let scratch = Scratch::new(false, None);
        let mut app = scratch.app(Platform::current());
        app.kept.kept_back_gb = 1;
        let reset = json!({"command": "prefs.reset"});
        let read = json!({"command": "prefs.get", "params": {"key": "memory.ramReservedGb"}});
        let run = app.request("run", json!({"steps": [reset, read]})).expect("both run");
        assert_eq!(run.pointer("/1/result"), Some(&json!(1)), "{run}");
        let batch = app.request("exec", json!({"command": "engine.batch", "params": {"steps": [reset, read]}})).expect("both run");
        assert_eq!(app.request("exec", read).expect("the setting"), json!(1), "after {batch}");
        assert_eq!(batch.pointer("/results/1"), Some(&json!(6)), "{batch}");
    }

    /// The exporter a caller wraps is the one the session exports through, and the wrapper's answer is used
    /// as it is: a wrapper that records its jobs sees the export, and one that refuses it is what answers.
    #[test]
    fn the_exporter_a_host_wraps_is_the_one_the_session_exports_through() {
        use effectcraft_engine::project::render_queue::{OutputFormat, RenderSettings};
        use effectcraft_engine::render_queue::{ExportJob, ExportResult};
        use std::sync::atomic::{AtomicUsize, Ordering};

        struct Refusing(Arc<dyn Exporter>, Arc<AtomicUsize>);
        impl Exporter for Refusing {
            fn formats(&self) -> Vec<OutputFormat> {
                self.0.formats()
            }
            fn supports_skip_existing(&self, settings: &RenderSettings) -> bool {
                self.0.supports_skip_existing(settings)
            }
            fn export(&self, _: &ExportJob, _: &mut dyn FnMut(u64, u64) -> bool) -> std::result::Result<ExportResult, String> {
                self.1.fetch_add(1, Ordering::SeqCst);
                Err("the wrapper answers".into())
            }
        }
        let scratch = Scratch::new(false, None);
        let seen = Arc::new(AtomicUsize::new(0));
        let mut app =
            EffectCraftApp::wrapping(&scratch.folders, |inner| Arc::new(Refusing(inner, seen.clone())), |expressions| expressions).expect("the app starts");
        let comp = json!({"steps": [{"command": "comp.new", "params": {"width": 8, "height": 6, "duration": 0.2, "frameRate": 10}}]});
        app.request("run", comp).expect("the composition is made");
        let out = scratch.folders.container.join("x.png");
        let refused = app.request_with_progress("export", json!({"output": out, "format": "png"}), &mut |_, _, _| true, &mut |_| Ok(())).unwrap_err();
        assert_eq!(seen.load(Ordering::SeqCst), 1, "the export reached the wrapper once");
        assert!(refused.to_string().contains("the wrapper answers"), "{refused}");
    }

    /// The expression engine a caller wraps is the one the session evaluates by, and the wrapper's answer is used as
    /// it is: what it refuses is why the property's expression fails.
    #[test]
    fn the_expression_engine_a_host_wraps_is_the_one_the_session_evaluates_by() {
        struct Refusing(Arc<dyn ExprHost>);
        impl ExprHost for Refusing {
            fn eval(&self, ctx: &EvalCtx, layer: &Layer, prop: &Property, value: &Evaluated) -> std::result::Result<Evaluated, String> {
                let evaluated = self.0.eval(ctx, layer, prop, value)?;
                Err(format!("the wrapper answers, not {evaluated:?}"))
            }
        }
        let scratch = Scratch::new(false, None);
        let mut app = EffectCraftApp::wrapping(&scratch.folders, |exporter| exporter, |inner| Arc::new(Refusing(inner))).expect("the app starts");
        let steps = json!({"steps": [
            {"command": "comp.new", "params": {"width": 8, "height": 6}},
            {"command": "layer.newSolid", "params": {"comp": 1, "name": "Box"}},
            {"command": "prop.setExpression", "params": {"layer": "Box", "path": "transform/opacity", "expression": "25 * 2"}}
        ]});
        app.request("run", steps).expect("the expression is set");
        let read = app.request("get", json!({"layer": "Box", "path": "transform/opacity"})).expect("the property reads");
        assert_eq!(read.get("expressionError"), Some(&json!("the wrapper answers, not Scalar(50.0)")), "{read}");
    }

    /// An engine over `app`, and the channel its listener hands each event it is told to, with what `stamp`
    /// answers as it is told.
    fn telling<S: Send + 'static>(app: impl CraftApp + 'static, stamp: impl Fn() -> S + Send + 'static) -> (Engine, mpsc::Receiver<(S, TaskEvent)>) {
        let engine = Engine::start(app, GpuChoice::CpuOnly).expect("the engine starts");
        let (told, heard) = mpsc::channel();
        engine.listen_for_tasks(Some(Box::new(move |event| drop(told.send((stamp(), event)))))).expect("the listener is set");
        (engine, heard)
    }

    /// What the ticks of a [`Counted`] app leave for the test to read, in the order the engine ran them: how
    /// many have begun, whether the last is still running, and the first to begin with the task the app watches
    /// finished, 0 while none has.
    #[derive(Default)]
    struct Beats {
        begun: AtomicUsize,
        running: AtomicBool,
        first_finished: AtomicUsize,
    }

    impl Beats {
        /// The tick begun by now, and whether it is still running.
        fn now(&self) -> (usize, bool) {
            (self.begun.load(Ordering::SeqCst), self.running.load(Ordering::SeqCst))
        }
    }

    /// The effects app with its ticks counted as they begin, as the core's own test of a landing counts its
    /// app's (`tasks.rs`): each tick counts itself, and notes whether the session lists the task `task` as
    /// finished by then (`Session::jobs`, which lists a task as running until its work has returned), before the
    /// app's own tick polls the session and tells what landed. It also holds the way to end the task's work, and
    /// ends it after the first tick has looked for finished work and waited for the end: the work therefore ends
    /// between one tick's look and the next, never inside a tick, where the counting and the app's own look
    /// could disagree about when it ended. It takes a request as the app does, and no other call of the app's,
    /// which the test makes none of.
    struct Counted {
        app: EffectCraftApp,
        task: String,
        beats: Arc<Beats>,
        end_work: Option<mpsc::Sender<()>>,
    }

    impl Counted {
        /// Whether the session lists the task as no longer running: its work has returned, whether or not a
        /// tick has landed it yet.
        fn work_ended(&mut self) -> bool {
            let session = self.app.server.backend().session();
            session.is_some_and(|session| session.jobs().iter().any(|job| job.id == self.task && !job.running))
        }
    }

    impl CraftApp for Counted {
        fn request(&mut self, method: &str, params: Value) -> Result<Value> {
            self.app.request(method, params)
        }

        fn tick(&mut self, told: &mut dyn FnMut(TaskEvent)) -> bool {
            let tick = self.beats.begun.fetch_add(1, Ordering::SeqCst) + 1;
            if self.work_ended() {
                let _ = self.beats.first_finished.compare_exchange(0, tick, Ordering::SeqCst, Ordering::SeqCst);
            }
            self.beats.running.store(true, Ordering::SeqCst);
            let more = self.app.tick(told);
            self.beats.running.store(false, Ordering::SeqCst);
            if let Some(end) = self.end_work.take() {
                let _ = end.send(());
                let ended = Instant::now();
                while !self.work_ended() {
                    assert!(ended.elapsed() < HANGS_AFTER, "the task's work never ended once the test ended it");
                    std::thread::sleep(Duration::from_millis(1));
                }
            }
            more
        }
    }

    /// The record of the task `event` tells of; any other event fails the test.
    fn record_of(event: TaskEvent) -> Value {
        match event {
            TaskEvent::Landed(record) => record,
            TaskEvent::Missed => panic!("tasks were said to be missed where one landed"),
        }
    }

    /// The fixture photo written into the container under `name`, as an app's picker would hand it over.
    fn photo(scratch: &Scratch, name: &str) -> PathBuf {
        let photo = scratch.folders.container.join(name);
        std::fs::write(&photo, crate::corpus::fixture("photo.png").expect("the corpus holds it")).expect("the fixture is written");
        photo
    }

    /// The command that imports `photo` in the background, as `exec` and each step of a `run` take it.
    fn import_in_the_background(photo: &Path) -> Value {
        json!({"command": "file.import", "params": {"paths": [photo], "background": true}})
    }

    /// A background import followed by no call lands by itself: the listener hears its one `done` record,
    /// `get_project` lists the file, and `jobs.list` lists the record told under `finished`. Which tick tells a
    /// task is the next test's to pin, with a task whose work the test ends.
    #[test]
    fn a_background_import_lands_with_no_call_and_is_told_once() {
        let scratch = Scratch::new(false, None);
        let app = scratch.app(Platform::Host);
        let photo = photo(&scratch, "photo.png");
        let (engine, heard) = telling(app, || ());
        let started = engine.request("exec", import_in_the_background(&photo)).expect("the import starts");
        let record = record_of(heard.recv_timeout(HANGS_AFTER).expect("the import was never told").1);
        assert_eq!((record.get("id"), record.get("status")), (started.get("job"), Some(&json!("done"))), "{record}");
        let get_project = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": "get_project", "arguments": {}}});
        let project = engine.mcp(&get_project.to_string()).expect("get_project answers").unwrap_or_default();
        assert!(project.contains("photo.png"), "get_project does not list the file: {project}");
        let jobs = engine.request("exec", json!({"command": "jobs.list"})).expect("jobs.list answers");
        assert_eq!(jobs.get("finished"), Some(&json!([record])), "jobs.list lists the record told");
        assert!(heard.try_recv().is_err(), "the import was told twice");
    }

    /// A task is told by the first tick to begin after its work ended, while that tick runs, with no call. The
    /// beat is read in the order of the app's ticks, never timed, as the core's test of a landing reads it: the
    /// app is [`Counted`], which ends the work itself after the first tick has looked for finished work and
    /// waited for the end, so the work ends between one tick's look and the next and never in a gap where the
    /// count and the app's own look could read it differently; the listener notes the tick begun when it is
    /// told and whether that tick still runs. A machine that stretches every beat slows the test and cannot
    /// fail it; an app that lands a task only at a later tick, or at a later call, is caught.
    #[test]
    fn a_task_is_told_by_the_first_tick_to_begin_after_its_work_ended() {
        let scratch = Scratch::new(false, None);
        let mut app = scratch.app(Platform::Host);
        let session = app.server.backend().session().expect("a headless session");
        let (end_work, waiting) = mpsc::channel::<()>();
        let work = move |_: &effectcraft_engine::jobs::TaskCtl| {
            waiting.recv().map_err(|_| "the test went away".to_string())?;
            let apply: effectcraft_engine::jobs::Apply = Box::new(|_| Ok(json!({})));
            Ok(apply)
        };
        let started = session.spawn_task("probe", "Lands", false, work).expect("a task starts");
        let task = started["job"].as_str().expect("the task is named").to_string();
        let beats = Arc::new(Beats::default());
        let read = beats.clone();
        let (_engine, heard) = telling(Counted { app, task, beats: beats.clone(), end_work: Some(end_work) }, move || read.now());
        let ((tick, while_it_ran), event) = heard.recv_timeout(HANGS_AFTER).expect("the task was never told");
        let first = beats.first_finished.load(Ordering::SeqCst);
        assert!(tick <= first, "the task had finished when tick {first} began and was told at tick {tick}");
        assert!(while_it_ran, "the task was told once tick {tick}, which landed it, had ended");
        let record = record_of(event);
        assert_eq!((record.get("id"), record.get("status")), (started.get("job"), Some(&json!("done"))), "{record}");
    }

    /// A failed task is told with its message, and a cancelled one as cancelled, each once. One poll applies the
    /// tasks it finds finished in the order they started (`poll_jobs`, `crates/engine/src/background/jobs.rs`),
    /// but these two may finish in different polls, so their records are compared by task.
    #[test]
    fn a_failed_and_a_cancelled_task_are_each_told_once() {
        let scratch = Scratch::new(false, None);
        let mut app = scratch.app(Platform::Host);
        let session = app.server.backend().session().expect("a headless session");
        let fails = session.spawn_task("probe", "Fails", false, |_| Err("no such file".to_string())).expect("a task starts");
        let waits = |task: &effectcraft_engine::jobs::TaskCtl| {
            while !task.cancelled() {
                std::thread::sleep(Duration::from_millis(1));
            }
            Err("stopped".to_string())
        };
        let cancelled = session.spawn_task("probe", "Waits", false, waits).expect("a task starts");
        let (engine, heard) = telling(app, || ());
        engine.request("exec", json!({"command": "jobs.cancel", "params": {"job": cancelled["job"]}})).expect("jobs.cancel answers");
        let ends: BTreeMap<String, (Value, Value)> = (0..2)
            .map(|_| {
                let record = record_of(heard.recv_timeout(HANGS_AFTER).expect("a task was never told").1);
                (record["id"].to_string(), (record["status"].clone(), record["message"].clone()))
            })
            .collect();
        let expected = BTreeMap::from([
            (fails["job"].to_string(), (json!("failed"), json!("no such file"))),
            (cancelled["job"].to_string(), (json!("cancelled"), json!(""))),
        ]);
        assert_eq!(ends, expected);
        engine.request("exec", json!({"command": "jobs.list"})).expect("jobs.list answers");
        assert!(heard.try_recv().is_err(), "a task was told twice");
    }

    /// More tasks land between two ticks than the job log keeps: the listener is told once that tasks may have
    /// been missed, before the records the log kept, each told once and in the log's order, as `jobs.list` lists
    /// them. A burst the log has room for past the record told last is all told, with nothing said missed. Each
    /// burst is one `run` of background imports ended by `jobs.wait`, so its tasks all land in that call and
    /// the tick after it reads them.
    #[test]
    fn a_burst_past_the_job_log_is_told_as_missed_once_before_the_records_it_kept() {
        let scratch = Scratch::new(false, None);
        let app = scratch.app(Platform::Host);
        let (engine, heard) = telling(app, || ());
        let mut named = 0..;
        let mut burst = |imports: usize| {
            let imports = named.by_ref().take(imports).map(|n| import_in_the_background(&photo(&scratch, &format!("photo-{n}.png"))));
            let steps: Vec<Value> = imports.chain([json!({"command": "jobs.wait"})]).collect();
            engine.request("run", json!({ "steps": steps })).expect("the run answers");
            // Answered after the tick that followed the run, so the listener has heard what it will of it.
            let jobs = engine.request("exec", json!({"command": "jobs.list"})).expect("jobs.list answers");
            let kept: Vec<TaskEvent> = jobs["finished"].as_array().cloned().unwrap_or_default().into_iter().map(TaskEvent::Landed).collect();
            (heard.try_iter().map(|(_, event)| event).collect::<Vec<_>>(), kept)
        };
        let (told, kept) = burst(1);
        assert_eq!(told, kept, "the first task was told");
        let (told, kept) = burst(JOB_LOG_KEEPS - 1);
        assert_eq!(told, kept.get(1..).unwrap_or_default(), "a burst the log had room for was told whole");
        let (told, kept) = burst(JOB_LOG_KEEPS + 1);
        let expected: Vec<TaskEvent> = std::iter::once(TaskEvent::Missed).chain(kept).collect();
        assert_eq!(told, expected, "a burst past the log was told as missed, once, before the records it kept");
    }

    /// A first read that finds the log already full is told tasks may have been missed too, once, before the
    /// records it kept. As many tasks landed since the listener was set as the log keeps, and a full log
    /// cannot tell that burst from a bigger one whose oldest record left before the read: what may have gone
    /// untold is what the listener is told of, and nothing more. No tick read between: the burst is one `run`
    /// ended by `jobs.wait`, its records applied as the run answers, so the tick after that call is the first.
    #[test]
    fn a_first_read_of_a_full_log_is_told_as_missed_once_before_the_records_it_kept() {
        let scratch = Scratch::new(false, None);
        let app = scratch.app(Platform::Host);
        let (engine, heard) = telling(app, || ());
        let steps: Vec<Value> = (0..JOB_LOG_KEEPS)
            .map(|n| import_in_the_background(&photo(&scratch, &format!("photo-first-{n}.png"))))
            .chain([json!({"command": "jobs.wait"})])
            .collect();
        engine.request("run", json!({ "steps": steps })).expect("the run answers");
        // The run answers after the tick that followed it, so the listener has heard all it will of the burst.
        let jobs = engine.request("exec", json!({"command": "jobs.list"})).expect("jobs.list answers");
        let filled = jobs["finished"].as_array().cloned().unwrap_or_default();
        assert_eq!(filled.len(), JOB_LOG_KEEPS, "the burst filled the log");
        let kept: Vec<TaskEvent> = filled.into_iter().map(TaskEvent::Landed).collect();
        let told: Vec<TaskEvent> = heard.try_iter().map(|(_, event)| event).collect();
        let expected: Vec<TaskEvent> = std::iter::once(TaskEvent::Missed).chain(kept).collect();
        assert_eq!(told, expected, "a full log read first was told as missed once, before the records it kept");
        assert!(heard.try_recv().is_err(), "the first read said missed twice over");
    }
}
