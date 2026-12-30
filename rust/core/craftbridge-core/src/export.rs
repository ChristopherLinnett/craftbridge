//! Export waiting (plan §13, L3; plan §16's `export.rs`): while `request_with_progress` runs, the
//! engine answers progress, cancel, `info` and, as busy, a call that asked not to wait, and
//! every other call waits in order until the export ends.
//!
//! The shape of this is set by what the engine can do while it is inside the app's export call.
//! The session is reached only on the engine thread (L1), and while `CraftApp::request_with_progress`
//! is on that thread's stack the engine cannot ask the app anything else: a second call into the
//! same session would re-enter a live `&mut` borrow, which is why the engine refuses a call from
//! its own thread. The one code of the engine's that runs during an export is the progress closure
//! handed to that call, run each time the app reports. So that closure is the engine's beat, and
//! everything L3 answers, it answers there:
//!
//! * **progress**: every report the app makes is relayed to the caller's listener as it arrives
//!   (a listener that fails is ignored and the export continues, plan §16's edge case);
//! * **cancel**: a [`CancelToken`] is set without the engine, and the closure answers `false` from
//!   the first beat after it, or after a close began, so an app that reports every
//!   [`PROGRESS_INTERVAL`] and stops at the first `false` stops within one interval (plan §16). A stop
//!   asked after the last beat finds no beat to answer it, so the engine reads the stop once more as the
//!   app's call returns, and a success that arrived behind it is answered `Cancelled`. One asked later
//!   still finds the answer on its way, and is the caller's own to settle ([`FinishedFiles`]);
//! * **`info`**: the one request answered during an export. At each beat the engine drains its
//!   inbox, answers queued `info` calls at once, and keeps every other call waiting in order. The
//!   answer is the one the app gave when the export began, asked of it then because it cannot be
//!   asked during the export: the newest state the engine can know. Every call that could change
//!   that state waits behind the export; what the export itself changes, such as the render item it
//!   queues, shows in the first `info` after it ends. `info` takes no parameters (plan §14), so each
//!   call is answered with that one answer whatever parameters it carries;
//! * **a preview call or a request that asked not to wait** ([`PreviewTurn::UnlessBusy`]): answered
//!   [`CraftError::Busy`] at the beat that drains it, naming the export's method, and dropped unrun,
//!   so nothing of it waits for the export and nothing it would have changed changes. What it brought,
//!   an attach's maker, is let go of behind the call's own guard, as its answer is made: a panic there
//!   is the call's answer, never the export's.

use crate::Result;
use crate::app::CraftApp;
use crate::cancel::CancelToken;
use crate::engine::{Answering, Message, PreviewTurn, Receipts, answer_call, answer_gpu_call, dispose, entered, guarded};
use crate::error::CraftError;
use crate::gpu_lifecycle::GpuLifecycle;
use crate::journal::{Claim, Journal, Pending};
use crate::own_folders::drawn;
pub use crate::own_folders::{OwnFolders, Place};
use crate::preview::Attaching;
use serde_json::Value;
use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Weak};
use std::time::Duration;

/// The interval a progress loop is measured on: 100 ms, the interval EffectCraft's own command
/// line waits between progress polls (`apps/effectcraft-cli/src/main.rs`, `wait_for_render`), so an export
/// made through CraftBridge reports progress and takes a cancel on the beat the desktop one does
/// (plan §16, §19). An implementation of [`CraftApp::request_with_progress`] reports on this beat
/// for as long as work remains; that is what bounds a cancel to one interval. It is also the beat the
/// engine ticks an app's background work on between calls ([`CraftApp::tick`]).
pub const PROGRESS_INTERVAL: Duration = Duration::from_millis(100);

/// The one call `request_with_progress` does not make the caller wait for, named by plan §13's L3.
pub(crate) const INFO_METHOD: &str = "info";

thread_local! {
    /// The claim the words of the export running on this thread share ([`work_outlives_the_call`]), held
    /// weakly, so that only a handle keeps it: once every handle has dropped there is none, and the end
    /// settles as though no word was said. The engine empties it as each export begins and as each ends,
    /// so a word said outside any export is no export's to settle by.
    // The initializer is `const` already. On Android, whose standard library keeps thread-locals in the
    // system's keys, the macro still wraps it in a function, which clippy then reads as one that could be
    // `const`.
    #[allow(clippy::missing_const_for_thread_local)]
    static OUTLIVED: Cell<Option<Weak<Claim>>> = const { Cell::new(None) };

    /// What the export running on this thread lists, while the app's call runs, so what the app asks from
    /// inside it ([`own_folders`]) is listed with its files. None with no journal, and outside a call.
    // Clippy reads it wrongly on Android, as it reads the one above.
    #[allow(clippy::missing_const_for_thread_local)]
    static LISTED: RefCell<Option<Pending>> = const { RefCell::new(None) };
}

/// Say, from inside [`CraftApp::request_with_progress`] and on the thread that runs it, that work the
/// call started may still write the files it listed once the call has ended: a stop gave up waiting
/// for that work, as one made while a panic unwinds out of the call does rather than hold the engine's
/// thread for ever. The word holds for that one call, and only when the call does not succeed: a call
/// that returns its answer is the app's own word that its work ended, however a stop asked after the
/// return is then answered.
///
/// The handle this answers stands for the writer, and its drop is the word that the writer has ended:
/// it may be moved to the writer and dropped on any thread, the writer's own as it ends among them.
/// Every word said in one call shares one claim, which lasts until the last of their handles drops. A
/// word whose handles have all dropped by the time the call returns claims nothing: its writer ended
/// within the call, which is settled as though the word was never said. Otherwise, in the order of time:
///
/// 1. As the call ends, nothing is deleted. The entries of what it did not list again as finished
///    (after a panic, all of them) stay claimed while a handle lives: listed and running as the
///    listing itself, so no start deletes a file they name, an export that lists one of their paths
///    is refused, and the journal's lock stays held with them, so no other process takes the journal.
/// 2. When the last handle drops, the entries go over as a killed export's: the next start deletes what
///    the writer left at them, and an export that lists one of the paths takes its entry over. Once no
///    other export of this process runs, the lock goes too, and another process may take the journal
///    and recover them.
///
/// A writer that never ends keeps the claim, and the lock, until the process ends: the next process
/// then recovers what it left, as it does after a kill.
pub fn work_outlives_the_call() -> Outlived {
    let claim = OUTLIVED.take().and_then(|said| said.upgrade()).unwrap_or_default();
    OUTLIVED.set(Some(Arc::downgrade(&claim)));
    Outlived { _claim: claim }
}

/// Ask, from inside [`CraftApp::request_with_progress`] and on the thread that runs it, for folders of the
/// export's own: a place for whatever its writer makes under names nobody could list beforehand, and for a
/// file until it is whole. `outputs` are the files the export is about to write, and it gets one folder for
/// each folder that is there now and that they land in or below, links followed: [`OwnFolders::of`] answers
/// which is whose. Each ask makes folders of its own. In the order of time:
///
/// 1. An output is refused where its listing would be for where it lands: outside the app's container, at a
///    folder or a link that leads to no file, where the app may not look at what stands there, or in another
///    export's own folder. Any other in a folder the app may put nothing new in has no own folder, and the others
///    have theirs: [`OwnFolders::replaceable`] refuses it in the system's word for as long as the export runs, and
///    the export writes nothing for it. Each folder is given a drawn name, `.craftbridge-export-` and letters, and
///    listed in the pending-export journal; then it is made, for the app's user alone. It is always made new: where
///    something has the name, or where the disk makes no folder for any other reason, the ask fails.
/// 2. The export asks before it writes any listed file that one of the folders is for, and writes each there and
///    nowhere else. [`OwnFolders::replaceable`] says, as a job begins, whether its output may be
///    replaced, and [`Place::put`] moves the files a job has finished, which is the one way a file of the
///    export's gets there: the journal names each before it moves, and one goes only where the export has listed
///    it, whatever its output has come to lead to since. So where an earlier file stood, it or the
///    whole new one stands at every moment, and stays however the export ends, since nothing keeps the one that
///    was replaced. Where nothing stood, the new one goes with an export that does not succeed. Any other file
///    that stands at an output as the export asks, or comes there since, is taken for another writer's, and stays
///    however the export ends, by a kill as well: a job that begins later replaces it as an earlier file, and one
///    that has begun leaves it. So what an export writes at an output itself stays too, half-written or not. Only
///    the half file an older export left there goes, where this one does not succeed. Two things are told wrongly. A
///    job that stops between the journal's write and a move, by a kill or because it is refused, leaves at the output,
///    for good, what an earlier job of the export had moved there, or half a file of an older export whose journal
///    waits set aside. And the export's file is told by its number, size and modification time alone, so one that has
///    all three, that very file edited in place or another that was given its number again, goes as the export's.
/// 3. While the export runs, no start removes its folders.
/// 4. As the call ends, whatever its outcome, each goes with all it holds, before the export's caller has the
///    answer. One the disk will not let go of stays listed for the next start, and so do all where the journal
///    could not be written first. When the call's work outlives it ([`work_outlives_the_call`]), they stay
///    claimed with its files, and go at the next start once that work has ended, as a killed export's do.
/// 5. After a kill they go at the next start, which names them in [`crate::Recovery::removed`], and nothing
///    of what they held. One the disk kept as its export ended goes at a start too, which says so in
///    [`crate::Recovery::journal`] alone, since no export was stopped.
///
/// Where no journal is kept, in an engine started without the app's folders and outside an export, nothing
/// is refused for where it lands, and the folders go as the last holder of the handle this answers drops
/// it, which is the writer's to hold. After a kill they stay.
///
/// # Errors
///
/// [`CraftError::Io`] for an output refused so, a journal that cannot be written, or could not hold the names
/// of all the files listed as they are moved, and a folder that cannot be made; [`CraftError::InvalidParams`]
/// for an output whose path names no file anywhere.
pub fn own_folders(outputs: &[PathBuf]) -> Result<OwnFolders> {
    LISTED.with_borrow_mut(|listed| match listed {
        Some(listed) => listed.own_folders(outputs),
        None => OwnFolders::unlisted(outputs),
    })
}

/// [`own_folders`] for no output: one folder in `folder`, for what the export's writer needs and no output takes. Where
/// `folder` is not there, it is in the nearest folder above that is, as an output's is, and `folder` is not made.
/// [`OwnFolders::of`] answers it for `folder` itself, and [`OwnFolders::replaceable`] says why the app has none there.
///
/// # Errors
///
/// Those of [`own_folders`].
pub fn own_folder_in(folder: &Path) -> Result<OwnFolders> {
    // The core looks at what stands at an output, and nothing stands at a name that is drawn.
    own_folders(&[folder.join(drawn())])
}

/// The handle of the word that a call's work may outlive it: it stands for the writer, and its drop is
/// the word that the writer has ended. The one place that spells out the contract is
/// [`work_outlives_the_call`].
#[derive(Debug)]
pub struct Outlived {
    /// Held for its drop alone: the last handle of a call's claim to drop hands its entries over.
    _claim: Arc<Claim>,
}

/// One export handed to the engine thread: the request to run, the token it is cancelled by, where
/// to report progress and where to answer.
pub(crate) struct ExportCall {
    method: String,
    params: Value,
    cancel: CancelToken,
    progress: Box<dyn FnMut(u64, u64, Option<f64>) + Send>,
    /// Sends the caller its answer: dropped with the call unrun, it lets the channel go, which the caller
    /// hears as the engine's close.
    answer: Box<dyn FnOnce(Result<Finished>) + Send>,
}

impl ExportCall {
    /// The export of `method`, built once the engine gives it the channel its answer goes back on. The
    /// engine keeps the files of one that succeeds before it answers.
    pub(crate) fn message<F>(method: &str, params: Value, on_progress: F, cancel: &CancelToken) -> impl FnOnce(Answering<Value>) -> Message
    where
        F: FnMut(u64, u64, Option<f64>) + Send + 'static,
    {
        Self::answering(method, params, on_progress, cancel, |ended| ended.and_then(|Finished { answer, files }| files.keep().map(|()| answer)))
    }

    /// The export of `method` as [`ExportCall::message`] builds it, whose caller says what becomes of its
    /// files ([`FinishedFiles`]).
    pub(crate) fn message_holding_files<F>(method: &str, params: Value, on_progress: F, cancel: &CancelToken) -> impl FnOnce(Answering<Finished>) -> Message
    where
        F: FnMut(u64, u64, Option<f64>) + Send + 'static,
    {
        Self::answering(method, params, on_progress, cancel, |mut ended| {
            if let Ok(Finished { files: FinishedFiles { listed: Some(listed) }, .. }) = &mut ended {
                listed.await_delivery();
            }
            ended
        })
    }

    fn answering<T, F>(
        method: &str,
        params: Value,
        on_progress: F,
        cancel: &CancelToken,
        end: fn(Result<Finished>) -> Result<T>,
    ) -> impl FnOnce(Answering<T>) -> Message
    where
        T: Send + 'static,
        F: FnMut(u64, u64, Option<f64>) + Send + 'static,
    {
        let (method, cancel, progress) = (method.to_string(), cancel.clone(), Box::new(on_progress));
        move |answer| {
            let answer = Box::new(move |ended| drop(answer.send(end(ended))));
            Message::Export { call: ExportCall { method, params, cancel, progress, answer } }
        }
    }
}

/// What an export that finished answers a caller that says itself what becomes of its files:
/// [`crate::Engine::send_request_with_progress_holding_files`].
#[derive(Debug)]
pub struct Finished {
    /// The app's answer, as [`crate::Engine::request_with_progress`] gives it.
    pub answer: Value,
    /// What the export wrote.
    pub files: FinishedFiles,
}

/// What a finished export wrote, until its caller says whether it stays. The engine reads a cancel for the
/// last time as the app's work ends, and its answer has still to reach whoever asked: a caller cancelled
/// in that instant is told so with the export finished behind it, and takes the files back here. In order:
///
/// 1. Held, the files stay listed in the pending-export journal, so when the process is killed before its
///    caller has the answer the next start deals with them as with a killed export's. They keep no later
///    export from their paths, and one that finishes there owns what it wrote: neither call below
///    touches it. What the export left at each path is in the journal too, so that start and a take-back
///    alike delete the export's own file and leave one another writer has put in its place since, but in the
///    two short moments `docs/background-exports.md` names.
/// 2. [`FinishedFiles::keep`] ends the listing, and only then is the caller told of the files.
/// 3. [`FinishedFiles::take_back`] deletes them instead, by the rules a cancelled export's go by: a file the
///    app listed again as finished stays. One that is still the export's and that a running export has listed
///    goes over to that export: it stays if that export finishes it, and goes if it does not. An earlier file
///    the export replaced is gone either way, since nothing keeps it; so the one that took its place whole,
///    from a folder of the export's own ([`own_folders`]), stays.
///
/// Dropped without either, the files are kept, the side that loses no work. Neither call is one of the
/// engine: each works on the calling thread, after the engine's end too, and waits only for the journal's
/// lock, which an export holds as it lists its files and as it ends and never while it runs. A start
/// without the app's folders keeps no journal, and then there is nothing to take back.
#[derive(Debug)]
pub struct FinishedFiles {
    listed: Option<Pending>,
}

impl FinishedFiles {
    /// Keep the files: the export's caller has its answer.
    ///
    /// # Errors
    ///
    /// [`CraftError::Io`] when the journal cannot be written: the next start may then delete the files, so
    /// the caller must hear it in place of the answer.
    pub fn keep(mut self) -> Result<()> {
        self.listed.take().map_or(Ok(()), Pending::clear)
    }

    /// Take the files back: the export's caller was told it was cancelled.
    ///
    /// # Errors
    ///
    /// [`CraftError::Io`], naming it, for a file the disk will not let go of or will not tell from another
    /// writer's. It stays listed, and the next start tries again. Also for another writer's file that the next
    /// start may delete, where the journal could be written neither as the export finished nor now.
    pub fn take_back(mut self) -> Result<()> {
        self.listed.take().map_or(Ok(()), Pending::remove)
    }
}

impl Drop for FinishedFiles {
    fn drop(&mut self) {
        if let Some(listed) = self.listed.take() {
            // Nobody waits for the answer, and what cannot be cleared stays listed.
            let _ = listed.clear();
        }
    }
}

/// The actor's side of itself that running an export touches: its inbox, the calls it has taken out
/// of the inbox to keep waiting in order, and its flag that a close has begun.
pub(crate) struct EngineSide<'a> {
    pub(crate) inbox: &'a Receiver<Message>,
    pub(crate) pending: &'a mut VecDeque<Message>,
    pub(crate) closing: &'a CancelToken,
    /// Where an export lists the files it is about to write, when the engine has folders.
    pub(crate) journal: Option<&'a Journal>,
    /// The engine's GPU, which an export waits for while it starts.
    pub(crate) gpu: &'a mut GpuLifecycle,
    /// What a handled attach answered while an export waits makes its slot's receipt of.
    pub(crate) receipts: &'a Receipts,
}

/// Run one export on the engine thread (plan §16 behaviour 3, plan §19's sequence): take the
/// `info` answer the calls during it will be given, run the app's own loop behind the never-crash
/// guard with the engine's beat as its progress closure and the journal's list as its lister, settle
/// what it listed ([`cleared`]), and answer the caller.
pub(crate) fn run_export(app: &mut dyn CraftApp, call: ExportCall, mut side: EngineSide<'_>) {
    let ExportCall { method, params, cancel, mut progress, answer } = call;
    // A stop is asked by the caller's token, or by a close, which stops every export (plan §16
    // behaviour 4).
    let closing = side.closing;
    let stop_asked = || cancel.is_cancelled() || closing.is_cancelled();
    await_the_gpu(app, &method, &mut side, stop_asked);
    // An export asked to stop before its turn came is answered without running anything.
    if stop_asked() {
        answer(Err(CraftError::Cancelled));
        let_go_of_the_listener(progress);
        return;
    }
    // Entered again: the last call answered in the wait may have lost the device.
    let app = entered(side.gpu, app);
    let info = info_of(app);
    // What the app lists while it runs, so a kill before it ends leaves files the next start deletes;
    // the list is settled below however the call ends, a panic included.
    LISTED.set(side.journal.map(Journal::pending));
    // A word said by some earlier call, or outside any call, is no part of this one: the slot is read
    // again before the app runs, and once more as it ends.
    OUTLIVED.take();
    let mut stopped = false;
    let ran = guarded(|| {
        app.request_with_progress(
            &method,
            params,
            &mut |done, total, seconds_left| {
                answer_queued(side.inbox, side.pending, &info, &method);
                // The caller's listener is app-side code too: it is run behind the same guard as a
                // call, and its failure is dropped, so the export continues (plan §16's edge case).
                let _ = guarded(|| progress(done, total, seconds_left));
                stopped = stopped || stop_asked();
                !stopped
            },
            &mut |outputs| LISTED.with_borrow_mut(|listed| listed.as_mut().map_or(Ok(()), |listed| listed.list(outputs))),
        )
    });
    let mut listed = LISTED.take();
    // A call that answers `Ok` is the app's own word that its work ended, whatever a stop asked after
    // the return makes the caller hear: the read comes before that rewrite, so only a failure or a
    // panic carries the word that work is still outstanding, and only while a handle of it lives.
    let ended_in_the_call = matches!(ran, Ok(Ok(_)));
    let outlived = OUTLIVED.take().and_then(|said| said.upgrade()).filter(|_| !ended_in_the_call);
    let outcome = match ran {
        // A panic is answered as one in any call is: `Internal`, with the session kept. After one
        // nothing the app said of its files is trusted, so no file it listed counts as finished, now or
        // at the next start when the work outlives the call.
        Err(panicked) => {
            if let Some(listed) = listed.as_mut() {
                listed.distrust_finished();
            }
            Err(panicked)
        }
        // Once the app was told to stop, the caller hears `Cancelled` whatever the app answered:
        // the caller asked to stop and the work stopped (`CraftApp::request_with_progress`).
        Ok(_) if stopped => Err(CraftError::Cancelled),
        // Work that ends between two beats would otherwise carry its success past a stop already asked,
        // and a caller told by its own side that it was cancelled would find the file. No beat told the
        // app to stop, so a failure it answers is its own, and is the one thing that stands.
        Ok(Ok(_)) if stop_asked() => Err(CraftError::Cancelled),
        Ok(answered) => answered,
    };
    // The claim is let go of inside `cleared`, before the answer is sent: should its writer have ended
    // meanwhile, the entries are handed over by the time the caller hears the answer.
    answer(match (outcome, listed) {
        (Ok(answer), listed) => Ok(Finished { answer, files: FinishedFiles { listed } }),
        (Err(ended), Some(listed)) => Err(cleared(ended, listed, outlived)),
        (Err(ended), None) => Err(ended),
    });
    let_go_of_the_listener(progress);
}

/// Wait for a GPU that is still starting before the export of `method` begins, so what an export writes never
/// depends on how far the start had come when it was asked for: begun on the CPU, the same card would be one
/// compositor's picture today and the other's tomorrow. The wait ends with the start, however it ends, and at
/// the first stop asked, which it hears within a beat ([`PROGRESS_INTERVAL`]). Calls made meanwhile are
/// answered or kept waiting as those made during the export are, but for those that ask after the GPU and its
/// surfaces alone ([`answer_gpu_calls`]): the export has taken neither yet.
fn await_the_gpu(app: &mut dyn CraftApp, method: &str, side: &mut EngineSide<'_>, stop_asked: impl Fn() -> bool) {
    if !side.gpu.starting() {
        return;
    }
    let info = info_of(app);
    loop {
        answer_queued(side.inbox, side.pending, &info, method);
        answer_gpu_calls(app, side);
        // Looked at only here, after the calls: a suspend made in the beat the start ended in is carried out
        // before the export begins too.
        if !side.gpu.starting() || stop_asked() {
            return;
        }
        side.gpu.settle_within(app, PROGRESS_INTERVAL);
    }
}

/// Answer the calls that ask after the GPU and its surfaces alone, in the order they were made, while an export
/// waits for the GPU, and keep every other waiting in its order. A present is one of the others: it draws the
/// document as the calls before it leave it, and a job that reports progress may change it, as a fill does. So a
/// call of this kind made after a present waits behind it, or the frame would find another surface or none.
///
/// A suspend waits for nothing: the app is leaving, and behind a present it would let the start end and the export
/// begin on the GPU in the background. The calls of its kind made before it go with it, so none of them is carried
/// out on a device asked for later, and a present it passed finds no device.
fn answer_gpu_calls(app: &mut dyn CraftApp, side: &mut EngineSide<'_>) {
    let suspend = side.pending.iter().rposition(|call| matches!(call, Message::SuspendGpu { .. }));
    let mut behind_a_present = false;
    for place in 0..side.pending.len() {
        let Some(call) = side.pending.pop_front() else { return };
        behind_a_present |= matches!(call, Message::PreviewPresent { .. } | Message::PreviewPresentShown { .. });
        let waits = behind_a_present && suspend.is_none_or(|last| place > last);
        side.pending.extend(if waits { Some(call) } else { answer_gpu_call(call, side.gpu, app, side.receipts) });
    }
}

/// The app's `info`, which the calls that ask it while the app cannot are answered with.
fn info_of(app: &mut dyn CraftApp) -> Result<Value> {
    guarded(|| app.request(INFO_METHOD, Value::Null)).flatten()
}

/// Let go of an export's listener once its answer is sent. The listener is the caller's code, its drop
/// too, so it goes through the disposer, and a panic there changes no answer, as a panic in a call of it
/// does not.
fn let_go_of_the_listener(progress: impl Send) {
    let _ = dispose(Ok(()), move || drop(progress));
}

/// Settle the entries of an export that `ended` without a success, and answer what its caller hears; those
/// of one that succeeded are settled by whoever sends its answer ([`FinishedFiles`]). Every such end, a
/// `Cancelled`, a failure the app answered and a panic the guard caught alike, first deletes what the call
/// listed, but for the files it listed again as finished, which a panic never keeps, since nothing the app
/// held is trusted after one, and those that took an earlier file's place whole ([`own_folders`]), so a file
/// at an output path always means a finished render. A call whose work `outlived` it deletes nothing, and
/// its entries are settled as [`work_outlives_the_call`] says. The caller hears the export's own error
/// unchanged. A file the disk will not let go of stays listed for the next start and is said as well: after
/// the error's own message, or in place of `Cancelled`, which carries none ([`CraftError::and_left`]).
fn cleared(ended: CraftError, listed: Pending, outlived: Option<Arc<Claim>>) -> CraftError {
    match match outlived {
        Some(claim) => listed.leave(&claim),
        None => listed.remove(),
    } {
        Ok(()) => ended,
        Err(left) => ended.and_left(&left),
    }
}

/// The engine's beat during an export of `method`: every call that arrived while the app was running
/// it comes out of the inbox here. `info` is answered at once from the export's own answer, whichever
/// turn it took, and any other call that asked not to wait is answered busy; everything else goes to
/// `pending`, in order, to run right after the export, ahead of anything sent after this beat, because
/// the inbox only ever holds calls made later than what an earlier beat drained.
///
/// A close is the last call a beat takes out, so once one waits in `pending` it is the last there, and what was
/// sent behind it stays in the inbox for the engine's end to refuse. That is the answer such a call gets with no
/// export running, whatever it asks and whichever turn it takes: a caller told busy would ask an engine that has
/// ended again, and an `info` would describe one.
fn answer_queued(inbox: &Receiver<Message>, pending: &mut VecDeque<Message>, info: &Result<Value>, method: &str) {
    while !matches!(pending.back(), Some(Message::Close))
        && let Ok(message) = inbox.try_recv()
    {
        match message {
            Message::Request { method: ref name, answer, .. } if name.as_str() == INFO_METHOD => {
                let _ = answer.send(info.clone());
            }
            Message::Request { turn: PreviewTurn::UnlessBusy, answer, .. } => answer_call(answer, || busy(method)),
            Message::PreviewAttach { make, turn: PreviewTurn::UnlessBusy, answer } => busy_attach(answer, make, method),
            Message::PreviewAttachSlot { make, turn: PreviewTurn::UnlessBusy, answer } => busy_attach(answer, make, method),
            Message::PreviewPresent { turn: PreviewTurn::UnlessBusy, answer, .. } | Message::PreviewDetach { turn: PreviewTurn::UnlessBusy, answer, .. } => {
                answer_call(answer, || busy(method));
            }
            Message::PreviewPresentShown { turn: PreviewTurn::UnlessBusy, answer, .. } => answer_call(answer, || busy(method)),
            Message::PreviewHolds { turn: PreviewTurn::UnlessBusy, answer, .. } => answer_call(answer, || busy(method)),
            other => pending.push_back(other),
        }
    }
}

/// Answer an attach that asked not to wait busy, into whichever slot it was for. The maker is the
/// caller's code: let go through the disposer inside its call's guard, a panic as it goes is the
/// attach's answer, where dropped here it would unwind the export this beat runs inside.
fn busy_attach<T>(answer: Answering<T>, make: Attaching, method: &str) {
    answer_call(answer, move || dispose(Ok(()), move || drop(make)).and_then(|()| busy(method)));
}

/// The answer of a call that asked not to wait, made while the engine runs the job `method`.
fn busy<T>(method: &str) -> Result<T> {
    Err(CraftError::busy(format!("the engine is running `{method}`, and this call asked not to wait behind it")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::{Answer, Engine, Inbox, Message, THREAD_NAME, lock};
    use crate::frames::{FrameBytes, PixelFormat};
    use crate::gpu::GpuChoice;
    use crate::gpu_lifecycle::Slot;
    use crate::testing::{DEADLINE, Gate, HANDED_IN_PANIC, PanicsAsItGoes, Scripted, close_begun, eventually, maker_that_panics_as_it_goes, queue_call, recv};
    use serde_json::json;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicBool, AtomicI64, AtomicUsize, Ordering};
    use std::sync::mpsc;
    use std::sync::{Arc, Mutex};
    use std::thread;

    /// The polls a fake export runs when nothing stops it.
    const POLLS: u64 = 4;

    /// One progress report as the caller's listener hears it.
    type Report = (u64, u64, Option<f64>);

    /// What the test and its fake app share: the gate that releases the export's next poll one at a
    /// time, the counters and marks the test reads, and the log of what the app ran, in order.
    struct Shared {
        /// The test opens the gate one turn at a time; the export waits here for each next poll.
        release: AtomicUsize,
        /// What `info` answers. A test changes it mid-export to pin the answer an export gives
        /// `info` calls while it runs: the state its export began with, not the state since.
        state: AtomicI64,
        /// `-1` until the progress closure answers `false`; then the poll that saw it.
        stop_poll: AtomicI64,
        /// Set if the progress closure answered `true` again after it had answered `false`.
        resumed: AtomicBool,
        /// When set, `request_with_progress` panics as it is entered, so a test can pin how a
        /// panicking export answers.
        panics_in_export: AtomicBool,
        /// When set, an export asked to stop panics on its way out, so a test can pin that a
        /// caught panic outranks the `Cancelled` the caller asked for.
        panics_when_stopped: AtomicBool,
        /// Whether the app stops at the first `false` (true) or keeps running to its end (false).
        stops_when_stopped: AtomicBool,
        polls: AtomicUsize,
        /// The progress reports the engine has answered, `true` or `false`. The engine reads the
        /// cancel and the close at the end of a beat, after relaying its report, so a test that
        /// cancels once it heard a report could still land in that same beat; once a beat is
        /// counted here the app is waiting for its next release and the next beat is the first
        /// to read anything set now.
        answered: AtomicUsize,
        /// While set, an export that ran to its end opens `at_end` and waits for `end_released`
        /// before it answers, so a test can hand the engine calls when no beat is left to take
        /// them out of the inbox.
        holds_its_end: AtomicBool,
        at_end: Gate,
        end_released: Gate,
        /// While set, the session's drop waits for `drop_released`, so a test can look at the
        /// engine between the end of its loop and the end of its session.
        hold_drop: AtomicBool,
        drop_released: Gate,
        dropped: AtomicBool,
        log: Mutex<Vec<String>>,
    }

    impl Shared {
        /// The export's wait for its next poll: true once released, false if the test never does
        /// and the deadline passes, an error the export answers rather than a hang. Each release
        /// buys exactly one poll: the wait takes one token, so releases a test opens ahead of time
        /// release later polls in turn, never several polls at once.
        fn wait_release(&self, seen: &mut usize) -> bool {
            let released = eventually(|| self.release.load(Ordering::SeqCst) > *seen);
            if released {
                *seen += 1;
            }
            released
        }

        /// Open the gate for `polls` more polls.
        fn open(&self, polls: u64) {
            self.release.fetch_add(usize::try_from(polls).unwrap(), Ordering::SeqCst);
        }

        /// Whether `flag` came to hold `want` before the deadline.
        fn wait_for(&self, flag: &AtomicI64, want: i64) -> bool {
            eventually(|| self.read(flag) == want)
        }

        fn read(&self, flag: &AtomicI64) -> i64 {
            flag.load(Ordering::SeqCst)
        }

        fn log(&self, line: &str) {
            lock(&self.log).push(line.to_string());
        }

        /// The lines of the log that start with `prefix`, in the order the app ran them.
        fn logged(&self, prefix: &str) -> Vec<String> {
            lock(&self.log).iter().filter(|line| line.starts_with(prefix)).cloned().collect()
        }
    }

    /// The fake app an export runs on: `info` answers its shared state, and `request_with_progress`
    /// is a §19 render runner in miniature. It reports a first progress, then waits for each
    /// released poll and reports it, and at the first progress the engine answers `false` it stops
    /// and answers its stop as a failure of its own, as a runner reporting a stopped job does.
    struct ExportApp {
        shared: Arc<Shared>,
        seen: usize,
    }

    fn export_app() -> (ExportApp, Arc<Shared>) {
        let shared = Arc::new(Shared {
            release: AtomicUsize::new(0),
            state: AtomicI64::new(0),
            stop_poll: AtomicI64::new(-1),
            resumed: AtomicBool::new(false),
            panics_in_export: AtomicBool::new(false),
            panics_when_stopped: AtomicBool::new(false),
            stops_when_stopped: AtomicBool::new(true),
            polls: AtomicUsize::new(0),
            answered: AtomicUsize::new(0),
            holds_its_end: AtomicBool::new(false),
            at_end: Gate::default(),
            end_released: Gate::default(),
            hold_drop: AtomicBool::new(false),
            drop_released: Gate::default(),
            dropped: AtomicBool::new(false),
            log: Mutex::new(Vec::new()),
        });
        (ExportApp { shared: shared.clone(), seen: 0 }, shared)
    }

    impl CraftApp for ExportApp {
        fn request(&mut self, method: &str, params: Value) -> Result<Value> {
            self.shared.log(&format!("{method} {params}"));
            match method {
                "info" => Ok(json!({ "state": self.shared.state.load(Ordering::SeqCst) })),
                "echo" => Ok(params),
                other => Err(CraftError::internal(format!("unknown method {other}"))),
            }
        }

        fn frame(&mut self, params: Value, format: PixelFormat) -> Result<FrameBytes> {
            self.shared.log(&format!("frame {params}"));
            FrameBytes::new(1, 1, format, vec![1, 2, 3, 255])
        }

        fn request_with_progress(
            &mut self,
            method: &str,
            params: Value,
            on_progress: &mut dyn FnMut(u64, u64, Option<f64>) -> bool,
            _list_outputs: &mut dyn FnMut(&[PathBuf]) -> Result<()>,
        ) -> Result<Value> {
            self.shared.log(&format!("export {method} {params}"));
            if self.shared.panics_in_export.load(Ordering::SeqCst) {
                panic!("boom in export");
            }
            for poll in 0..=POLLS {
                if poll != 0 && !self.shared.wait_release(&mut self.seen) {
                    return Err(CraftError::internal("the test never released the export's next poll"));
                }
                self.shared.polls.fetch_add(1, Ordering::SeqCst);
                let go_on = on_progress(poll, POLLS, Some(poll as f64));
                self.shared.answered.fetch_add(1, Ordering::SeqCst);
                if go_on {
                    if self.shared.read(&self.shared.stop_poll) >= 0 {
                        self.shared.resumed.store(true, Ordering::SeqCst);
                    }
                    continue;
                }
                if self.shared.panics_when_stopped.load(Ordering::SeqCst) {
                    panic!("boom after stop");
                }
                // The engine asked this export to stop: the record is for the tests' "within one
                // interval" checks; whether the app honours it now is the fake's switch.
                if self.shared.read(&self.shared.stop_poll) < 0 {
                    self.shared.stop_poll.store(i64::try_from(poll).unwrap_or(i64::MAX), Ordering::SeqCst);
                }
                if self.shared.stops_when_stopped.load(Ordering::SeqCst) {
                    return Err(CraftError::command_failed(method, "stopped by its caller", None));
                }
            }
            if self.shared.holds_its_end.load(Ordering::SeqCst) {
                self.shared.at_end.open();
                if !self.shared.end_released.wait() {
                    return Err(CraftError::internal("the test never let the export end"));
                }
            }
            Ok(json!({ "done": POLLS }))
        }

        fn mcp(&mut self, line: &str) -> Option<String> {
            self.shared.log(&format!("mcp {line}"));
            Some(format!("mcp {line}"))
        }

        /// Takes the device it is handed without using it, as a preview needs the engine to hold one.
        fn attach_gpu(&mut self, _gpu: &crate::gpu::GpuDevice) -> Result<()> {
            Ok(())
        }

        fn present(&mut self, params: Value, _surface: &mut crate::preview::Surface) -> Result<()> {
            self.shared.log(&format!("present {params}"));
            Ok(())
        }
    }

    impl Drop for ExportApp {
        fn drop(&mut self) {
            if self.shared.hold_drop.load(Ordering::SeqCst) {
                let _ = self.shared.drop_released.wait();
            }
            self.shared.dropped.store(true, Ordering::SeqCst);
        }
    }

    /// Every progress report the engine relays, as an event channel the test waits on.
    struct ProgressRx(mpsc::Receiver<Report>);

    impl ProgressRx {
        /// The next report the engine relayed, waiting for it up to the deadline.
        fn next(&self) -> Option<Report> {
            self.0.recv_timeout(DEADLINE).ok()
        }
        /// Whether no report is waiting now.
        fn none_yet(&self) -> bool {
            self.0.try_recv().is_err()
        }
    }

    /// A listener that sends each report it hears to the channel the test reads.
    fn listener() -> (impl FnMut(u64, u64, Option<f64>) + Send + 'static, ProgressRx) {
        let (events, reports) = mpsc::channel();
        let listen = move |done, total, seconds_left| {
            let _ = events.send((done, total, seconds_left));
        };
        (listen, ProgressRx(reports))
    }

    /// Hand one export to the engine from the test's own thread, so it lands in the inbox behind
    /// everything handed over before it and ahead of everything after, with no thread to schedule.
    fn queue_export(engine: &Engine, cancel: &CancelToken) -> (ProgressRx, oneshot::Receiver<Result<Value>>) {
        let (listen, progress) = listener();
        (progress, engine.submit(ExportCall::message("export", Value::Null, listen, cancel)).unwrap())
    }

    /// Start an engine and one export on it, through the public call a caller makes, with `listen`
    /// as the caller's listener, and take the parts back: from this call's return the engine has
    /// answered the export's first beat, so every test starts at one proven point inside a running
    /// export, between two beats.
    fn start_export(listen: impl FnMut(u64, u64, Option<f64>) + Send + 'static) -> (Arc<Engine>, Arc<Shared>, CancelToken, mpsc::Receiver<Result<Value>>) {
        start_export_on(GpuChoice::CpuOnly, |_| {}, listen)
    }

    /// [`start_export`] on an engine started on `gpu` and handed to `ready` before the export is made.
    fn start_export_on(
        gpu: GpuChoice,
        ready: impl FnOnce(&Engine),
        listen: impl FnMut(u64, u64, Option<f64>) + Send + 'static,
    ) -> (Arc<Engine>, Arc<Shared>, CancelToken, mpsc::Receiver<Result<Value>>) {
        let (app, shared) = export_app();
        let engine = Arc::new(Engine::start(app, gpu).unwrap());
        ready(&engine);
        let cancel = CancelToken::new();
        let (answer, answers) = mpsc::channel();
        let (exporting, token) = (engine.clone(), cancel.clone());
        thread::spawn(move || answer.send(exporting.request_with_progress("export", Value::Null, listen, &token)));
        assert!(eventually(|| shared.answered.load(Ordering::SeqCst) == 1), "the engine never answered the export's first beat");
        (engine, shared, cancel, answers)
    }

    /// [`start_export`] with a listener the test reads, which has heard the export's first report.
    fn started_export() -> (Arc<Engine>, Arc<Shared>, CancelToken, ProgressRx, mpsc::Receiver<Result<Value>>) {
        started_export_on(GpuChoice::CpuOnly, |_| {})
    }

    /// [`started_export`] on an engine started on `gpu` and handed to `ready` before the export is made.
    fn started_export_on(gpu: GpuChoice, ready: impl FnOnce(&Engine)) -> (Arc<Engine>, Arc<Shared>, CancelToken, ProgressRx, mpsc::Receiver<Result<Value>>) {
        let (listen, progress) = listener();
        let (engine, shared, cancel, answers) = start_export_on(gpu, ready, listen);
        assert_eq!(progress.next(), Some((0, POLLS, Some(0.0))), "the export never started");
        (engine, shared, cancel, progress, answers)
    }

    /// What the fake app ran, in the order it ran, without the `info` each export asks the app for as
    /// it begins: the one reading of the log every order test below compares against.
    fn ran(log: &Mutex<Vec<String>>) -> Vec<String> {
        lock(log).iter().filter(|entry| !entry.starts_with("info")).cloned().collect()
    }

    /// The plan §16 interval, written out rather than read from the constant, so an interval
    /// retyped to anything else fails here.
    #[test]
    fn the_progress_interval_is_the_clis_interval() {
        assert_eq!(PROGRESS_INTERVAL, Duration::from_millis(100));
    }

    /// While an export runs, an ordinary call waits: it is not answered while the engine is still
    /// inside the export, only after the export ended, and the calls waiting run in the order they
    /// were made (plan §13, L3).
    #[test]
    fn a_call_during_an_export_waits_until_it_ends_then_runs_in_order() {
        let (engine, shared, _cancel, progress, answers) = started_export();
        let waiting: Vec<_> = (1..=3).map(|n| queue_call(&engine, "echo", json!({ "n": n }))).collect();

        // The export moves, its next poll arrives, and still none of the waiting calls has been
        // answered: the engine ran no call while it was inside the export.
        shared.open(1);
        assert_eq!(progress.next(), Some((1, POLLS, Some(1.0))), "the export never polled again");
        assert!(waiting.iter().all(|call| call.try_recv().is_err()), "a call was answered during the export");

        // Let the export end; the waiting calls run after it, in the order they were made.
        shared.open(POLLS - 1);
        assert_eq!(recv(&answers), Ok(json!({ "done": POLLS })));
        for (n, call) in (1..=3).zip(&waiting) {
            assert_eq!(recv(call), Ok(json!({ "n": n })));
        }
        assert_eq!(ran(&shared.log), ["export export null", "echo {\"n\":1}", "echo {\"n\":2}", "echo {\"n\":3}"], "the calls ran out of order");
        engine.close().unwrap();
    }

    /// An MCP line sent during an export is not the exception `info` is: it waits in `pending` like
    /// every other call, and runs when the export ends, in the order it was made among the calls it
    /// waited with (plan §13, L3).
    #[test]
    fn an_mcp_line_during_an_export_waits_until_it_ends_then_runs_in_order() {
        let (engine, shared, _cancel, progress, answers) = started_export();
        let before = queue_call(&engine, "echo", json!({ "n": 1 }));
        let line = engine.submit(Message::mcp("one")).unwrap();
        let after = queue_call(&engine, "echo", json!({ "n": 2 }));

        // The export moves, its next poll arrives, and the line is still unanswered: the engine ran
        // no line while it was inside the export.
        shared.open(1);
        assert_eq!(progress.next(), Some((1, POLLS, Some(1.0))), "the export never polled again");
        assert!(line.try_recv().is_err(), "an mcp line was answered during the export");

        // Let the export end; the line runs after it, between the calls that waited with it.
        shared.open(POLLS - 1);
        assert_eq!(recv(&answers), Ok(json!({ "done": POLLS })));
        assert_eq!(recv(&before), Ok(json!({ "n": 1 })));
        assert_eq!(recv(&line), Ok(Some("mcp one".to_string())), "the mcp line went unanswered once the export ended");
        assert_eq!(recv(&after), Ok(json!({ "n": 2 })));
        assert_eq!(
            ran(&shared.log),
            ["export export null", "echo {\"n\":1}", "mcp one", "echo {\"n\":2}"],
            "the line ran between the calls that waited with it"
        );
        engine.close().unwrap();
    }

    /// A frame asked for during an export waits like every call but `info`: it is not answered
    /// while the export runs, and it runs after the export ends, ahead of a call made after it
    /// (plan §13 L3, §17's "a preview during an export waits").
    #[test]
    fn a_frame_during_an_export_waits_until_it_ends_then_runs_in_order() {
        let (engine, shared, _cancel, progress, answers) = started_export();
        let frame = engine.submit(Message::frame(json!({ "n": 1 }), PixelFormat::Rgba8Straight)).unwrap();
        let echo = queue_call(&engine, "echo", json!({ "n": 2 }));
        shared.open(1);
        assert_eq!(progress.next(), Some((1, POLLS, Some(1.0))), "the export never polled again");
        assert!(frame.try_recv().is_err(), "a frame was answered during the export");
        shared.open(POLLS - 1);
        assert_eq!(recv(&answers), Ok(json!({ "done": POLLS })));
        assert_eq!(recv(&frame), FrameBytes::new(1, 1, PixelFormat::Rgba8Straight, vec![1, 2, 3, 255]));
        assert_eq!(recv(&echo), Ok(json!({ "n": 2 })));
        assert_eq!(ran(&shared.log), ["export export null", "frame {\"n\":1}", "echo {\"n\":2}"], "the calls ran out of order");
        engine.close().unwrap();
    }

    /// A present made during an export waits like every call but `info`: it is not answered while the
    /// export runs, and once the export ends it runs ahead of a call made after it (plan §17's "a
    /// preview during an export waits"). This engine renders on the CPU, so its answer is the refusal of
    /// a preview with no device.
    #[test]
    fn a_present_during_an_export_waits_until_it_ends_then_runs_in_order() {
        let (engine, shared, _cancel, progress, answers) = started_export();
        let present = engine.submit(Message::preview_present(json!({ "n": 1 }), PreviewTurn::default())).unwrap();
        let echo = queue_call(&engine, "echo", json!({ "n": 2 }));
        shared.open(1);
        assert_eq!(progress.next(), Some((1, POLLS, Some(1.0))), "the export never polled again");
        assert!(present.try_recv().is_err(), "a present was answered during the export");
        shared.open(POLLS - 1);
        assert_eq!(recv(&answers), Ok(json!({ "done": POLLS })));
        assert_eq!(recv(&echo), Ok(json!({ "n": 2 })));
        let no_device = Err(CraftError::gpu("there is no device to preview on"));
        assert_eq!(present.try_recv(), Ok(no_device), "the present was answered before the call made after it");
        engine.close().unwrap();
    }

    /// [`started_export`] on the host's device, previewing into `held`, which was attached before the
    /// export began.
    fn previewing_export(held: &Scripted) -> (Arc<Engine>, Arc<Shared>, ProgressRx, mpsc::Receiver<Result<Value>>) {
        let (engine, shared, _cancel, progress, answers) = started_export_on(GpuChoice::Preferred, |engine| {
            engine.attach_preview(held.clone().maker()).expect("a scripted surface attaches to the host's device")
        });
        (engine, shared, progress, answers)
    }

    /// The engine's words for a preview call that asked not to wait, made while this test's export runs.
    fn busy_in_export<T>() -> Result<T> {
        Err(CraftError::busy("the engine is running `export`, and this call asked not to wait behind it"))
    }

    /// A present that asks not to wait, made during an export, is answered busy at the export's next
    /// beat, while the export still runs, and runs nothing then or after; today's present, made before
    /// it, is answered only once the export has ended, and runs in its turn (plan §13, L3).
    #[test]
    fn a_present_that_does_not_wait_is_answered_busy_at_the_next_beat_and_one_that_waits_after_the_export() {
        let held = Scripted::new((8, 8), []);
        let (engine, shared, progress, answers) = previewing_export(&held);
        let waits = engine.submit(Message::preview_present(json!({ "n": 1 }), PreviewTurn::InOrder)).unwrap();
        let busy = engine.submit(Message::preview_present(json!({ "n": 2 }), PreviewTurn::UnlessBusy)).unwrap();
        // Between beats the engine is inside the app: only a beat answers the call.
        assert!(busy.try_recv().is_err(), "the present was answered between the export's beats");
        shared.open(1);
        assert_eq!(progress.next(), Some((1, POLLS, Some(1.0))), "the export never polled again");
        // A beat answers what it takes out of the inbox before it relays its report.
        assert_eq!(busy.try_recv(), Ok(busy_in_export()), "the present that does not wait was not answered busy at the next beat");
        assert!(answers.try_recv().is_err(), "the export ended before the busy answer");
        assert!(waits.try_recv().is_err(), "the present that waits was answered during the export");
        shared.open(POLLS - 1);
        assert_eq!(recv(&answers), Ok(json!({ "done": POLLS })));
        assert_eq!(recv(&waits), Ok(()), "the present that waits was not answered once the export ended");
        // A call made after both runs after whatever was queued behind the export: the busy present is not.
        assert_eq!(engine.request("echo", json!({ "n": 3 })), Ok(json!({ "n": 3 })));
        assert_eq!(ran(&shared.log), ["export export null", "present {\"n\":1}", "echo {\"n\":3}"], "the busy present ran after all");
        engine.close().unwrap();
    }

    /// A request that asks not to wait, made during an export, is answered busy at the export's next beat and
    /// never runs, while one that waits is answered once the export has ended. An `info` that asks not to wait
    /// is answered at that beat, never busy: the beat has its answer (plan §13, L3).
    #[test]
    fn a_request_that_does_not_wait_is_answered_busy_at_the_next_beat_and_never_runs() {
        let (engine, shared, _cancel, progress, answers) = started_export();
        let asked = [("echo", PreviewTurn::InOrder), ("value_set", PreviewTurn::UnlessBusy), (INFO_METHOD, PreviewTurn::UnlessBusy)];
        let [waits, busy, info] = asked.map(|(method, turn)| engine.submit(Message::request(method, json!({ "v": 7 }), turn)).unwrap());
        assert!(busy.try_recv().is_err(), "the request was answered between the export's beats");
        shared.open(1);
        assert_eq!(progress.next(), Some((1, POLLS, Some(1.0))), "the export never polled again");
        // A beat answers what it takes out of the inbox before it relays its report, so each is answered by now.
        assert_eq!(busy.try_recv(), Ok(busy_in_export()), "the request that does not wait was not answered busy at the next beat");
        assert_eq!(info.try_recv(), Ok(Ok(json!({ "state": 0 }))), "an `info` that does not wait was not answered at the beat");
        assert!(waits.try_recv().is_err(), "the request that waits was answered during the export");
        shared.open(POLLS - 1);
        assert_eq!(recv(&answers), Ok(json!({ "done": POLLS })));
        assert_eq!(recv(&waits), Ok(json!({ "v": 7 })), "the request that waits was not answered once the export ended");
        // Closing runs every call still queued, so a busy request left waiting would be in the log.
        engine.close().unwrap();
        assert_eq!(ran(&shared.log), ["export export null", "echo {\"v\":7}"], "the busy request ran after all");
    }

    /// An attach, a detach, a query and a present answered with its fate that ask not to wait are each
    /// answered busy at the export's next beat, and change nothing: the surface the engine held before
    /// the export is the one it holds after it, and the attach's surface was never made.
    #[test]
    fn preview_calls_that_do_not_wait_are_answered_busy_and_the_held_surface_stays() {
        let held = Scripted::new((8, 8), []);
        let (engine, shared, progress, answers) = previewing_export(&held);
        let other = Scripted::new((4, 4), []);
        let attach = engine.submit(Message::preview_attach(other.clone().maker(), PreviewTurn::UnlessBusy)).unwrap();
        let detach = engine.submit(Message::preview_detach(PreviewTurn::UnlessBusy)).unwrap();
        let holds = engine.submit(Message::preview_holds(PreviewTurn::UnlessBusy)).unwrap();
        let shown = engine.submit(Message::preview_present_shown(Value::Null, PreviewTurn::UnlessBusy)).unwrap();
        shared.open(1);
        assert_eq!(progress.next(), Some((1, POLLS, Some(1.0))), "the export never polled again");
        assert_eq!((attach.try_recv(), detach.try_recv()), (Ok(busy_in_export()), Ok(busy_in_export())), "the attach and the detach");
        assert_eq!((holds.try_recv(), shown.try_recv()), (Ok(busy_in_export()), Ok(busy_in_export())), "the query and the present");
        assert!(answers.try_recv().is_err(), "the export ended before the busy answers");
        assert_eq!(other.holders(), 1, "the busy attach's surface was made, or is kept to be made");
        shared.open(POLLS - 1);
        assert_eq!(recv(&answers), Ok(json!({ "done": POLLS })));
        assert_eq!(engine.has_preview_surface(), Ok(true), "a busy detach gave the surface up");
        assert_eq!((held.holders(), other.holders()), (2, 1), "the engine holds another surface than the one it held");
        engine.close().unwrap();
    }

    /// The error `answer` holds by now: none while its call is unanswered, or was answered with no error.
    fn refused_by_now<T>(answer: &oneshot::Receiver<Result<T>>) -> Option<CraftError> {
        answer.try_recv().ok().and_then(Result::err)
    }

    /// A handled attach, present, present answered with its fate, detach and holding check that ask not
    /// to wait are each answered busy at the export's next beat, and change nothing: the surface held by
    /// handle before the export is held after it, no present ran, and the busy attach's surface was never
    /// made.
    #[test]
    fn handled_preview_calls_that_do_not_wait_are_answered_busy_and_change_nothing() {
        let held = Scripted::new((8, 8), []);
        let mut attached = None;
        let (engine, shared, _cancel, progress, answers) = started_export_on(GpuChoice::Preferred, |engine| {
            attached = engine.send_attach_preview_slot(held.clone().maker(), PreviewTurn::InOrder).and_then(Answer::wait).ok();
        });
        let handle = attached.expect("a scripted surface attaches by handle to the host's device");
        let (slot, turn) = (Slot::Handled(handle.slot), PreviewTurn::UnlessBusy);
        let other = Scripted::new((4, 4), []);
        let attach = engine.submit(Message::preview_attach_slot(other.clone().maker(), turn)).unwrap();
        let present = engine.submit(Message::preview_present_in(slot, Value::Null, turn)).unwrap();
        let shown = engine.submit(Message::preview_present_shown_in(slot, Value::Null, turn)).unwrap();
        let detach = engine.submit(Message::preview_detach_in(slot, turn)).unwrap();
        let holds = engine.submit(Message::preview_holds_in(slot, turn)).unwrap();
        shared.open(1);
        assert_eq!(progress.next(), Some((1, POLLS, Some(1.0))), "the export never polled again");
        // A beat answers what it takes out of the inbox before it relays its report, so each is answered by now.
        let refused = [refused_by_now(&attach), refused_by_now(&present), refused_by_now(&shown), refused_by_now(&detach), refused_by_now(&holds)];
        let busy = busy_in_export::<()>().err();
        assert_eq!(refused, [(); 5].map(|()| busy.clone()), "the attach, the present, the present with its fate, the detach and the holding check");
        assert!(answers.try_recv().is_err(), "the export ended before the busy answers");
        assert_eq!(other.holders(), 1, "the busy attach made its surface, or keeps its maker to make it");
        shared.open(POLLS - 1);
        assert_eq!(recv(&answers), Ok(json!({ "done": POLLS })));
        let still = engine.send_has_preview_surface_slot(handle, PreviewTurn::InOrder).and_then(Answer::wait);
        assert_eq!((still, held.holders()), (Ok(true), 2), "a busy detach let the handled surface go");
        assert_eq!(other.holders(), 1, "the busy attach ran after the export");
        assert_eq!(ran(&shared.log), ["export export null"], "a busy present ran after all");
        engine.close().unwrap();
    }

    /// A call the export's beats took out of the inbox runs before one still in the inbox when the
    /// export ends: the inbox then holds only calls made after the export's last beat, which are
    /// newer than every call a beat took out (plan §13, L3).
    #[test]
    fn calls_taken_out_during_an_export_run_before_those_made_after_its_last_beat() {
        let (engine, shared, _cancel, _progress, answers) = started_export();
        shared.holds_its_end.store(true, Ordering::SeqCst);
        let earlier = queue_call(&engine, "echo", json!({ "n": 1 }));
        shared.open(POLLS);
        // Past its last report and not yet answered: no beat is left to take a call out.
        assert!(shared.at_end.wait(), "the export never reached its end");
        let later = queue_call(&engine, "echo", json!({ "n": 2 }));
        shared.end_released.open();
        assert_eq!(recv(&answers), Ok(json!({ "done": POLLS })));
        assert_eq!(recv(&earlier), Ok(json!({ "n": 1 })));
        assert_eq!(recv(&later), Ok(json!({ "n": 2 })));
        assert_eq!(shared.logged("echo"), ["echo {\"n\":1}", "echo {\"n\":2}"], "a call made after the export's last beat ran ahead of one made before it");
        engine.close().unwrap();
    }

    /// `info` is the exception L3 makes: an `info` call made while an export runs is answered on
    /// the export's next beat, while the export is still running, with the state the app answered
    /// when the export began (plan §16 behaviour 3).
    #[test]
    fn info_is_answered_during_an_export_from_the_state_at_its_start() {
        let (engine, shared, _cancel, progress, answers) = started_export();

        // A call waits ahead of the ask, so the beat has to look past the calls it keeps waiting.
        let ahead = queue_call(&engine, "echo", json!({ "n": 1 }));
        let asking = queue_call(&engine, "info", Value::Null);
        // Between polls the engine sits inside the app and answers nothing.
        assert!(asking.try_recv().is_err(), "info answered between the engine's beats");

        // The app's state moves while the export runs; the answer the export's `info` calls get is
        // the one its start took.
        shared.state.store(99, Ordering::SeqCst);
        shared.open(1);
        assert_eq!(progress.next(), Some((1, POLLS, Some(1.0))));
        // A beat answers what it takes out of the inbox before it relays its report, so the answer
        // is here by the time the report is.
        let answered = asking.try_recv();
        assert!(answered.is_ok(), "info was not answered at the export's next beat");
        assert_eq!(answered.ok(), Some(Ok(json!({ "state": 0 }))), "info answered live state, not the export's start");
        assert!(ahead.try_recv().is_err(), "the call ahead of info ran during the export");
        assert!(answers.try_recv().is_err(), "the export ended before its info call was answered");
        // Nothing new is drained before the next beat: a second ask waits for it too.
        let later = queue_call(&engine, "info", json!({}));
        assert!(later.try_recv().is_err());
        shared.open(POLLS - 1);
        assert_eq!(recv(&answers), Ok(json!({ "done": POLLS })));
        assert_eq!(recv(&later), Ok(json!({ "state": 0 })));
        assert_eq!(recv(&ahead), Ok(json!({ "n": 1 })));
        // The app was asked for `info` exactly once, at the export's start: the calls waiting
        // behind are answered from that answer, not by re-entering the app.
        assert_eq!(shared.logged("info").len(), 1, "the app was asked for info once per export");
        // After the export, `info` is the app's own live answer again.
        assert_eq!(engine.request("info", Value::Null), Ok(json!({ "state": 99 })));
        engine.close().unwrap();
    }

    /// A cancelled export stops at the very next progress poll, within one progress interval of
    /// the cancel, and the call answers `Cancelled` whatever the stopped app answered (plan §16).
    #[test]
    fn a_cancel_stops_the_export_at_the_next_progress_poll_and_answers_cancelled() {
        let (engine, shared, cancel, progress, answers) = started_export();

        cancel.cancel();
        shared.open(1);
        // The poll that follows the cancel still reports its progress, which it made before the
        // engine answered it `false`, and it is the poll that sees the stop: one interval, no
        // later.
        assert_eq!(progress.next(), Some((1, POLLS, Some(1.0))));
        assert!(shared.wait_for(&shared.stop_poll, 1), "the app never saw the progress closure answer false");
        // The app answered its stop with a failure of its own; the caller asked to stop and hears
        // that it did.
        assert_eq!(recv(&answers), Err(CraftError::Cancelled));
        // The export stopped there: every report it made was relayed before its answer, and the
        // poll that saw the stop was its last.
        assert!(progress.none_yet(), "the export reported past the stop");
        assert_eq!(shared.polls.load(Ordering::SeqCst), 2, "the export ran past the poll that saw the stop");
        // A call after the cancelled export runs normally: the session is intact.
        assert_eq!(engine.request("echo", json!({ "n": 7 })), Ok(json!({ "n": 7 })));
        engine.close().unwrap();
    }

    /// A token set before its export's turn came is answered `Cancelled` without the app running
    /// any of the export.
    #[test]
    fn an_export_already_cancelled_before_it_starts_answers_cancelled_without_running() {
        let (app, shared) = export_app();
        let engine = Engine::start(app, GpuChoice::CpuOnly).unwrap();
        let cancel = CancelToken::new();
        cancel.cancel();
        let (progress, answers) = queue_export(&engine, &cancel);
        assert_eq!(recv(&answers), Err(CraftError::Cancelled));
        assert!(progress.none_yet());
        assert!(lock(&shared.log).is_empty(), "the export ran although it was cancelled first");
        assert_eq!(shared.polls.load(Ordering::SeqCst), 0);
        engine.close().unwrap();
    }

    /// An app that keeps running after the engine answered its progress closure `false`, a fake
    /// that ignores the stop, still answers `Cancelled`: the caller asked to stop and the engine
    /// heard it, whatever the app made of it afterwards.
    #[test]
    fn an_app_that_ignores_the_stop_still_answers_cancelled() {
        let (engine, shared, cancel, _progress, answers) = started_export();
        // The fake reads this flag only when it sees a `false`, which comes after the cancel below.
        shared.stops_when_stopped.store(false, Ordering::SeqCst);
        cancel.cancel();
        shared.open(POLLS);
        // The export ran to its end (`{"done": …}` is what the app tried to answer); the caller
        // hears `Cancelled`, and the stop was still seen at the first poll after the cancel.
        assert_eq!(recv(&answers), Err(CraftError::Cancelled));
        assert!(shared.wait_for(&shared.stop_poll, 1));
        assert_eq!(
            shared.polls.load(Ordering::SeqCst),
            usize::try_from(POLLS + 1).unwrap(),
            "the app did not run the export to its end after ignoring the stop"
        );
        // Every report after the first `false` was answered `false` too.
        assert!(!shared.resumed.load(Ordering::SeqCst), "the engine answered `true` again after it had answered `false`");
        engine.close().unwrap();
    }

    /// A stop asked once the export has made its last report, by its caller or by a close, is read as the
    /// app's call returns: no report told the app to stop, it answers success, and the caller hears
    /// `Cancelled`.
    #[test]
    fn a_stop_asked_after_the_last_report_is_read_as_the_export_ends() {
        for by_close in [false, true] {
            let (engine, shared, cancel, _progress, answers) = started_export();
            shared.holds_its_end.store(true, Ordering::SeqCst);
            shared.open(POLLS);
            assert!(shared.at_end.wait(), "the export never reached its end");
            let closer = by_close.then(|| close_begun(&engine));
            if !by_close {
                cancel.cancel();
            }
            shared.end_released.open();
            assert_eq!(recv(&answers), Err(CraftError::Cancelled), "by a close: {by_close}");
            assert_eq!(shared.read(&shared.stop_poll), -1, "a report told the app to stop, so this tests nothing");
            match closer {
                Some(closer) => assert_eq!(closer.join().unwrap(), Ok(())),
                None => engine.close().unwrap(),
            }
        }
    }

    /// A panic inside the app's export is answered as a panic in any call is: `Internal` with the
    /// panic's message, and the session keeps serving (`CraftApp::request_with_progress`, plan §16).
    #[test]
    fn a_panicking_export_answers_internal_and_the_session_stays() {
        let (app, shared) = export_app();
        let engine = Engine::start(app, GpuChoice::CpuOnly).unwrap();
        shared.panics_in_export.store(true, Ordering::SeqCst);
        let (progress, answers) = queue_export(&engine, &CancelToken::new());
        assert_eq!(recv(&answers), Err(CraftError::Internal { message: "boom in export".to_string() }));
        assert!(progress.none_yet(), "a call that answered `Internal` reported progress");
        assert_eq!(engine.request("echo", json!({ "n": 1 })), Ok(json!({ "n": 1 })), "the session died with the export");
        engine.close().unwrap();
    }

    /// An export that dies in a panic on its way out after being asked to stop answers `Internal`:
    /// the caught panic is what the guard found, `Cancelled` only what the caller asked for. A
    /// wrong answer here would report a crashed export as a clean cancel.
    #[test]
    fn a_panic_after_the_stop_outranks_the_cancel() {
        let (engine, shared, cancel, _progress, answers) = started_export();
        shared.panics_when_stopped.store(true, Ordering::SeqCst);
        cancel.cancel();
        shared.open(1);
        assert_eq!(recv(&answers), Err(CraftError::Internal { message: "boom after stop".to_string() }));
        engine.close().unwrap();
    }

    /// `close` while an export runs stops it as a cancel does, at its next poll, and returns only
    /// once the export has stopped, the session has ended and the thread is joined (plan §16
    /// behaviour 4). The caller's own token is left as it was: it may be shared with other work.
    #[test]
    fn close_during_an_export_stops_it_as_a_cancel_does_and_joins_the_thread() {
        let (engine, shared, cancel, _progress, answers) = started_export();

        let closer = close_begun(&engine);
        shared.open(1);
        assert!(shared.wait_for(&shared.stop_poll, 1), "the close did not stop the export at its next poll");
        assert_eq!(recv(&answers), Err(CraftError::Cancelled), "a close answered the export as something other than a cancel");
        assert!(!cancel.is_cancelled(), "the close set the caller's own token");
        // The close came back only after the thread ended, which is what joining means, and the
        // session had ended by then.
        assert_eq!(closer.join().unwrap(), Ok(()));
        assert!(shared.dropped.load(Ordering::SeqCst), "close returned before the session ended");
        assert_eq!(engine.request("echo", Value::Null), Err(CraftError::internal("engine is closed")));
        engine.close().unwrap();
    }

    /// An export still waiting for its turn when a close begins is stopped too: it answers
    /// `Cancelled` without running, so the close waits for no export to run to its end.
    #[test]
    fn close_stops_an_export_waiting_behind_the_one_running_without_running_it() {
        let (engine, shared, _cancel, _progress, answers) = started_export();
        let (waiting_progress, waiting_answers) = queue_export(&engine, &CancelToken::new());

        let closer = close_begun(&engine);
        shared.open(1);
        assert_eq!(recv(&answers), Err(CraftError::Cancelled));
        assert_eq!(recv(&waiting_answers), Err(CraftError::Cancelled), "the waiting export was not stopped by the close");
        assert!(waiting_progress.none_yet(), "the waiting export ran after the close");
        assert_eq!(shared.logged("export").len(), 1, "the waiting export ran after the close");
        assert_eq!(closer.join().unwrap(), Ok(()));
        assert!(shared.dropped.load(Ordering::SeqCst));
    }

    /// A cancel of an export still waiting for its turn is honoured at that turn: the export answers
    /// `Cancelled` without running, and the export running ahead of it is not touched.
    #[test]
    fn an_export_cancelled_while_it_waits_its_turn_answers_cancelled_without_running() {
        let (engine, shared, _cancel, _progress, answers) = started_export();
        let token = CancelToken::new();
        let (queued_progress, queued_answers) = queue_export(&engine, &token);
        token.cancel();
        shared.open(POLLS);
        assert_eq!(recv(&answers), Ok(json!({ "done": POLLS })), "cancelling the waiting export stopped the running one");
        assert_eq!(recv(&queued_answers), Err(CraftError::Cancelled));
        assert!(queued_progress.none_yet(), "the export cancelled while it waited reported progress");
        assert_eq!(shared.logged("export").len(), 1, "the export cancelled while it waited ran at its turn");
        engine.close().unwrap();
    }

    /// Why a call has no answer when its caller has waited this long for one, or none when it has one.
    type Unanswered = Box<dyn Fn(Duration) -> Option<oneshot::RecvTimeoutError>>;

    /// Every kind of call a beat answers when no close is queued, and one it never does, each sent through `racer`.
    fn race(racer: &Inbox) -> [(&'static str, Unanswered); 10] {
        fn sent<T: 'static>(racer: &Inbox, message: impl FnOnce(Answering<T>) -> Message) -> Unanswered {
            let (answer, raced) = oneshot::channel();
            racer.send(message(answer)).unwrap();
            Box::new(move |within| raced.recv_timeout(within).err())
        }
        let (in_order, turn) = (PreviewTurn::InOrder, PreviewTurn::UnlessBusy);
        let maker = || Scripted::new((4, 4), []).maker();
        [
            ("a request in order", sent(racer, Message::request("echo", Value::Null, in_order))),
            ("a request unless busy", sent(racer, Message::request("echo", Value::Null, turn))),
            ("an `info` in order", sent(racer, Message::request(INFO_METHOD, Value::Null, in_order))),
            ("an `info` unless busy", sent(racer, Message::request(INFO_METHOD, Value::Null, turn))),
            ("an attach", sent(racer, Message::preview_attach(maker(), turn))),
            ("a handled attach", sent(racer, Message::preview_attach_slot(maker(), turn))),
            ("a present", sent(racer, Message::preview_present(Value::Null, turn))),
            ("a present with its fate", sent(racer, Message::preview_present_shown(Value::Null, turn))),
            ("a detach", sent(racer, Message::preview_detach(turn))),
            ("a holding check", sent(racer, Message::preview_holds(turn))),
        ]
    }

    /// A call that races a close during an export, sent once the close was queued, waits behind it, whatever it
    /// asks and whichever turn it takes: neither the beat that takes the close out of the inbox nor one after it
    /// answers the call busy, or an `info` with what the export's start answered. Each is refused as soon as the
    /// engine stops, before the session's drop has ended, as a call behind a close always is. A call sent ahead
    /// of the close is answered busy, as at any beat.
    #[test]
    fn a_call_racing_a_close_during_an_export_is_refused_before_the_session_ends() {
        let (engine, shared, _cancel, progress, answers) = started_export();
        shared.hold_drop.store(true, Ordering::SeqCst);
        // The export runs on past the stop the close asks for, so more beats follow the one that takes the close.
        shared.stops_when_stopped.store(false, Ordering::SeqCst);
        let racer = engine.racer().unwrap();

        let ahead = engine.submit(Message::request("echo", Value::Null, PreviewTurn::UnlessBusy)).unwrap();
        let closer = close_begun(&engine);
        let mut behind = Vec::from(race(&racer));
        for poll in 1..=2 {
            shared.open(1);
            assert_eq!(progress.next(), Some((poll, POLLS, Some(poll as f64))), "the export never polled again");
            // A beat answers what it takes out of the inbox before it relays its report.
            for (call, unanswered) in &behind {
                assert_eq!(unanswered(Duration::ZERO), Some(oneshot::RecvTimeoutError::Timeout), "beat {poll} answered {call}, sent behind the close");
            }
            behind.extend(race(&racer));
        }
        assert_eq!(ahead.try_recv(), Ok(busy_in_export()), "the call sent ahead of the close was not answered busy");
        shared.open(POLLS - 2);
        assert_eq!(recv(&answers), Err(CraftError::Cancelled));
        for (call, unanswered) in &behind {
            assert_eq!(unanswered(DEADLINE), Some(oneshot::RecvTimeoutError::Disconnected), "{call}, sent behind the close, was not refused");
        }
        assert!(!shared.dropped.load(Ordering::SeqCst), "a call behind the close waited for the session's drop");
        shared.drop_released.open();
        assert_eq!(closer.join().unwrap(), Ok(()));
        assert_eq!(ran(&shared.log), ["export export null"], "a call behind the close ran");
    }

    /// Attaches sent behind a close during an export, whose makers panic as they are let go, each go through
    /// the disposer as the engine ends: the close answers the first such panic, and the end goes on to the
    /// session's drop. Both attaches, the default and a handled one.
    #[test]
    fn attaches_behind_a_close_during_an_export_go_through_the_disposer_and_the_end_goes_on() {
        let (engine, shared, _cancel, _progress, answers) = started_export();
        let racer = engine.racer().unwrap();
        let closer = close_begun(&engine);
        let turn = PreviewTurn::InOrder;
        racer.send(Message::preview_attach(maker_that_panics_as_it_goes(), turn)(oneshot::channel().0)).unwrap();
        racer.send(Message::preview_attach_slot(maker_that_panics_as_it_goes(), turn)(oneshot::channel().0)).unwrap();
        shared.open(1);
        assert_eq!(recv(&answers), Err(CraftError::Cancelled));
        assert_eq!(closer.join().unwrap(), Err(CraftError::internal(HANDED_IN_PANIC)), "the close's answer");
        assert!(shared.dropped.load(Ordering::SeqCst), "the end stopped before the session's drop");
    }

    /// A progress listener that fails is dropped and the export runs on: a panic out of the
    /// caller's callback is not allowed to stop the export or the engine (plan §16's edge case).
    #[test]
    fn a_progress_listener_that_panics_is_ignored_and_the_export_continues() {
        let (engine, shared, _cancel, answers) = start_export(|_done, _total, _seconds_left| panic!("the listener blew up"));
        shared.open(POLLS);
        assert_eq!(recv(&answers), Ok(json!({ "done": POLLS })), "a failing listener stopped the export");
        assert_eq!(shared.polls.load(Ordering::SeqCst), usize::try_from(POLLS + 1).unwrap());
        assert_eq!(engine.request("echo", json!({ "n": 1 })), Ok(json!({ "n": 1 })), "the engine died with the listener");
        engine.close().unwrap();
    }

    /// A listener that panics as it is let go, as the caller's code may, goes through the disposer once its
    /// export is answered, whether the export ran or was cancelled before its turn: each keeps its answer,
    /// and the engine answers on.
    #[test]
    fn a_listener_that_panics_as_it_is_let_go_leaves_its_export_its_answer() {
        let (ran, waited) = (PanicsAsItGoes, PanicsAsItGoes);
        let (engine, shared, _cancel, answers) = start_export(move |_, _, _| {
            let _held = &ran;
        });
        let cancelled = CancelToken::new();
        cancelled.cancel();
        let call = ExportCall::message(
            "export",
            Value::Null,
            move |_, _, _| {
                let _held = &waited;
            },
            &cancelled,
        );
        let behind = engine.submit(call).unwrap();
        shared.open(POLLS);
        assert_eq!(recv(&answers), Ok(json!({ "done": POLLS })));
        assert_eq!(recv(&behind), Err(CraftError::Cancelled));
        assert_eq!(engine.request("echo", json!({ "n": 1 })), Ok(json!({ "n": 1 })), "the engine died with a listener");
        engine.close().unwrap();
    }

    /// Ignoring a failing listener costs the caller nothing else: a cancel still stops the export
    /// at its next report, and the call answers `Cancelled`.
    #[test]
    fn a_progress_listener_that_panics_does_not_keep_a_cancel_from_stopping_the_export() {
        let (engine, shared, cancel, answers) = start_export(|_done, _total, _seconds_left| panic!("the listener blew up"));
        cancel.cancel();
        shared.open(1);
        assert!(shared.wait_for(&shared.stop_poll, 1), "a failing listener kept the cancel from stopping the export");
        assert_eq!(recv(&answers), Err(CraftError::Cancelled));
        engine.close().unwrap();
    }

    /// Progress arrives on the engine thread, as `Engine::request_with_progress` promises: the
    /// export runs on that thread (plan §13, L1), and the engine's beat — where it hands each
    /// report to the caller's listener — runs there with it. A listener cannot assert this from
    /// inside itself, because a failing listener is ignored (plan §16's edge case), so the
    /// listener records the name of the thread that called it and the test reads the record.
    #[test]
    fn progress_arrives_on_the_engine_thread() {
        let (naming, named) = mpsc::channel();
        let (_engine, shared, _cancel, answers) = start_export(move |_done, _total, _seconds_left| {
            let _ = naming.send(thread::current().name().unwrap_or("<unnamed>").to_string());
        });
        shared.open(POLLS);
        assert_eq!(recv(&answers), Ok(json!({ "done": POLLS })));
        let names: Vec<String> = named.try_iter().collect();
        assert_eq!(names.len(), usize::try_from(POLLS + 1).unwrap(), "the listener heard one report per poll");
        assert!(names.iter().all(|name| name == THREAD_NAME), "progress arrived off the engine thread: {names:?}");
    }

    /// A second export is a call like any other: it waits behind the export in flight and runs
    /// after it ends, never beside it (plan §13's one export at a time), and it takes its turn
    /// among the other calls waiting, after those made before it and before those made after.
    #[test]
    fn a_second_export_waits_behind_the_one_running_and_runs_after_it_ends() {
        let (engine, shared, _first_cancel, _first_progress, first_answers) = started_export();
        let before = queue_call(&engine, "echo", json!({ "n": 1 }));
        let (second_progress, second_answers) = queue_export(&engine, &CancelToken::new());
        let after = queue_call(&engine, "echo", json!({ "n": 2 }));

        shared.open(1);
        assert!(eventually(|| shared.polls.load(Ordering::SeqCst) == 2), "the first export never polled again");
        assert!(second_progress.none_yet(), "two exports ran at once");
        shared.open(POLLS - 1);
        assert_eq!(recv(&first_answers), Ok(json!({ "done": POLLS })));
        // Only now does the second export run, and the call made after it still waits.
        assert_eq!(second_progress.next(), Some((0, POLLS, Some(0.0))));
        assert!(after.try_recv().is_err(), "a call made after the second export ran while it did");
        shared.open(POLLS);
        assert_eq!(recv(&second_answers), Ok(json!({ "done": POLLS })));
        assert_eq!(recv(&before), Ok(json!({ "n": 1 })));
        assert_eq!(recv(&after), Ok(json!({ "n": 2 })));
        assert_eq!(
            ran(&shared.log),
            ["export export null", "echo {\"n\":1}", "export export null", "echo {\"n\":2}"],
            "the second export did not take its turn in order"
        );
        engine.close().unwrap();
    }

    /// An app with no request that runs with progress keeps the trait's default: an export asked
    /// of it answers `Unsupported` naming the method, reports nothing, and the engine serves on.
    #[test]
    fn an_app_without_a_progress_request_answers_unsupported_and_keeps_serving() {
        struct PlainApp;
        impl CraftApp for PlainApp {
            fn request(&mut self, _method: &str, params: Value) -> Result<Value> {
                Ok(params)
            }
        }
        let engine = Engine::start(PlainApp, GpuChoice::CpuOnly).unwrap();
        let (progress, answers) = queue_export(&engine, &CancelToken::new());
        assert_eq!(recv(&answers), Err(CraftError::unsupported("`export` does not run with progress in this app")));
        assert!(progress.none_yet(), "an app without the request reported progress");
        assert_eq!(engine.request("echo", json!({ "n": 1 })), Ok(json!({ "n": 1 })));
        engine.close().unwrap();
    }
}
