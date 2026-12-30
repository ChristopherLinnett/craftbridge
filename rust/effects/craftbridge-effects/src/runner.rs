//! The render runner (AD3): what the command line's `render` does with the render queue, written on
//! EffectCraft's public render-queue commands and `Session` calls, with the command line's loop
//! turned into the progress contract of the core's export call.
//!
//! Every command goes through the plugin's door ([`execute`]), so the confinement checks every output
//! path and the failures map onto their rows as for `exec`. What the command line reads from its
//! session itself — the queue's items, the render's progress and the stop — the runner reads through
//! the same `Session` calls, and it also waits on the render's thread, which no command does: only
//! once that thread has ended has a stopped exporter removed the files it opened.
//!
//! The runner is also the only caller that starts a render (a fill has its own runner, `fill.rs`): it
//! lists every file the render may write before it starts, which the door refuses every other call to
//! do, so a render the system kills leaves files the next start can delete.

use craftbridge_core::export::{Outlived, work_outlives_the_call};
use craftbridge_core::{CraftError, PROGRESS_INTERVAL, Result};
use effectcraft_automation::Backend;
use effectcraft_engine::commands::text_edit::active_editor_snapshot;
use effectcraft_engine::project::render_queue::{OutputFormat, RenderSettings, RenderStatus};
use effectcraft_engine::project::{GroupKind, ItemKind, Node, Project};
use effectcraft_engine::render::passes::block_on;
use effectcraft_engine::render_queue::{ExportJob, ExportResult, Exporter, LocalFuture};
use effectcraft_engine::{Session, effects};
use serde_json::Value;
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use crate::methods::{RENDER, execute, execute_listed, lacks_capability, object};
use crate::requests::{ALLOW_MISSING_EFFECTS, RenderRequest};
use crate::{outputs, own_folder};

/// The caller's progress listener: `(done, total, seconds left)`, answering `false` to stop.
pub(crate) type Progress<'a> = &'a mut dyn FnMut(u64, u64, Option<f64>) -> bool;

/// The core's lister of the files an export may write: each call adds to the export's list.
pub(crate) type ListOutputs<'a> = &'a mut dyn FnMut(&[PathBuf]) -> Result<()>;

/// How long a wait for a stopped job sleeps between its looks: a stopped job reports at its next frame,
/// which is soon, so this is short.
const WIND_DOWN: Duration = Duration::from_millis(2);

/// How long a panic's unwinding waits for the job it stopped. A job that never reaches its next look at
/// the stop would otherwise hold the engine's thread for ever, turning one caught panic into a hang of
/// every later call. Past this the panic unwinds with the job told to stop, and the core is told that
/// the job outlives the call, with a handle the job's writer holds until it ends ([`WriterEnd`]); what
/// the core does then is [`work_outlives_the_call`]'s to say. A job that does look removes its files
/// itself: the exporter the files it opened, the fill the frames it wrote.
const PANIC_WAIT: Duration = Duration::from_secs(if cfg!(test) { 2 } else { 10 });

/// How a render or a fill ended as the watch saw it.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Ended {
    /// The job ran to its end, finished or failed.
    Ran,
    /// The listener answered `false` and the job was stopped.
    Stopped,
}

/// The end of a job's writer, as the core hears of it. The job keeps one copy inside what it is started
/// with ([`started_with`]): the render inside its exporter, the fill inside its file services. It lets
/// go of that copy, on its own thread, only as it ends, and the runner keeps another. A stop that gives
/// up waiting for the job puts here the handle of the word that the job outlives the call
/// ([`work_outlives_the_call`]), which then drops with the last copy: as the writer ends, or with the
/// runner's own copy, within the call, should the writer have ended already.
#[derive(Clone, Default)]
pub(crate) struct WriterEnd(Arc<OnceLock<Outlived>>);

impl WriterEnd {
    /// Say that the job outlives the call, the word held until its writer ends. One word is enough: a
    /// second in the same call would share the first's claim.
    fn outlives_the_call(&self) {
        let _ = self.0.set(work_outlives_the_call());
    }
}

/// The session's exporter while a render starts, which the render's thread keeps for the whole run and
/// lets go of only once the run has ended (`crates/engine/src/render_queue.rs`, `Session::start_render_with`
/// and `run_work`): every call is the session's own exporter's, made in a folder of the call's own
/// ([`own_folder::export`]), and the writer's end rides along with it.
struct Rendering {
    exporter: Arc<dyn Exporter>,
    folders: own_folder::Folders,
    /// How many calls there have been, which names each one's folder.
    calls: AtomicUsize,
    /// Held for its drop alone, which is the render's end.
    _end: WriterEnd,
}

impl Exporter for Rendering {
    fn export_async<'a>(
        &'a self,
        job: &'a ExportJob<'a>,
        progress: &'a mut dyn FnMut(u64, u64) -> bool,
    ) -> LocalFuture<'a, std::result::Result<ExportResult, String>> {
        Box::pin(own_folder::export(&*self.exporter, &self.folders, self.calls.fetch_add(1, Ordering::Relaxed), job, progress))
    }

    fn export(&self, job: &ExportJob, progress: &mut dyn FnMut(u64, u64) -> bool) -> std::result::Result<ExportResult, String> {
        block_on(self.export_async(job, progress))
    }

    fn formats(&self) -> Vec<OutputFormat> {
        self.exporter.formats()
    }

    fn supports_skip_existing(&self, settings: &RenderSettings) -> bool {
        self.exporter.supports_skip_existing(settings)
    }
}

/// Start a job with `command`, with one of the session's parts (`part`) set to what `stand_in` makes of
/// the session's own while the job starts, and the session's own put back once it has: the job keeps
/// what it started with, and the stand-in, kept by the job alone, lasts as long as the job does.
pub(crate) fn started_with<T>(
    backend: &mut Backend,
    part: impl Fn(&mut Session) -> &mut T,
    stand_in: impl FnOnce(&T) -> T,
    command: &str,
    params: Value,
) -> Result<Value> {
    let slot = part(session(backend)?);
    let standing_in = stand_in(slot);
    let own = std::mem::replace(slot, standing_in);
    let started = execute_listed(backend, command, params);
    if let Some(session) = backend.session() {
        *part(session) = own;
    }
    started
}

/// Where an `export` call's render request sits: its parameters are the request.
pub(crate) fn export_request(params: &Value) -> Option<&Value> {
    Some(params)
}

/// `export`: what [`render`] answers of the request the parameters are. The answer is the command line's
/// own, which has no place for what the render left out.
pub(crate) fn export(backend: &mut Backend, params: &Value, on_progress: Progress<'_>, list_outputs: ListOutputs<'_>) -> Result<Value> {
    render(backend, params, on_progress, list_outputs).map(|rendered| rendered.answer)
}

/// A render that ran to its end.
pub(crate) struct Rendered {
    /// `{rendered: [{comp, output, seconds, timing, timingSummary}]}`.
    pub(crate) answer: Value,
    /// Each layer the render left an effect out of because nothing provides it, as `file.findMissing` names
    /// one, `{comp, layer, effect}`; none unless the request allowed it.
    pub(crate) left_out: Vec<Value>,
}

/// Export what `params` ask for, a request of its own or the project's own queue: [`start`] it, then
/// [`finish`] it. A request refused before its render starts leaves the session as it was ([`all_or_nothing`]).
/// A refused queue changed nothing but the status of the items the engine refused, which is its answer to an
/// app that shows its queue, so that stays.
pub(crate) fn render(backend: &mut Backend, params: &Value, on_progress: Progress<'_>, list_outputs: ListOutputs<'_>) -> Result<Rendered> {
    let request = RenderRequest::from_params(params)?;
    let started = if request.queue {
        start(backend, &request, on_progress, list_outputs)
    } else {
        all_or_nothing(backend, |backend| start(backend, &request, on_progress, list_outputs))
    }?;
    finish(backend, started, on_progress, list_outputs)
}

/// Run `work`, and put the session back as it stood before it should `work` fail, so a call refused part way
/// leaves the app nothing to find, undo or save. It is what EffectCraft's own rollback of a failed command
/// batch does (crates/engine/src/cmd/batch.rs), over the same parts of the session:
///
/// * the project and the undo history, together because the history finds every state, and every branch's
///   parent, by the identity of the project it holds (`history::key`): a history put back under another project
///   detaches the branch that grew from the state before the call. Each command recorded a step of its own,
///   which would crowd the user's edits out of a history kept short;
/// * the editor's state: the composition a command opened over the user's, the selection and the time. A text
///   edit that was open is a new one to an input method, as after any replaced project, which is told from the
///   editor `work` left ([`active_editor_snapshot`]);
/// * the saved project, which the engine's first command after a plug-in registers replaces with one whose
///   effects it brought up to date, a command that fails included: a saved project would read as edited. No
///   `work` saves, so the one before it is always the one on disk;
/// * the marks a replaced project needs: its plug-in effects are brought up to date by the next command again,
///   and `Session::bump` clears the mark of unsaved edits where the project is the saved one.
///
/// The session's journal goes back too, which the engine writes repro scripts from and which a batch's steps never
/// enter: a script that ran the commands of `work` again would not make the project the session holds. It goes back
/// whole, not cut to the length it had, since the engine drops its oldest commands as it grows past 10,000. The
/// events need nothing, since the backend drains them after every command. Files are not the session's: `work`
/// answers for those it wrote.
pub(crate) fn all_or_nothing<T>(backend: &mut Backend, work: impl FnOnce(&mut Backend) -> Result<T>) -> Result<T> {
    let before = session(backend)?;
    let (project, history, state) = (before.project.clone(), before.history.clone(), before.state.clone());
    let (saved, journal) = (before.saved_project.clone(), before.journal.clone());
    let done = work(backend);
    if done.is_err()
        && let Some(session) = backend.session()
    {
        let edited = active_editor_snapshot(session);
        session.project = project;
        session.history = history;
        session.state = state;
        session.saved_project = saved;
        session.journal = journal;
        session.sanitize_after_replacement(edited.as_ref());
        session.plugins_seen = usize::MAX;
        session.bump();
    }
    done
}

/// A render the engine has taken, which [`finish`] sees to its end.
pub(crate) struct Started {
    /// The items it renders: the request's own, or every one ticked in the project's queue.
    attempted: Vec<u64>,
    /// Whether it renders the project's own queue.
    queue: bool,
    left_out: Vec<Value>,
    end: WriterEnd,
}

/// Queue the request (or take the project's own queue), refuse it where the render would leave an effect
/// out that the request does not allow missing, ask for the export's own folders, list every file the render may
/// write with `list_outputs`, and start it in the background. Any of these may refuse, with the queue already
/// changed: the caller runs this through [`all_or_nothing`].
pub(crate) fn start(backend: &mut Backend, request: &RenderRequest, on_progress: Progress<'_>, list_outputs: ListOutputs<'_>) -> Result<Started> {
    // A request is added to the queue first, since only the engine names the files an item writes, and
    // it is then the only item listed and rendered.
    let added = match request.to_queue_params()? {
        Some(queued) => Some(added_item(&execute(backend, None, "renderQueue.add", queued, None)?)?),
        None => None,
    };
    unqueue_all_but(backend, added)?;
    // Looked at before anything is listed or written.
    let left_out = missing_effects(session(backend)?, request.allow_missing_effects)?;
    let attempted: Vec<u64> = match added {
        Some(item) => vec![item],
        None => session(backend)?.project.render_queue.iter().filter(|item| item.is_queued()).map(|item| item.id).collect(),
    };
    // The one of the app's working folders that the session names.
    let working = session(backend)?.models_dir.clone();
    // The file names are known only now: the render writes `card_00000.png` on for a PNG sequence asked
    // for at `card.png`. A refusal of the folders or of the listing stops the export before any file is
    // written.
    //
    // Going through a sequence of thousands of files is the export's longest step before its first
    // frame, and the render's own watch reports only once it is over, so each time through keeps the
    // beat itself: each chunk is reported before it is dealt with, the first before anything looks at a
    // single file, and a listener that answers `false` stops the export there, where nothing is written.
    // Nothing is done yet and no frame has been timed, so each of those reports says so and carries no
    // estimate.
    let mut each_chunk = |deal_with: ListOutputs<'_>| {
        outputs::list_queued(session(backend)?, &attempted, &mut |paths| if on_progress(0, 0, None) { deal_with(paths) } else { Err(CraftError::Cancelled) })
    };
    // The folders come before the listing, so the journal says of each file as it lists it that the export
    // writes nothing in its place: what another writer puts there is not the export's then, even after a
    // kill. They are asked for with one output of each folder, and each that is a link, which may lead to
    // another, so that a sequence is never collected.
    let (mut seen, mut asked) = (HashSet::new(), Vec::new());
    each_chunk(&mut |paths| {
        asked.extend(paths.iter().filter(|path| path.is_symlink() || path.parent().is_some_and(|folder| seen.insert(folder.to_path_buf()))).cloned());
        Ok(())
    })?;
    let folders = own_folder::Folders::asked(&asked, working.as_deref())?;
    each_chunk(list_outputs)?;
    let end = WriterEnd::default();
    let writing = |own: &Option<Arc<dyn Exporter>>| {
        own.clone().map(|exporter| Arc::new(Rendering { exporter, folders, calls: AtomicUsize::new(0), _end: end.clone() }) as Arc<dyn Exporter>)
    };
    let how = object([("wait", Value::Bool(false)), ("allowMissing", Value::Bool(request.allow_missing))]);
    if let Err(refused) = started_with(backend, |session| &mut session.exporter, writing, RENDER, how) {
        // The engine refuses a render whose every item is refused with a sentence about an empty
        // queue; the reason each item got is the one that says why.
        return Err(match report(session(backend)?, &attempted) {
            Err(reason @ CraftError::Unsupported { .. }) => reason,
            _ => refused,
        });
    }
    Ok(Started { attempted, queue: request.queue, left_out, end })
}

/// Report the progress of a `started` render every [`PROGRESS_INTERVAL`] and answer what it rendered, or
/// stop it as soon as `on_progress` answers `false`. A queue lists again the files of the items it finished
/// however it ends, so the core keeps them when the call does not succeed.
///
/// The progress is the current item's frames, as the command line's progress lines give it: a
/// request renders one item, and a queue's items each count their own frames.
pub(crate) fn finish(backend: &mut Backend, started: Started, on_progress: Progress<'_>, list_outputs: ListOutputs<'_>) -> Result<Rendered> {
    let Started { attempted, queue, left_out, end } = started;
    let ended = watching(session(backend)?, stop_and_wait, end, |session| watch(session, on_progress));
    let session = session(backend)?;
    session.poll_render();
    let answer = if ended == Ended::Stopped { Err(CraftError::Cancelled) } else { report(session, &attempted) };
    // A single export has no finished part to keep: a stop that lands as its one item finishes, which
    // the engine then reports `Done`, leaves nothing like any other stop.
    if queue {
        // A queue renders on past a failed item and stops at a cancel, and its status says which items
        // finished and where, so their files stay: the files of a success too, since a stop asked after
        // the last report is read only as this returns. Should this listing be refused they are deleted
        // with the rest, and the caller still hears the render's own end, which is what it needs.
        let _ = outputs::list_finished(session, &attempted, list_outputs);
    }
    answer.map(|answer| Rendered { answer, left_out })
}

/// Take every item of the project's queue but the one the request `added` off it, as the command line's
/// `render` takes them off, since that item is the only one the render may write. The engine looks for
/// missing effects through every item still queued, so an effect missing from one of the others would
/// otherwise refuse this one's export. A request that added nothing renders the queue as it stands.
fn unqueue_all_but(backend: &mut Backend, added: Option<u64>) -> Result<()> {
    let Some(item) = added else { return Ok(()) };
    let others: Vec<u64> = session(backend)?.project.render_queue.iter().map(|other| other.id).filter(|other| *other != item).collect();
    for other in others {
        execute(backend, None, "renderQueue.setRender", object([("item", Value::from(other)), ("render", Value::Bool(false))]), None)?;
    }
    Ok(())
}

/// The effects the queued render would leave out because nothing provides them, refused unless `allowed`.
/// The engine leaves such an effect out without an error, so the look is the caller's to make before it
/// renders, as the command line makes it. The refusal is the command line's up to the end of the list;
/// after it the command line names a variable of its environment and a flag, and this the request's field.
fn missing_effects(session: &Session, allowed: bool) -> Result<Vec<Value>> {
    let missing = session.queued_missing_effects();
    if missing.is_empty() {
        return Ok(Vec::new());
    }
    if allowed {
        return Ok(layers_left_without(Arc::clone(&session.project)));
    }
    let words = format!(
        "the queued render would run effects that are not installed, so it would leave them out: {}. Effects that an After Effects import could not convert are listed here too. Set `{ALLOW_MISSING_EFFECTS}` to render without them",
        missing.join(", ")
    );
    Err(CraftError::command_failed(RENDER, words, None))
}

/// The layers whose effects the queue of `project` leaves out. The engine answers the effects alone, and a
/// layer with one of them may lose nothing: its effect may be off, or the layer never drawn. So it is asked
/// once more, of a copy of the project where each effect nothing provides is known by the layer it is on, and
/// its own rule of what a render runs says which layers those are.
fn layers_left_without(mut project: Arc<Project>) -> Vec<Value> {
    let mut layers = Vec::new();
    for (comp, item) in &mut Arc::make_mut(&mut project).items {
        let ItemKind::Comp(shown) = &mut item.kind else { continue };
        for layer in &mut Arc::make_mut(shown).layers {
            for node in layer.props.sub_mut("effects").into_iter().flat_map(|effects| &mut effects.children) {
                if let Node::Group(group) = node
                    && let GroupKind::Effect { effect } = &mut group.kind
                    && effects::find(effect).is_none()
                {
                    let known = format!("craftbridge.left-out.{}", layers.len());
                    let id = std::mem::replace(effect, known.clone());
                    layers.push((known, object([("comp", Value::from(comp.0)), ("layer", Value::from(layer.id.0)), ("effect", Value::from(id))])));
                }
            }
        }
    }
    let mut asked = Session::new();
    asked.project = project;
    let left_out = asked.queued_missing_effects();
    layers.into_iter().filter(|(known, _)| left_out.contains(known)).map(|(_, layer)| layer).collect()
}

/// The id of the item `renderQueue.add` answered it added.
fn added_item(answer: &Value) -> Result<u64> {
    answer.get("item").and_then(Value::as_u64).ok_or_else(|| CraftError::internal(format!("`renderQueue.add` answered no item: {answer}")))
}

/// Run `watch` over a job running on `session`, and `stop` it should `watch` panic, waiting for it to end
/// for at most [`PANIC_WAIT`]. The answer to a panic deletes what the export listed, so a job left
/// running would write its next files after that, where no list names them: `stop` answers whether the
/// job ended, and a job that did not, or whose stop panicked too, is said to outlive the call, the word
/// held by the job's `end` until its writer ends.
pub(crate) fn watching<T>(
    session: &mut Session,
    stop: impl FnMut(&mut Session, Option<Duration>) -> bool,
    end: WriterEnd,
    watch: impl FnOnce(&mut Session) -> T,
) -> T {
    struct StopOnPanic<'s, F: FnMut(&mut Session, Option<Duration>) -> bool> {
        session: &'s mut Session,
        stop: F,
        end: WriterEnd,
    }
    impl<F: FnMut(&mut Session, Option<Duration>) -> bool> Drop for StopOnPanic<'_, F> {
        fn drop(&mut self) {
            if std::thread::panicking() {
                // A stop that panics as well while this one unwinds would abort the process, so it is caught
                // here and what it panicked with is leaked rather than dropped, since that is app code too.
                // It may have left the job running, so it counts as a stop that gave up waiting.
                let ended = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| (self.stop)(self.session, Some(PANIC_WAIT)))).unwrap_or_else(|again| {
                    std::mem::forget(again);
                    false
                });
                if !ended {
                    self.end.outlives_the_call();
                }
            }
        }
    }
    let guard = StopOnPanic { session, stop, end };
    watch(&mut *guard.session)
}

/// Look until `ended` answers yes, for at most `limit` when there is one, and answer whether it did.
pub(crate) fn wait_for_end(limit: Option<Duration>, mut ended: impl FnMut() -> bool) -> bool {
    let started = Instant::now();
    while !ended() {
        if limit.is_some_and(|limit| started.elapsed() >= limit) {
            return false;
        }
        std::thread::sleep(WIND_DOWN);
    }
    true
}

/// Stop the render and wait for its thread to end, for at most `limit` when there is one, and answer
/// whether it ended: the exporter removes the files it opened only when it sees the stop, and holds
/// them open until then.
fn stop_and_wait(session: &mut Session, limit: Option<Duration>) -> bool {
    session.stop_render();
    let Some(job) = session.render_job.as_mut() else { return true };
    if limit.is_some() && !wait_for_end(limit, || job.is_finished()) {
        return false;
    }
    job.wait();
    true
}

/// The in-process session behind the backend, which the plugin always builds headless.
pub(crate) fn session(backend: &mut Backend) -> Result<&mut Session> {
    backend.session().ok_or_else(|| CraftError::internal("the runners need the in-process session, and this backend has none"))
}

/// Poll the running render at each beat and hand its progress to the listener, until the job ends or
/// the listener answers `false`. A stop waits for the render's thread to wind down: the exporter
/// removes the files it opened only when it sees the stop, so returning earlier would hand back a
/// session whose output still exists and whose render a later export would find running.
fn watch(session: &mut Session, on_progress: Progress<'_>) -> Ended {
    loop {
        session.poll_render();
        let Some(state) = session.render_progress().filter(|_| session.is_rendering()) else { return Ended::Ran };
        if !on_progress(state.done, state.total, state.remaining) {
            stop_and_wait(session, None);
            return Ended::Stopped;
        }
        std::thread::sleep(PROGRESS_INTERVAL);
    }
}

/// The rendered items in the command line's shape, or its failure: every attempted item that did not
/// finish, `name: reason` joined as the command line joins them.
fn report(session: &Session, attempted: &[u64]) -> Result<Value> {
    let (mut rendered, mut failed, mut unavailable) = (Vec::new(), Vec::new(), true);
    for item in session.project.render_queue.iter().filter(|item| attempted.contains(&item.id)) {
        let name = session.project.item(item.comp).map_or_else(|| "?".to_string(), |comp| comp.name.clone());
        match &item.status {
            RenderStatus::Done => {
                let timing = serde_json::to_value(&item.last_timing)
                    .map_err(|error| CraftError::internal(format!("`{RENDER}`: the render's timing cannot be written: {error}")))?;
                rendered.push(object([
                    ("comp", Value::from(name)),
                    ("output", Value::from(item.last_output.clone())),
                    ("seconds", Value::from(item.render_time)),
                    ("timing", timing),
                    ("timingSummary", Value::from(item.last_timing.as_ref().map(|timing| timing.summary()))),
                ]));
            }
            RenderStatus::Failed(reason) => {
                // An export format the build lacks is `Unsupported`, as the same refusal is anywhere.
                unavailable &= lacks_capability(reason);
                failed.push(format!("{name}: {reason}"));
            }
            other => {
                unavailable = false;
                failed.push(format!("{name}: {}", other.label()));
            }
        }
    }
    match (failed.is_empty(), unavailable) {
        (true, _) => Ok(object([("rendered", Value::Array(rendered))])),
        (false, true) => Err(CraftError::unsupported(failed.join("; "))),
        (false, false) => Err(CraftError::command_failed(RENDER, failed.join("; "), None)),
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::collections::BTreeSet;
    use std::path::Path;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, AtomicU64};

    use craftbridge_core::folders::Folders;
    use craftbridge_core::{CancelToken, CraftApp, Engine, GpuChoice, JOURNAL_FILE};
    use effectcraft_engine::project::ItemId;
    use effectcraft_engine::render_queue::CANCELLED;
    use effectcraft_render::memory::Accountant;

    use crate::exporter::PooledExporter;
    use crate::exporter::tests::{Cache, HANGS_AFTER, ITEM, WITHIN, let_in, until};
    use crate::frame_need::tests::Clock;
    use crate::outputs::tests::{EARLIER, OWN_FOLDER, earlier_file, files_below, held_in};

    /// How long the fake exporter takes over a frame: the code under test is slowed, never the
    /// machine, so the runner's beats fall inside the export however fast the machine is.
    const FRAME: std::time::Duration = std::time::Duration::from_millis(30);

    /// An exporter that writes its output first, takes its time over each frame and removes the
    /// output when stopped, as the real one does, so the runner is tested on its own logic.
    struct Slow {
        frames: u64,
        written: Arc<AtomicBool>,
        started: Arc<AtomicU64>,
    }

    impl Exporter for Slow {
        fn formats(&self) -> Vec<OutputFormat> {
            vec![OutputFormat::PngSequence, OutputFormat::H264]
        }
        fn export(&self, job: &ExportJob, progress: &mut dyn FnMut(u64, u64) -> bool) -> std::result::Result<ExportResult, String> {
            self.started.fetch_add(1, Ordering::SeqCst);
            for file in outputs::rendered(job.project, job.item, job.path) {
                std::fs::write(file, b"partial").map_err(|error| error.to_string())?;
            }
            self.written.store(true, Ordering::SeqCst);
            for done in 0..self.frames {
                std::thread::sleep(FRAME);
                if !progress(done, self.frames) {
                    let _ = std::fs::remove_file(job.path);
                    return Err(CANCELLED.into());
                }
            }
            Ok(ExportResult { path: job.path.to_string(), frames: self.frames, ..Default::default() })
        }
    }

    /// A lister for the tests that are not about the listing.
    fn unlisted(_: &[PathBuf]) -> Result<()> {
        Ok(())
    }

    struct Rig {
        backend: Backend,
        written: Arc<AtomicBool>,
        started: Arc<AtomicU64>,
        dir: tempfile::TempDir,
    }

    fn rig(frames: u64) -> Rig {
        rig_on(frames, |slow| Arc::new(slow))
    }

    /// The rig, with the session exporting through what `exporter` makes of its slow exporter.
    fn rig_on(frames: u64, exporter: impl FnOnce(Slow) -> Arc<dyn Exporter>) -> Rig {
        let dir = tempfile::tempdir().expect("a scratch folder");
        let (written, started) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicU64::new(0)));
        let exporter = exporter(Slow { frames, written: written.clone(), started: started.clone() });
        let session = Session { exporter: Some(exporter), ..Default::default() };
        let mut backend = Backend::headless(session);
        for (command, params) in [
            ("comp.new", serde_json::json!({"name": "A", "width": 16, "height": 16, "duration": 1, "frameRate": 10})),
            ("layer.newSolid", serde_json::json!({"comp": 1, "name": "Bg"})),
        ] {
            backend.exec(command, params).expect("the project builds");
        }
        Rig { backend, written, started, dir }
    }

    fn out(rig: &Rig, name: &str) -> String {
        rig.dir.path().join(name).display().to_string()
    }

    fn queue(rig: &mut Rig) -> Vec<(u64, bool, String)> {
        let session = rig.backend.session().expect("a session");
        session.project.render_queue.iter().map(|item| (item.id, item.render, item.status.label().to_string())).collect()
    }

    /// Run an export of its own file that the journal refuses to list, and say it was refused: the
    /// one refusal both history tests stand on, put in one place.
    fn refused_export(rig: &mut Rig, name: &str) {
        let refused_out = out(rig, name);
        let refused = export(&mut rig.backend, &serde_json::json!({"output": refused_out, "format": "h264"}), &mut |_, _, _| true, &mut |_| {
            Err(CraftError::io("the journal cannot be written"))
        });
        assert_eq!(refused, Err(CraftError::io("the journal cannot be written")));
    }

    #[test]
    fn the_listener_hears_the_frames_and_the_item_renders_to_its_end() {
        let mut rig = rig(5);
        let mut heard = Vec::new();
        let output = out(&rig, "a.mp4");
        let answer = export(
            &mut rig.backend,
            &serde_json::json!({"output": output, "format": "h264"}),
            &mut |done, total, _| {
                heard.push((done, total));
                true
            },
            &mut unlisted,
        )
        .expect("the export renders");
        assert_eq!(answer["rendered"][0]["comp"], "A");
        assert_eq!(answer["rendered"][0]["output"], output.as_str());
        assert!(heard.iter().all(|(_, total)| *total == 5 || *total == 0) && !heard.is_empty(), "{heard:?}");
    }

    #[test]
    fn the_projects_other_items_are_unqueued_and_this_one_is_the_only_one_rendered() {
        let mut rig = rig(1);
        let other = out(&rig, "other.mp4");
        rig.backend.exec("renderQueue.add", serde_json::json!({"output": other, "format": "h264"})).expect("another item is queued");
        let output = out(&rig, "mine.mp4");
        export(&mut rig.backend, &serde_json::json!({"output": output, "format": "h264"}), &mut |_, _, _| true, &mut unlisted).expect("the export renders");
        assert_eq!(rig.started.load(Ordering::SeqCst), 1, "only the requested item reached the exporter");
        let items = queue(&mut rig);
        assert_eq!(items, [(1, false, "Unqueued".to_string()), (2, false, "Done".to_string())]);
        assert!(!Path::new(&other).exists());
    }

    #[test]
    fn a_queue_request_renders_the_projects_own_queue_and_adds_nothing() {
        let mut rig = rig(1);
        let own = out(&rig, "own.mp4");
        rig.backend.exec("renderQueue.add", serde_json::json!({"output": own, "format": "h264"})).expect("an item is queued");
        let answer =
            export(&mut rig.backend, &serde_json::json!({"queue": true, "output": "ignored"}), &mut |_, _, _| true, &mut unlisted).expect("the queue renders");
        assert_eq!(answer["rendered"].as_array().map(Vec::len), Some(1));
        assert_eq!(queue(&mut rig).len(), 1, "nothing was added");
    }

    /// The files of a long sequence's export: more than one chunk of the listing, so a cancel can
    /// fall inside the listing, and the count the acceptance names.
    const MANY: u32 = 18_000;

    /// The comp of [`MANY`] frames, queued as a sequence of files: the export's own listing is what
    /// takes the time before its first frame, so a test of the cancel reaching it needs a sequence,
    /// not the short ones the other tests of this module export.
    fn queue_many(rig: &mut Rig) -> String {
        rig.backend
            .exec("comp.new", serde_json::json!({"name": "Long", "width": 16, "height": 16, "duration": 1800, "frameRate": 10}))
            .expect("the long comp builds");
        out(rig, "many.png")
    }

    /// The export's start answers a cancel however many files it writes: it reports as it goes through
    /// them, and a listener that answers `false` on one of those reports stops the export there —
    /// the render never starts, so there is nothing to take back out again. The listing of a
    /// sequence of thousands of files is the longest step between the export's start and its first
    /// frame, and an export deaf through it can be ended by the system, a background task's time
    /// run out, before any cancel reaches it.
    #[test]
    fn an_export_cancelled_while_its_files_are_listed_never_starts_the_render() {
        let mut rig = rig(1);
        let output = queue_many(&mut rig);
        // The listing counts itself, and the listener stops at the first report that finds files
        // listed. A report can find some files listed only while they are being listed: the render's
        // reports come after the last of them, by when the render has already started. The stop
        // stays stopped, as a cancel does, so a build that hears the answer and goes on regardless
        // is stopped by the next report too.
        let (listed, stopped) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicBool::new(false)));
        let (told, asked) = (listed.clone(), stopped.clone());
        let answer = export(
            &mut rig.backend,
            &serde_json::json!({"comp": "Long", "output": output, "format": "png"}),
            &mut |_, _, _| {
                if told.load(Ordering::SeqCst) > 0 {
                    asked.store(true, Ordering::SeqCst);
                }
                !asked.load(Ordering::SeqCst)
            },
            &mut |paths| {
                told.fetch_add(paths.len(), Ordering::SeqCst);
                Ok(())
            },
        );
        assert_eq!(answer, Err(CraftError::Cancelled), "the cancel taken in the listing ends the export");
        assert_eq!(rig.started.load(Ordering::SeqCst), 0, "a cancel taken in the listing never starts the render");
        let listed = listed.load(Ordering::SeqCst);
        assert!(listed > 0 && listed < MANY as usize, "the listing stopped where the cancel came, not ran out: {listed} of {MANY} files were listed");
        assert_eq!(files_below(rig.dir.path()), BTreeSet::new(), "an export stopped in its listing leaves no file behind");
    }

    /// Stopped as it goes through the files the first time, for the folders to ask for, an export has listed none and
    /// asked for none.
    #[test]
    fn an_export_cancelled_before_its_files_are_listed_asks_for_no_folder() {
        for stop_at in [1, 2] {
            let mut rig = rig(1);
            let output = queue_many(&mut rig);
            let (mut reports, mut listed) = (0, 0);
            let answer = export(
                &mut rig.backend,
                &serde_json::json!({"comp": "Long", "output": output, "format": "png"}),
                &mut |_, _, _| {
                    reports += 1;
                    reports < stop_at
                },
                &mut |paths| {
                    listed += paths.len();
                    Ok(())
                },
            );
            assert_eq!((answer, reports, listed), (Err(CraftError::Cancelled), stop_at, 0));
            assert_eq!(std::fs::read_dir(rig.dir.path()).expect("the folder reads").count(), 0, "a folder was asked for");
        }
    }

    /// The export's start keeps its beat, each of the two times it goes through the files: every chunk is
    /// reported before it is looked at for the folders to ask for, and again before the journal is handed it,
    /// so a listener has a report to answer `false` to before every look.
    #[test]
    fn the_listing_reports_before_the_journal_is_handed_a_file_and_before_every_chunk() {
        let mut rig = rig(1);
        let output = queue_many(&mut rig);
        // Each report, as `None`, and each chunk handed to the journal, as its count of files.
        let heard = std::cell::RefCell::new(Vec::new());
        export(
            &mut rig.backend,
            &serde_json::json!({"comp": "Long", "output": output, "format": "png"}),
            &mut |_, _, _| {
                heard.borrow_mut().push(None);
                true
            },
            &mut |paths| {
                heard.borrow_mut().push(Some(paths.len()));
                Ok(())
            },
        )
        .expect("the export renders");
        let heard = heard.into_inner();
        let chunks: Vec<usize> = heard.iter().flatten().copied().collect();
        assert!(chunks.len() > 1 && chunks.iter().sum::<usize>() > MANY as usize, "every file was listed, in chunks: {chunks:?}");
        // One report per chunk each time, not two: a second report with no work between says nothing the
        // listener has not just heard.
        let last_chunk = heard.iter().rposition(Option::is_some).expect("the export handed over a chunk");
        let expected: Vec<Option<usize>> = chunks.iter().map(|_| None).chain(chunks.iter().flat_map(|files| [None, Some(*files)])).collect();
        assert_eq!(&heard[..=last_chunk], &expected[..], "the start reported once before every chunk, and only once: {heard:?}");
    }

    /// Whether the memory of [`too_little_memory`] has been asked for its figure.
    static MEMORY_ASKED: AtomicBool = AtomicBool::new(false);

    /// A device whose memory holds no frame at all, which notes that it was asked.
    fn too_little_memory() -> std::result::Result<u64, String> {
        MEMORY_ASKED.store(true, Ordering::SeqCst);
        Ok(1)
    }

    /// An export whose frame the device's memory cannot hold is refused by the exporter as each job
    /// starts, from the job the render makes, which exists only once the render has begun: so the
    /// listing comes first, and every file of the export is listed while the memory has not yet been
    /// asked. The refusal is the export's answer, the exporter that writes is never reached, and
    /// nothing is written; the core ends the entries of an export that fails, so nothing of it stays
    /// listed either.
    #[test]
    fn an_export_the_memory_cannot_hold_is_listed_before_it_is_refused_and_writes_nothing() {
        let mut rig = rig_on(1, |slow| Arc::new(PooledExporter::over(Arc::new(slow), too_little_memory)));
        let (output, earlier) = (out(&rig, "card.png"), earlier_file(rig.dir.path().join("card_00000.png")));
        let mut listed = 0;
        let answer = export(&mut rig.backend, &serde_json::json!({"output": output, "format": "png"}), &mut |_, _, _| true, &mut |paths| {
            // Time for a render started before the listing ended to have asked the memory.
            std::thread::sleep(std::time::Duration::from_millis(200));
            assert!(!MEMORY_ASKED.load(Ordering::SeqCst), "the memory was asked before every file of the export was listed");
            listed += paths.len();
            Ok(())
        });
        assert!(listed > 0 && MEMORY_ASKED.load(Ordering::SeqCst), "the export was listed, {listed} files, and then held to the memory");
        assert_eq!(
            answer,
            Err(CraftError::command_failed(
                RENDER,
                "A: a frame of 16x16 needs 16384 bytes to render on the CPU and write, and the device reports 1 bytes available",
                None
            ))
        );
        assert_eq!(rig.started.load(Ordering::SeqCst), 0, "the refused export reached the exporter that writes");
        assert_eq!(held_in(rig.dir.path()), ["card_00000.png"], "a refused export leaves nothing, its own folder neither");
        assert_eq!(std::fs::read(earlier).expect("the earlier file"), EARLIER, "a refused export writes nothing");
    }

    /// A 16 by 16 frame lacks two of its four items, so its export waits: for the platform to show them, or for the
    /// export that is under way to end.
    #[test]
    fn an_export_cancelled_while_it_waits_for_its_memory_ends_there_and_writes_nothing() {
        static CACHES: Accountant = Accountant::new(40 * ITEM);
        static LOOKS: AtomicU64 = AtomicU64::new(0);
        let figure = || {
            LOOKS.fetch_add(1, Ordering::SeqCst);
            Ok(2 * ITEM as u64)
        };
        let _cache = Cache::of(36, &CACHES);
        for beside_another in [false, true] {
            let _other = beside_another.then(|| let_in(&CACHES, || Ok(4 * ITEM as u64), 4, &mut |_, _| true).expect("there is memory for one"));
            LOOKS.store(0, Ordering::SeqCst);
            let mut rig = rig_on(1, |slow| Arc::new(PooledExporter::beside(&CACHES, Arc::new(slow), figure, Some(HANGS_AFTER))));
            let (output, earlier) = (out(&rig, "card.png"), earlier_file(rig.dir.path().join("card_00000.png")));
            let (mut asked, mut meanwhile) = (None, Vec::new());
            let answer = export(
                &mut rig.backend,
                &serde_json::json!({"output": output, "format": "png"}),
                &mut |_, _, _| {
                    meanwhile = held_in(rig.dir.path());
                    asked = (LOOKS.load(Ordering::SeqCst) >= 3).then(Instant::now);
                    asked.is_none()
                },
                &mut unlisted,
            );
            assert_eq!(answer, Err(CraftError::Cancelled));
            let took = asked.expect("the export waited as it was cancelled").elapsed();
            assert!(took < HANGS_AFTER / 2, "the cancel was answered after {took:?}");
            assert_eq!(rig.started.load(Ordering::SeqCst), 0, "the cancelled export reached the exporter that writes");
            assert_eq!(meanwhile, [OWN_FOLDER, "card_00000.png"], "an export that waits has its own folder already");
            assert_eq!(held_in(rig.dir.path()), ["card_00000.png"], "a cancelled export leaves nothing, its own folder neither");
            assert_eq!(std::fs::read(earlier).expect("the earlier file"), EARLIER, "a cancelled export writes nothing");
        }
    }

    /// What `exported` answers, and what `stop` does, which is called once `begun`, or once the export ended without.
    fn stopped_once<T>(exported: impl FnOnce() -> Result<Value> + Send, what: &str, begun: impl Fn() -> bool, stop: impl FnOnce() -> T) -> (Result<Value>, T) {
        std::thread::scope(|together| {
            let export = together.spawn(exported);
            let waited = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| until(what, || begun() || export.is_finished())));
            let stopped = stop();
            let answered = export.join().expect("the export answers");
            waited.unwrap_or_else(|why| std::panic::resume_unwind(why));
            (answered, stopped)
        })
    }

    /// Every frame of an export is counted before the first is drawn, which takes seconds for a long one. The app hears
    /// meanwhile that nothing is done yet, and whoever stops the export is heard: the app, or an engine that closes.
    #[test]
    fn an_export_ends_where_it_is_stopped_while_its_frames_are_counted() {
        const FRAMES: usize = 100;
        for closes in [false, true] {
            let Rig { mut backend, dir, started, .. } = rig_on(1, |slow| Arc::new(PooledExporter::over(Arc::new(slow), || Ok(1 << 40))));
            for (command, params) in [
                ("comp.new", serde_json::json!({"name": "Long", "width": 16, "height": 16, "duration": FRAMES / 10, "frameRate": 10})),
                ("layer.newSolid", serde_json::json!({"comp": "Long", "name": "A"})),
                ("effect.apply", serde_json::json!({"comp": "Long", "layers": ["A"], "effect": "ec.blur.gaussian"})),
                ("prop.setExpression", serde_json::json!({"comp": "Long", "layer": "A", "path": "effects/#1/blurriness", "expression": "time * 10"})),
            ] {
                backend.exec(command, params).expect("the project builds");
            }
            let clock = Arc::new(Clock::that_takes(Duration::from_millis(60)));
            session(&mut backend).expect("a session").expr = Some(clock.clone());
            let folders = folders_in(&dir);
            let engine = Engine::start_in(&folders, Behind::over(backend), GpuChoice::CpuOnly).expect("the engine starts");
            let before = held_in(&folders.container);
            let request = serde_json::json!({"output": folders.container.join("a.mp4"), "format": "h264"});
            let (cancel, heard) = (CancelToken::new(), Arc::new(Mutex::new(Vec::new())));
            let listener = {
                let heard = heard.clone();
                move |done, total, left| heard.lock().unwrap().push((done, total, left))
            };
            let exported = || engine.request_with_progress("export runs", request, listener, &cancel);
            let stop = || {
                if closes {
                    return engine.close();
                }
                cancel.cancel();
                Ok(())
            };
            let (answered, stopped) = stopped_once(exported, "the frames are counted", || clock.asked() >= 5, stop);
            assert_eq!((answered, stopped), (Err(CraftError::Cancelled), Ok(())), "the engine closes: {closes}");
            let heard = std::mem::take(&mut *heard.lock().unwrap());
            assert!(!heard.is_empty() && heard.iter().all(|report| *report == (0, 0, None)), "the engine closes: {closes}, and it reported {heard:?}");
            assert!(clock.asked() < FRAMES, "all of its frames were counted, and the engine closes: {closes}");
            assert_eq!(started.load(Ordering::SeqCst), 0, "the export never began");
            assert_eq!((held_in(&folders.container), journal_of(&folders)), (before, String::new()), "it left something, or its entries");
            engine.close().expect("the engine closes");
        }
    }

    #[test]
    fn an_engine_closes_while_its_export_waits_for_another_engines_to_end() {
        static CACHES: Accountant = Accountant::new(40 * ITEM);
        static LOOKS: AtomicU64 = AtomicU64::new(0);
        let figure = || {
            LOOKS.fetch_add(1, Ordering::SeqCst);
            Ok(4 * ITEM as u64)
        };
        let _other = let_in(&CACHES, figure, 4, &mut |_, _| true).expect("there is memory for one");
        let Rig { backend, dir, started, .. } = rig_on(1, |slow| Arc::new(PooledExporter::beside(&CACHES, Arc::new(slow), figure, WITHIN)));
        let folders = folders_in(&dir);
        let engine = Engine::start_in(&folders, Behind::over(backend), GpuChoice::CpuOnly).expect("the engine starts");
        let earlier = earlier_file(folders.container.join("a.mp4"));
        let before = held_in(&folders.container);
        let request = serde_json::json!({"output": &earlier, "format": "h264"});
        let exported = || engine.request_with_progress("export runs", request, |_, _, _| {}, &CancelToken::new());
        // An export nobody stops waits for the other as long as this test holds it.
        let (answered, closed) = stopped_once(exported, "the export waits", || LOOKS.load(Ordering::SeqCst) >= 4, || engine.close());
        assert_eq!((answered, closed), (Err(CraftError::Cancelled), Ok(())));
        assert_eq!(started.load(Ordering::SeqCst), 0, "the export never began");
        assert_eq!((held_in(&folders.container), journal_of(&folders)), (before, String::new()), "it left something, or its entries");
        assert_eq!(std::fs::read(earlier).expect("the earlier file"), EARLIER, "an export that never began writes nothing");
    }

    /// The first export's frames render on a thread of their own while its listener waits, so it comes to its end, and the
    /// second begins. Both write into one folder, where the second's own stands as the first moves its file and ends.
    #[test]
    fn an_export_a_listener_starts_and_waits_for_waits_for_the_one_it_listens_to_and_runs() {
        static CACHES: Accountant = Accountant::new(40 * ITEM);
        // Frames enough for the first to be under way at a beat of its listener.
        let rig = || rig_on(10, |slow| Arc::new(PooledExporter::beside(&CACHES, Arc::new(slow), || Ok(4 * ITEM as u64), WITHIN)));
        let (mut first, mut second) = (rig(), rig());
        let [one, two] = ["a.mp4", "b.mp4"].map(|name| serde_json::json!({"output": out(&first, name), "format": "h264"}));
        let (started, mut inside) = (first.started.clone(), None);
        let mut listener = |_, _, _| {
            if inside.is_none() && started.load(Ordering::SeqCst) == 1 {
                let begun = Instant::now();
                inside = Some(export(&mut second.backend, &two, &mut |_, _, _| begun.elapsed() < HANGS_AFTER, &mut unlisted));
            }
            true
        };
        export(&mut first.backend, &one, &mut listener, &mut unlisted).expect("the first export ends");
        inside.expect("the listener started another").expect("the second export runs once the first has ended");
        assert_eq!(held_in(first.dir.path()), ["a.mp4", "b.mp4"]);
    }

    #[test]
    fn the_first_false_stops_the_render_and_leaves_no_output() {
        let mut rig = rig(1000);
        let written = rig.written.clone();
        let output = out(&rig, "c.mp4");
        let mut calls = 0;
        let stopped = export(
            &mut rig.backend,
            &serde_json::json!({"output": output, "format": "h264"}),
            &mut |_, _, _| {
                calls += 1;
                // Stop only once the exporter has written its output, so the stop has something to remove.
                !(calls >= 3 && written.load(Ordering::SeqCst))
            },
            &mut unlisted,
        );
        assert_eq!(stopped, Err(CraftError::Cancelled));
        assert!(!Path::new(&output).exists(), "a stopped render leaves no output");
        assert!(!rig.backend.session().expect("a session").is_rendering(), "the render's thread has wound down on return");
        assert_eq!(queue(&mut rig), [(1, true, "User Stopped".to_string())]);
    }

    /// A panic in the watch, as one in a post-render import that `poll_render` runs on this thread,
    /// stops the render and waits for it: the answer to a panic deletes what the export listed, so a
    /// render left running would write its next files after that, where no list names them.
    #[test]
    fn a_panic_in_the_watch_stops_the_render_before_the_call_unwinds() {
        let mut rig = rig(1000);
        let written = rig.written.clone();
        let output = out(&rig, "p.mp4");
        let request = serde_json::json!({"output": output, "format": "h264"});
        let unwound = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            export(
                &mut rig.backend,
                &request,
                &mut |_, _, _| {
                    assert!(!written.load(Ordering::SeqCst), "boom in the beat");
                    true
                },
                &mut unlisted,
            )
        }));
        assert!(unwound.is_err(), "the panic did not reach the call");
        assert!(!rig.backend.session().expect("a session").is_rendering(), "the render ran on after the call had unwound");
        assert!(!Path::new(&output).exists(), "the stopped render left its file");
    }

    /// An exporter that writes the start of its file at once, then holds until `let_go`, asked with the
    /// engine's progress call, answers yes, so a test holds it at the point it names on any machine. Let
    /// go, it looks at the stop once more when `looks` says so; otherwise it is past its last look and
    /// finishes its file.
    struct Held {
        let_go: Box<dyn Fn(&mut dyn FnMut(u64, u64) -> bool) -> bool + Send + Sync>,
        looks: bool,
    }

    impl Held {
        /// Past its last look at the stop: it waits for the stop, then finishes whatever it was told.
        fn finishing() -> Self {
            Self { let_go: Box::new(|progress| !progress(1, 2)), looks: false }
        }

        /// Stuck on a frame: it takes no look at the stop until `released` is set, and then one more when
        /// `looks` says so.
        fn stuck(released: Arc<AtomicBool>, looks: bool) -> Self {
            Self { let_go: Box::new(move |_| released.load(Ordering::SeqCst)), looks }
        }
    }

    impl Exporter for Held {
        fn formats(&self) -> Vec<OutputFormat> {
            vec![OutputFormat::H264]
        }
        fn export(&self, job: &ExportJob, progress: &mut dyn FnMut(u64, u64) -> bool) -> std::result::Result<ExportResult, String> {
            std::fs::write(job.path, b"the start of the movie").map_err(|error| error.to_string())?;
            let _ = progress(1, 2);
            let held = Instant::now();
            while !(self.let_go)(progress) && held.elapsed() < HANGS_AFTER {
                std::thread::sleep(FRAME);
            }
            if self.looks && !progress(2, 2) {
                let _ = std::fs::remove_file(job.path);
                return Err(CANCELLED.into());
            }
            std::fs::write(job.path, b"the movie").map_err(|error| error.to_string())?;
            Ok(ExportResult { path: job.path.to_string(), frames: 2, ..Default::default() })
        }
    }

    /// Export an H.264 movie at each of `names` in the scratch folder, as the project's queue or, when not
    /// `queued`, the one alone, stopped as the first finishes: once its movie is at its output, which is past the
    /// last look at the stop. An item after it waits for the stop. Answers the outputs, what the export
    /// listed, in order, the engine's own word on its items, and the files it left.
    fn stopped_as_the_first_finishes(names: &[&str], queued: bool) -> (Vec<String>, Vec<PathBuf>, Vec<String>, BTreeSet<String>) {
        let released = Arc::new(AtomicBool::new(false));
        let first = released.clone();
        let held = Held { let_go: Box::new(move |progress| first.swap(false, Ordering::SeqCst) || !progress(1, 2)), looks: false };
        let mut rig = rig_on(1, |_| Arc::new(held));
        let outputs: Vec<String> = names.iter().map(|name| out(&rig, name)).collect();
        let mut items = outputs.iter().map(|output| serde_json::json!({"output": output, "format": "h264"}));
        let request = if queued {
            for item in items {
                rig.backend.exec("renderQueue.add", item).expect("the item is queued");
            }
            serde_json::json!({"queue": true})
        } else {
            items.next().expect("an output")
        };
        let mut listed = Vec::new();
        let mut stop_once_moved = |done, _, _| {
            if done == 0 {
                return true;
            }
            released.store(true, Ordering::SeqCst);
            assert!(wait_for_end(Some(HANGS_AFTER), || Path::new(&outputs[0]).exists()), "the first item's movie never reached its output");
            false
        };
        let stopped = export(&mut rig.backend, &request, &mut stop_once_moved, &mut |paths: &[PathBuf]| {
            listed.extend_from_slice(paths);
            Ok(())
        });
        assert_eq!(stopped, Err(CraftError::Cancelled));
        let statuses = queue(&mut rig).into_iter().map(|item| item.2).collect();
        (outputs, listed, statuses, files_below(rig.dir.path()))
    }

    /// How many times `listed` names `output`.
    fn listings(listed: &[PathBuf], output: &str) -> usize {
        listed.iter().filter(|path| path.as_path() == Path::new(output)).count()
    }

    /// A single export stopped just as its render finishes is told `Cancelled`, and leaves nothing, though
    /// the engine reports its one item `Done`: its file is not listed again as finished.
    #[test]
    fn a_single_export_stopped_as_it_finishes_keeps_nothing() {
        let (outputs, listed, statuses, _) = stopped_as_the_first_finishes(&["single.mp4"], false);
        assert_eq!(statuses, ["Done"], "the stop landed too early to test this");
        assert_eq!(listings(&listed, &outputs[0]), 1, "a cancelled single export kept its file");
    }

    /// A queue stopped just as its last item finishes keeps that item, which it reports `Done`.
    #[test]
    fn a_queue_stopped_as_its_last_item_finishes_keeps_it() {
        let (outputs, listed, statuses, _) = stopped_as_the_first_finishes(&["last.mp4"], true);
        assert_eq!(statuses, ["Done"], "the stop landed too early to test this");
        assert_eq!(listings(&listed, &outputs[0]), 2, "the finished item was not listed again");
    }

    /// A queue that finishes lists its files again, so the core keeps them when a stop asked after the last
    /// report makes the call `Cancelled`. A single export that finishes lists nothing again, so that stop
    /// leaves nothing of it.
    #[test]
    fn a_queue_that_finishes_lists_its_files_again_and_a_single_export_does_not() {
        for (queued, times) in [(true, 2), (false, 1)] {
            let mut rig = rig(1);
            let output = out(&rig, "done.mp4");
            let item = serde_json::json!({"output": output, "format": "h264"});
            if queued {
                rig.backend.exec("renderQueue.add", item.clone()).expect("the item is queued");
            }
            let request = if queued { serde_json::json!({"queue": true}) } else { item };
            let mut listed = Vec::new();
            export(&mut rig.backend, &request, &mut |_, _, _| true, &mut |paths: &[PathBuf]| {
                listed.extend_from_slice(paths);
                Ok(())
            })
            .expect("the export renders");
            assert_eq!(listings(&listed, &output), times, "queued: {queued}");
        }
    }

    /// A queue stopped between two items, as the first finishes, keeps the first and nothing of the
    /// second, whose render ends though its frames are whole.
    #[test]
    fn a_queue_stopped_between_two_items_keeps_the_first_and_nothing_of_the_second() {
        let (outputs, listed, statuses, left) = stopped_as_the_first_finishes(&["first.mp4", "second.mp4"], true);
        assert_eq!(statuses, ["Done", "User Stopped"]);
        assert_eq!((listings(&listed, &outputs[0]), listings(&listed, &outputs[1])), (2, 1), "only the finished item is listed again");
        assert_eq!(left, BTreeSet::from(["first.mp4".to_string()]), "the item the stop ended left a file");
    }

    /// A panic in the watch unwinds though the render it stopped never ends, and the render, told to
    /// stop, takes its file away when it next looks.
    #[test]
    fn a_panic_unwinds_though_the_render_does_not_end() {
        let released = Arc::new(AtomicBool::new(false));
        let stuck = Held::stuck(released.clone(), true);
        let mut rig = rig_on(1, |_| Arc::new(stuck));
        let output = out(&rig, "stuck.mp4");
        let request = serde_json::json!({"output": output, "format": "h264"});
        let unwound = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            export(
                &mut rig.backend,
                &request,
                &mut |done, _, _| {
                    assert_eq!(done, 0, "boom in the beat");
                    true
                },
                &mut unlisted,
            )
        }));
        assert!(unwound.is_err(), "the panic did not reach the call");
        let session = rig.backend.session().expect("a session");
        assert!(session.is_rendering(), "the call waited for a render that does not end");
        released.store(true, Ordering::SeqCst);
        wait_for_end(Some(HANGS_AFTER), || {
            session.poll_render();
            !session.is_rendering()
        });
        assert!(!session.is_rendering(), "the render never saw its stop");
        assert!(!Path::new(&output).exists(), "the stopped render left its file");
    }

    /// A stop that panics as well, while the call unwinds from a panic in the watch, must not end the
    /// process: the first panic still reaches the caller.
    #[test]
    fn a_stop_that_panics_again_leaves_the_first_panic_to_unwind() {
        let mut session = Session::default();
        let unwound = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            watching(&mut session, |_, _| panic!("boom in the stop"), WriterEnd::default(), |_| -> () { panic!("boom in the watch") })
        }));
        let said = unwound.err().and_then(|payload| payload.downcast_ref::<&str>().map(|text| (*text).to_string()));
        assert_eq!(said.as_deref(), Some("boom in the watch"));
    }

    /// The runner behind the core's own engine, which keeps the pending-export journal of its folders.
    /// `export` is the runner's export with a beat that panics once the job has reported a frame: a panic
    /// in the runner's watch, since the core runs the caller's own listener behind a guard of its own.
    /// `export runs` is the same export with the caller's beat untouched. Any other method lists the
    /// file its `output` names, writes the start of it, and then has a stop panic while a panic in the
    /// watch unwinds, over a job that stands in for one the stop could not stop: the job's copy of the
    /// writer's end, which the app keeps until it closes. `request` answers whether the session still
    /// renders.
    struct Behind(Backend, Vec<WriterEnd>);

    impl Behind {
        fn over(backend: Backend) -> Self {
            Self(backend, Vec::new())
        }
    }

    impl CraftApp for Behind {
        fn request(&mut self, _method: &str, _params: Value) -> Result<Value> {
            let session = session(&mut self.0)?;
            session.poll_render();
            Ok(Value::Bool(session.is_rendering()))
        }

        fn request_with_progress(
            &mut self,
            method: &str,
            params: Value,
            on_progress: &mut dyn FnMut(u64, u64, Option<f64>) -> bool,
            list_outputs: &mut dyn FnMut(&[PathBuf]) -> Result<()>,
        ) -> Result<Value> {
            if method == "export" {
                return export(
                    &mut self.0,
                    &params,
                    &mut |done, total, left| {
                        // `assert!`, not `assert_eq!`, so the panic's message is exactly what the caller hears.
                        assert!(done == 0, "boom in the beat");
                        on_progress(done, total, left)
                    },
                    list_outputs,
                );
            }
            if method == "export runs" {
                return export(&mut self.0, &params, on_progress, list_outputs);
            }
            let output = PathBuf::from(params["output"].as_str().expect("the test names an output"));
            list_outputs(std::slice::from_ref(&output))?;
            std::fs::write(&output, b"the start of the movie").expect("the file is written");
            let job = WriterEnd::default();
            self.1.push(job.clone());
            watching(session(&mut self.0)?, |_, _| panic!("boom in the stop"), job, |_| -> Result<Value> { panic!("boom in the watch") })
        }
    }

    /// The folders of an engine, in `dir`.
    pub(crate) fn folders_in(dir: &tempfile::TempDir) -> Folders {
        Folders::inside(dir.path().join("container"), "")
    }

    /// Run `method` behind an engine over `backend` with the folders `folders`, to the file `name` in their
    /// container: the engine, the output and what the call answered.
    fn behind_an_engine(backend: Backend, folders: &Folders, method: &str, name: &str) -> (Engine, PathBuf, Result<Value>) {
        let engine = Engine::start_in(folders, Behind::over(backend), GpuChoice::CpuOnly).expect("the engine starts");
        let output = folders.container.join(name);
        let request = serde_json::json!({"output": output, "format": "h264"});
        let answered = engine.request_with_progress(method, request, |_, _, _| {}, &CancelToken::new());
        (engine, output, answered)
    }

    /// Whether the session behind `engine` still renders, asked of the engine.
    fn rendering(engine: &Engine) -> bool {
        engine.request("rendering", Value::Null) == Ok(Value::Bool(true))
    }

    /// What the pending-export journal of `folders` holds, as text: nothing when there is none.
    pub(crate) fn journal_of(folders: &Folders) -> String {
        std::fs::read_to_string(folders.config.join(JOURNAL_FILE)).unwrap_or_default()
    }

    /// What a start on `folders` removes, below the container as the start resolves it, with the engine it
    /// made closed again at once.
    pub(crate) fn removed_by_a_start(folders: &Folders) -> Vec<PathBuf> {
        let next = Engine::start_in(folders, Behind::over(Backend::headless(Session::default())), GpuChoice::CpuOnly).expect("the next engine starts");
        let removed = next.recovery().removed.clone();
        next.close().expect("the next engine closes");
        removed
    }

    /// Close `engine` and start another on `folders`: what the new start removed.
    fn removed_by_the_next_start(engine: Engine, folders: &Folders) -> Vec<PathBuf> {
        engine.close().expect("the engine closes");
        removed_by_a_start(folders)
    }

    /// Start engines on `folders` one after another until one leaves the journal empty, and answer what
    /// that one removed. A start deals with nothing a claim still keeps, so the first to empty the journal
    /// is the first after the claim's release; the bound is a failure's, never a time the passing test
    /// waits out.
    pub(crate) fn removed_once_released(folders: &Folders) -> Vec<PathBuf> {
        let mut removed = Vec::new();
        let released = wait_for_end(Some(HANGS_AFTER), || {
            removed = removed_by_a_start(folders);
            journal_of(folders).is_empty()
        });
        assert!(released, "no start dealt with the entries once their writer had ended: {}", journal_of(folders));
        removed
    }

    /// `name` in `folders`' container as a start resolves it.
    fn resolved(folders: &Folders, name: &str) -> PathBuf {
        std::fs::canonicalize(&folders.container).expect("the container resolves").join(name)
    }

    /// The folder of its own the one export under way in `folders`' container has there, as a start resolves it,
    /// while it holds the file the export is writing.
    fn own_folder_of(folders: &Folders) -> PathBuf {
        let files = files_below(&folders.container);
        let own = files.iter().filter_map(|file| file.split_once('/')).find(|(folder, _)| folder.starts_with(OWN_FOLDER));
        resolved(folders, own.unwrap_or_else(|| panic!("the file the export is writing is gone: {files:?}")).0)
    }

    /// An export abandoned mid-run by a panic whose stop gave up: the rig's render ignores the stop
    /// until the test raises `released`, and the export ran and answered the panic it was, with the
    /// render proved still running as the call answered. The rig comes back whole so its scratch
    /// folder and its engine outlive the test's own calls.
    fn abandoned_writer(released: &Arc<AtomicBool>, name: &str) -> (tempfile::TempDir, Engine, PathBuf) {
        let Rig { backend, dir, .. } = rig_on(1, |_| Arc::new(Held::stuck(released.clone(), false)));
        let folders = folders_in(&dir);
        let (engine, output, answered) = behind_an_engine(backend, &folders, "export", name);
        assert_eq!(answered, Err(CraftError::Internal { message: "boom in the beat".to_string() }));
        assert!(rendering(&engine), "the render ended inside the bound, so this tests nothing");
        (dir, engine, output)
    }

    /// Let the abandoned writer end its file, and wait until the render reports that it has ended: its
    /// file is finished then, though its thread may hold its exporter a moment longer. The release is the
    /// test's, and the end it waits for is the render's own report, not a pause in place of one.
    fn release_and_wait(released: &AtomicBool, engine: &Engine) {
        released.store(true, Ordering::SeqCst);
        assert!(wait_for_end(Some(HANGS_AFTER), || !rendering(engine)), "the render never ended");
    }

    /// A render that does not end inside the bound a panic's stop waits for, and then finishes its file,
    /// moves nothing to its output, which the stop took back. The stop tells the core that the render
    /// outlives the call, so the core takes nothing away as it answers the panic and keeps the export's
    /// entries, and the next start takes the folder the render wrote in. The caller still hears the panic.
    #[test]
    fn a_render_that_outlives_a_panics_stop_moves_nothing_and_leaves_its_folder_to_the_next_start() {
        let released = Arc::new(AtomicBool::new(false));
        let (dir, engine, output) = abandoned_writer(&released, "late.mp4");
        let folders = folders_in(&dir);
        let own = own_folder_of(&folders);
        release_and_wait(&released, &engine);
        assert!(!output.exists(), "a render stopped before it finished moved its file");
        engine.close().expect("the engine closes");
        assert_eq!(removed_once_released(&folders), [own]);
    }

    /// A render that ends inside the bound a panic's stop waits for is settled as the call answers: what it
    /// wrote is gone, the entries are cleared, and the next start has nothing to do.
    #[test]
    fn a_render_that_ends_inside_a_panics_stop_is_deleted_and_cleared_as_the_call_answers() {
        let Rig { backend, dir, .. } = rig_on(1, |_| Arc::new(Held::finishing()));
        let folders = folders_in(&dir);
        let (engine, output, answered) = behind_an_engine(backend, &folders, "export", "ended.mp4");
        assert_eq!(answered, Err(CraftError::Internal { message: "boom in the beat".to_string() }));
        assert!(!rendering(&engine), "the call answered before the render ended");
        assert!(!output.exists(), "a render stopped before it finished moved its file");
        assert_eq!(journal_of(&folders), "", "the entries outlived a render that ended inside the bound");
        assert_eq!(removed_by_the_next_start(engine, &folders), Vec::<PathBuf>::new());
    }

    /// A stop that panics as well, while a panic in the watch unwinds, may have left the job running, so
    /// the core is told so: the file stays claimed while the job's copy of the writer's end lives, and the
    /// start after the job's end deletes it.
    #[test]
    fn a_stop_that_panics_leaves_the_exports_file_listed_for_the_next_start() {
        let Rig { backend, dir, .. } = rig(1);
        let folders = folders_in(&dir);
        let (engine, output, answered) = behind_an_engine(backend, &folders, "stop panics", "cut.mp4");
        assert_eq!(answered, Err(CraftError::Internal { message: "boom in the watch".to_string() }));
        assert_eq!(removed_by_a_start(&folders), Vec::<PathBuf>::new(), "a start deleted what the job the stop could not stop may still write");
        assert!(output.exists() && journal_of(&folders).contains("cut.mp4"), "the core settled an export whose stop panicked as one whose job ended");
        assert_eq!(removed_by_the_next_start(engine, &folders), [resolved(&folders, "cut.mp4")]);
    }

    /// An abandoned render's claim lasts as long as the render's writer, not as long as its engine: closed
    /// while the writer still runs, the engine leaves the export's entries claimed, so a start deletes
    /// nothing the writer is writing; the writer's own end, with no engine left to see it, hands them to
    /// the next start, which takes the folder the writer wrote in as a killed export's.
    #[test]
    fn an_abandoned_render_keeps_its_file_from_every_start_until_its_writer_ends_though_its_engine_closed_first() {
        let released = Arc::new(AtomicBool::new(false));
        let (dir, engine, output) = abandoned_writer(&released, "late.mp4");
        let folders = folders_in(&dir);
        let own = own_folder_of(&folders);
        engine.close().expect("the engine closes");
        assert_eq!(removed_by_a_start(&folders), Vec::<PathBuf>::new(), "a start deleted what the abandoned render was still writing");
        assert_eq!(own_folder_of(&folders), own, "the file the abandoned render is writing is gone");
        released.store(true, Ordering::SeqCst);
        assert_eq!(removed_once_released(&folders), [own], "the start after the writer ended did not take what it left");
        assert!(!output.exists(), "a render stopped before it finished moved its file");
    }

    /// An export of a path whose abandoned writer still runs is refused, in the same words as for an
    /// export that has not ended, by the journal the claim keeps. The refusal comes to a second engine on
    /// the same folders, and lasts exactly as long as the writer: once the writer has ended, the same
    /// export asked of the second engine again takes the entry over and succeeds, while the first engine,
    /// which abandoned the writer, is asked nothing. The bytes at the path are then the second export's own,
    /// and it clears the entries it took over as its own; the folder the writer wrote in goes at the next start.
    #[test]
    fn a_same_path_export_is_refused_while_the_abandoned_writer_runs_and_taken_over_once_it_ends() {
        let released = Arc::new(AtomicBool::new(false));
        let (dir, engine, output) = abandoned_writer(&released, "same.mp4");
        let folders = folders_in(&dir);
        let own = own_folder_of(&folders);
        // The second engine's exporter writes `partial`, which the abandoned writer never writes.
        let other = rig(1);
        let second = Engine::start_in(&folders, Behind::over(other.backend), GpuChoice::CpuOnly).expect("the second engine starts");
        let request = serde_json::json!({"output": output, "format": "h264"});
        let export_again = || second.request_with_progress("export runs", request.clone(), |_, _, _| {}, &CancelToken::new());
        let why = export_again().expect_err("a same-path export was allowed while its abandoned writer still ran").to_string();
        assert!(why.contains("has not ended"), "{why}");
        assert_eq!(own_folder_of(&folders), own, "the refused export deleted what its writer is still writing");
        released.store(true, Ordering::SeqCst);
        assert!(wait_for_end(Some(HANGS_AFTER), || export_again().is_ok()), "the export was still refused once its writer had ended");
        assert_eq!(std::fs::read(&output).ok().as_deref(), Some(&b"partial"[..]), "the bytes at the path are not the second export's own");
        assert!(!journal_of(&folders).contains("same"), "the export that took over left entries behind: {}", journal_of(&folders));
        engine.close().expect("the engine closes");
        assert_eq!(removed_by_the_next_start(second, &folders), [own]);
        assert!(output.is_file(), "the next start took the finished export's file");
    }

    /// A single export whose listing is refused leaves the project's queue as it found it: the item it
    /// added is taken back, and the items the project had ticked stay ticked, so a later export of the
    /// project's own queue renders what the project chose.
    #[test]
    fn a_refused_listing_leaves_the_projects_queue_as_it_was() {
        let mut rig = rig(1);
        let own = out(&rig, "own.mp4");
        rig.backend.exec("renderQueue.add", serde_json::json!({"output": own, "format": "h264"})).expect("the project's own item is queued");
        let before = queue(&mut rig);
        let held = CraftError::io("the output file is listed by an export that has not ended");
        let request = serde_json::json!({"output": out(&rig, "refused.mp4"), "format": "h264"});
        let refused = export(&mut rig.backend, &request, &mut |_, _, _| true, &mut |_| Err(held.clone()));
        assert_eq!(refused, Err(held));
        assert_eq!(queue(&mut rig), before, "the refused export left the project's queue changed");
    }

    /// The user's own edit against a history kept two levels short: it queues an item with the undo
    /// history at its shortest useful length. The shortening is the point — a refused export that
    /// left steps of its own behind would crowd this edit out of the history altogether.
    fn user_edits_behind_a_short_history(rig: &mut Rig) {
        rig.backend.exec("prefs.set", serde_json::json!({"key": "general.undoLevels", "value": 2})).expect("the undo history is kept two steps short");
        let own = out(rig, "own.mp4");
        rig.backend.exec("renderQueue.add", serde_json::json!({"output": own, "format": "h264"})).expect("the user queues an item");
    }

    /// A refused export puts the undo history back with the queue: `edit.undo` reaches the user's own
    /// edit, and none of the export's queueing, however short the undo history is.
    #[test]
    fn a_refused_export_leaves_the_undo_history_as_it_was() {
        let mut rig = rig(1);
        user_edits_behind_a_short_history(&mut rig);
        refused_export(&mut rig, "refused.mp4");
        rig.backend.exec("edit.undo", serde_json::json!({})).expect("the undo reaches a step");
        assert_eq!(
            queue(&mut rig),
            Vec::<(u64, bool, String)>::new(),
            "one edit.undo after a refused export reached the export's own queueing, or restored its refused item, instead of the user's"
        );
    }

    /// The history finds each branch by the identity of the project it grows from, and a state no
    /// undo, redo or branch entry names is held by nothing but the session's own project: a refused
    /// export that puts the history back while leaving the project at the one its queueing and
    /// removing installed detaches the branch that grew from the state before it. Then
    /// `edit.history.list` omits that branch and `edit.history.goto` cannot reach it. A refused
    /// export puts the project back with its history, as EffectCraft's own rolled-back batch
    /// restores the two together: the state is back, and the branch grows from it as it did.
    #[test]
    fn a_refused_export_leaves_the_history_and_its_branches_as_they_were() {
        let mut rig = rig(1);
        let own = out(&rig, "own.mp4");
        rig.backend.exec("renderQueue.add", serde_json::json!({"output": own, "format": "h264"})).expect("the user queues an item from the current state");
        rig.backend.exec("edit.undo", serde_json::json!({})).expect("the undo reaches back to that state");
        let other = out(&rig, "other.mp4");
        rig.backend.exec("renderQueue.add", serde_json::json!({"output": other, "format": "h264"})).expect("the user queues another item from the same state");
        rig.backend.exec("edit.undo", serde_json::json!({})).expect("the undo reaches back to that state again");
        // The undone queueing of `own` is a branch off the working line, growing from the current
        // state, which only the session's own project holds.
        let before = rig.backend.exec("edit.history.list", serde_json::json!({})).expect("the history is listed");
        let states = before["states"].as_array().expect("the history list holds its states");
        let branch = states.iter().find(|state| state["line"] == Value::Bool(false)).cloned().expect("the second undo kept the first edit as a branch");
        refused_export(&mut rig, "refused.mp4");
        let after = rig.backend.exec("edit.history.list", serde_json::json!({})).expect("the history is listed after the refusal");
        assert_eq!(after, before, "a refused export left the history other than as it was: {after}");
        rig.backend.exec("edit.history.goto", serde_json::json!({"id": branch["id"]})).expect("the branch is reachable after a refused export");
        let reached = rig.backend.exec("edit.history.list", serde_json::json!({})).expect("the history is listed at the branch");
        assert!(
            reached["states"]
                .as_array()
                .expect("the history list holds its states")
                .iter()
                .any(|state| state["id"] == branch["id"] && state["current"] == Value::Bool(true)),
            "reaching the branch did not make it the current state"
        );
        assert_eq!(queue(&mut rig).len(), 1, "the branch's state did not bring back its own queued item");
    }

    /// A refused listing is not the only refusal that finds the export's item already queued: a
    /// render the engine refuses before its first frame — a format the build's exporters do not
    /// write — comes after the queueing too, and by then the export has unqueued the project's own
    /// items as well. A refusal at the render's start steps back the very same way the refused
    /// listing does: the item it added is out of the queue, the project's own ticks and the undo
    /// record are back as they were, so a refusal the app was told nothing about leaves nothing for
    /// `edit.undo` to find, however short `general.undoLevels` keeps the history.
    #[test]
    fn an_export_refused_at_its_render_start_leaves_the_queue_and_the_history_as_they_were() {
        let mut rig = rig(1);
        user_edits_behind_a_short_history(&mut rig);
        let before = queue(&mut rig);
        let states = rig.backend.exec("edit.history.list", serde_json::json!({})).expect("the history is listed");
        let refused_out = out(&rig, "x.gif");
        let error = export(&mut rig.backend, &serde_json::json!({"output": refused_out, "format": "gif"}), &mut |_, _, _| true, &mut unlisted)
            .expect_err("the exporter cannot write a gif");
        assert!(matches!(error, CraftError::Unsupported { .. }), "a format the exporters lack is `Unsupported`, got {error:?}");
        assert_eq!(queue(&mut rig), before, "an export refused at its render start left the queue changed");
        let after = rig.backend.exec("edit.history.list", serde_json::json!({})).expect("the history is listed after the refusal");
        assert_eq!(after, states, "an export refused at its render start left the undo history changed: {after}");
        rig.backend.exec("edit.undo", serde_json::json!({})).expect("the undo reaches a step");
        assert_eq!(
            queue(&mut rig),
            Vec::<(u64, bool, String)>::new(),
            "one edit.undo after an export refused at its render start found the export's own queueing instead of the user's"
        );
    }

    /// The project's own queue is not put back when its render is refused as it starts: the engine has written
    /// on each item why it does not render, which is where an app that shows the queue reads it.
    #[test]
    fn a_queue_refused_at_its_render_start_keeps_the_reason_on_its_item() {
        let mut rig = rig(1);
        let own = out(&rig, "own.gif");
        rig.backend.exec("renderQueue.add", serde_json::json!({"output": own, "format": "gif"})).expect("the user queues an item");
        export(&mut rig.backend, &serde_json::json!({"queue": true}), &mut |_, _, _| true, &mut unlisted).expect_err("the exporter cannot write a gif");
        let status = rig.backend.session().expect("a session").project.render_queue[0].status.clone();
        assert!(matches!(&status, RenderStatus::Failed(why) if why.contains("export is not available")), "{status:?}");
    }

    /// An effect id nothing provides, as a project made with a plug-in this build has not loaded names one.
    const GONE: &str = "vendor.helper.gone";

    /// Give the layer `layer` of the composition `comp` an effect nothing provides: one of the engine's own,
    /// whose id is then changed, since the engine applies none it does not know.
    fn lose_an_effect(backend: &mut Backend, comp: u64, layer: &str) {
        lose_an_effect_to(backend, comp, layer, GONE);
    }

    /// [`lose_an_effect`], with the effect known by `id` from then on.
    fn lose_an_effect_to(backend: &mut Backend, comp: u64, layer: &str, id: &str) {
        let applied = backend.exec("effect.apply", serde_json::json!({"comp": comp, "layers": [layer], "effect": "fill"})).expect("the effect applies");
        let effect = applied["effects"][0].as_u64().expect("the effect is named");
        let project = Arc::make_mut(&mut backend.session().expect("a session").project);
        let comp = project.comp_mut(ItemId(comp)).expect("the composition is there");
        let group = comp.layers.iter_mut().find_map(|layer| layer.props.find_group_mut(effect)).expect("the effect is on the layer");
        group.kind = GroupKind::Effect { effect: id.into() };
    }

    /// The refusal of an export that would leave the effect `id` out.
    pub(crate) fn refused_without(id: &str) -> CraftError {
        let words = format!(
            "the queued render would run effects that are not installed, so it would leave them out: {id}. Effects that an After Effects import could not convert are listed here too. Set `allowMissingEffects` to render without them"
        );
        CraftError::command_failed("renderQueue.render", words, None)
    }

    /// An export that would leave an effect out is refused, naming it, before the journal is handed a file
    /// and before the exporter is reached, and the session is the one it was: the very project it held, its
    /// other item still ticked, and the same history. `queue` renders the project's own item the same way,
    /// and has nothing to take back.
    #[test]
    fn an_export_that_would_leave_an_effect_out_is_refused_with_nothing_listed_and_nothing_changed() {
        for queued in [false, true] {
            let mut rig = rig(1);
            user_edits_behind_a_short_history(&mut rig);
            lose_an_effect(&mut rig.backend, 1, "Bg");
            let before = queue(&mut rig);
            let states = rig.backend.exec("edit.history.list", serde_json::json!({})).expect("the history is listed");
            let project = rig.backend.session().expect("a session").project.clone();
            let request = if queued { serde_json::json!({"queue": true}) } else { serde_json::json!({"output": out(&rig, "x.mp4"), "format": "h264"}) };
            let mut listed = 0;
            let refused = export(&mut rig.backend, &request, &mut |_, _, _| true, &mut |paths| {
                listed += paths.len();
                Ok(())
            });
            assert_eq!(refused, Err(refused_without(GONE)), "{request}");
            assert_eq!((listed, rig.started.load(Ordering::SeqCst)), (0, 0), "{request}: a file was listed or the render started");
            assert_eq!(files_below(rig.dir.path()), BTreeSet::new(), "{request}: the refused export wrote a file");
            assert_eq!(queue(&mut rig), before, "{request}: the queue changed");
            assert!(Arc::ptr_eq(&rig.backend.session().expect("a session").project, &project), "{request}: the session holds another project");
            let after = rig.backend.exec("edit.history.list", serde_json::json!({})).expect("the history is listed after the refusal");
            assert_eq!(after, states, "{request}: the history changed");
        }
    }

    /// Whatever refuses an export once its item is queued, an effect nothing provides, the listing or the
    /// render's start, the app is told of no change, since none was made: a project saved before it is still
    /// saved, one with edits of its own still has them unsaved, and the queue, with an item already rendered
    /// and one the user took off, and the undo and the redo waiting are the ones that were there.
    #[test]
    fn a_refused_export_leaves_a_saved_project_saved_and_an_unsaved_one_unsaved() {
        for (refusal, format) in [("a missing effect", "h264"), ("the listing", "h264"), ("the render's start", "gif")] {
            for saved in [true, false] {
                let mut rig = rig(1);
                let rendered = serde_json::json!({"output": out(&rig, "rendered.mp4"), "format": "h264"});
                export(&mut rig.backend, &rendered, &mut |_, _, _| true, &mut unlisted).expect("the first item renders");
                if refusal == "a missing effect" {
                    lose_an_effect(&mut rig.backend, 1, "Bg");
                }
                for (command, params) in [
                    ("renderQueue.add", serde_json::json!({"output": out(&rig, "off.mp4"), "format": "h264"})),
                    ("renderQueue.setRender", serde_json::json!({"index": 2, "render": false})),
                    ("renderQueue.add", serde_json::json!({"output": out(&rig, "waiting.mp4"), "format": "h264"})),
                    ("layer.newSolid", serde_json::json!({"comp": 1, "name": "Undone"})),
                    ("edit.undo", serde_json::json!({})),
                ] {
                    rig.backend.exec(command, params).expect("the project is edited");
                }
                let session = rig.backend.session().expect("a session");
                if saved {
                    session.mark_saved();
                }
                assert_eq!(session.is_dirty(), !saved, "the project is not in the state this case is about");
                let (project, before) = (session.project.clone(), queue(&mut rig));
                assert_eq!(
                    before.iter().map(|(_, ticked, status)| (*ticked, status.as_str())).collect::<Vec<_>>(),
                    [(false, "Done"), (false, "Unqueued"), (true, "Queued")]
                );
                let history = rig.backend.exec("edit.history.list", serde_json::json!({})).expect("the history is listed");
                let request = serde_json::json!({"output": out(&rig, "refused.x"), "format": format});
                let listing = |_: &[PathBuf]| if refusal == "the listing" { Err(CraftError::io("the journal cannot be written")) } else { Ok(()) };
                export(&mut rig.backend, &request, &mut |_, _, _| true, &mut { listing }).expect_err("the export is refused");
                let session = rig.backend.session().expect("a session");
                assert_eq!(session.is_dirty(), !saved, "{refusal}, saved {saved}: the refused export changed whether the project has unsaved edits");
                assert!(Arc::ptr_eq(&session.project, &project), "{refusal}, saved {saved}: the session holds another project");
                assert_eq!(queue(&mut rig), before, "{refusal}, saved {saved}: the queue changed");
                let after = rig.backend.exec("edit.history.list", serde_json::json!({})).expect("the history is listed after the refusal");
                assert_eq!(after, history, "{refusal}, saved {saved}: the history changed");
            }
        }
    }

    /// The engine brings a project's plug-in effects up to date once for every plug-in that is registered,
    /// after the first command that follows, and here that command is the refused export's own. The project
    /// put back is the one from before it, so the next command has to bring it up to date again.
    #[test]
    fn a_refused_export_leaves_a_plug_ins_new_parameters_for_the_next_command_to_add() {
        const LATE: &str = "io.github.christopherlinnett.craftbridge.late";
        let mut rig = rig(1);
        lose_an_effect_to(&mut rig.backend, 1, "Bg", LATE);
        effectcraft_plugin::loader(&crate::test_plugin::module(LATE), "late.wasm").expect("the plug-in is registered");
        let held = rig.backend.session().expect("a session").project.clone();
        refused_export(&mut rig, "refused.mp4");
        assert!(Arc::ptr_eq(&rig.backend.session().expect("a session").project, &held), "the refused export left another project");
        rig.backend.exec("edit.history.list", serde_json::json!({})).expect("the next command runs");
        let upgraded = rig.backend.session().expect("a session").project.clone();
        assert!(!Arc::ptr_eq(&upgraded, &held), "the next command did not bring the project's plug-in effects up to date");
    }

    /// The engine brings a saved project's plug-in effects up to date together with the saved copy of it, after
    /// the first command that follows the plug-in, one that fails included. A call refused at that very command
    /// puts both back, so the project still reads as saved.
    #[test]
    fn a_call_refused_at_its_first_command_leaves_a_saved_project_saved() {
        const LATE: &str = "io.github.christopherlinnett.craftbridge.later";
        let mut rig = rig(1);
        lose_an_effect_to(&mut rig.backend, 1, "Bg", LATE);
        let session = rig.backend.session().expect("a session");
        session.mark_saved();
        let held = session.project.clone();
        effectcraft_plugin::loader(&crate::test_plugin::module(LATE), "later.wasm").expect("the plug-in is registered");
        let params = serde_json::json!({"template": rig.dir.path().join("none.ectemplate"), "output": {"output": out(&rig, "x.mp4")}});
        crate::templates::render(&mut rig.backend, &params, &mut |_, _, _| true, &mut unlisted).expect_err("there is no such template");
        let session = rig.backend.session().expect("a session");
        assert!(Arc::ptr_eq(&session.project, &held), "the refused call left another project");
        assert!(!session.is_dirty(), "the refused call left a saved project with unsaved edits");
    }

    /// A text being edited when a call is refused is still being edited, and is the same edit to an input method
    /// only if the call left it alone: one that opened another composition ended it for a while, and what the
    /// input method was composing is not taken up again.
    #[test]
    fn a_refused_call_renews_a_text_edit_it_ended_and_keeps_one_it_left_alone() {
        for (command, params, kept) in
            [("comp.new", serde_json::json!({"name": "Other"}), false), ("renderQueue.add", serde_json::json!({"output": "x.mp4", "format": "h264"}), true)]
        {
            let mut rig = rig(1);
            rig.backend.exec("layer.newText", serde_json::json!({"comp": 1, "text": "Hello", "name": "Words"})).expect("a text layer");
            rig.backend.exec("text.edit", serde_json::json!({"layer": "Words"})).expect("the text is edited");
            let before = rig.backend.session().expect("a session").state.text_edit.clone().expect("a text edit");
            all_or_nothing(&mut rig.backend, |backend| -> Result<()> {
                backend.exec(command, params).expect("the command runs");
                Err(CraftError::Cancelled)
            })
            .expect_err("the call is refused");
            let after = rig.backend.session().expect("a session").state.text_edit.clone().expect("the text is still edited");
            assert_eq!((after.layer, after.anchor, after.caret), (before.layer, before.anchor, before.caret), "`{command}`");
            assert_eq!(after.session == before.session, kept, "`{command}`: the edit an input method knows");
        }
    }

    /// The engine drops the oldest commands of its journal as it grows past 10,000. A call refused after that gives
    /// them back, and leaves none of its own.
    #[test]
    fn a_refused_call_gives_back_the_commands_a_full_journal_lost_to_it() {
        let mut rig = rig(1);
        let full: Vec<(String, Value)> = (0..10_000).map(|at| ("comp.new".to_string(), serde_json::json!({"name": format!("{at}")}))).collect();
        rig.backend.session().expect("a session").journal.clone_from(&full);
        all_or_nothing(&mut rig.backend, |backend| -> Result<()> {
            backend.exec("comp.new", serde_json::json!({"name": "Other"})).expect("the command runs");
            assert!(session(backend)?.journal.len() < full.len(), "the engine dropped no command");
            Err(CraftError::Cancelled)
        })
        .expect_err("the call is refused");
        assert!(rig.backend.session().expect("a session").journal == full, "the journal is not the one from before the call");
    }

    /// A request that allows missing effects renders without them, and answers what any export answers: the
    /// answer has no place for what was left out.
    #[test]
    fn an_export_allowed_to_leave_effects_out_renders_and_answers_as_any_other() {
        for queued in [false, true] {
            let mut rig = rig(1);
            lose_an_effect(&mut rig.backend, 1, "Bg");
            let output = out(&rig, "x.mp4");
            let item = serde_json::json!({"output": output, "format": "h264"});
            let mut request = if queued { serde_json::json!({"queue": true}) } else { item.clone() };
            if queued {
                rig.backend.exec("renderQueue.add", item).expect("the item is queued");
            }
            request["allowMissingEffects"] = Value::Bool(true);
            let answer = export(&mut rig.backend, &request, &mut |_, _, _| true, &mut unlisted).expect("the export renders without the effect");
            assert_eq!(answer.as_object().map(|answer| answer.keys().map(String::as_str).collect::<Vec<_>>()), Some(vec!["rendered"]), "{request}");
            assert_eq!(answer["rendered"][0]["output"], output.as_str(), "{request}");
        }
    }

    /// A single export is held to the effects of its own composition: an item the project has ticked beside
    /// it, whose composition has an effect nothing provides, is not rendered by it and refuses nothing.
    #[test]
    fn an_effect_missing_from_another_queued_item_does_not_refuse_an_export() {
        let mut rig = rig(1);
        let other = out(&rig, "other.mp4");
        rig.backend.exec("renderQueue.add", serde_json::json!({"output": other, "format": "h264"})).expect("the project's own item is queued");
        lose_an_effect(&mut rig.backend, 1, "Bg");
        rig.backend.exec("comp.new", serde_json::json!({"name": "Whole", "width": 16, "height": 16, "duration": 1, "frameRate": 10})).expect("a second comp");
        let request = serde_json::json!({"comp": "Whole", "output": out(&rig, "whole.mp4"), "format": "h264"});
        let answer = export(&mut rig.backend, &request, &mut |_, _, _| true, &mut unlisted).expect("the export renders");
        assert_eq!(answer["rendered"][0]["comp"], "Whole");
        assert!(!Path::new(&other).exists(), "the project's own item was rendered");
    }

    #[test]
    fn a_failed_item_fails_the_export_in_the_command_lines_words() {
        let mut rig = rig(1);
        let output = out(&rig, "x.mp4");
        std::fs::create_dir(&output).expect("a folder stands at the output");
        let error =
            export(&mut rig.backend, &serde_json::json!({"output": output, "format": "h264"}), &mut |_, _, _| true, &mut unlisted).expect_err("the item fails");
        match error {
            CraftError::CommandFailed { command, message, step } => {
                assert_eq!((command.as_str(), step), (RENDER, None));
                assert_eq!(message, format!("A: i/o: {output}: cannot replace a non-regular file: {output}"));
            }
            other => panic!("a failed item is `CommandFailed`, got {other:?}"),
        }
        assert_eq!(rig.started.load(Ordering::SeqCst), 0, "an output that cannot be replaced cost a render");
    }

    #[test]
    fn a_format_the_exporter_lacks_is_unsupported() {
        let mut rig = rig(1);
        let output = out(&rig, "x.gif");
        let mut asked = Vec::new();
        let error = export(&mut rig.backend, &serde_json::json!({"output": output, "format": "gif"}), &mut |_, _, _| true, &mut |paths| {
            asked.extend(paths.iter().cloned());
            Ok(())
        })
        .expect_err("not offered");
        assert!(asked.is_empty(), "a render that writes nothing lists nothing: {asked:?}");
        match error {
            CraftError::Unsupported { message } => assert!(message.starts_with("A: ") && message.ends_with("export is not available"), "{message}"),
            other => panic!("an export format the build lacks is `Unsupported`, got {other:?}"),
        }
    }

    #[test]
    fn a_refused_listing_stops_the_export_before_the_exporter_is_reached() {
        let mut rig = rig(3);
        let output = out(&rig, "listed.mp4");
        let mut asked = Vec::new();
        let refused = export(&mut rig.backend, &serde_json::json!({"output": output, "format": "h264"}), &mut |_, _, _| true, &mut |paths| {
            asked.extend(paths.iter().cloned());
            Err(CraftError::io("the journal cannot be written"))
        });
        assert_eq!(refused, Err(CraftError::io("the journal cannot be written")));
        assert_eq!(rig.started.load(Ordering::SeqCst), 0, "the exporter was never reached");
        assert!(!Path::new(&output).exists());
        assert_eq!(asked, [PathBuf::from(&output), PathBuf::from(out(&rig, "listed_RenderLog.txt"))]);
    }

    /// The id the project's composition named `name` answers to.
    fn comp_id(backend: &mut Backend, name: &str) -> u64 {
        let session = backend.session().expect("a session");
        session.project.items.iter().find(|(_, item)| item.name == name).expect("the composition is there").0.0
    }

    /// The id of the layer named `name` of the composition known by `comp`.
    fn layer_id(backend: &mut Backend, comp: u64, name: &str) -> u64 {
        let session = backend.session().expect("a session");
        let project = session.project.clone();
        let comp = project.comp(ItemId(comp)).expect("the composition is there");
        comp.layers.iter().find(|layer| layer.name == name).expect("the layer is there").id.0
    }

    /// What an `info` answer says of the session's own document. The rest counts what the whole process has
    /// registered, decoded and encoded, which other tests add to meanwhile.
    pub(crate) fn of_the_document(info: &Value) -> Value {
        object(["project", "activeComp", crate::session::PROJECT_EPOCH_KEY].map(|key| (key, info[key].clone())))
    }

    /// What the app reads of the session — `info` and `edit.history.list` — answers the same after a
    /// refused export as before it, every key and every state id alike: an export refused for an
    /// effect nothing provides, or by the journal, moved no epoch, told no listener of a change,
    /// and leaves a saved project read as saved and an edited one read as edited, in the answers
    /// themselves and not only in the session's own mark.
    #[test]
    fn a_refused_export_answers_the_same_info_and_history_as_before() {
        for refusal in ["a missing effect", "the listing"] {
            for saved in [true, false] {
                let mut rig = rig(1);
                if refusal == "a missing effect" {
                    lose_an_effect(&mut rig.backend, 1, "Bg");
                }
                let own = out(&rig, "own.mp4");
                rig.backend.exec("renderQueue.add", serde_json::json!({"output": own, "format": "h264"})).expect("the user queues an item");
                let session = rig.backend.session().expect("a session");
                if saved {
                    session.mark_saved();
                }
                assert_eq!(session.is_dirty(), !saved, "the project is not in the state this case is about");
                let info = crate::info::info(&mut rig.backend, &serde_json::json!({})).expect("the session answers its info");
                let history = rig.backend.exec("edit.history.list", serde_json::json!({})).expect("the history is listed");
                let request = serde_json::json!({"output": out(&rig, "refused.x"), "format": "h264"});
                let listing = |_: &[PathBuf]| if refusal == "the listing" { Err(CraftError::io("the journal cannot be written")) } else { Ok(()) };
                let refused = export(&mut rig.backend, &request, &mut |_, _, _| true, &mut { listing });
                assert_eq!(
                    refused,
                    if refusal == "a missing effect" { Err(refused_without(GONE)) } else { Err(CraftError::io("the journal cannot be written")) },
                    "{refusal}: the export was not refused as this case means"
                );
                let now_info = crate::info::info(&mut rig.backend, &serde_json::json!({})).expect("the session answers its info after the refusal");
                let now_history = rig.backend.exec("edit.history.list", serde_json::json!({})).expect("the history is listed after the refusal");
                assert_eq!(of_the_document(&now_info), of_the_document(&info), "{refusal}, saved {saved}: `info` read a change after a refused export");
                assert_eq!(
                    serde_json::to_string(&now_history).expect("the history lists as text"),
                    serde_json::to_string(&history).expect("the earlier history listed as text"),
                    "{refusal}, saved {saved}: the history reads a change after a refused export"
                );
            }
        }
    }

    /// The app drags with a run of edits that share one merge key, and the session keeps that key
    /// open between them. A refused export between two of the edits puts the record back with the
    /// queue, and the key is part of the record: the next edit under the same key joins the drag's
    /// one undo step, and one undo still takes the whole drag rather than half of it.
    #[test]
    fn a_refused_export_leaves_a_drag_under_one_merge_key_one_undo_step() {
        let mut rig = rig(1);
        lose_an_effect(&mut rig.backend, 1, "Bg");
        for start in [0.1, 0.2] {
            rig.backend.exec("comp.workArea", serde_json::json!({"comp": 1, "start": start, "merge": "drag"})).expect("the drag moves the work area");
        }
        let before = rig.backend.exec("project.summary", serde_json::json!({})).expect("the project is summarized");
        let request = serde_json::json!({"output": out(&rig, "refused.mp4"), "format": "h264"});
        assert_eq!(
            export(&mut rig.backend, &request, &mut |_, _, _| true, &mut unlisted),
            Err(refused_without(GONE)),
            "the export is refused between the drag's edits"
        );
        rig.backend.exec("comp.workArea", serde_json::json!({"comp": 1, "start": 0.3, "merge": "drag"})).expect("the drag continues past the refusal");
        let after = rig.backend.exec("project.summary", serde_json::json!({})).expect("the project is summarized once the drag ends");
        let steps =
            |summary: &Value| summary["undo"].as_array().expect("the undo steps are listed").iter().filter(|step| step.as_str() == Some("Work Area")).count();
        assert_eq!(steps(&before), 1, "the test's own two edits did not merge into one step");
        assert_eq!(steps(&after), 1, "a refused export ended the drag: its edits stand as two undo steps");
    }

    /// A render that is allowed to go on without effects answers one warning row per layer and
    /// effect it left out, in the order the project holds them: a layer that lost two effects is
    /// named twice, and an effect on a layer the render never draws is no warning at all — the
    /// engine was asked which layers were left out about a copy it renamed to tell them apart, and
    /// only keeps what its own render-rule says it would leave out. The project the render ran
    /// keeps its missing effects under the ids they had: nothing of the copy's rename reaches the
    /// render, or any binding that names an effect by id or path.
    #[test]
    fn a_render_left_without_effects_answers_one_row_per_layer_and_effect() {
        let mut rig = rig(1);
        lose_an_effect_to(&mut rig.backend, 1, "Bg", "vendor.helper.first");
        lose_an_effect_to(&mut rig.backend, 1, "Bg", "vendor.helper.second");
        rig.backend.exec("layer.newSolid", serde_json::json!({"comp": 1, "name": "Off"})).expect("a second layer");
        lose_an_effect_to(&mut rig.backend, 1, "Off", "vendor.helper.undrawn");
        rig.backend
            .exec("layer.setSwitch", serde_json::json!({"comp": 1, "layers": ["Off"], "switch": "video", "value": false}))
            .expect("the second layer is hidden");
        let bg = layer_id(&mut rig.backend, 1, "Bg");
        let request = serde_json::json!({"output": out(&rig, "left-out.mp4"), "format": "h264", "allowMissingEffects": true});
        let rendered = render(&mut rig.backend, &request, &mut |_, _, _| true, &mut unlisted).expect("the render runs, leaving the effects out");
        assert_eq!(
            rendered.left_out,
            vec![
                serde_json::json!({"comp": 1, "layer": bg, "effect": "vendor.helper.first"}),
                serde_json::json!({"comp": 1, "layer": bg, "effect": "vendor.helper.second"}),
            ],
            "the two effects one layer lost answered as other than one row each, in the order the layer holds them, or the layer nothing draws warned of its effect too"
        );
        let session = rig.backend.session().expect("a session");
        let comp = session.project.comp(ItemId(1)).expect("the composition is there");
        let mut ids: Vec<String> = comp
            .layers
            .iter()
            .flat_map(|layer| layer.effects().into_iter().flat_map(|effects| effects.groups()))
            .filter_map(|group| match &group.kind {
                GroupKind::Effect { effect } => Some(effect.clone()),
                _ => None,
            })
            .collect();
        ids.sort();
        assert_eq!(ids, ["vendor.helper.first", "vendor.helper.second", "vendor.helper.undrawn"], "the copy's rename reached the project the render ran");
    }

    /// Two layers of one composition, each missing one effect, inside a queue that reaches that
    /// composition twice, with a third missing effect on a layer of a composition the queue never
    /// draws: the warnings name each drawn layer once, however many items draw it, and no other.
    #[test]
    fn a_queue_that_draws_one_composition_twice_warns_of_its_layers_once() {
        let mut rig = rig(1);
        rig.backend
            .exec("comp.new", serde_json::json!({"name": "Inner", "width": 8, "height": 8, "duration": 1, "frameRate": 10}))
            .expect("the inner comp builds");
        rig.backend.exec("layer.newSolid", serde_json::json!({"comp": "Inner", "name": "X"})).expect("the first layer");
        rig.backend.exec("layer.newSolid", serde_json::json!({"comp": "Inner", "name": "Y"})).expect("the second layer");
        let inner = comp_id(&mut rig.backend, "Inner");
        lose_an_effect_to(&mut rig.backend, inner, "X", GONE);
        lose_an_effect_to(&mut rig.backend, inner, "Y", GONE);
        lose_an_effect_to(&mut rig.backend, 1, "Bg", GONE);
        for name in ["p1.mp4", "p2.mp4"] {
            rig.backend
                .exec("renderQueue.add", serde_json::json!({"comp": "Inner", "output": out(&rig, name), "format": "h264"}))
                .expect("the comp is queued again");
        }
        let (x, y) = (layer_id(&mut rig.backend, inner, "X"), layer_id(&mut rig.backend, inner, "Y"));
        let expected: Vec<Value> =
            vec![serde_json::json!({"comp": inner, "layer": x, "effect": GONE}), serde_json::json!({"comp": inner, "layer": y, "effect": GONE})];
        let rendered = render(&mut rig.backend, &serde_json::json!({"queue": true, "allowMissingEffects": true}), &mut |_, _, _| true, &mut unlisted)
            .expect("the queue renders, leaving the effects out");
        let left_out = rendered.left_out;
        let as_rows = |rows: &[Value]| {
            let mut rows: Vec<String> = rows.iter().map(Value::to_string).collect();
            rows.sort();
            rows
        };
        assert_eq!(
            as_rows(&left_out),
            as_rows(&expected),
            "two items drawing one composition repeated its layers' rows, or the undrawn composition warned of its layer too"
        );
    }
}
