//! The Content-Aware Fill runner (AD20): what `contentFill.generate` does when it is asked to wait,
//! written on EffectCraft's public session calls, with the wait turned into the progress contract of
//! the core's export call.
//!
//! The command writes the fill's frames, `fill_00000.png` on, into one folder from a background task
//! the exporter never sees, so nothing but this runner can tell the pending-export journal what a
//! killed fill leaves. The runner therefore reads the call as the command will, lists every frame it
//! may write before it starts the task, and gives the command exactly what it read — the composition
//! and layer by their ids, the folder, the range — so the command can write only what was listed. A
//! call it cannot read as the command would is not started: it is handed to the engine in a form that
//! fails where the command's own reading fails, so the refusal comes in the engine's words and no
//! fill can have started. The frames are written in place, at the names listed, never through the
//! session's own writer, whose temporary files no listing can name.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use craftbridge_core::{CraftError, PROGRESS_INTERVAL, Result};
use effectcraft_automation::confine::Access;
use effectcraft_automation::{Backend, Error};
use effectcraft_engine::project::{Comp, ItemId, LayerId};
use effectcraft_engine::{EngineError, Services, Session};
use effectcraft_time::Tick;
use serde_json::Value;
use serde_json::map::Map;

use crate::methods::{FILL, execute_listed, failure, object_params};
use crate::outputs;
use crate::reference::given;
use crate::runner::{Ended, ListOutputs, Progress, WriterEnd, session, started_with, wait_for_end, watching};
use crate::services::{StandIn, Writes};
use crate::shape::{COMP_PARAM, Param};

/// The name of frame `k` of a fill's sequence, which the command numbers from zero whatever the
/// frame of the composition it fills (`crates/engine/src/cmd/content_fill.rs`, `frame_path`).
fn frame_name(k: usize) -> String {
    format!("fill_{k:05}.png")
}

/// What a call takes beside the keys of `contentFill.generate`, which the plugin reads before it hands the
/// call on: the composition the layer is looked for in ([`named`]), the active one when left out.
pub(crate) const EXTRA_PARAMS: [Param; 1] = [COMP_PARAM];

/// What one call will write, read as the command reads it.
struct Plan {
    /// The folder of the sequence.
    dir: PathBuf,
    /// How many frames the command fills: frame `k` of `0..frames` is [`frame_name`].
    frames: usize,
    /// The composition, the layer and the range the command is told, so it reads nothing the plan did
    /// not: the range only when the call's own spelling is one the command accepts, since the command
    /// refuses any other before it writes.
    given: Vec<(&'static str, Value)>,
}

/// What was on the disk before the fill started, which a fill that does not finish must leave as it
/// was.
struct Before {
    files: HashSet<PathBuf>,
    /// The folder and each folder above it that was not there, deepest first: the fill's spill creates
    /// them all, and the pending-export journal removes them all after a kill.
    missing: Vec<PathBuf>,
}

impl Plan {
    /// Read `fields` as `contentFill.generate` does, or `None` where it would refuse: no composition,
    /// no layer, or none of them selected.
    fn of(session: &mut Session, fields: &Map<String, Value>) -> Option<Self> {
        let given = Value::Object(fields.clone());
        let (comp_id, layer_id) = named(session, fields)?;
        let comp = session.project.comp(comp_id)?;
        let layer = comp.layer(layer_id)?;
        let range = range_of(session, &given);
        let entire = range.unwrap_or(true);
        let (from, to) = if entire { (layer.in_point, layer.out_point) } else { (comp.work_area.0.max(layer.in_point), comp.work_area.1.min(layer.out_point)) };
        let (from, to) = (from.max(Tick::ZERO), to.min(comp.duration));
        let dir = given.get("outputDir").and_then(Value::as_str).map_or_else(|| default_dir(session, &layer.name), PathBuf::from);
        let mut told =
            vec![("comp", Value::from(comp_id.0)), ("layer", Value::from(layer_id.0)), ("outputDir", Value::from(dir.to_string_lossy().into_owned()))];
        if let Some(entire) = range {
            told.push(("range", Value::from(if entire { "entire" } else { "workArea" })));
        }
        Some(Self { dir, frames: frames_between(comp, from, to), given: told })
    }

    /// Every file the fill may write, in the order it writes them.
    fn files(&self) -> impl Iterator<Item = PathBuf> + '_ {
        (0..self.frames).map(|k| self.dir.join(frame_name(k)))
    }

    /// Refuse, in the confinement's own words, a folder or a frame the session may not write, before
    /// anything is listed or started. The confinement checks an absolute path a call to the command
    /// names only as one it reads, a relative one not at all, and none when the command picks the
    /// folder itself (`crates/automation/src/confine.rs`, `Confinement::check_command`), and a fill's
    /// writes go past the session's file service, which would refuse them: the frames through the
    /// runner's own writer ([`FrameWrites`]), the scratch file and the folders by the engine on the disk
    /// itself. So without this a fill would write into the bundle, into the process's working folder, or
    /// into the system's temporary folder for a project with no file, wherever the engine keeps no
    /// journal to refuse its listing.
    /// Each frame is checked as well as the folder, so a frame whose name is a link out of the
    /// container is refused in the same words whether or not the engine keeps a journal, which
    /// refuses to list any link.
    fn check_writes(&self, backend: &Backend) -> std::result::Result<(), Error> {
        let Some(confinement) = backend.confinement() else { return Ok(()) };
        for path in std::iter::once(self.dir.clone()).chain(self.files()) {
            confinement.check(&path.to_string_lossy(), Access::Write)?;
        }
        Ok(())
    }

    /// The call as the command is given it: the caller's own parameters, the plan's over them, and no
    /// waiting, which would run the whole fill with no progress and nothing to stop it.
    fn call(&self, mut fields: Map<String, Value>) -> Value {
        for (key, value) in &self.given {
            fields.insert((*key).to_string(), value.clone());
        }
        fields.insert("wait".to_string(), Value::Bool(false));
        Value::Object(fields)
    }

    fn before(&self) -> Before {
        let missing = self.dir.ancestors().take_while(|folder| !folder.as_os_str().is_empty() && !folder.exists()).map(Path::to_path_buf).collect();
        Before { files: self.files().filter(|path| path.exists()).collect(), missing }
    }

    /// Take away what a fill that failed left: the engine leaves every folder its scratch file made
    /// above the fill's own, and a frame whose write failed or panicked part-way, which it never counted
    /// as written. What the call found already there stays. An engine with a journal deletes the same files
    /// and folders as the call ends, however it ends; this is what does it for an engine started without
    /// folders, which keeps no journal.
    fn withdraw(&self, before: &Before) {
        for path in self.files().filter(|path| !before.files.contains(path)) {
            let _ = std::fs::remove_file(path);
        }
        for folder in &before.missing {
            // A folder that still holds anything else stays: `remove_dir` leaves it.
            let _ = std::fs::remove_dir(folder);
        }
    }
}

/// How a fill's task writes: the session's file services with this in the place of their writes
/// ([`StandIn`]) stand in the session while the task starts, and the task keeps them for its whole run.
/// Each frame the runner listed is written straight to its own name, and every other write is the
/// session's own. The session's own write puts a file down through a temporary file beside it, named for
/// the process and a count the engine keeps to itself (`Services::store_file` and `FsServices` in
/// `crates/engine/src/services.rs`, `atomic_write` and `create_temp` in
/// `crates/engine/src/settings/config.rs`), which no listing can name, so a kill that lands while a
/// frame is written would leave that file, and the folders that hold it, for good. Written in place, a
/// frame a kill cuts short is one the journal lists. A link at a frame's name is taken away
/// first, as the session's own rename over it would replace it, so no frame is written through one.
/// The writer's end rides along with it, since the task lets go of the services it started with only as
/// its work ends, by a panic too: `generate`'s closure in `crates/engine/src/cmd/content_fill.rs` owns them,
/// and `start_task` in `crates/engine/src/background/jobs.rs` runs it under a guard, then marks the task
/// finished.
struct FrameWrites {
    frames: HashSet<PathBuf>,
    /// Held for its drop alone, which is the task's end.
    _end: WriterEnd,
}

impl Writes for FrameWrites {
    fn write_file(&self, own: &dyn Services, path: &str, data: &[u8]) -> std::io::Result<()> {
        own.write_file(path, data)
    }
    fn store_file(&self, own: &dyn Services, path: &str, data: &[u8]) -> std::io::Result<()> {
        let frame = Path::new(path);
        if !self.frames.contains(frame) {
            return own.store_file(path, data);
        }
        // As the session's own store makes the folder: a folder it cannot make fails the write itself.
        if let Some(folder) = frame.parent().filter(|folder| !folder.as_os_str().is_empty()) {
            let _ = std::fs::create_dir_all(folder);
        }
        if std::fs::symlink_metadata(frame).is_ok_and(|found| found.file_type().is_symlink()) {
            std::fs::remove_file(frame)?;
        }
        std::fs::write(frame, data)
    }
}

/// Start the fill's task as the plan calls it, with the session's services writing by [`FrameWrites`],
/// carrying `end`, while the task starts ([`started_with`]): no other call writes the frames.
fn start(backend: &mut Backend, plan: &Plan, fields: Map<String, Value>, end: &WriterEnd) -> Result<Value> {
    let frames = plan.files().collect();
    let writes = |own: &Arc<dyn Services>| Arc::new(StandIn { own: own.clone(), writes: FrameWrites { frames, _end: end.clone() } }) as Arc<dyn Services>;
    started_with(backend, |session| &mut session.services, writes, FILL, plan.call(fields))
}

/// The frames the command fills between `from` and `to`: the frame the nearest frame boundary to
/// `from` falls in, through the frame before `to`, none for a range that holds none
/// (`crates/engine/src/cmd/content_fill.rs`, `generate`).
fn frames_between(comp: &Comp, from: Tick, to: Tick) -> usize {
    if to <= from {
        return 0;
    }
    let rate = comp.frame_rate;
    let (first, last) = (rate.frame_at(rate.snap_nearest(from)), rate.frame_at(to - Tick(1)));
    usize::try_from(last.saturating_sub(first).saturating_add(1)).unwrap_or(0)
}

/// Whether the fill covers the layer's whole duration, as the command reads `range`: the call's own
/// spelling, else the panel's setting, `entire` only when it says so. `None` for a spelling the
/// command refuses (`crates/engine/src/cmd/content_fill.rs`, `set`).
fn range_of(session: &Session, given: &Value) -> Option<bool> {
    match given.get("range").and_then(Value::as_str) {
        Some("workArea" | "work area") => Some(false),
        Some("entire" | "entireDuration" | "layer") => Some(true),
        Some(_) => None,
        None => Some(session.state.content_fill.range == "entire"),
    }
}

/// The composition and the layer a call names, or `None` where the engine finds none. The engine finds
/// both, so a fill knows every form of a reference the command knows, one a later EffectCraft adds
/// included. `Session::resolve_comp` finds the composition. No public call finds a layer, so the query
/// `layer.tree` (`crates/engine/src/cmd/query.rs`) is asked for it: it looks for the layer as the command
/// does (`layer_p`, `crates/engine/src/cmd/params.rs`), the first selected one when the call has no
/// `layer`, and changes nothing. The session itself is asked, past the confinement, which would take a
/// layer's name that begins as a path does for a file to read.
fn named(session: &mut Session, fields: &Map<String, Value>) -> Option<(ItemId, LayerId)> {
    let comp = session.resolve_comp(fields.get("comp")).ok()?;
    let mut asked = Map::from_iter([("comp".to_string(), Value::from(comp.0)), ("depth".to_string(), Value::from(0))]);
    if let Some(layer) = fields.get("layer") {
        asked.insert("layer".to_string(), layer.clone());
    }
    let layer = session.execute("layer.tree", Value::Object(asked)).ok()?;
    Some((comp, LayerId(layer.get("id")?.as_u64()?)))
}

/// The folder the command chooses when the call names none: `<layer>_Fill_<k>` for the first `k` that
/// holds nothing, in the `Fill` folder beside the project, or in the system's temporary folder for a
/// project with no file (`crates/engine/src/cmd/content_fill.rs`, `default_dir`).
fn default_dir(session: &Session, layer_name: &str) -> PathBuf {
    let base = match session.path.as_deref().and_then(|saved| Path::new(saved).parent()) {
        Some(folder) => folder.join("Fill"),
        None => std::env::temp_dir().join("effectcraft-fill"),
    };
    let safe: String = layer_name.chars().map(|c| if c.is_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect();
    let free = |dir: &PathBuf| {
        let named = dir.to_string_lossy();
        !session.services.exists(&named) && !session.services.exists(&format!("{named}/{}", frame_name(0)))
    };
    (1_u64..).map(|k| base.join(format!("{safe}_Fill_{k}"))).find(free).unwrap_or(base)
}

/// A fill renders no movie, so its call holds no render request and never chooses hardware encoding.
pub(crate) fn render_request(_: &Value) -> Option<&Value> {
    None
}

/// `contentFill.generate`: read the call, refuse a folder or frame the confinement does not let the
/// session write, list every frame the fill may write with `list_outputs`, start the fill as a
/// background task, report its progress every [`PROGRESS_INTERVAL`] and answer what the command
/// answers when it waits, `{layer, item, name, frames, files}`, or stop the task as soon as
/// `on_progress` answers `false`. A fill that finished lists its frames again, so the core keeps them.
///
/// The progress is the task's own `(done, total)`: the layer's frames read, then the fill, then the
/// files written. It has no estimate of the time left.
pub(crate) fn generate(backend: &mut Backend, params: &Value, on_progress: Progress<'_>, list_outputs: ListOutputs<'_>) -> Result<Value> {
    let fields = object_params(params, FILL)?.into_owned();
    // The command reads a `comp` that is neither an id nor a name as none, which would fill the active
    // composition's layer for a caller that named another by mistake: only the shape is checked here —
    // [`named`] has the engine find the one an id, a name or digits name, and the active one for a left-out `comp`.
    given(&fields, "comp", FILL)?;
    let Some(plan) = Plan::of(session(backend)?, &fields) else { return Err(refused(backend, fields)) };
    plan.check_writes(backend).map_err(|error| failure(error, FILL, params, false))?;
    outputs::list_in_chunks(plan.files(), list_outputs)?;
    let before = plan.before();
    let end = WriterEnd::default();
    let started = start(backend, &plan, fields, &end)?;
    let task = match started.get("job").and_then(Value::as_str) {
        Some(job) if job.starts_with("task:") => job.to_string(),
        _ => return Err(CraftError::internal(format!("`{FILL}` did not start a background task: {started}"))),
    };
    let stop = |session: &mut Session, limit| stop_and_wait(session, &task, limit);
    let answer = match watching(session(backend)?, stop, end, |session| watch(session, &task, on_progress)) {
        Ended::Stopped => Err(CraftError::Cancelled),
        Ended::Ran => outcome(session(backend)?, &task, params),
    };
    match &answer {
        // The project's new layer reads the frames, so a stop asked after the last report, which is read
        // only as this returns, must not delete them from under it. Should this listing be refused the
        // caller still hears the fill's own end, which is what it needs.
        Ok(_) => {
            let _ = outputs::list_in_chunks(plan.files(), list_outputs);
        }
        // A stop is the core's alone, which deletes what was listed.
        Err(CraftError::Cancelled) => {}
        // A fill that fails, one whose own thread panicked among them, leaves the container as a restart
        // after a kill does: the engine takes away only the frames it finished writing and the one folder
        // it made, never a frame cut short or the folders above that its scratch file made.
        Err(_) => plan.withdraw(&before),
    }
    answer
}

/// The refusal of a call the runner cannot read as the command does, in the engine's own words. The
/// command is handed the call with a `range` it refuses, which it checks right after it has resolved
/// the composition and the layer, so it fails where its own reading of the call fails, and fails
/// there for any call the runner read too narrowly: a fill is never started.
fn refused(backend: &mut Backend, mut fields: Map<String, Value>) -> CraftError {
    fields.insert("range".to_string(), Value::from(""));
    match execute_listed(backend, FILL, Value::Object(fields)) {
        Err(error) => error,
        Ok(answer) => CraftError::internal(format!("`{FILL}` answered a call that names no range: {answer}")),
    }
}

/// Hand the running fill's progress to the listener at each beat, until the task ends or the listener
/// answers `false`. The poll that ends a task puts its layer into the project, so the listener is asked
/// once more about a task that has ended before it: a stop asked since the last beat still leaves no
/// layer. A stop waits for the task's thread to wind down: the command removes the frames it wrote only
/// when its task sees the stop, so returning earlier would hand back a session whose frames still exist
/// and whose task a later call would find running.
fn watch(session: &mut Session, task: &str, on_progress: Progress<'_>) -> Ended {
    loop {
        let Some(job) = session.jobs().into_iter().find(|job| job.id == task) else { return Ended::Ran };
        if !on_progress(job.done, job.total, None) {
            stop_and_wait(session, task, None);
            return Ended::Stopped;
        }
        if job.running {
            std::thread::sleep(PROGRESS_INTERVAL);
        } else {
            session.poll_jobs();
        }
    }
}

/// Tell the task to stop and wait until it has ended, for at most `limit` when there is one, and answer
/// whether it ended: it takes away the frames it wrote only when it sees the stop, and may write one
/// more frame before it does, so nothing may delete what the call listed while it runs.
fn stop_and_wait(session: &mut Session, task: &str, limit: Option<std::time::Duration>) -> bool {
    session.cancel_job(task);
    wait_for_end(limit, || {
        session.poll_jobs();
        !session.jobs().iter().any(|job| job.id == task)
    })
}

/// The fill's answer once its task has ended: what the command answers when it waits, or its failure
/// as the same call would fail it.
fn outcome(session: &Session, task: &str, params: &Value) -> Result<Value> {
    let Some(record) = session.job_log.iter().rev().find(|record| record.id == task) else {
        return Err(CraftError::internal(format!("`{FILL}`: the task {task} ended and left no record")));
    };
    if record.status == "done" {
        return Ok(record.result.clone());
    }
    let why = if record.message.is_empty() { record.status.clone() } else { record.message.clone() };
    Err(failure(Error::Engine(EngineError::Other(why)), FILL, params, false))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runner::tests::{folders_in, journal_of, removed_by_a_start, removed_once_released};
    use crate::services::tests::passes_every_call_on;
    use crate::session;
    use craftbridge_core::{CancelToken, CraftApp, Engine, GpuChoice};
    use effectcraft_automation::confine::Confinement;
    use serde_json::json;
    use std::collections::BTreeSet;
    use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
    use std::sync::{Condvar, Mutex};
    use std::thread::ThreadId;
    use std::time::Duration;

    /// How long a test waits for a gate before it fails instead of hanging: a bound on a failure, never a
    /// timing the passing test depends on.
    const DEADLINE: Duration = Duration::from_secs(30);

    /// What the fill's file writes wait at: each write arrives and waits until the gate is open, so a test
    /// holds the task at a point it can name, whatever the machine's speed.
    #[derive(Default)]
    struct Gate {
        state: Mutex<(usize, bool)>,
        changed: Condvar,
    }

    impl Gate {
        fn arrive_and_wait(&self) {
            let mut state = self.state.lock().expect("the gate's lock");
            state.0 += 1;
            self.changed.notify_all();
            let _ = self.changed.wait_timeout_while(state, DEADLINE, |state| !state.1).expect("the gate's lock");
        }

        fn wait_until_arrived(&self, writes: usize) {
            let state = self.state.lock().expect("the gate's lock");
            let (state, _) = self.changed.wait_timeout_while(state, DEADLINE, |state| state.0 < writes).expect("the gate's lock");
            assert!(state.0 >= writes, "the fill never reached its write");
        }

        fn open(&self) {
            self.state.lock().expect("the gate's lock").1 = true;
            self.changed.notify_all();
        }
    }

    /// The session's own file services, with `at_frame` run on the fill's own thread as it comes to each
    /// frame and every file the session's services write noted: the command asks whether each frame is
    /// there right before it writes it, and the runner's own writer of the frames passes every other call
    /// on.
    struct AtFrames<F> {
        inner: Arc<dyn Services>,
        at_frame: F,
        written: Arc<Mutex<Vec<String>>>,
    }

    impl<F: Fn(&Path) + Send + Sync> Services for AtFrames<F> {
        fn read_file(&self, path: &str) -> std::io::Result<Vec<u8>> {
            self.inner.read_file(path)
        }
        fn write_file(&self, path: &str, data: &[u8]) -> std::io::Result<()> {
            self.written.lock().expect("the record").push(path.to_string());
            self.inner.write_file(path, data)
        }
        fn store_file(&self, path: &str, data: &[u8]) -> std::io::Result<()> {
            self.written.lock().expect("the record").push(path.to_string());
            self.inner.store_file(path, data)
        }
        fn exists(&self, path: &str) -> bool {
            if Path::new(path).file_name().is_some_and(|name| name.to_string_lossy().starts_with("fill_")) {
                (self.at_frame)(Path::new(path));
            }
            self.inner.exists(path)
        }
    }

    /// The file services that only record the path each `store_file` is asked to store, so a test can
    /// name who was asked to write.
    #[derive(Default)]
    struct Recorder {
        stored: Mutex<Vec<String>>,
    }

    impl Services for Recorder {
        fn read_file(&self, path: &str) -> std::io::Result<Vec<u8>> {
            Err(std::io::Error::new(std::io::ErrorKind::NotFound, format!("the recorder has nothing at {path}")))
        }
        fn write_file(&self, _path: &str, _data: &[u8]) -> std::io::Result<()> {
            Ok(())
        }
        fn exists(&self, _path: &str) -> bool {
            false
        }
        fn store_file(&self, path: &str, _data: &[u8]) -> std::io::Result<()> {
            self.stored.lock().expect("the recorder").push(path.to_string());
            Ok(())
        }
    }

    struct Rig {
        backend: Backend,
        dir: tempfile::TempDir,
    }

    /// A project of one 32 by 24 solid comp of `frames` frames at ten a second, with a hole cut in its
    /// solid, so a fill has something to fill.
    fn rig(frames: u32) -> Rig {
        let dir = tempfile::tempdir().expect("a scratch folder");
        let backend = session::tests::backend_running([
            ("comp.new", json!({"name": "A", "width": 32, "height": 24, "duration": f64::from(frames) / 10.0, "frameRate": 10})),
            ("layer.newSolid", json!({"comp": 1, "name": "Bg"})),
            ("layer.addMask", json!({"rect": [10.0, 8.0, 6.0, 6.0], "mode": "subtract"})),
        ]);
        Rig { backend, dir }
    }

    impl Rig {
        fn out(&self, name: &str) -> String {
            self.dir.path().join(name).display().to_string()
        }

        /// Run `at_frame` on the fill's own thread as it comes to each frame, and note what the session's
        /// own services write.
        fn at_frames(&mut self, at_frame: impl Fn(&Path) + Send + Sync + 'static) -> Arc<Mutex<Vec<String>>> {
            let written = Arc::<Mutex<Vec<String>>>::default();
            let session = self.backend.session().expect("a session");
            session.services = Arc::new(AtFrames { inner: session.services.clone(), at_frame, written: written.clone() });
            written
        }

        /// Hold the fill's frames at a gate, and note what the session's own services write.
        fn watch(&mut self) -> (Arc<Gate>, Arc<Mutex<Vec<String>>>) {
            let gate = Arc::<Gate>::default();
            let held = gate.clone();
            (gate, self.at_frames(move |_| held.arrive_and_wait()))
        }

        fn gate(&mut self) -> Arc<Gate> {
            self.watch().0
        }

        /// Have the thread of the first fill that comes to its third frame panic there with [`BOOM`], two
        /// frames written and the third begun, as a write cut short leaves it. The thread names itself
        /// first, and what this answers is disconnected once it has panicked, since the panic takes the
        /// sender along.
        fn panic_at_the_third_frame(&mut self) -> Receiver<ThreadId> {
            let (naming, panicked) = channel();
            let first = Mutex::new(Some(naming));
            self.at_frames(move |frame| {
                if !frame.ends_with(frame_name(2)) {
                    return;
                }
                let Some(naming) = first.lock().expect("the first fill's sender").take() else { return };
                assert!(frame.with_file_name(frame_name(1)).exists(), "the fill came to its third frame before its second was written");
                std::fs::write(frame, b"the start of a frame").expect("the frame is begun");
                let _ = naming.send(std::thread::current().id());
                panic!("{BOOM}");
            });
            panicked
        }
    }

    /// What a fill's own thread says as a test has it panic.
    const BOOM: &str = "boom in the fill's own thread";

    /// What `scenario` answers, run on a thread of its own: a fill that never ends holds the engine's
    /// thread, and whoever waits for it or lets go of the engine with it, so the test fails at its deadline
    /// instead of hanging.
    fn within_the_deadline<T: Send + 'static>(scenario: impl FnOnce() -> T + Send + 'static) -> T {
        let (answering, answered) = channel();
        let running = std::thread::spawn(move || answering.send(scenario()));
        match answered.recv_timeout(DEADLINE) {
            Ok(answer) => answer,
            Err(RecvTimeoutError::Timeout) => panic!("the fill, or a call after it, never ended"),
            // The scenario's own assertion failed, and has said why.
            Err(RecvTimeoutError::Disconnected) => std::panic::resume_unwind(running.join().expect_err("the scenario ended with no answer")),
        }
    }

    /// Run `generate` with the progress given, answering what its lister was handed, in order.
    fn run_listing(rig: &mut Rig, params: &Value, on_progress: Progress<'_>) -> (Result<Value>, Vec<PathBuf>) {
        let mut listed = Vec::new();
        let answer = generate(&mut rig.backend, params, on_progress, &mut |paths| {
            listed.extend(paths.iter().cloned());
            Ok(())
        });
        (answer, listed)
    }

    /// [`run_listing`], answering each file the lister was handed once, where it was first listed: a fill
    /// that finished lists its frames again as it ends.
    fn run(rig: &mut Rig, params: &Value, on_progress: Progress<'_>) -> (Result<Value>, Vec<PathBuf>) {
        let (answer, mut listed) = run_listing(rig, params, on_progress);
        let mut seen = BTreeSet::new();
        listed.retain(|path| seen.insert(path.clone()));
        (answer, listed)
    }

    fn files_below(dir: &str) -> BTreeSet<PathBuf> {
        std::fs::read_dir(dir).into_iter().flatten().flatten().map(|entry| entry.path()).collect()
    }

    /// What the command itself answers `params` with, a refusal mapped as `exec` maps it.
    fn engine_answers(rig: &mut Rig, params: &Value) -> Result<Value> {
        rig.backend.exec(FILL, params.clone()).map_err(|error| failure(error, FILL, params, false))
    }

    /// The command's own refusal of `params`, which the runner's must match word for word.
    fn engine_says(rig: &mut Rig, params: &Value) -> CraftError {
        engine_answers(rig, params).expect_err("the engine answered")
    }

    /// A project whose layers and compositions tell the forms of a reference apart, each layer with a hole
    /// to fill. The layers of "A", from the top: "Bg", whose id is 4, while the fourth place is another
    /// layer's; "3", which stands second; "@x" and "#x", names that begin as an id and a place do; "@4",
    /// named as the id of "Bg" is written; and two called "Twin". Beside "A", whose id is 1, are a
    /// composition named "1" and one named "@1", each with one layer.
    fn crowd() -> Rig {
        let mut rig = rig(1);
        let mut exec = |command: &str, params: Value| rig.backend.exec(command, params).unwrap_or_else(|error| panic!("{command}: {error}"));
        let comps = [("1", vec!["In 1"]), ("@1", vec!["In @1"])];
        for (comp, _) in &comps {
            exec("comp.new", json!({"name": comp, "width": 32, "height": 24, "duration": 0.1, "frameRate": 10}));
        }
        for (comp, layers) in [("A", vec!["Twin", "Twin", "@4", "#x", "@x", "3"])].into_iter().chain(comps) {
            for layer in layers {
                let made = exec("layer.newSolid", json!({"comp": comp, "name": layer}));
                exec("layer.addMask", json!({"comp": comp, "layer": made["layer"], "rect": [10.0, 8.0, 6.0, 6.0], "mode": "subtract"}));
            }
        }
        // A new layer is never given a name the composition has already.
        exec("layer.rename", json!({"comp": "A", "layer": "Twin 2", "name": "Twin"}));
        exec("layer.arrange", json!({"comp": "A", "layers": [4], "to": "front"}));
        rig
    }

    /// The layers of every composition, from the top, each by its id and name.
    fn layers(rig: &mut Rig) -> Vec<Vec<(LayerId, String)>> {
        let project = &rig.backend.session().expect("a session").project;
        project.items.values().filter_map(|item| item.as_comp()).map(|comp| comp.layers.iter().map(|layer| (layer.id, layer.name.clone())).collect()).collect()
    }

    /// What a fill found, by its answer: the fill's name, which has the filled layer's in it, and every
    /// composition's layers, among which the fill stands above the layer it filled. The fill is then undone,
    /// so the next call reads the same project.
    fn found(rig: &mut Rig, answer: Result<Value>) -> Result<(String, Vec<Vec<(LayerId, String)>>)> {
        let answer = answer?;
        let stands = layers(rig);
        rig.backend.exec("edit.undo", json!({})).expect("the fill is undone");
        Ok((answer["name"].as_str().expect("the fill has a name").to_string(), stands))
    }

    /// The runner finds the layer and the composition the command finds, by every form of a reference and by
    /// texts and values that come near one: each call goes to the runner and to the command itself, and both
    /// fill the same layer, or both refuse in the same words, the runner with nothing listed. So a change in
    /// how EffectCraft reads one of them that the runner does not follow fails here.
    #[test]
    fn a_fill_finds_what_the_command_finds_in_every_form_of_a_reference() {
        let past_u64 = "18446744073709551616";
        let of_a = |layer: Value| json!({"comp": 1, "layer": layer});
        let first_of = |comp: Value| json!({"comp": comp, "layer": "#1"});
        // A call, and the layer it names, if it names one.
        let calls = [
            // The layer with an id, and never the one at that place.
            (of_a(json!("@4")), Some("Bg")),
            (of_a(json!("@0004")), Some("Bg")),
            (of_a(json!("@1")), None),
            (of_a(json!("@3")), None),
            (of_a(json!("@0")), None),
            (of_a(json!("@99999")), None),
            (of_a(json!(format!("@{past_u64}"))), None),
            // `@` with anything else after it is a name.
            (of_a(json!("@x")), Some("@x")),
            (of_a(json!("@")), None),
            (of_a(json!("@#1")), None),
            (of_a(json!("@+4")), None),
            (of_a(json!("@-4")), None),
            (of_a(json!("@ 4")), None),
            (of_a(json!("@4 ")), None),
            (of_a(json!(" @4")), None),
            (of_a(json!("@@4")), None),
            (of_a(json!("@4.0")), None),
            (of_a(json!("@\u{ff14}")), None),
            // A number: an id, else a place.
            (of_a(json!(4)), Some("Bg")),
            (of_a(json!(2)), Some("3")),
            (of_a(json!(0)), None),
            (of_a(json!(-1)), None),
            (of_a(json!(4.0)), None),
            (of_a(json!(1.5)), None),
            (of_a(json!(99999)), None),
            (of_a(json!(u64::MAX)), None),
            // A place.
            (of_a(json!("#1")), Some("Bg")),
            (of_a(json!("#4")), Some("#x")),
            (of_a(json!("#04")), Some("#x")),
            (of_a(json!("#+4")), Some("#x")),
            (of_a(json!("#0")), None),
            (of_a(json!("#8")), None),
            (of_a(json!("#")), None),
            (of_a(json!("#-1")), None),
            (of_a(json!(format!("#{past_u64}"))), None),
            (of_a(json!("#x")), Some("#x")),
            // A name, else digits read as the number they spell.
            (of_a(json!("Bg")), Some("Bg")),
            (of_a(json!("Twin")), Some("Twin")),
            (of_a(json!("3")), Some("3")),
            (of_a(json!("4")), Some("Bg")),
            (of_a(json!("0004")), Some("Bg")),
            (of_a(json!("5")), Some("@4")),
            (of_a(json!("+4")), None),
            (of_a(json!(" 4")), None),
            (of_a(json!("\u{ff14}")), None),
            (of_a(json!(past_u64)), None),
            (of_a(json!("bg")), None),
            (of_a(json!("")), None),
            (of_a(json!("-")), None),
            // No form of a reference.
            (json!({"layer": null}), None),
            (of_a(json!(true)), None),
            (of_a(json!([4])), None),
            (of_a(json!({"id": 4})), None),
            // No layer named: the first selected one, which is the active composition's.
            (json!({}), Some("In @1")),
            (json!({"comp": "@1"}), Some("In @1")),
            (json!({"comp": 1}), None),
            // A composition: an id, a name, else digits read as the id they spell. No form of it is an id
            // alone, so "@1" is a name.
            (first_of(json!(1)), Some("Bg")),
            (first_of(json!("A")), Some("Bg")),
            (first_of(json!("1")), Some("In 1")),
            (first_of(json!("01")), Some("Bg")),
            (first_of(json!("@1")), Some("In @1")),
            (first_of(json!("@01")), None),
            (first_of(json!("#1")), None),
            (first_of(json!("nope")), None),
            (first_of(json!("-")), None),
            (first_of(json!("")), None),
            (first_of(json!(past_u64)), None),
            (first_of(json!(0)), None),
            (first_of(json!(99999)), None),
            (first_of(json!(u64::MAX)), None),
            // The folder the solids are in.
            (first_of(json!(2)), None),
            (first_of(json!("2")), None),
            (first_of(Value::Null), Some("In @1")),
            (json!({"layer": "#1"}), Some("In @1")),
        ];
        let mut rig = crowd();
        let as_made = layers(&mut rig);
        let mut apart = Vec::new();
        for (call, layer) in calls {
            let (ours, theirs) = (rig.out("ours"), rig.out("theirs"));
            let given = |out: &str| {
                let mut given = call.clone();
                given["outputDir"] = json!(out);
                given["wait"] = json!(true);
                given
            };
            // The undo of a fill leaves nothing selected.
            let select = |rig: &mut Rig| rig.backend.exec("layer.select", json!({"layers": ["In @1"]})).expect("the layer is selected");
            select(&mut rig);
            let (answer, listed) = run(&mut rig, &given(&ours), &mut |_, _, _| true);
            let ours = found(&mut rig, answer);
            assert_eq!(layers(&mut rig), as_made, "{call}: the next call would read another project");
            select(&mut rig);
            let answer = engine_answers(&mut rig, &given(&theirs));
            let theirs = found(&mut rig, answer);
            let name = |found: &Result<(String, _)>| found.as_ref().ok().map(|(name, _)| name.clone());
            assert_eq!(name(&theirs), layer.map(|layer| format!("Fill 1 [{layer}]")), "{call}: the command");
            if ours != theirs || listed.len() != usize::from(layer.is_some()) {
                apart.push(format!("{call}: the runner {ours:?} with {listed:?} listed, the command {theirs:?}"));
            }
        }
        assert!(apart.is_empty(), "{} calls are read apart:\n{}", apart.len(), apart.join("\n"));
    }

    /// An id alone never becomes a place or a name: once the layer with the id 4 is deleted, `"@4"` is refused
    /// in the engine's words, with nothing listed and no fill started, though a fourth layer stands and it is
    /// the one named "@4". The number 4 is that layer's place.
    #[test]
    fn a_fill_of_a_deleted_layers_id_is_refused_and_fills_no_other_layer() {
        let mut rig = crowd();
        rig.backend.exec("comp.open", json!({"comp": 1})).expect("the composition opens");
        rig.backend.exec("edit.clear", json!({"layers": ["@4"]})).expect("the layer goes");
        let as_left = layers(&mut rig);
        let call = |rig: &Rig, layer: Value| json!({"comp": 1, "layer": layer, "outputDir": rig.out("fill")});
        let stale = call(&rig, json!("@4"));
        let (answer, listed) = run(&mut rig, &stale, &mut |_, _, _| true);
        assert_eq!((answer, listed), (Err(engine_says(&mut rig, &stale)), Vec::new()));
        assert!(rig.backend.session().expect("a session").jobs().is_empty(), "a task started");
        assert_eq!(layers(&mut rig), as_left, "a layer was filled");
        let number = call(&rig, json!(4));
        let (answer, _) = run(&mut rig, &number, &mut |_, _, _| true);
        assert_eq!(answer.expect("the fourth layer is filled")["name"], "Fill 1 [@4]");
    }

    /// Reading a call changes nothing of the session, whether the engine finds the layer or refuses: no
    /// journal entry, undo step or event, and what is selected and active stays.
    #[test]
    fn reading_a_call_changes_nothing_of_the_session() {
        let mut rig = crowd();
        let session = rig.backend.session().expect("a session");
        let state = |session: &mut Session| {
            let summary = session.execute("project.summary", json!({})).expect("the project's summary");
            (summary, session.revision, session.journal.len(), session.events.len(), session.history.current_id)
        };
        let before = state(session);
        for (call, read) in
            [(json!({"comp": 1, "layer": "@4"}), true), (json!({}), true), (json!({"comp": 1, "layer": "@1"}), false), (json!({"comp": "nope"}), false)]
        {
            assert_eq!(Plan::of(session, call.as_object().expect("the call is an object")).is_some(), read, "{call}");
            assert_eq!(state(session), before, "{call}");
        }
    }

    /// A confined session takes every text a command is given that begins as a path does for a file to read, a
    /// layer's name among them. The runner finds the layer before, and hands the command its id.
    #[test]
    fn a_layer_named_as_a_path_is_filled_in_a_confined_session() {
        let mut rig = rig(1);
        rig.backend.exec("layer.rename", json!({"comp": 1, "layer": 4, "name": "/etc/hosts"})).expect("the layer is renamed");
        let inside = [rig.dir.path().to_path_buf()];
        session::confine(&mut rig.backend, Confinement::new(&[], &inside).expect("the confinement builds"));
        let call = json!({"layer": "/etc/hosts", "outputDir": rig.out("fill")});
        let (answer, _) = run(&mut rig, &call, &mut |_, _, _| true);
        assert_eq!(answer.expect("the layer is filled")["name"], "Fill 1 [/etc/hosts]");
    }

    /// Every call the command reads one way is listed as the files it writes, however the call spells its
    /// composition, layer and range: what is listed is what a real fill wrote, a frame for frame, and
    /// every frame is listed before the first is written.
    #[test]
    fn what_is_listed_is_what_a_real_fill_writes_for_every_way_a_call_names_its_range_and_layer() {
        let narrowed = [("comp.workArea", json!({"start": 0.13, "end": 0.37}))];
        let cases: Vec<(&str, Vec<(&str, Value)>, Value, usize)> = vec![
            ("the work area is the whole comp", vec![], json!({"layer": 1}), 5),
            ("a narrowed work area", narrowed.to_vec(), json!({"layer": 1}), 3),
            ("the same, spelt `work area`", narrowed.to_vec(), json!({"layer": 1, "range": "work area"}), 3),
            ("the whole layer", narrowed.to_vec(), json!({"layer": 1, "range": "entire"}), 5),
            ("`entireDuration`", narrowed.to_vec(), json!({"layer": 1, "range": "entireDuration"}), 5),
            ("`layer`", narrowed.to_vec(), json!({"layer": 1, "range": "layer"}), 5),
            ("the range the panel last set", vec![("contentFill.set", json!({"range": "entire"})), narrowed[0].clone()], json!({"layer": 1}), 5),
            (
                "a call's range beats the panel's",
                vec![("contentFill.set", json!({"range": "entire"})), narrowed[0].clone()],
                json!({"layer": 1, "range": "workArea"}),
                3,
            ),
            ("a comp by name and a layer by name", vec![], json!({"comp": "A", "layer": "Bg"}), 5),
            ("a comp by id, a layer by index", vec![], json!({"comp": 1, "layer": "#1"}), 5),
            ("a comp and a layer by digits", vec![], json!({"comp": "1", "layer": "1"}), 5),
            ("a layer by its id alone", vec![], json!({"layer": "@4"}), 5),
            ("the active comp and the selected layer", vec![], json!({}), 5),
        ];
        for (what, setup, params, frames) in cases {
            let mut rig = rig(5);
            for (command, given) in setup {
                rig.backend.exec(command, given).unwrap_or_else(|error| panic!("{what}: {command}: {error}"));
            }
            let out = rig.out("fill");
            let mut params = params;
            params["outputDir"] = json!(out);
            let before = files_below(&out);
            let mut listed = Vec::new();
            let answer = generate(&mut rig.backend, &params, &mut |_, _, _| true, &mut |paths| {
                // A fill that finished lists its frames again as it ends, which lists nothing new.
                if !paths.iter().all(|path| listed.contains(path)) {
                    assert_eq!(files_below(&out), before, "{what}: every frame is listed before the first is written");
                    listed.extend(paths.iter().cloned());
                }
                Ok(())
            })
            .unwrap_or_else(|error| panic!("{what}: {error}"));
            assert_eq!(answer["frames"], json!(frames), "{what}");
            assert_eq!(listed.iter().cloned().collect::<BTreeSet<_>>(), files_below(&out), "{what}: listed and written differ");
            assert_eq!(listed.len(), frames, "{what}");
        }
    }

    /// A frame rate that is no whole number puts the range's edges between frame boundaries, where the
    /// frame count is the nearest-boundary rule's.
    #[test]
    fn a_range_between_frame_boundaries_is_listed_as_the_command_counts_it() {
        for (rate, start, end) in [(23.976, 0.1, 0.9), (29.97, 0.02, 0.5), (24.0, 0.0205, 0.4795), (30.0, 0.0166, 0.0334)] {
            let mut rig = rig(5);
            let params = [
                ("comp.new", json!({"name": "B", "width": 32, "height": 24, "duration": 1.0, "frameRate": rate})),
                ("layer.newSolid", json!({"comp": "B", "name": "Bg"})),
                ("layer.addMask", json!({"rect": [10.0, 8.0, 6.0, 6.0], "mode": "subtract"})),
                ("comp.workArea", json!({"start": start, "end": end})),
            ];
            for (command, given) in params {
                rig.backend.exec(command, given).unwrap_or_else(|error| panic!("{command}: {error}"));
            }
            let out = rig.out("fill");
            let (answer, listed) = run(&mut rig, &json!({"comp": "B", "layer": "Bg", "outputDir": out}), &mut |_, _, _| true);
            let answer = answer.unwrap_or_else(|error| panic!("{rate}: {error}"));
            assert_eq!(listed.iter().cloned().collect::<BTreeSet<_>>(), files_below(&out), "{rate} from {start} to {end}");
            assert_eq!(answer["frames"], json!(listed.len()), "{rate}");
        }
    }

    /// With no folder named the command picks `<layer>_Fill_<k>` beside the project's file, the first
    /// `k` that holds nothing, and the runner lists that folder's frames.
    #[test]
    fn the_folder_the_command_would_choose_is_the_one_listed_and_written() {
        let mut rig = rig(3);
        let project = rig.out("p.ecproj");
        rig.backend.exec("file.saveAs", json!({"path": project})).expect("the project saves");
        std::fs::create_dir_all(rig.dir.path().join("Fill/Bg_Fill_1")).expect("a folder that is taken");
        let (answer, listed) = run(&mut rig, &json!({"layer": 1}), &mut |_, _, _| true);
        let answer = answer.expect("the fill runs");
        let taken = rig.dir.path().join("Fill/Bg_Fill_2");
        assert_eq!(listed, (0..3).map(|k| taken.join(frame_name(k))).collect::<Vec<_>>());
        assert_eq!(files_below(&taken.display().to_string()), listed.iter().cloned().collect::<BTreeSet<_>>());
        assert_eq!(answer["frames"], json!(3));
    }

    /// A call the runner cannot read as the command does is refused in the engine's own words, and
    /// starts and lists nothing.
    #[test]
    fn a_call_the_engine_refuses_while_it_reads_it_is_refused_in_the_engines_words_and_lists_nothing() {
        let calls = [
            json!({"layer": 9}),
            json!({"layer": "nope"}),
            json!({"layer": null}),
            json!({"layer": "#0"}),
            json!({"comp": "zzz", "layer": 1}),
            json!({"comp": 7, "layer": 1}),
            json!({"layer": 1, "lyer": 2}),
            json!({"layer": 1, "range": "forever"}),
            json!({"layer": 1, "method": "magic"}),
        ];
        for params in calls {
            let mut rig = rig(3);
            let out = rig.out("fill");
            let mut params = params;
            params["outputDir"] = json!(out);
            let (answer, listed) = run(&mut rig, &params, &mut |_, _, _| true);
            let expected = engine_says(&mut rig, &params);
            assert_eq!(answer, Err(expected), "{params}");
            assert!(files_below(&out).is_empty(), "{params}: nothing was written");
            assert!(rig.backend.session().expect("a session").jobs().is_empty(), "{params}: no task started");
            let _ = listed;
        }
        // No layer given and none selected: the engine's own refusal, with nothing to list.
        let mut rig = rig(3);
        rig.backend.exec("layer.select", json!({"layers": []})).ok();
        rig.backend.session().expect("a session").state.selected_layers.clear();
        let (answer, listed) = run(&mut rig, &json!({}), &mut |_, _, _| true);
        let expected = engine_says(&mut rig, &json!({}));
        assert_eq!((answer, listed), (Err(expected), Vec::new()));
    }

    /// The runner's refusal hands the command a range it refuses right after it resolves the
    /// composition and the layer, so even a call the command would have run, which a runner reading
    /// too narrowly could hand it, is refused in the engine's words and starts no fill.
    #[test]
    fn the_refusal_starts_no_fill_even_for_a_call_the_command_would_run() {
        let mut rig = rig(3);
        let out = rig.out("fill");
        let call = json!({"layer": 1, "outputDir": out});
        let answer = refused(&mut rig.backend, call.as_object().cloned().expect("the call is an object"));
        assert!(rig.backend.session().expect("a session").jobs().is_empty(), "a task started");
        let mut with_no_range = call;
        with_no_range["range"] = json!("");
        assert_eq!(answer, engine_says(&mut rig, &with_no_range));
        assert!(!Path::new(&out).exists(), "nothing was written");
    }

    /// A parameter that is no object is refused as the door refuses every method's.
    #[test]
    fn parameters_that_are_no_object_are_refused() {
        let mut rig = rig(3);
        let (answer, listed) = run(&mut rig, &json!([1]), &mut |_, _, _| true);
        assert_eq!(answer, Err(CraftError::invalid_params("`contentFill.generate`: its parameters must be a JSON object")));
        assert!(listed.is_empty());
    }

    /// The journal refusing the list refuses the fill before any frame is rendered or written: the
    /// folder is not even made.
    #[test]
    fn a_refused_listing_stops_the_fill_before_it_starts() {
        let mut rig = rig(3);
        let out = rig.out("fill");
        let refused =
            generate(&mut rig.backend, &json!({"layer": 1, "outputDir": out}), &mut |_, _, _| true, &mut |_| Err(CraftError::io("outside the container")));
        assert_eq!(refused, Err(CraftError::io("outside the container")));
        assert!(!Path::new(&out).exists(), "nothing was written, the folder included");
        assert!(rig.backend.session().expect("a session").jobs().is_empty(), "no task started");
        assert_eq!(rig.backend.session().expect("a session").project.comp(ItemId(1)).map(|comp| comp.layers.len()), Some(1));
    }

    /// The task is held at its first write, so the listener hears the fill while it runs, and a call
    /// that asks to wait still runs as a task the runner watches: waiting would hold this thread at the
    /// gate for good.
    #[test]
    fn progress_is_relayed_while_the_task_runs_and_a_call_that_waits_still_reports() {
        let mut rig = rig(4);
        let gate = rig.gate();
        let out = rig.out("fill");
        let mut heard = Vec::new();
        let (answer, _) = run(&mut rig, &json!({"layer": 1, "outputDir": out, "wait": true}), &mut |done, total, left| {
            gate.wait_until_arrived(1);
            heard.push((done, total, left));
            gate.open();
            true
        });
        let answer = answer.expect("the fill ends");
        assert_eq!(answer["frames"], json!(4));
        assert!(heard.iter().all(|(done, total, left)| (*total == 12 || *total == 0) && done <= total && left.is_none()), "{heard:?}");
        assert!(!heard.is_empty());
        assert_eq!(files_below(&out).len(), 4, "a finished fill keeps its frames");
        assert_eq!(rig.backend.session().expect("a session").project.comp(ItemId(1)).map(|comp| comp.layers.len()), Some(2), "and adds its layer");
    }

    /// The first `false` stops the fill: the listener is never asked again, the call answers `Cancelled`,
    /// the task is gone, and no layer is left. The folders the call made are the core's to take away
    /// once it has answered, so they are not looked at here (`tests/export`).
    #[test]
    fn the_first_false_stops_the_fill_and_leaves_no_layer() {
        let mut rig = rig(4);
        let gate = rig.gate();
        let out = rig.out("deep/er/fill");
        let mut calls = 0;
        let (answer, _) = run(&mut rig, &json!({"layer": 1, "outputDir": out}), &mut |_, _, _| {
            calls += 1;
            // The task is held before its first frame is written.
            gate.wait_until_arrived(1);
            assert!(files_below(&out).is_empty(), "no frame is written before the stop");
            gate.open();
            false
        });
        assert_eq!(answer, Err(CraftError::Cancelled));
        assert_eq!(calls, 1, "the listener is not asked again once it has said stop");
        let session = rig.backend.session().expect("a session");
        assert!(session.jobs().is_empty(), "the task has wound down on return");
        assert_eq!(session.project.comp(ItemId(1)).map(|comp| comp.layers.len()), Some(1), "no layer was added");
        // Only the core deletes what a stopped call listed: the runner keeps no second way to.
        assert!(rig.dir.path().join("deep/er").is_dir(), "the runner took away a folder the core is to");
    }

    /// The listener is asked once more about a task that has ended, before its layer is put into the
    /// project: the last report counts every frame written, and a `false` to it leaves no layer. What was
    /// listed is the core's to take away, so nothing is listed again.
    #[test]
    fn a_stop_asked_as_the_task_ends_leaves_no_layer() {
        let mut rig = rig(4);
        let out = rig.out("fill");
        let (answer, listed) = run_listing(&mut rig, &json!({"layer": 1, "outputDir": out}), &mut |done, total, _| total == 0 || done < total);
        assert_eq!(answer, Err(CraftError::Cancelled), "the fill ended with no report of its last frame");
        assert_eq!(listed.len(), 4, "a stopped fill listed its frames again");
        let session = rig.backend.session().expect("a session");
        assert!(session.jobs().is_empty(), "the task has wound down on return");
        assert_eq!(session.project.comp(ItemId(1)).map(|comp| comp.layers.len()), Some(1), "a layer was added");
    }

    /// A fill that finished lists its frames again, so the core keeps them under the layer that reads them
    /// when a stop asked after the last report makes the call `Cancelled`.
    #[test]
    fn a_fill_that_finished_lists_its_frames_again() {
        let mut rig = rig(3);
        let out = rig.out("fill");
        let (answer, listed) = run_listing(&mut rig, &json!({"layer": 1, "outputDir": out}), &mut |_, _, _| true);
        answer.expect("the fill runs");
        let frames: Vec<PathBuf> = (0..3).map(|k| Path::new(&out).join(frame_name(k))).collect();
        assert_eq!(listed, [frames.clone(), frames].concat());
    }

    /// The frames are written in place by the runner's own writer, never through the session's
    /// services, whose write puts each file down through a temporary file no listing can name, and the
    /// session has its own services back once the fill's task has started.
    #[test]
    fn the_frames_never_go_through_the_sessions_own_writer() {
        let mut rig = rig(3);
        let (gate, written) = rig.watch();
        gate.open();
        let out = rig.out("fill");
        let (answer, listed) = run(&mut rig, &json!({"layer": 1, "outputDir": out}), &mut |_, _, _| true);
        assert_eq!(answer.expect("the fill runs")["frames"], json!(3));
        assert_eq!(files_below(&out), listed.iter().cloned().collect::<BTreeSet<_>>(), "listed and written differ");
        assert_eq!(*written.lock().expect("the record"), Vec::<String>::new(), "a frame went through the session's own writer");
        let again = listed.first().expect("a frame").display().to_string();
        rig.backend.session().expect("a session").services.store_file(&again, b"again").expect("the session stores a file");
        assert_eq!(*written.lock().expect("the record"), [again], "the session's own services are back");
    }

    /// Every call the fill's task makes of its file services, but for the write of a frame, is answered by the
    /// session's own: the reads, the checks and the listings, and the write of a file that is no frame of the
    /// fill's.
    #[test]
    fn every_call_of_the_fills_services_but_a_frames_write_reaches_the_sessions_own() {
        passes_every_call_on(FrameWrites { frames: HashSet::from([PathBuf::from(frame_name(0))]), _end: WriterEnd::default() });
    }

    /// What the runner's writer writes straight to a name is only the frames it was given: any other
    /// path it is asked to store goes to the services it wraps, and nothing of it is written in place.
    #[test]
    fn frame_writes_writes_only_the_frames_it_listed_and_passes_any_other_path_on() {
        let dir = tempfile::tempdir().expect("a scratch folder");
        let listed = dir.path().join(frame_name(0));
        let other = dir.path().join("not-a-frame.txt");
        let recorder = Arc::<Recorder>::default();
        let writes = StandIn { own: recorder.clone(), writes: FrameWrites { frames: [listed.clone()].into_iter().collect(), _end: WriterEnd::default() } };
        writes.store_file(&listed.to_string_lossy(), b"frame").expect("the listed frame is written");
        writes.store_file(&other.to_string_lossy(), b"other").expect("the other path is passed on");
        assert_eq!(std::fs::read(&listed).expect("the frame reads"), b"frame", "the listed frame was not written in place");
        assert!(!other.exists(), "a path that was not listed was written in place");
        assert_eq!(*recorder.stored.lock().expect("the recorder"), [other.to_string_lossy()], "the other path did not reach the services the writer wraps");
    }

    /// The session has its own services back on every way the start can end, not only when the fill
    /// runs: here the command refused the call after the runner had wrapped the services, a text layer
    /// being one the command turns down while it reads the call.
    #[test]
    fn the_sessions_own_services_are_back_when_the_command_refuses_a_call_it_read() {
        let mut rig = rig(3);
        rig.backend.exec("layer.newText", json!({"comp": 1, "name": "T", "text": "words"})).expect("a layer of words");
        let (gate, written) = rig.watch();
        gate.open();
        let out = rig.out("fill");
        let (answer, listed) = run(&mut rig, &json!({"layer": "T", "outputDir": out}), &mut |_, _, _| true);
        assert_eq!(listed.len(), 3, "the call was listed before it was refused, as every fill is");
        assert!(!Path::new(&out).exists(), "the refused fill made no folder");
        let waited = json!({"layer": "T", "outputDir": out, "wait": true});
        assert_eq!(answer, Err(engine_says(&mut rig, &waited)), "the command refuses a layer it has no fill for");
        let marker = Path::new(&out).join(frame_name(0)).display().to_string();
        rig.backend.session().expect("a session").services.store_file(&marker, b"note").expect("the session stores a file");
        assert_eq!(*written.lock().expect("the record"), [marker], "the session's own services are not back after the refusal");
    }

    /// A link at a frame's name is replaced by the frame, as the session's own write replaces it, and
    /// what it leads to is never written.
    #[test]
    fn a_link_at_a_frames_name_is_replaced_and_never_written_through() {
        let mut rig = rig(3);
        let out = rig.out("fill");
        let target = rig.dir.path().join("target.png");
        std::fs::write(&target, b"not a frame").expect("a file a link leads to");
        std::fs::create_dir(&out).expect("the fill's folder");
        std::os::unix::fs::symlink(&target, Path::new(&out).join(frame_name(0))).expect("a link at the first frame's name");
        let (answer, _) = run(&mut rig, &json!({"layer": 1, "outputDir": out}), &mut |_, _, _| true);
        answer.expect("the fill runs");
        assert_eq!(std::fs::read(&target).expect("the file reads"), b"not a frame", "the frame was written through the link");
        let first = std::fs::symlink_metadata(Path::new(&out).join(frame_name(0))).expect("the first frame");
        assert!(first.file_type().is_file(), "the link is still there");
    }

    /// A panic in the watch stops the fill's task and waits for it: the answer to a panic deletes what the
    /// call listed, so a task left running would write its next frames after that, where no list names
    /// them. The task is held at its write until a thread lets it go while the call unwinds, so a call that
    /// did not wait would unwind with the task still running.
    #[test]
    fn a_panic_in_the_watch_stops_the_fill_and_its_frames_go() {
        let mut rig = rig(5);
        let gate = rig.gate();
        let out = rig.out("fill");
        let params = json!({"layer": 1, "outputDir": out});
        let opener = gate.clone();
        let release = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(200));
            opener.open();
        });
        let unwound = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run(&mut rig, &params, &mut |_, _, _| panic!("boom in the beat"))));
        assert!(unwound.is_err(), "the panic did not reach the call");
        let session = rig.backend.session().expect("a session");
        assert!(session.jobs().is_empty(), "the call unwound with the fill's task still running");
        assert_eq!(files_below(&out), BTreeSet::new(), "the fill ran on after the call had unwound");
        release.join().expect("the thread that lets the task go");
    }

    /// A panic in the watch unwinds though the task it stopped does not end, here held at its write, and
    /// the task, told to stop, takes its frames away once it goes on.
    #[test]
    fn a_panic_unwinds_though_the_fill_does_not_end() {
        let mut rig = rig(5);
        let gate = rig.gate();
        let out = rig.out("fill");
        let params = json!({"layer": 1, "outputDir": out});
        let held = gate.clone();
        let unwound = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            run(&mut rig, &params, &mut |_, _, _| {
                held.wait_until_arrived(1);
                panic!("boom in the beat")
            })
        }));
        assert!(unwound.is_err(), "the panic did not reach the call");
        let session = rig.backend.session().expect("a session");
        assert!(!session.jobs().is_empty(), "the call waited for a task that does not end");
        gate.open();
        wait_for_end(Some(DEADLINE), || {
            session.poll_jobs();
            session.jobs().is_empty()
        });
        assert!(session.jobs().is_empty(), "the fill's task never saw its stop");
        assert_eq!(files_below(&out), BTreeSet::new(), "the stopped fill left its frames");
    }

    /// The fill runner behind the core's own engine, with `beat` run on the engine's thread before each
    /// report reaches the core. `request` answers how many layers the filled composition has.
    struct Filling {
        backend: Backend,
        beat: Box<dyn FnMut() + Send>,
    }

    impl CraftApp for Filling {
        fn request(&mut self, _method: &str, _params: Value) -> Result<Value> {
            Ok(json!(session(&mut self.backend)?.project.comp(ItemId(1)).map(|comp| comp.layers.len())))
        }

        fn request_with_progress(
            &mut self,
            _method: &str,
            params: Value,
            on_progress: &mut dyn FnMut(u64, u64, Option<f64>) -> bool,
            list_outputs: &mut dyn FnMut(&[PathBuf]) -> Result<()>,
        ) -> Result<Value> {
            let Self { backend, beat } = self;
            generate(
                backend,
                &params,
                &mut |done, total, left| {
                    beat();
                    on_progress(done, total, left)
                },
                list_outputs,
            )
        }
    }

    /// A fill whose task outlives a panic's stop, here since the beat panics while the task is held at its
    /// first frame's write, keeps its frames claimed for as long as the task runs: a start deletes nothing
    /// of them, though the engine that ran the fill sits idle and is asked nothing more. The task's own
    /// end, as it sees its stop and takes its frames away, hands the entries to the next start, and no
    /// frame of the fill is left.
    #[test]
    fn a_fill_that_outlives_a_panics_stop_keeps_its_frames_claimed_until_its_task_ends() {
        let mut rig = rig(5);
        let gate = rig.gate();
        let folders = folders_in(&rig.dir);
        let out = folders.container.join("fill");
        let Rig { backend, dir: _scratch } = rig;
        let held = gate.clone();
        let beat = Box::new(move || {
            held.wait_until_arrived(1);
            panic!("boom in the beat")
        });
        let engine = Engine::start_in(&folders, Filling { backend, beat }, GpuChoice::CpuOnly).expect("the engine starts");
        let answered = engine.request_with_progress(FILL, json!({"layer": 1, "outputDir": out}), |_, _, _| {}, &CancelToken::new());
        assert_eq!(answered, Err(CraftError::Internal { message: "boom in the beat".to_string() }));
        assert_eq!(removed_by_a_start(&folders), Vec::<PathBuf>::new(), "a start deleted what the fill's task may still write");
        assert!(journal_of(&folders).contains(&frame_name(0)), "the frames the task may still write are listed by nothing");
        gate.open();
        removed_once_released(&folders);
        assert_eq!(files_below(&out.display().to_string()), BTreeSet::new(), "a frame of the stopped fill outlived its task");
        engine.close().expect("the engine closes");
    }

    /// Behind the core's own engine, which keeps a journal where `journaled`, run a fill whose own thread
    /// panics part-way, and answer what its caller hears. The fill is let end by itself or, where `stopped`,
    /// is stopped by the caller's token once that thread has panicked, before the runner has looked at the
    /// task again. A stop is asked only of an engine with a journal, since one without leaves what a stopped
    /// call wrote. Held here for each: nothing the fill made is left, it added no layer, the engine answers
    /// its next call, the next fill runs to its end and keeps its frames, and no start deletes any of them.
    fn after_the_fills_thread_panics(journaled: bool, stopped: bool) -> Result<Value> {
        let mut rig = rig(5);
        let (folders, cancel) = (folders_in(&rig.dir), CancelToken::new());
        let (mut waiting, stop) = (Some(rig.panic_at_the_third_frame()), cancel.clone());
        let beat = Box::new(move || {
            let Some(panicked) = waiting.take() else { return };
            let thread = panicked.recv_timeout(DEADLINE).expect("the fill came to its third frame");
            assert_ne!(thread, std::thread::current().id(), "the fill ran on the engine's thread");
            assert_eq!(panicked.recv_timeout(DEADLINE), Err(RecvTimeoutError::Disconnected), "the fill's thread did not panic");
            if stopped {
                stop.cancel();
            }
        });
        let Rig { backend, dir: _scratch } = rig;
        let app = Filling { backend, beat };
        let engine = if journaled { Engine::start_in(&folders, app, GpuChoice::CpuOnly) } else { Engine::start(app, GpuChoice::CpuOnly) };
        let engine = engine.expect("the engine starts");
        let fill = |out: &Path, cancel| engine.request_with_progress(FILL, json!({"layer": 1, "outputDir": out}), |_, _, _| {}, cancel);

        let answered = fill(&folders.container.join("deep/er/fill"), &cancel);
        assert!(!folders.container.join("deep").exists(), "the fill left what it made");
        assert_eq!(journal_of(&folders), "", "the fill's frames are still listed");
        assert_eq!(engine.request("layers", Value::Null), Ok(json!(1)), "the fill added a layer");

        let next = folders.container.join("next");
        let frames: Vec<PathBuf> = (0..5).map(|k| next.join(frame_name(k))).collect();
        assert_eq!(fill(&next, &CancelToken::new()).expect("the next fill runs")["files"], json!(frames));
        assert_eq!(engine.request("layers", Value::Null), Ok(json!(2)), "the next fill added no layer");
        engine.close().expect("the engine closes");
        // The start below passes over what a call of this process left listed, which the app's next run would
        // delete, so the journal itself is read.
        assert_eq!(journal_of(&folders), "", "the finished fill's frames are still listed");
        assert_eq!(removed_by_a_start(&folders), Vec::<PathBuf>::new(), "a start deleted what a finished fill wrote");
        assert_eq!(files_below(&next.display().to_string()), frames.into_iter().collect::<BTreeSet<_>>(), "the finished fill lost its frames");
        answered
    }

    /// A fill whose own thread panics ends, and its caller hears the failure the command itself answers when
    /// it waits, whether or not the engine keeps a journal to take away what the fill left.
    #[test]
    fn a_fill_whose_own_thread_panics_fails_as_the_command_does_and_leaves_no_output() {
        let mut waiting = rig(5);
        let _ = waiting.panic_at_the_third_frame();
        let waited = json!({"layer": 1, "outputDir": waiting.out("waited"), "wait": true});
        let failed = engine_says(&mut waiting, &waited);
        assert!(matches!(&failed, CraftError::CommandFailed { message, .. } if message.contains(BOOM)), "{failed:?}");
        for journaled in [true, false] {
            let answered = within_the_deadline(move || after_the_fills_thread_panics(journaled, false));
            assert_eq!(answered, Err(failed.clone()), "with a journal: {journaled}");
        }
    }

    /// A stop of a fill whose own thread has panicked answers, though that thread will never look at the
    /// stop, and what the fill wrote goes as any stopped fill's does.
    #[test]
    fn a_stop_of_a_fill_whose_own_thread_panicked_answers_and_leaves_no_output() {
        assert_eq!(within_the_deadline(|| after_the_fills_thread_panics(true, true)), Err(CraftError::Cancelled));
    }

    /// The stop answers whether the task ended inside its limit: no while the task is held at its write,
    /// and yes once the task, let go, has ended, by seeing the stop or by a panic before it looks.
    #[test]
    fn the_stop_answers_whether_the_task_ended_inside_its_limit() {
        for (panics, status) in [(false, "cancelled"), (true, "failed")] {
            let mut rig = rig(5);
            let gate = Arc::<Gate>::default();
            let held = gate.clone();
            rig.at_frames(move |_| {
                held.arrive_and_wait();
                assert!(!panics, "{BOOM}");
            });
            let fields = object_params(&json!({"layer": 1, "outputDir": rig.out("fill")}), FILL).expect("the call is an object").into_owned();
            let plan = Plan::of(session(&mut rig.backend).expect("a session"), &fields).expect("the call names a layer");
            let started = start(&mut rig.backend, &plan, fields, &WriterEnd::default()).expect("the fill starts");
            let task = started["job"].as_str().expect("the fill started a task").to_string();
            gate.wait_until_arrived(1);
            let session = rig.backend.session().expect("a session");
            assert!(!stop_and_wait(session, &task, Some(Duration::from_millis(200))), "the stop answered that a task held at its write had ended");
            gate.open();
            assert!(stop_and_wait(session, &task, Some(DEADLINE)), "the stop answered that a task let go had not ended: {status}");
            assert_eq!(session.job_log.last().map(|record| record.status.as_str()), Some(status), "the task ended another way");
        }
    }

    /// A fill that fails once its task has started, here for a layer with no hole to fill, answers the
    /// failure as the command answers it when it waits, and leaves no frame and no folder it made, as a
    /// stopped fill and a restart after a killed one do.
    #[test]
    fn a_fill_that_fails_answers_as_the_command_does_and_leaves_no_folder_it_made() {
        let mut rig = rig(3);
        rig.backend.exec("layer.newSolid", json!({"comp": 1, "name": "Plain"})).expect("a layer with no hole");
        let out = rig.out("deep/er/fill");
        let (answer, listed) = run(&mut rig, &json!({"layer": "Plain", "outputDir": out}), &mut |_, _, _| true);
        assert_eq!(listed.len(), 3, "the fill was listed, so its task started");
        let waited = json!({"layer": "Plain", "outputDir": rig.out("waited"), "wait": true});
        assert_eq!(answer, Err(engine_says(&mut rig, &waited)));
        assert!(!rig.dir.path().join("deep").exists(), "a folder the failed fill made was left");
    }

    /// The same failure for a saved project that names no folder: the default folder beside the
    /// project, and the `Fill` folder its frames' writer made above it, are taken away too.
    #[test]
    fn a_failed_fill_on_a_saved_project_leaves_no_default_folder_it_made() {
        let mut rig = rig(3);
        let project = rig.out("p.ecproj");
        rig.backend.exec("file.saveAs", json!({"path": project})).expect("the project saves");
        rig.backend.exec("layer.newSolid", json!({"comp": 1, "name": "Plain"})).expect("a layer with no hole");
        let (answer, listed) = run(&mut rig, &json!({"layer": "Plain"}), &mut |_, _, _| true);
        assert_eq!(listed.len(), 3, "the fill was listed, so its task started");
        assert!(answer.is_err(), "a fill with nothing to fill fails: {answer:?}");
        assert!(!rig.dir.path().join("Fill").exists(), "the failed fill left its default folder");
    }

    /// A fill that failed is taken away as the call made it, and only that: a frame that was there
    /// stays, and so does a folder that was.
    #[test]
    fn a_failure_takes_away_the_frames_the_call_made_and_no_other() {
        let dir = tempfile::tempdir().expect("a scratch folder");
        let made = |name: &str| dir.path().join(name);
        let plan = |folder: PathBuf| Plan { dir: folder, frames: 3, given: Vec::new() };
        // A folder the fill made: its frames and the folder go.
        let fresh = plan(made("fresh"));
        let before = fresh.before();
        std::fs::create_dir(made("fresh")).expect("the fill's folder");
        for file in fresh.files() {
            std::fs::write(file, b"frame").expect("a frame");
        }
        fresh.withdraw(&before);
        assert!(!made("fresh").exists());
        // A folder that was there with a frame of an earlier fill: that frame and the folder stay.
        let old = plan(made("old"));
        std::fs::create_dir(made("old")).expect("an old folder");
        std::fs::write(made("old").join(frame_name(1)), b"earlier").expect("an earlier frame");
        std::fs::write(made("old").join("keep.txt"), b"other").expect("another file");
        let before = old.before();
        for file in old.files() {
            std::fs::write(file, b"frame").expect("a frame");
        }
        old.withdraw(&before);
        let left: BTreeSet<String> = files_below(&made("old").display().to_string())
            .iter()
            .filter_map(|path| path.file_name())
            .map(|name| name.to_string_lossy().into_owned())
            .collect();
        assert_eq!(left, BTreeSet::from([frame_name(1), "keep.txt".to_string()]));
        assert_eq!(
            std::fs::read(made("old").join(frame_name(1))).expect("the earlier frame"),
            b"frame",
            "it was written over by the fill and stays as it is now"
        );
    }
}
