//! The engine actor: one thread per engine, calls answered in the order they were made, and a
//! panic inside the app answered as `Internal` with the session kept (plan §16).

use crate::Result;
use crate::app::CraftApp;
use crate::cancel::CancelToken;
use crate::error::CraftError;
use crate::export::{self, ExportCall, Finished, PROGRESS_INTERVAL};
use crate::folders::Folders;
use crate::frames::{FrameBytes, PixelFormat};
use crate::gpu::{GpuChoice, Retirement};
use crate::gpu_lifecycle::{GpuLifecycle, Slot};
use crate::journal::{Journal, Recovery};
use crate::platform::autorelease::pooled;
use crate::platform::cpu;
use crate::platform::memory::{give_back_freed_memory, give_back_freed_memory_when_it_runs_short};
use crate::preview::{Attaching, SurfaceMaker};
use crate::surface::Presented;
use crate::tasks::{TaskListener, Tasks};
use serde_json::Value;
use std::collections::VecDeque;
use std::panic::{self, AssertUnwindSafe};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, RwLock};
use std::thread::{self, JoinHandle, ThreadId};

/// The name every engine thread carries, so a thread listing of the host app shows the engine (plan §16).
/// Crate-visible so an export test checks its progress against this one name, not a copy of it.
pub(crate) const THREAD_NAME: &str = "craftbridge-engine";

/// The reason every call answers after [`Engine::close`], or loses the race to it.
const CLOSED: &str = "engine is closed";

/// The reason a call made from inside one of the engine's own calls is refused: the engine runs one
/// call at a time, so it could answer that call only after the call that made it, which is waiting
/// for the answer, and the two would wait for each other for ever.
const REENTERED: &str = "engine called from inside one of its own calls";

/// The answer when a panic's payload panics again as it is dropped, so its message cannot be read.
const PAYLOAD_PANICKED: &str = "a caught panic's payload panicked as it was dropped";

/// The reason a handled preview call naming another engine's slot is refused.
const FOREIGN_HANDLE: &str = "the preview handle names a slot of another engine";

/// The number the next engine of the process takes, which its preview handles carry.
static NEXT_ENGINE: AtomicU64 = AtomicU64::new(0);

/// A call to the engine thread and where to answer it. Each call carries its own answer channel,
/// used once: the channel a call is answered on is that call's alone, so an answer cannot reach a
/// waiting caller by mistake. An export carries its payload as one `ExportCall`, so everything the
/// export mechanism needs travels as one item and the export's own file owns it. A resume carries how many words that
/// the engine is to use its GPU no more had been said as it was asked.
pub(crate) enum Message {
    Request { method: String, params: Value, turn: PreviewTurn, answer: Answering<Value> },
    Frame { params: Value, format: PixelFormat, answer: Answering<FrameBytes> },
    Mcp { line: String, answer: Answering<Option<String>> },
    SuspendGpu { answer: Answering<()> },
    ResumeGpu { asked: u64, answer: Answering<Option<String>> },
    PreviewAttach { make: Attaching, turn: PreviewTurn, answer: Answering<()> },
    PreviewAttachSlot { make: Attaching, turn: PreviewTurn, answer: Answering<Receipt> },
    PreviewPresent { slot: Slot, params: Value, turn: PreviewTurn, answer: Answering<()> },
    PreviewPresentShown { slot: Slot, params: Value, turn: PreviewTurn, answer: Answering<Presented> },
    PreviewDetach { slot: Slot, turn: PreviewTurn, answer: Answering<()> },
    PreviewHolds { slot: Slot, turn: PreviewTurn, answer: Answering<bool> },
    Export { call: ExportCall },
    ListenForTasks { listener: Option<TaskListener>, answer: Answering<()> },
    Close,
}

/// How a preview call or a plain request ([`Engine::send_request`]) takes its turn on the engine's one thread
/// (plan §13, L3), so what prepares a preview's frame takes the turn that shows it. A long job — a method that
/// reports progress ([`Engine::request_with_progress`]: `export`, `template.render`, `contentFill.generate`)
/// — holds the thread until it ends, and the engine reaches its inbox meanwhile only at the job's progress
/// beats, one every [`crate::PROGRESS_INTERVAL`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum PreviewTurn {
    /// In the order the calls were made, as every call: behind the call the engine is running, a long
    /// job's whole length included, and behind every call made before it.
    #[default]
    InOrder,
    /// In order too, but never for a long job: a beat of a job that finds the call still waiting — the
    /// job was running when the call was made, or was made before it — answers it [`CraftError::Busy`],
    /// naming the job. The busy call ran nothing and leaves nothing queued: a surface attached stays
    /// attached, the session stays as it was, and its caller asks again. An `info` request is never busy,
    /// since a beat answers it in either turn. With no job running it answers as [`PreviewTurn::InOrder`].
    UnlessBusy,
}

/// One preview slot of an engine beside its default slot: what [`Engine::send_attach_preview_slot`]
/// answers, and what the handled calls name to act on that slot alone.
///
/// Each slot holds one surface, made and let go as the default slot's is: made on the engine's one
/// device, and dropped by the slot's own detach ([`Engine::send_detach_preview_slot`]), and with every
/// other slot's by [`Engine::suspend_gpu`], a device lost and the engine's end. A resume brings none
/// back. Every call that names no handle acts on the default slot alone, and
/// [`Engine::has_preview_surface`] answers for it alone.
///
/// A handle whose surface was let go names an empty slot for good: its detach answers `Ok`, its holding
/// check `false`, and its present the refusal the empty default slot's present answers
/// ([`crate::gpu_refusal`]). No later attach takes its slot, since each answers a slot no earlier one
/// had. Every handled call refuses a handle of another engine as [`CraftError::InvalidParams`], after
/// the refusals every call meets: one after close, and one from inside the engine's own calls. A
/// handle's holding check also answers `false`, never an error, once its surface was found lost or the
/// platform says the object behind it is gone ([`crate::surface::Swapchain::gone`]), where the default
/// slot's answers as [`Engine::has_preview_surface`] says.
///
/// A slot is reached only through its handle, so a handled attach's [`Answer`] holds its slot until its
/// caller reads the handle out of it. An attach whose caller has stopped waiting when the engine answers
/// it lets its slot go in the same step, before the next call, and an answer let go unread, however long
/// after the engine sent it, hands the engine a detach of its slot; neither touches another slot. Once
/// its caller has read the handle, the slot is the caller's until its detach. A caller whose owner of the
/// slot outlives the call keeps the slot's [`Receipt`] instead
/// ([`Engine::send_attach_preview_slot_receipt_of`]), which holds the slot until it is dropped.
///
/// A handle is a value, its two numbers, so it is copied, compared and handed across a boundary as they
/// are.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PreviewHandle {
    /// The engine whose slot it is: a number no other engine of the process has.
    pub engine: u64,
    /// The slot's number within that engine.
    pub slot: u64,
}

/// Where the engine thread sends one call's answer: a oneshot channel, whose receiving end a caller
/// either blocks on or awaits ([`Answer`]), so the engine thread's own send is what wakes either.
pub(crate) type Answering<T> = oneshot::Sender<Result<T>>;

/// The answer to one call the engine has accepted, which the engine thread sends once the call has
/// run.
///
/// [`Answer::wait`] blocks the calling thread until it comes; awaiting [`Answer::answered`] blocks no
/// thread, so a caller whose own thread must not block, an app's main thread behind the FFI, waits for
/// the engine's answer without a thread to wait on its behalf. Either way the call has already been
/// handed to the engine, in the order the calls were made, before the caller starts to wait. A call
/// the engine dropped unrun, because a close ran ahead of it in the queue, answers `engine is closed`,
/// never as though it ran.
#[must_use = "an answer says whether its call ran"]
pub struct Answer<T> {
    waiting: Waiting<T>,
}

/// What an [`Answer`] waits on: the answer itself, or a handled attach's [`Receipt`], read into its
/// handle as the answer is.
enum Waiting<T> {
    Plain(oneshot::Receiver<Result<T>>),
    Receipt(oneshot::Receiver<Result<Receipt>>, fn(Receipt) -> T),
}

/// A handled attach's slot, held: what [`Engine::send_attach_preview_slot_receipt_of`] answers, and what an
/// [`Answer`] reads the handle out of for the other handled attaches. Until it is read it holds its slot:
/// dropped unread, wherever it then is and on whatever thread, the engine's own among them, it hands the
/// engine a detach of that slot, as [`PreviewHandle`] says, straight into the engine's inbox, so no refusal
/// of a call made from inside the engine's own calls stops it. Slot numbers are never taken again, so a
/// detach that comes late reaches that slot alone, and one sent after the engine's end, which let every slot
/// go, is no error.
pub struct Receipt {
    handle: PreviewHandle,
    /// The engine's inbox, until the caller reads the handle.
    inbox: Option<Inbox>,
}

impl Receipt {
    /// The handle of the slot this receipt holds, which the handled calls name; the receipt still holds the slot.
    #[must_use]
    pub const fn handle(&self) -> PreviewHandle {
        self.handle
    }

    /// The handle, read: from here the slot is the caller's, and the receipt sends nothing.
    fn read(mut self) -> PreviewHandle {
        self.inbox = None;
        self.handle
    }
}

impl Drop for Receipt {
    fn drop(&mut self) {
        if let Some(inbox) = self.inbox.take() {
            // Nobody waits for the detach's own answer, and an engine already closed has let every slot go.
            let _ = inbox.send(Message::preview_detach_in(Slot::Handled(self.handle.slot), PreviewTurn::InOrder)(oneshot::channel().0));
        }
    }
}

/// What the engine thread makes each handled attach's [`Receipt`] of: the engine's number, which every
/// handle it answers carries, and its own way into the inbox, which a receipt let go unread sends its
/// detach through and the engine's end shuts.
pub(crate) struct Receipts {
    number: u64,
    inbox: Inbox,
}

impl Receipts {
    /// The receipt of the handled slot of this number.
    fn of(&self, slot: u64) -> Receipt {
        Receipt { handle: PreviewHandle { engine: self.number, slot }, inbox: Some(self.inbox.clone()) }
    }
}

/// A way into an engine's inbox, and the one place every call is sent through. Every send holds the
/// shutter's lock shared and is refused once the engine's end has shut the inbox, and the end shuts it
/// holding the lock alone, so every call sent before the shut is in the inbox when the end drains it and
/// none lands after: what a refused call carries, an attach's maker among them, goes back to its sender,
/// never into the inbox's own drop.
#[derive(Clone)]
pub(crate) struct Inbox {
    sender: Sender<Message>,
    shutter: Arc<Shutter>,
}

/// Whether the engine's end has shut its inbox, behind the lock every send and the shut take.
#[derive(Default)]
struct Shutter {
    shut: RwLock<bool>,
    /// What a test runs on the engine thread between the end's drain and the inbox's drop.
    #[cfg(test)]
    between_drain_and_drop: Mutex<Option<Box<dyn FnOnce() + Send>>>,
}

impl Inbox {
    /// A new inbox, and its receiving end, which only the engine thread holds.
    fn new() -> (Inbox, Receiver<Message>) {
        let (sender, incoming) = mpsc::channel();
        (Inbox { sender, shutter: Arc::default() }, incoming)
    }

    /// Put `message` in the inbox, or hand it back when the end has shut it or the engine thread has
    /// gone.
    pub(crate) fn send(&self, message: Message) -> Result<(), mpsc::SendError<Message>> {
        let shut = self.shutter.shut.read().unwrap_or_else(PoisonError::into_inner);
        if *shut {
            return Err(mpsc::SendError(message));
        }
        self.sender.send(message)
    }

    /// Refuse every send from now on. The shut waits for every send under way, so a call sent before it
    /// is in the inbox, and none lands after it.
    fn shut(&self) {
        *self.shutter.shut.write().unwrap_or_else(PoisonError::into_inner) = true;
    }
}

impl<T> Answer<T> {
    /// Block until the engine answers.
    pub fn wait(self) -> Result<T> {
        match self.waiting {
            Waiting::Plain(waiting) => answer_of(waiting),
            Waiting::Receipt(waiting, read) => answer_of(waiting).map(read),
        }
    }

    /// The engine's answer, awaited without blocking a thread. Any executor drives it, none needed of
    /// its own: the engine thread's send wakes whoever polls it.
    pub async fn answered(self) -> Result<T> {
        match self.waiting {
            Waiting::Plain(waiting) => waiting.await.map_err(|_| closed())?,
            Waiting::Receipt(waiting, read) => waiting.await.map_err(|_| closed())?.map(read),
        }
    }
}

impl Message {
    /// A plain call of `method`, built once the engine gives it the channel its answer goes back on.
    pub(crate) fn request(method: &str, params: Value, turn: PreviewTurn) -> impl FnOnce(Answering<Value>) -> Message {
        let method = method.to_string();
        move |answer| Message::Request { method, params, turn, answer }
    }

    /// A frame call, built once the engine gives it the channel its answer goes back on.
    pub(crate) fn frame(params: Value, format: PixelFormat) -> impl FnOnce(Answering<FrameBytes>) -> Message {
        move |answer| Message::Frame { params, format, answer }
    }

    /// One line of the app's MCP transport, built once the engine gives it the channel its answer goes
    /// back on: the one line the app replies with, or none for a line that needs no reply (a
    /// notification).
    pub(crate) fn mcp(line: &str) -> impl FnOnce(Answering<Option<String>>) -> Message {
        let line = line.to_string();
        move |answer| Message::Mcp { line, answer }
    }

    /// The call that gives the GPU up for the background, built once the engine gives it the channel
    /// its answer goes back on.
    pub(crate) fn suspend_gpu() -> impl FnOnce(Answering<()>) -> Message {
        |answer| Message::SuspendGpu { answer }
    }

    /// The call that asks for the GPU again, made with `asked` words said that the engine is to use none, built
    /// once the engine gives it the channel its answer goes back on.
    pub(crate) fn resume_gpu(asked: u64) -> impl FnOnce(Answering<Option<String>>) -> Message {
        move |answer| Message::ResumeGpu { asked, answer }
    }

    /// Attaching the preview surface in the default slot, built once the engine gives it the channel
    /// its answer goes back on: the platform's call to make its surface, run on the engine thread where
    /// the device is (§20).
    pub(crate) fn preview_attach(make: impl Into<Attaching>, turn: PreviewTurn) -> impl FnOnce(Answering<()>) -> Message {
        let make = make.into();
        move |answer| Message::PreviewAttach { make, turn, answer }
    }

    /// Attaching the preview surface in a new slot, built as [`Message::preview_attach`] is.
    pub(crate) fn preview_attach_slot(make: impl Into<Attaching>, turn: PreviewTurn) -> impl FnOnce(Answering<Receipt>) -> Message {
        let make = make.into();
        move |answer| Message::PreviewAttachSlot { make, turn, answer }
    }

    /// One `present` call on the default slot, built once the engine gives it the channel its answer
    /// goes back on.
    pub(crate) fn preview_present(params: Value, turn: PreviewTurn) -> impl FnOnce(Answering<()>) -> Message {
        Self::preview_present_in(Slot::Default, params, turn)
    }

    /// [`Message::preview_present`] on `slot`.
    pub(crate) fn preview_present_in(slot: Slot, params: Value, turn: PreviewTurn) -> impl FnOnce(Answering<()>) -> Message {
        move |answer| Message::PreviewPresent { slot, params, turn, answer }
    }

    /// The same call as [`Message::PreviewPresent`] answered with what the surface did with the frame,
    /// instead of answering nothing at all (§16, §17), on the default slot, built once the engine gives
    /// it the channel its answer goes back on.
    pub(crate) fn preview_present_shown(params: Value, turn: PreviewTurn) -> impl FnOnce(Answering<Presented>) -> Message {
        Self::preview_present_shown_in(Slot::Default, params, turn)
    }

    /// [`Message::preview_present_shown`] on `slot`.
    pub(crate) fn preview_present_shown_in(slot: Slot, params: Value, turn: PreviewTurn) -> impl FnOnce(Answering<Presented>) -> Message {
        move |answer| Message::PreviewPresentShown { slot, params, turn, answer }
    }

    /// Emptying the default preview slot, built once the engine gives it the channel its answer goes
    /// back on.
    pub(crate) fn preview_detach(turn: PreviewTurn) -> impl FnOnce(Answering<()>) -> Message {
        Self::preview_detach_in(Slot::Default, turn)
    }

    /// [`Message::preview_detach`] on `slot`.
    pub(crate) fn preview_detach_in(slot: Slot, turn: PreviewTurn) -> impl FnOnce(Answering<()>) -> Message {
        move |answer| Message::PreviewDetach { slot, turn, answer }
    }

    /// Asking whether the engine holds a preview surface in the default slot, built once the engine
    /// gives it the channel its answer goes back on.
    pub(crate) fn preview_holds(turn: PreviewTurn) -> impl FnOnce(Answering<bool>) -> Message {
        Self::preview_holds_in(Slot::Default, turn)
    }

    /// [`Message::preview_holds`] on `slot`.
    pub(crate) fn preview_holds_in(slot: Slot, turn: PreviewTurn) -> impl FnOnce(Answering<bool>) -> Message {
        move |answer| Message::PreviewHolds { slot, turn, answer }
    }
}

/// A handle to one engine: its own thread, and its own session of a [`CraftApp`].
///
/// Two engines in one app are allowed, each with its own thread and session (plan §16). A handle is
/// `Send + Sync`, so every thread of the app calls the same engine through it.
///
/// Dropping a handle closes the engine, as [`Engine::close`] does: the session ends and the thread is
/// joined before the drop returns, so nothing the session holds outlives the handle.
pub struct Engine {
    /// The actor's inbox. `close` takes it, so a call after close is refused here, in the caller's
    /// thread, without waiting for the engine (plan §16: a call after close is `Internal`).
    inbox: Mutex<Option<Inbox>>,
    /// The engine thread, answering with how its session ended. The first close from outside the
    /// engine's own calls takes it and joins it while holding the lock, so a racing close returns only
    /// once the thread has stopped.
    thread: Mutex<Option<JoinHandle<Result<()>>>>,
    /// Set once a close has begun. Every export reads it beside its caller's token, when it starts
    /// and at each progress beat, so a close stops the export running and every export waiting
    /// behind it as a cancel does (plan §16 behaviour 4). It is the engine's own flag rather than the
    /// callers' tokens, which a caller may share with work on another engine that this close must
    /// not stop.
    closing: CancelToken,
    /// The engine thread's id, so a call from inside one of the engine's own calls is told apart.
    id: ThreadId,
    /// The engine's number among the process's engines, which every [`PreviewHandle`] it answers
    /// carries, so a handle of another engine is told apart.
    number: u64,
    /// The word that the engine is to use its GPU no more, which reaches it with no turn ([`Engine::retire_gpu`]).
    retirement: Retirement,
    /// What the start did about the pending-export journal it found (empty for an engine started
    /// without folders, which keeps no journal).
    recovery: Recovery,
}

impl Engine {
    /// Start one engine with no folders: spawn its thread, and there ask for the GPU `gpu` allows,
    /// before the first call it makes (plan §16 behaviour 1, §17). What `app` builds for the device
    /// ([`CraftApp::prepare_gpu`]) is built beside the engine, which answers calls and renders on the
    /// CPU meanwhile and hands the app its GPU between two of them; `info.gpu` says until then that the
    /// GPU is starting ([`crate::GPU_STARTING`]). A method that reports progress waits for it instead,
    /// so what an export renders on never depends on how early it was asked. A device that
    /// cannot be had, or that the app cannot take, is no failure to start: the engine runs on the CPU
    /// and `info.gpu` says why. Every start names its `gpu`, so no engine stays on the CPU because
    /// its caller did not choose. It keeps no pending-export journal, so a kill mid-export leaves its
    /// partial files and a call it answers `Cancelled` leaves what its app wrote: an app's own engine
    /// starts in its folders, with [`Engine::start_in_with`] (or [`Engine::start_in`] for an app
    /// already built). Like every start, it first refuses a processor the build cannot run on (see
    /// [`Engine::start_in_with`]).
    ///
    /// # Errors
    ///
    /// [`CraftError::Unsupported`] on a processor the build cannot run on, or when the thread itself
    /// cannot start; a session that fails to build is the app crate's own `start` to judge.
    pub fn start<A: CraftApp + 'static>(app: A, gpu: GpuChoice) -> Result<Engine> {
        Self::launch(None, || Ok(app), gpu)
    }

    /// Start one engine in the app's `folders` on the GPU `gpu` allows, for an app already built:
    /// first refuse a processor the build cannot run on, as every start does (see
    /// [`Engine::start_in_with`]), then prepare the folders, deal with the files the pending-export
    /// journal still lists (deleting those an export the system killed was writing) and clear it, then
    /// start the engine's thread as [`Engine::start`] does, with every export from then on journaled
    /// (plan §16, D-17). What the journal step did is [`Engine::recovery`]; a journal it cannot read
    /// or a file it cannot delete never fails the start. The app is already built, so an app crate
    /// whose build runs the Craft app's own code starts with [`Engine::start_in_with`] instead.
    ///
    /// # Errors
    ///
    /// What [`Engine::start`] refuses, or what [`Folders::prepare`] refuses.
    pub fn start_in<A: CraftApp + 'static>(folders: &Folders, app: A, gpu: GpuChoice) -> Result<Engine> {
        Self::launch(Some(folders), || Ok(app), gpu)
    }

    /// Start as [`Engine::start_in`] does, building the app here, from the same `folders`, once the
    /// start has checked that the processor can run it and has prepared them, so `build` is handed
    /// folders that exist. This is the start every app crate's constructor makes: on an Android arm64
    /// phone whose processor lacks half-precision arithmetic (FEAT_FP16, which the library is built
    /// for) the start is refused as [`CraftError::Unsupported`], in words that name the missing
    /// feature, before `build` runs and before the folders are touched, so no Craft app code runs
    /// there. The check reads the kernel's
    /// capability bits, since the compiler's own feature detection reads true on a build that has the
    /// feature compiled in. iOS and the x86_64 emulator take no half-precision path and have no floor.
    ///
    /// # Errors
    ///
    /// What [`Engine::start_in`] refuses, and whatever `build` fails with.
    pub fn start_in_with<A: CraftApp + 'static>(folders: &Folders, build: impl FnOnce(&Folders) -> Result<A>, gpu: GpuChoice) -> Result<Engine> {
        Self::launch(Some(folders), || build(folders), gpu)
    }

    /// What the start did about the pending-export journal.
    #[must_use]
    pub fn recovery(&self) -> &Recovery {
        &self.recovery
    }

    /// Every start's one path: the processor check first, so nothing else runs on a processor the
    /// build cannot run on; then the folders, so an app built here is built from folders that exist,
    /// which is also how an app crate's tests see that its app is built inside a start that checked
    /// first; then the app, built where the start says; then the journal; then the hardware decoders,
    /// registered from what the platform answers (plan §18): on Android the codec list the app handed over
    /// before it started, so a start there with no list leaves every stream to the software decoders; then
    /// the ask to be told when memory runs short, which an engine at rest has to act on too; then the thread.
    fn launch<A: CraftApp + 'static>(folders: Option<&Folders>, build: impl FnOnce() -> Result<A>, gpu: GpuChoice) -> Result<Engine> {
        cpu::require_fp16(cpu::kernel_hwcap())?;
        let prepared = match folders {
            Some(folders) => Some((folders, folders.prepare()?)),
            None => None,
        };
        let app = build()?;
        let (journal, recovery) = match prepared {
            Some((folders, confinement)) => {
                let journal = Journal::new(folders, &confinement)?;
                let recovery = journal.recover();
                (Some(journal), recovery)
            }
            None => (None, Recovery::default()),
        };
        craftbridge_media::register(true);
        give_back_freed_memory_when_it_runs_short();
        Self::spawn(app, journal, recovery, gpu)
    }

    fn spawn<A: CraftApp + 'static>(app: A, journal: Option<Journal>, recovery: Recovery, gpu: GpuChoice) -> Result<Engine> {
        let (inbox, incoming) = Inbox::new();
        let closing = CancelToken::new();
        // Wraps only after 2^64 engines of one process, which no app starts.
        let number = NEXT_ENGINE.fetch_add(1, Ordering::Relaxed);
        let receipts = Receipts { number, inbox: inbox.clone() };
        let retirement = Retirement::default();
        let thread = thread::Builder::new()
            .name(THREAD_NAME.to_string())
            .spawn({
                let (closing, retirement) = (closing.clone(), retirement.clone());
                move || {
                    let mut app: Box<dyn CraftApp> = Box::new(app);
                    let gpu = GpuLifecycle::start(&mut *app, gpu, retirement);
                    run(app, incoming, closing, journal, gpu, receipts)
                }
            })
            .map_err(|error| CraftError::internal(format!("cannot start the engine thread: {error}")))?;
        Ok(Engine { id: thread.thread().id(), number, inbox: Mutex::new(Some(inbox)), thread: Mutex::new(Some(thread)), closing, retirement, recovery })
    }

    /// Make one call and wait for the engine's answer.
    ///
    /// This blocks the calling thread until the engine answers; [`Engine::send_request`] makes the
    /// same call and hands back its [`Answer`] to await instead, which is how the FFI layer keeps an
    /// app's main thread from blocking (plan §14, §20). The call runs on the engine thread in the
    /// order the calls were made, and a panic inside the app is answered as [`CraftError::Internal`]
    /// — this call never returns a panic and never stops the session. A call made from inside one of
    /// this engine's own calls is refused with `Internal` at once rather than waiting for itself.
    pub fn request(&self, method: &str, params: Value) -> Result<Value> {
        self.send_request(method, params, PreviewTurn::default())?.wait()
    }

    /// Hand [`Engine::request`]'s call to the engine, to take its turn as `turn` says, and answer with its
    /// [`Answer`], without waiting for it. The call is in the engine's queue when this returns, so calls
    /// handed over one after another run in that order however their answers are waited for.
    ///
    /// # Errors
    ///
    /// What [`Engine::request`] refuses before the call reaches the engine: a call after close, or one
    /// made from inside one of the engine's own calls.
    pub fn send_request(&self, method: &str, params: Value, turn: PreviewTurn) -> Result<Answer<Value>> {
        self.send(Message::request(method, params, turn))
    }

    /// Make one long call that reports progress and can be cancelled, and wait for the engine's
    /// answer (plan §16, §19). It waits its turn as any call does, then runs on the app's
    /// [`CraftApp::request_with_progress`]; while it runs the engine answers only progress, cancel,
    /// `info` and, as busy, a call that asked not to wait ([`PreviewTurn::UnlessBusy`]) (plan §13, L3). Progress arrives on `on_progress`, on the engine thread, as the app
    /// reports it, and a listener that fails is ignored, so a panicking listener never stops the
    /// export (plan §16's edge case). A cancel is `cancel` set from any thread, needing no call to
    /// the engine: the app is told to stop at its next report, and the call answers
    /// [`CraftError::Cancelled`]; one set after the app's last report is read as the app's call
    /// returns, and answers that in place of a success; a token already set when the export's turn
    /// comes answers it without running. On an engine started in the app's folders
    /// ([`Engine::start_in`]) a call
    /// answered `Cancelled` leaves none of the files its app listed for it and wrote, nor a folder
    /// made for them that then holds nothing, deleted by the pending-export journal's rules whenever
    /// the stop landed: a listed file still as it was when listed stays, a file the disk will not let
    /// go of is answered as [`CraftError::Io`], naming it, and a folder it will not remove, which then
    /// holds nothing of the call, stays for the next start. An `info` call made meanwhile is answered
    /// at the export's next report with the state the app described when the export began. Every
    /// other call waits in the order it was made until the export ends. A call made from inside one
    /// of this engine's own calls is refused with `Internal` at once, as [`Engine::request`] does.
    pub fn request_with_progress<F>(&self, method: &str, params: Value, on_progress: F, cancel: &CancelToken) -> Result<Value>
    where
        F: FnMut(u64, u64, Option<f64>) + Send + 'static,
    {
        self.send_request_with_progress(method, params, on_progress, cancel)?.wait()
    }

    /// Hand [`Engine::request_with_progress`]'s export to the engine and answer with its [`Answer`],
    /// without waiting for it, as [`Engine::send_request`] does for a plain call. Progress and cancel
    /// work as they do there.
    ///
    /// # Errors
    ///
    /// What [`Engine::send_request`] refuses.
    pub fn send_request_with_progress<F>(&self, method: &str, params: Value, on_progress: F, cancel: &CancelToken) -> Result<Answer<Value>>
    where
        F: FnMut(u64, u64, Option<f64>) + Send + 'static,
    {
        self.send(ExportCall::message(method, params, on_progress, cancel))
    }

    /// [`Engine::send_request_with_progress`] for a caller that can still be cancelled once the engine has
    /// answered: a success comes with the files the export wrote, which the caller keeps as it takes the
    /// answer, or takes back when it was cancelled by then ([`FinishedFiles`]).
    ///
    /// # Errors
    ///
    /// What [`Engine::send_request`] refuses.
    ///
    /// [`FinishedFiles`]: crate::FinishedFiles
    pub fn send_request_with_progress_holding_files<F>(&self, method: &str, params: Value, on_progress: F, cancel: &CancelToken) -> Result<Answer<Finished>>
    where
        F: FnMut(u64, u64, Option<f64>) + Send + 'static,
    {
        self.send(ExportCall::message_holding_files(method, params, on_progress, cancel))
    }

    /// Render one frame as `format` and wait for the engine's answer (plan §14, §16). It is the
    /// call of a frame, which binary pixels need because `request`'s JSON cannot carry them: it
    /// waits its turn as any call does, runs on the app's [`CraftApp::frame`], and so waits behind
    /// an export in the order it was made (plan §13, L3). A panic inside the app is answered as
    /// [`CraftError::Internal`] and the session stays, and a call made from inside one of this
    /// engine's own calls is refused with `Internal` at once, as [`Engine::request`] does.
    pub fn frame(&self, params: Value, format: PixelFormat) -> Result<FrameBytes> {
        self.send_frame(params, format)?.wait()
    }

    /// Hand [`Engine::frame`]'s call to the engine and answer with its [`Answer`], without waiting for
    /// it, as [`Engine::send_request`] does for a plain call.
    ///
    /// # Errors
    ///
    /// What [`Engine::send_request`] refuses.
    pub fn send_frame(&self, params: Value, format: PixelFormat) -> Result<Answer<FrameBytes>> {
        self.send(Message::frame(params, format))
    }

    /// Hand one line of the app's MCP transport to the engine and wait for its reply: the app's
    /// [`CraftApp::mcp`], run on the engine thread in the order the calls were made, so the MCP
    /// endpoint and [`Engine::request`] act on one session. `Ok(None)` is a line that needs no reply.
    /// A line is no exception to export waiting: one made during an export waits behind it in the
    /// order it was made (plan §13, L3).
    ///
    /// Refused and failed as [`Engine::request`] is: a call after close, one made from inside one of
    /// the engine's own calls, and a panic inside the app all answer `Internal` rather than as a
    /// reply, since a reply the app never wrote must not read as one.
    pub fn mcp(&self, line: &str) -> Result<Option<String>> {
        self.send_mcp(line)?.wait()
    }

    /// Hand [`Engine::mcp`]'s line to the engine and answer with its [`Answer`], without waiting for
    /// it, as [`Engine::send_request`] does for a plain call.
    ///
    /// # Errors
    ///
    /// What [`Engine::send_request`] refuses.
    pub fn send_mcp(&self, line: &str) -> Result<Answer<Option<String>>> {
        self.send(Message::mcp(line))
    }

    /// Give the GPU up and wait for the engine to have done it (plan §14, §17, L7): the app's device,
    /// the engine's own handle to it and every preview surface made on it, so nothing of the engine can
    /// submit GPU work while the app is in the background, which iOS ends an app for. Every render
    /// answers on the CPU until [`Engine::resume_gpu`], and a preview comes back only when the app
    /// attaches its surface again ([`Engine::attach_preview`]). It waits its turn as any call does, so
    /// the calls made before it have run, and suspending twice is not an error. One made during
    /// an export waits for the export to end (plan §16 behaviour 3), since the engine cannot reach the
    /// session while the export runs: the export renders on the device it started on until then, unless the engine is
    /// told at once to use it no more ([`Engine::retire_gpu`]). One made
    /// while the GPU is starting ends the start: it waits for the program being compiled for the device,
    /// which nothing can stop, for a second at the most, and for no other. The device has no work once this
    /// answers. That is so too for one made during an export that still waits for the GPU, which then renders
    /// on the CPU: it goes before the calls that wait for the export, so a present among them finds no device.
    ///
    /// # Errors
    ///
    /// What [`Engine::send_request`] refuses, and `Internal` when a preview surface panicked as it went,
    /// or the app's own `drop_gpu` panicked; the GPU is given up either way.
    pub fn suspend_gpu(&self) -> Result<()> {
        self.send_suspend_gpu()?.wait()
    }

    /// Hand [`Engine::suspend_gpu`]'s call to the engine and answer with its [`Answer`], without
    /// waiting for it, as [`Engine::send_request`] does for a plain call.
    ///
    /// # Errors
    ///
    /// What [`Engine::send_request`] refuses.
    pub fn send_suspend_gpu(&self) -> Result<Answer<()>> {
        self.send(Message::suspend_gpu())
    }

    /// Tell the engine to use its GPU no more, from any thread and at once, whatever the engine runs. An app says so
    /// the moment its system takes the GPU from it, as iOS does once the app is in the background: a command handed to
    /// the GPU there ends in an error that reaches nobody, and what is read back is whatever was there before. The call
    /// takes no turn and waits for nothing, so it answers while an export runs, from inside one of the engine's own
    /// calls, and once the engine is closed.
    ///
    /// The render under way takes no picture from the GPU from then on. The app hears of it as it hears of a device
    /// that failed ([`GpuFailure::tell`]): what it still waits for from the device is refused, and it draws that
    /// picture and every later one on the CPU. The engine lets go of the device before its next call, and of every
    /// preview surface with it, and `info.gpu` then says what it says after [`Engine::suspend_gpu`], since nothing
    /// failed. A GPU that is starting is given up as well, and an export that waits for it renders on the CPU. A
    /// [`Engine::resume_gpu`] made afterwards asks for a device again, and one made before this and not answered yet
    /// asks for none. Said twice, or to an engine on the CPU, it changes nothing.
    ///
    /// The device itself, and the memory the engine's renders hold on it, go only at the engine's next call. So an app
    /// that leaves for the background makes a [`Engine::suspend_gpu`] too, which is that call.
    ///
    /// [`GpuFailure::tell`]: crate::GpuFailure::tell
    pub fn retire_gpu(&self) {
        self.retirement.say();
    }

    /// Ask for a device again as the start did and wait for the engine to have one (plan §14, §17),
    /// answering `None` once a device came and the CPU note when none did. What the app builds for the
    /// device is built beside the engine as at the start ([`Engine::start`]): renders answer on the CPU
    /// until it is, a surface can be attached at once, and `info.gpu` names what became of it. An engine
    /// that never suspended, or that holds a device already, keeps it. No
    /// device is no failure: the app is handed the CPU note `info.gpu` reports and the engine stays
    /// on the CPU, so the caller hears it as an answer, never as an error.
    ///
    /// # Errors
    ///
    /// What [`Engine::send_request`] refuses, `Internal` when the app panicked, and what the app
    /// answers when it cannot take a device it builds nothing for beforehand (an engine that failed so
    /// stays on the CPU, and a later resume asks again; a build that fails beside the engine leaves it so
    /// too, with its reason in `info.gpu`, and with the device where that still works, so previews go on).
    pub fn resume_gpu(&self) -> Result<Option<String>> {
        self.send_resume_gpu()?.wait()
    }

    /// Hand [`Engine::resume_gpu`]'s call to the engine and answer with its [`Answer`], without
    /// waiting for it, as [`Engine::send_request`] does for a plain call.
    ///
    /// # Errors
    ///
    /// What [`Engine::send_request`] refuses.
    pub fn send_resume_gpu(&self) -> Result<Answer<Option<String>>> {
        self.send(Message::resume_gpu(self.retirement.said()))
    }

    /// Attach the surface `make` builds as this engine's preview in its default slot, and wait for the
    /// engine's answer (plan §16, §20); [`PreviewHandle`] says what other slots there are. `make` — a
    /// platform's call, holding the app's layer, window or texture — runs on the engine thread on the
    /// device the engine holds, the one device the preview and every frame it shows are made on: an engine on the CPU, whether it chose so, found no device or gave its
    /// device up for the background, answers `Gpu` saying there is nothing to preview on, as a
    /// surface whose handle the platform cannot use answers at this call rather than at the first
    /// frame. An engine whose device failed while its GPU started asks for another here, or at a present, to
    /// show on. Attaching again replaces the surface attached, which is given up before the new one is
    /// made: that is how a lost one is given up and a new one taken, and an attach that fails leaves
    /// no surface attached. The surface goes with the device on a failure and on
    /// [`Engine::suspend_gpu`], and an app attaches it again once the device is back. It waits its
    /// turn as any call does, and a call made from inside one of this engine's own calls is refused
    /// with `Internal` at once, as [`Engine::request`] does. An attach that names the object its surface is
    /// made of ([`Engine::send_attach_preview_of`]) is refused while another slot holds it, as [`Attaching`]
    /// says.
    pub fn attach_preview(&self, make: SurfaceMaker) -> Result<()> {
        self.send_attach_preview(make, PreviewTurn::default())?.wait()
    }

    /// Hand [`Engine::attach_preview`]'s attach to the engine, to take its turn as `turn` says, and
    /// answer with its [`Answer`], without waiting for it, as [`Engine::send_request`] does for a plain
    /// call.
    ///
    /// # Errors
    ///
    /// What [`Engine::send_request`] refuses.
    pub fn send_attach_preview(&self, make: SurfaceMaker, turn: PreviewTurn) -> Result<Answer<()>> {
        self.send_attach_preview_of(make.into(), turn)
    }

    /// Hand [`Engine::send_attach_preview`]'s attach to the engine for the object `attaching` names, as
    /// [`Attaching`] says.
    ///
    /// # Errors
    ///
    /// What [`Engine::send_request`] refuses.
    pub fn send_attach_preview_of(&self, attaching: Attaching, turn: PreviewTurn) -> Result<Answer<()>> {
        self.send(Message::preview_attach(attaching, turn))
    }

    /// Draw one preview frame and wait for the engine's answer (plan §14, §16, §17). The call runs
    /// on the app's [`CraftApp::present`] with the default slot's surface, so it waits behind an export
    /// in the order it was made, as every other call (plan §13, L3). With no device — the engine on
    /// the CPU, or the GPU dropped, and its surface with it — it is refused as an attach is, and with a
    /// device and no surface attached — never attached, after an attach that failed or after
    /// [`Engine::detach_preview`] — it answers [`CraftError::Gpu`] `{ "no surface" }`, in the one order
    /// [`crate::gpu_refusal`] writes; the session is untouched either way, and so it is by a
    /// surface that is lost or fails: §17's answers, none of them a panic,
    /// none of them the session's end. A panic inside the app is answered as [`CraftError::Internal`]
    /// and the session stays, and a call made from inside one of this engine's own calls is refused
    /// with `Internal` at once.
    pub fn present(&self, params: Value) -> Result<()> {
        self.send_present(params, PreviewTurn::default())?.wait()
    }

    /// Hand [`Engine::present`]'s call to the engine, to take its turn as `turn` says, and answer with
    /// its [`Answer`], without waiting for it, as [`Engine::send_request`] does for a plain call.
    ///
    /// # Errors
    ///
    /// What [`Engine::send_request`] refuses.
    pub fn send_present(&self, params: Value, turn: PreviewTurn) -> Result<Answer<()>> {
        self.send(Message::preview_present(params, turn))
    }

    /// Draw one preview frame as [`Engine::present`] does, and answer what the surface did with it:
    /// [`Presented::Shown`] when the surface took the frame and queued it for display,
    /// [`Presented::Skipped`] when it took none (plan §16, §17) — [`Presented`] says what each answer
    /// means and how far it reaches. The call is [`Engine::present`] in every other way: the same
    /// place in the queue, the same answers of `Gpu` and `Internal`, the same session kept, and a
    /// caller that does not ask what became of its frame reads [`Engine::present`] and hears the
    /// answer it has always heard.
    pub fn present_shown(&self, params: Value) -> Result<Presented> {
        self.send_present_shown(params, PreviewTurn::default())?.wait()
    }

    /// Hand [`Engine::present_shown`]'s call to the engine, to take its turn as `turn` says, and answer
    /// with its [`Answer`], without waiting for it, as [`Engine::send_request`] does for a plain call.
    ///
    /// # Errors
    ///
    /// What [`Engine::send_request`] refuses.
    pub fn send_present_shown(&self, params: Value, turn: PreviewTurn) -> Result<Answer<Presented>> {
        self.send(Message::preview_present_shown(params, turn))
    }

    /// Empty the preview surface and wait for the engine's answer: the surface, the platform
    /// handle it holds and its frame upload are dropped on the engine thread, behind the same
    /// guard as a call (§16), bar a swapchain the platform is still configuring past the engine's
    /// bound, which goes as [`crate::preview`] says. Every present then answers `{ "no surface" }`
    /// until a new surface is attached (§17). Detaching with nothing attached answers `Ok`: it is
    /// what a detach does.
    pub fn detach_preview(&self) -> Result<()> {
        self.send_detach_preview(PreviewTurn::default())?.wait()
    }

    /// Hand [`Engine::detach_preview`]'s call to the engine, to take its turn as `turn` says, and
    /// answer with its [`Answer`], without waiting for it, as [`Engine::send_request`] does for a plain
    /// call.
    ///
    /// # Errors
    ///
    /// What [`Engine::send_request`] refuses.
    pub fn send_detach_preview(&self, turn: PreviewTurn) -> Result<Answer<()>> {
        self.send(Message::preview_detach(turn))
    }

    /// Ask the engine whether it holds a preview surface in its default slot right now, and wait for
    /// its answer: from the moment a surface is attached ([`Engine::attach_preview`]) until one is
    /// given up ([`Engine::detach_preview`]), or the GPU goes with it — on [`Engine::suspend_gpu`] or
    /// on a device lost. A preview call asks this and skips its attach only while the answer is yes and
    /// the surface held is its own, so an attach runs on the engine's own hold, not on a copy of the
    /// fact kept by the caller (plan §16, §17, §22, §23). The query runs on the engine thread as
    /// every call does, behind the settling of a device that failed since the last call, so it
    /// answers of the device the engine truly holds, never of one it has given up.
    pub fn has_preview_surface(&self) -> Result<bool> {
        self.send_has_preview_surface(PreviewTurn::default())?.wait()
    }

    /// Hand [`Engine::has_preview_surface`]'s query to the engine, to take its turn as `turn` says, and
    /// answer with its [`Answer`], without waiting for it, as [`Engine::send_request`] does for a plain
    /// call.
    ///
    /// # Errors
    ///
    /// What [`Engine::send_request`] refuses.
    pub fn send_has_preview_surface(&self, turn: PreviewTurn) -> Result<Answer<bool>> {
        self.send(Message::preview_holds(turn))
    }

    /// Tell `listener` of each background task the app lands from now on, in place of the listener told so
    /// far, and wait for the engine to have taken it; `None` tells nobody (plan §16). Each record is the app's
    /// own, told once, on the engine thread between two calls, as [`CraftApp::tick`] says. The tasks land
    /// whether a listener is set or not, and one that landed before this call is not told to `listener`. The
    /// call waits its turn as any call does, so once it has answered, the listener it replaced hears nothing
    /// more, and none hears anything once the engine is closed. A listener that panics misses that record
    /// alone.
    pub fn listen_for_tasks(&self, listener: Option<TaskListener>) -> Result<()> {
        self.send_listen_for_tasks(listener)?.wait()
    }

    /// Hand [`Engine::listen_for_tasks`]'s call to the engine and answer with its [`Answer`], without waiting
    /// for it, as [`Engine::send_request`] does for a plain call.
    ///
    /// # Errors
    ///
    /// What [`Engine::send_request`] refuses.
    pub fn send_listen_for_tasks(&self, listener: Option<TaskListener>) -> Result<Answer<()>> {
        self.send(|answer| Message::ListenForTasks { listener, answer })
    }

    /// Hand an attach of the surface `make` builds in a new preview slot to the engine, to take its turn
    /// as `turn` says, and answer with its [`Answer`]: the [`PreviewHandle`] of the slot, which says what
    /// a slot is. The surface is made as [`Engine::attach_preview`] makes the default slot's, with every
    /// refusal of it, and an attach that is refused makes no slot; every other slot keeps its surface.
    ///
    /// # Errors
    ///
    /// What [`Engine::send_request`] refuses.
    pub fn send_attach_preview_slot(&self, make: SurfaceMaker, turn: PreviewTurn) -> Result<Answer<PreviewHandle>> {
        self.send_attach_preview_slot_of(make.into(), turn)
    }

    /// Hand [`Engine::send_attach_preview_slot`]'s attach to the engine for the object `attaching` names,
    /// as [`Attaching`] says.
    ///
    /// # Errors
    ///
    /// What [`Engine::send_request`] refuses.
    pub fn send_attach_preview_slot_of(&self, attaching: Attaching, turn: PreviewTurn) -> Result<Answer<PreviewHandle>> {
        self.send_attach_slot(attaching, turn, Receipt::read)
    }

    /// Hand [`Engine::send_attach_preview_slot_of`]'s attach to the engine, and answer its slot's [`Receipt`]
    /// unread, which holds the slot until it is dropped: for a caller whose owner of the slot outlives the
    /// call, as a foreign caller's object does, so no path between the engine's answer and that owner can
    /// leave the slot with nobody to let it go.
    ///
    /// # Errors
    ///
    /// What [`Engine::send_request`] refuses.
    pub fn send_attach_preview_slot_receipt_of(&self, attaching: Attaching, turn: PreviewTurn) -> Result<Answer<Receipt>> {
        self.send_attach_slot(attaching, turn, std::convert::identity)
    }

    /// Hand a handled attach of the object `attaching` names to the engine, and answer what `read` makes of its
    /// slot's [`Receipt`] once the engine answers.
    fn send_attach_slot<T>(&self, attaching: Attaching, turn: PreviewTurn, read: fn(Receipt) -> T) -> Result<Answer<T>> {
        Ok(Answer { waiting: Waiting::Receipt(self.submit(Message::preview_attach_slot(attaching, turn))?, read) })
    }

    /// Hand [`Engine::send_present`]'s call to the engine on the slot `handle` names, as
    /// [`PreviewHandle`] says, in place of the default slot.
    ///
    /// # Errors
    ///
    /// What [`Engine::send_request`] refuses, and a handle of another engine ([`PreviewHandle`]).
    pub fn send_present_slot(&self, handle: PreviewHandle, params: Value, turn: PreviewTurn) -> Result<Answer<()>> {
        self.send_slot_call(handle, |slot| Message::preview_present_in(slot, params, turn))
    }

    /// Hand [`Engine::send_present_shown`]'s call to the engine on the slot `handle` names, as
    /// [`PreviewHandle`] says, in place of the default slot.
    ///
    /// # Errors
    ///
    /// What [`Engine::send_request`] refuses, and a handle of another engine ([`PreviewHandle`]).
    pub fn send_present_shown_slot(&self, handle: PreviewHandle, params: Value, turn: PreviewTurn) -> Result<Answer<Presented>> {
        self.send_slot_call(handle, |slot| Message::preview_present_shown_in(slot, params, turn))
    }

    /// Hand [`Engine::send_detach_preview`]'s call to the engine on the slot `handle` names, as
    /// [`PreviewHandle`] says, in place of the default slot.
    ///
    /// # Errors
    ///
    /// What [`Engine::send_request`] refuses, and a handle of another engine ([`PreviewHandle`]).
    pub fn send_detach_preview_slot(&self, handle: PreviewHandle, turn: PreviewTurn) -> Result<Answer<()>> {
        self.send_slot_call(handle, |slot| Message::preview_detach_in(slot, turn))
    }

    /// Hand [`Engine::send_has_preview_surface`]'s query to the engine on the slot `handle` names, as
    /// [`PreviewHandle`] says, in place of the default slot.
    ///
    /// # Errors
    ///
    /// What [`Engine::send_request`] refuses, and a handle of another engine ([`PreviewHandle`]).
    pub fn send_has_preview_surface_slot(&self, handle: PreviewHandle, turn: PreviewTurn) -> Result<Answer<bool>> {
        self.send_slot_call(handle, |slot| Message::preview_holds_in(slot, turn))
    }

    /// Hand one call to the engine thread and answer with what its caller waits on.
    fn send<T>(&self, message: impl FnOnce(Answering<T>) -> Message) -> Result<Answer<T>> {
        Ok(Answer { waiting: Waiting::Plain(self.submit(message)?) })
    }

    /// Hand one call on the slot `handle` names to the engine thread, as [`Engine::send`] does, and
    /// answer with what its caller waits on. A handle of another engine is refused only once the call
    /// has met every refusal a call meets, so a call after close is refused as every call after close is.
    fn send_slot_call<T, M>(&self, handle: PreviewHandle, message: impl FnOnce(Slot) -> M) -> Result<Answer<T>>
    where
        M: FnOnce(Answering<T>) -> Message,
    {
        let inbox = self.sender()?;
        if handle.engine != self.number {
            return Err(CraftError::invalid_params(FOREIGN_HANDLE));
        }
        Ok(Answer { waiting: Waiting::Plain(hand_over(&inbox, message(Slot::Handled(handle.slot)))?) })
    }

    /// Hand one call to the engine thread and take the channel its answer comes back on: the one
    /// way every call reaches the engine.
    pub(crate) fn submit<T>(&self, message: impl FnOnce(Answering<T>) -> Message) -> Result<oneshot::Receiver<Result<T>>> {
        match self.sender() {
            Ok(inbox) => hand_over(&inbox, message),
            // What a refused call carries may be the app's (an attach's maker): it goes through the
            // disposer, and the refusal stays the answer.
            Err(refused) => dispose(Err(refused), move || drop(message)),
        }
    }

    /// The sender a call is handed to the inbox through. A call from inside one of this engine's own
    /// calls is refused with `Internal` at once rather than waiting for itself, and one after close is
    /// refused without waiting for the engine.
    fn sender(&self) -> Result<Inbox> {
        if self.on_engine_thread() {
            return Err(CraftError::internal(REENTERED));
        }
        lock(&self.inbox).clone().ok_or_else(closed)
    }

    /// Stop the engine: stop the thread after the calls already accepted, end the session, and join
    /// the thread. Answers `Internal` when a preview surface panicked as it went, or the session's own
    /// drop panicked.
    ///
    /// Idempotent: the close that joins the thread answers with how the session ended, and every
    /// other close `Ok`, each only once the thread has stopped. The exception is a close from inside
    /// one of the engine's own calls, which cannot wait for that call to end: it refuses new calls
    /// and answers `Ok` at once, and the thread stops when the call ends. A call still running is
    /// finished before the thread stops, so close waits for it, bar an export: a close stops the
    /// export running and every export waiting as a cancel does, so the wait is the running one's
    /// next progress report, not its whole length, and a waiting one answers `Cancelled` without
    /// running (plan §16 behaviour 4). A GPU still starting is given up as [`Engine::suspend_gpu`]
    /// gives it up. Any other call handed to the engine before the close is
    /// answered first, in order; one that races the close is either answered whole or refused with
    /// `engine is closed`, never left waiting on a dead engine; and once any close has returned,
    /// every call is refused.
    pub fn close(&self) -> Result<()> {
        // A close from inside one of the engine's own calls cannot wait for that call to end, and a
        // thread joining itself panics: the thread stops once the call ends, and a close or drop from
        // outside joins it.
        if !self.begin_close() {
            return Ok(());
        }
        let mut thread = lock(&self.thread);
        let Some(handle) = thread.take() else { return Ok(()) };
        // A join error would mean a panic outside every guard, which the loop does not leave room
        // for; the thread is gone either way, and the app hears `Internal`, never a crash.
        handle.join().unwrap_or_else(|_| Err(CraftError::internal("the engine thread stopped unexpectedly")))
    }

    /// The half of [`Engine::close`] that waits for nothing: refuse every call made from here on,
    /// queue the stop behind the calls already accepted and stop the exports running and waiting.
    /// It answers whether the caller may now wait for the thread to stop with a second `close`, which
    /// is `false` from inside one of the engine's own calls, where that wait would be for itself.
    ///
    /// A caller whose own thread must not block, the FFI behind an app's main thread, makes this call
    /// as it is made, so the calls made after it are refused in order, and leaves the wait to a thread
    /// of its own.
    pub fn begin_close(&self) -> bool {
        // The inbox goes first, so new calls are refused from here on. Close queues behind the calls
        // already accepted, so they are all answered first, and dropping this sender after it
        // disconnects the inbox for good.
        let inbox = lock(&self.inbox).take();
        if let Some(inbox) = inbox {
            let _ = inbox.send(Message::Close);
        }
        // Every export stops as a cancel stops it (plan §16 behaviour 4), so the join waits for
        // the running one's next progress report, not its end. Set once `Close` is queued, so a call
        // sent by anyone who sees the engine closing lands behind it and is refused.
        self.closing.cancel();
        !self.on_engine_thread()
    }

    /// Whether the caller is this engine's own thread, which is inside one of its calls.
    fn on_engine_thread(&self) -> bool {
        thread::current().id() == self.id
    }
}

#[cfg(test)]
impl Engine {
    /// Whether a close has begun, by which point its `Close` is queued and every export stops.
    pub(crate) fn is_closing(&self) -> bool {
        self.closing.is_cancelled()
    }

    /// A sender for the inbox, as a caller holds one it took before a close took the inbox, for
    /// the tests of a call that races a close.
    pub(crate) fn racer(&self) -> Option<Inbox> {
        lock(&self.inbox).clone()
    }
}

#[cfg(test)]
impl Inbox {
    /// Hand the engine thread `hook` to run between its end's drain and the inbox's drop.
    pub(crate) fn run_between_drain_and_drop(&self, hook: Box<dyn FnOnce() + Send>) {
        *lock(&self.shutter.between_drain_and_drop) = Some(hook);
    }

    /// Run what a test handed in for the moment between the end's drain and the inbox's drop.
    fn between_drain_and_drop(&self) {
        let hook = lock(&self.shutter.between_drain_and_drop).take();
        if let Some(hook) = hook {
            hook();
        }
    }
}

impl Drop for Engine {
    /// A handle dropped without `close` closes: an unjoined thread would end the session at some
    /// later time, after the app has let go of what the session borrowed from it.
    fn drop(&mut self) {
        let _ = self.close();
    }
}

/// The value behind `mutex`. Poisoning can only come from a panic while the lock was held, and nothing that can
/// panic runs between two writes under one of the engine's locks, so what each holds is whole and the poisoned
/// guard is used rather than losing the engine.
pub(crate) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Hand one call to the engine through `inbox`, giving it the channel its answer comes back on.
///
/// A call the engine stopped before running lost its race to a close: it is refused with `engine is
/// closed` and never answered as though it ran, so a write that never happened cannot read as done.
/// This send fails when the engine had already stopped; [`answer_of`] fails when a close ran ahead
/// of the call in the queue and the engine dropped it unrun.
fn hand_over<T>(inbox: &Inbox, message: impl FnOnce(Answering<T>) -> Message) -> Result<oneshot::Receiver<Result<T>>> {
    let (answer, waiting) = oneshot::channel();
    match inbox.send(message(answer)) {
        Ok(()) => Ok(waiting),
        Err(unsent) => dispose(Err(closed()), move || drop(unsent)),
    }
}

/// Wait for the answer to a call [`hand_over`] handed over; a call the engine dropped unrun is
/// refused with `engine is closed`.
fn answer_of<T>(waiting: oneshot::Receiver<Result<T>>) -> Result<T> {
    waiting.recv().map_err(|_| closed())?
}

/// The engine thread's loop, `gpu` started on `app`: take one call, run it on the app, answer it, tick the app, and
/// take the next; then end the session. Answers with how the session's drop went.
///
/// One call at a time, in inbox order, because the session is reached only here (plan §16, L1). The
/// loop ends at `Close`, which a handle's drop sends too: `receipts` keep a way into the inbox of the
/// loop's own, so the inbox never empties of senders before it. While an export runs, calls
/// that arrive are taken into `pending` at the export's beats, in order and none past a close, and run
/// from there before anything made after them (plan §13, L3); `pending` is why the loop takes its next
/// message from it before it waits on the inbox. The app is ticked after each call and, while its last
/// tick said work runs, at each beat that passes with no call ([`CraftApp::tick`]): only here, so no
/// tick runs while a call is being answered. Each call and each tick enters the app through [`entered`].
fn run(
    mut app: Box<dyn CraftApp>,
    incoming: Receiver<Message>,
    closing: CancelToken,
    journal: Option<Journal>,
    mut gpu: GpuLifecycle,
    receipts: Receipts,
) -> Result<()> {
    let mut pending: VecDeque<Message> = VecDeque::new();
    let mut tasks = Tasks::default();
    loop {
        let message = match next_message(&mut pending, &incoming, tasks.running) {
            Next::Call(message) => Some(message),
            Next::Beat => None,
            Next::End => break,
        };
        if let Some(message) = message {
            // The close enters no work of the app: the GPU goes with everything else once the loop ends.
            let app: &mut dyn CraftApp = if matches!(message, Message::Close) { &mut *app } else { entered(&mut gpu, &mut *app) };
            match message {
                Message::Close => break,
                Message::ListenForTasks { listener, answer } => answer_call(answer, || tasks.listen(listener)),
                Message::Request { method, params, answer, .. } => answer_call(answer, || app.request(&method, params)),
                Message::Frame { params, format, answer } => answer_call(answer, || app.frame(params, format)),
                Message::Mcp { line, answer } => answer_call(answer, || Ok(app.mcp(&line))),
                Message::PreviewPresent { slot, params, answer, .. } => answer_call(answer, || gpu.present_preview(slot, app, params)),
                Message::PreviewPresentShown { slot, params, answer, .. } => answer_call(answer, || gpu.present_shown(slot, app, params)),
                Message::Export { call } => {
                    let side = export::EngineSide {
                        inbox: &incoming,
                        pending: &mut pending,
                        closing: &closing,
                        journal: journal.as_ref(),
                        gpu: &mut gpu,
                        receipts: &receipts,
                    };
                    export::run_export(app, call, side)
                }
                message @ (Message::SuspendGpu { .. }
                | Message::ResumeGpu { .. }
                | Message::PreviewAttach { .. }
                | Message::PreviewAttachSlot { .. }
                | Message::PreviewDetach { .. }
                | Message::PreviewHolds { .. }) => drop(answer_gpu_call(message, &mut gpu, app, &receipts)),
            }
        }
        tasks.tick(entered(&mut gpu, &mut *app));
    }
    // Calls queued behind the close are refused now, not after the session's drop has run. All of them are
    // still in the inbox, since an export's beats take nothing out of it past a close. Their callers read
    // the disconnect as `engine is closed`. What a call carries may be the app's (an attach's maker), so
    // each goes through the disposer, and the end goes on whatever they did. The inbox is shut first, so
    // every call sent before is drained here and every later one is refused at its sender (`Inbox`): the
    // inbox is empty as it is dropped.
    receipts.inbox.shut();
    let mut ended = Ok(());
    while let Ok(discarded) = incoming.try_recv() {
        ended = dispose(ended, move || drop(discarded));
    }
    #[cfg(test)]
    receipts.inbox.between_drain_and_drop();
    drop(incoming);
    // The surfaces and the device go with the engine (plan §16 behaviour 4) as every way the GPU goes lets
    // them go, behind the same guard as a call: letting go of a surface is the platform's code (its layer,
    // window or texture) and wgpu's, and a panic there is the close's answer rather than a thread that died
    // outside its guard. The session's drop is app code too, guarded the same way, and runs whatever the
    // GPU's going did.
    let released = guarded(|| gpu.release(&mut *app)).flatten();
    // The listener is the caller's code, let go of through the disposer, before the session it heard of.
    let ended = dispose(ended.and(released), move || drop(tasks));
    let ended = dispose(ended, move || drop(app));
    // The session holds the app's largest buffers, and a phone counts what the library an iOS app links keeps of
    // what it was given back as the app's still: a freed mapping may wait there for the next block of its size.
    // An export asks for what waits as it is let in; a close asks here, so an app that has let go of a session has
    // its memory back even with no export to follow it. Where another engine is still running, the ask costs its
    // next buffers a remap, which a process that had no such waiting would pay anyway.
    give_back_freed_memory();
    ended
}

/// The app, for work of its own the engine thread runs on it: a call or a tick. A device that failed since the app
/// last ran is dropped first (plan §17, L7), whoever reported the failure meanwhile — the device on its own while
/// the engine waited, or the app's own work in the call just answered, which the tick after it follows — so no
/// work of the app, an export's included, starts on a lost device. Every way into the app's work goes through
/// here, an export that has waited for its GPU and the calls answered meanwhile ([`answer_gpu_call`]) among them;
/// only the close does not, since the GPU goes with everything else at the end.
pub(crate) fn entered<'a>(gpu: &mut GpuLifecycle, app: &'a mut dyn CraftApp) -> &'a mut dyn CraftApp {
    gpu.settle(app);
    app
}

/// Answer `message` where it asks after the engine's GPU and its surfaces alone, which needs nothing the app holds
/// but its own device, and hand any other back unanswered. It enters the app itself, so each call finds the device a
/// call before it lost gone, from the engine's loop and from an export that waits alike.
pub(crate) fn answer_gpu_call(message: Message, gpu: &mut GpuLifecycle, app: &mut dyn CraftApp, receipts: &Receipts) -> Option<Message> {
    let app = entered(gpu, app);
    match message {
        Message::SuspendGpu { answer } => answer_call(answer, || gpu.suspend(app)),
        Message::ResumeGpu { asked, answer } => answer_call(answer, || gpu.resume(app, asked)),
        Message::PreviewAttach { make, answer, .. } => answer_call(answer, || gpu.attach_default(make)),
        Message::PreviewAttachSlot { make, answer, .. } => answer_attach_slot(gpu, make, answer, receipts),
        Message::PreviewDetach { slot, answer, .. } => answer_call(answer, || {
            gpu.detach(slot);
            Ok(())
        }),
        Message::PreviewHolds { slot, answer, .. } => answer_call(answer, || Ok(gpu.holds(slot))),
        other => return Some(other),
    }
    None
}

/// Run a handled attach and answer it with its slot's [`Receipt`], letting the slot go again in the same
/// step when its caller has gone, as [`PreviewHandle`] says. That surface's going has no caller to answer.
fn answer_attach_slot(gpu: &mut GpuLifecycle, make: Attaching, answer: Answering<Receipt>, receipts: &Receipts) {
    if let Some(Ok(unreceived)) = answered(answer, || gpu.attach_slot(make).map(|slot| receipts.of(slot))) {
        let slot = Slot::Handled(unreceived.read().slot);
        let _ = dispose(Ok(()), || gpu.detach(slot));
    }
}

/// Run one call behind the never-crash guard and send what it answered, or the panic it ended in, back
/// to its caller: a call of the app, or the refusal of a call an export's beat answers busy, which lets
/// go of what the call brought there, so a panic as it goes is that call's answer and never the export's.
/// The caller may already have gone (a UI that stopped waiting); losing the answer is not an error for
/// the engine — the call still ran, in order, and the next call is answered normally.
pub(crate) fn answer_call<T>(answer: Answering<T>, call: impl FnOnce() -> Result<T>) {
    let _ = answered(answer, call);
}

/// Run `call` and send its answer as [`answer_call`] does, and hand back the answer its caller, already
/// gone, will never read.
fn answered<T>(answer: Answering<T>, call: impl FnOnce() -> Result<T>) -> Option<Result<T>> {
    answer.send(guarded(call).flatten()).err().map(oneshot::SendError::into_inner)
}

/// What the engine thread does next.
enum Next {
    /// Run this call.
    Call(Message),
    /// Tick the app: a beat passed with no call while its work runs.
    Beat,
    /// End: every handle has dropped the inbox.
    End,
}

/// What to do next: run a call kept waiting during an export first, in the order it arrived, and otherwise
/// the next the inbox holds, waited for at most one beat ([`PROGRESS_INTERVAL`]) while the app's work is
/// `running`, and for as long as it takes while none is.
fn next_message(pending: &mut VecDeque<Message>, incoming: &Receiver<Message>, running: bool) -> Next {
    if let Some(message) = pending.pop_front() {
        return Next::Call(message);
    }
    if !running {
        return incoming.recv().map_or(Next::End, Next::Call);
    }
    match incoming.recv_timeout(PROGRESS_INTERVAL) {
        Ok(message) => Next::Call(message),
        Err(RecvTimeoutError::Timeout) => Next::Beat,
        Err(RecvTimeoutError::Disconnected) => Next::End,
    }
}

/// Run `work` behind the never-crash boundary (AGENTS §3): a panic that unwinds out of it becomes
/// `Internal` carrying the panic's message, and the thread that ran it goes on. It is the one panic
/// guard: the engine thread runs each call of the app behind it, and the boundary runs behind it
/// what it runs off the engine thread, a constructor building the app among them, so every caught
/// panic answers alike.
///
/// `AssertUnwindSafe` is deliberate: a panic may leave the session half-changed, and plan §14 and §16
/// keep the session as the panic left it — the document is kept, not rolled back — as EffectCraft's
/// own guard does. Only an unwinding panic can be caught: one raised while another unwinds, by a
/// destructor in the app's own cleanup, is an abort Rust itself makes, before any guard runs.
///
/// What Apple's frameworks put aside to be let go of later goes as `work` ends, panicking or not, and so before
/// its caller is answered: an app that heard its detach answered finds its layer let go of.
///
/// # Errors
///
/// `Internal` when `work` panics.
pub fn guarded<T>(work: impl FnOnce() -> T) -> Result<T> {
    pooled(|| panic::catch_unwind(AssertUnwindSafe(work))).map_err(|caught| {
        // Reading the payload drops it, and its drop is app code as well, run after the guard above
        // has returned: one that panics again is caught here, and what it panicked with is leaked
        // rather than dropped a third time.
        panic::catch_unwind(AssertUnwindSafe(|| CraftError::from_panic(caught))).unwrap_or_else(|again| {
            std::mem::forget(again);
            CraftError::internal(PAYLOAD_PANICKED)
        })
    })
}

/// Let go of something the app handed in (a maker, a surface, a call that carries one), or run its hook,
/// under a guard of its own, so a panic there neither stops what follows nor, panicking again while
/// another unwinds, aborts the process. It answers `first` when that had already failed, and otherwise
/// what this disposal came to: a run of disposals keeps the first failure and always goes on.
pub(crate) fn dispose<T>(first: Result<T>, work: impl FnOnce()) -> Result<T> {
    let disposed = guarded(work);
    first.and_then(|kept| disposed.map(|()| kept))
}

/// The error every refused call answers.
fn closed() -> CraftError {
    CraftError::internal(CLOSED)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::preview::Surface;
    use crate::testing::{Arrives, DEADLINE, Gate, HANDED_IN_PANIC, Scripted, close_begun, eventually, maker_that_panics_as_it_goes, queue_call, recv};
    use serde_json::json;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, OnceLock, Weak};

    /// The straight-RGBA frame the fake app renders for `params`: one pixel whose bytes are the
    /// call's `v`, so a frame that came back crossed with another call's shows in its bytes.
    fn pixel_of(params: &Value) -> Vec<u8> {
        let v = params.get("v").and_then(Value::as_u64).unwrap_or_default();
        vec![u8::try_from(v).unwrap_or(u8::MAX), 0, 0, 255]
    }

    /// The fake app the runtime is proven on: it keeps a session (a value, plus a log of the calls
    /// it ran in the order it ran them, which is the engine's ordering made visible), and it can be
    /// told to panic, to block until the test releases it, to call its own engine, or to hold its
    /// drop until the test releases it or to panic in it.
    struct FakeApp {
        log: Vec<String>,
        value: i64,
        shared: Arc<Shared>,
        hold_drop: bool,
        drop_panicking: bool,
    }

    /// What the test and its fake app share. `entered` opens when the blocking call has reached the
    /// app and `released` lets it end; `drop_entered` opens when the session's drop has begun and
    /// `drop_released` lets a held drop end; `dropped` says the session has ended; and `engine` is
    /// the app's own engine, held weakly so the session does not keep its own engine alive.
    struct Shared {
        entered: Gate,
        released: Gate,
        drop_entered: Gate,
        drop_released: Gate,
        dropped: AtomicBool,
        engine: OnceLock<Weak<Engine>>,
    }

    /// A panic payload whose own drop panics again.
    struct PanicsOnDrop;

    impl Drop for PanicsOnDrop {
        fn drop(&mut self) {
            panic!("the payload's drop");
        }
    }

    impl FakeApp {
        fn new() -> (FakeApp, Arc<Shared>) {
            let shared = Arc::new(Shared {
                entered: Gate::default(),
                released: Gate::default(),
                drop_entered: Gate::default(),
                drop_released: Gate::default(),
                dropped: AtomicBool::new(false),
                engine: OnceLock::new(),
            });
            (FakeApp { log: Vec::new(), value: 0, shared: shared.clone(), hold_drop: false, drop_panicking: false }, shared)
        }

        fn own_engine(&self) -> Result<Arc<Engine>> {
            self.shared.engine.get().and_then(Weak::upgrade).ok_or_else(|| CraftError::internal("no engine to call"))
        }
    }

    impl CraftApp for FakeApp {
        /// Takes the device it is handed without using it, as a preview needs the engine to hold one.
        fn attach_gpu(&mut self, _gpu: &crate::gpu::GpuDevice) -> Result<()> {
            Ok(())
        }

        fn request(&mut self, method: &str, params: Value) -> Result<Value> {
            self.log.push(format!("{method} {params}"));
            match method {
                "echo" => Ok(params),
                "value_set" => {
                    self.value = params.get("v").and_then(Value::as_i64).unwrap_or_default();
                    Ok(Value::Null)
                }
                "value_get" => Ok(Value::from(self.value)),
                "log" => Ok(Value::from(self.log.iter().map(|entry| Value::String(entry.clone())).collect::<Vec<_>>())),
                "panic_str" => panic!("boom"),
                "panic_fmt" => panic!("boom {}", self.value),
                "panic_value" => std::panic::panic_any(42u64),
                "panic_payload_drop" => std::panic::panic_any(PanicsOnDrop),
                "panic_after_write" => {
                    self.value = params.get("v").and_then(Value::as_i64).unwrap_or_default();
                    panic!("boom after write");
                }
                // Blocks the engine thread until the test releases it; fails the test (an error,
                // not a hang) if the release never comes.
                "wait" => {
                    self.shared.entered.open();
                    if self.shared.released.wait() { Ok(Value::Null) } else { Err(CraftError::internal("never released")) }
                }
                "thread" => Ok(Value::from(thread::current().name().unwrap_or("<unnamed>").to_string())),
                "thread_id" => Ok(Value::from(format!("{:?}", thread::current().id()))),
                "reenter" => self.own_engine()?.request("echo", Value::Null),
                "reenter_progress" => self.own_engine()?.request_with_progress("echo", Value::Null, |_, _, _| {}, &CancelToken::new()),
                "close_self" => self.own_engine()?.close().map(|()| Value::Null),
                "begin_close_self" => Ok(Value::from(self.own_engine()?.begin_close())),
                "hold_drop" => {
                    self.hold_drop = true;
                    Ok(Value::Null)
                }
                "drop_panicking" => {
                    self.drop_panicking = true;
                    Ok(Value::Null)
                }
                other => Err(CraftError::internal(format!("unknown method {other}"))),
            }
        }

        fn frame(&mut self, params: Value, format: PixelFormat) -> Result<FrameBytes> {
            self.log.push(format!("frame {params}"));
            match params.get("how").and_then(Value::as_str) {
                Some("panic") => panic!("boom in frame"),
                Some("reenter") => self.own_engine()?.frame(params, format),
                // A buffer that is not the size it names: the core's own check refuses it.
                Some("short") => FrameBytes::new(2, 2, format, pixel_of(&params)),
                _ => FrameBytes::new(1, 1, format, pixel_of(&params)),
            }
        }

        fn present(&mut self, params: Value, surface: &mut Surface) -> Result<()> {
            self.log.push(format!("present {params}"));
            match params.get("how").and_then(Value::as_str) {
                Some("panic") => panic!("boom in present"),
                Some("reenter") => self.own_engine()?.present(params),
                // Draw through the surface the way the app that previews does: what the surface does
                // with the frame is then the frame's answer, and a test asks the engine for it.
                Some("draw") => surface.present_frame(&FrameBytes::new(1, 1, PixelFormat::Rgba8Straight, vec![0, 0, 0, 255])?).map(drop),
                // Draw what the surface says it is: the size the platform's handle last reported,
                // so a test sees the app got a surface the engine had configured at its size.
                Some("size") => {
                    self.log.push(format!("surface {:?}", surface.size()));
                    Ok(())
                }
                _ => Ok(()),
            }
        }

        /// The fake's MCP endpoint: it answers a line with the thread it ran on and the session's
        /// value, so a test sees both where it ran and that it reached the same session as `request`.
        fn mcp(&mut self, line: &str) -> Option<String> {
            match line {
                "" => None,
                "panic" => panic!("mcp boom"),
                // The line a call sends from inside one of the engine's own calls: it answers what
                // the engine refused it with.
                "reenter" => self.own_engine().ok().and_then(|engine| engine.mcp("inner").err()).map(|refused| refused.to_string()),
                _ => Some(format!("{line}@{}:{}", thread::current().name().unwrap_or("<unnamed>"), self.value)),
            }
        }
    }

    impl Drop for FakeApp {
        fn drop(&mut self) {
            self.shared.drop_entered.open();
            if self.hold_drop {
                let _ = self.shared.drop_released.wait();
            }
            self.shared.dropped.store(true, Ordering::SeqCst);
            if self.drop_panicking {
                panic!("boom on drop");
            }
        }
    }

    fn call(engine: &Engine, method: &str) -> Result<Value> {
        engine.request(method, Value::Null)
    }

    /// One plain call through a sender a caller already holds, as [`Engine::request`] makes it.
    fn call_on(inbox: &Inbox, method: &str, params: Value) -> Result<Value> {
        hand_over(inbox, Message::request(method, params, PreviewTurn::InOrder)).and_then(answer_of)
    }

    /// An engine whose fake app can call its own engine, which the tests of a call made from inside a
    /// call need.
    fn self_aware_engine(gpu: GpuChoice) -> (Arc<Engine>, Arc<Shared>) {
        let (app, shared) = FakeApp::new();
        let engine = Arc::new(Engine::start(app, gpu).unwrap());
        assert!(shared.engine.set(Arc::downgrade(&engine)).is_ok());
        (engine, shared)
    }

    /// One call made to `engine` from a thread of its own, with a deadline on the answer, so an engine
    /// waiting for itself fails the test instead of hanging the suite.
    fn from_another_thread<T: Send + 'static>(
        engine: &Arc<Engine>,
        call: impl FnOnce(&Engine) -> Result<T> + Send + 'static,
    ) -> Result<Result<T>, mpsc::RecvTimeoutError> {
        let (answering, answered) = mpsc::channel();
        let calling = engine.clone();
        thread::spawn(move || answering.send(call(&calling)));
        answered.recv_timeout(DEADLINE)
    }

    /// Make the engine busy: a `wait` call that has reached the app and stays there until the test
    /// opens `released`, and the handle of the thread that made it. Nothing lets it end on a timer,
    /// so a call answered, or a close or drop returned, before the test opened the gate did so
    /// without waiting for the call in flight, however slowly the machine runs.
    fn busy(engine: &Arc<Engine>, shared: &Shared) -> JoinHandle<Result<Value>> {
        let waiting = engine.clone();
        let blocked = thread::spawn(move || call(&waiting, "wait"));
        assert!(shared.entered.wait(), "the blocked call never reached the app");
        blocked
    }

    /// Every call runs on the engine's own thread — the one named `craftbridge-engine` — and each
    /// call is answered with its own result, in the order the calls were made (L1).
    #[test]
    fn calls_run_in_order_on_the_engine_thread() {
        let (app, _shared) = FakeApp::new();
        let engine = Engine::start(app, GpuChoice::CpuOnly).unwrap();
        // The plan's own name for the thread, written out rather than read from the constant, so a
        // renamed thread fails here.
        assert_eq!(call(&engine, "thread").unwrap(), Value::from("craftbridge-engine"), "plan §16 names the thread");
        assert_ne!(
            call(&engine, "thread_id").unwrap(),
            Value::from(format!("{:?}", thread::current().id())),
            "the call ran on the caller's thread, not the engine's"
        );
        // Rounds of set/get/log from one caller: each call sees exactly the session the calls before
        // it left, and the log grows by exactly the calls made, so none is lost, repeated or run
        // twice. One caller never has two calls queued at once; the order of queued calls is the
        // queued-call test's to prove.
        for round in 1..=30u64 {
            engine.request("value_set", json!({ "v": round })).unwrap();
            assert_eq!(engine.request("value_get", Value::Null).unwrap(), Value::from(round), "round {round}");
            let log = engine.request("log", Value::Null).unwrap();
            let entries = log.as_array().unwrap_or_else(|| panic!("round {round}: log answered {log}"));
            // The two opening thread reads, plus three calls per round including this one.
            assert_eq!(entries.len(), 2 + 3 * round as usize, "round {round}");
        }
        engine.close().unwrap();
    }

    /// Calls from many threads are each answered exactly once, with their own answer: nothing is
    /// dropped, duplicated, or crossed over between the answer channels.
    #[test]
    fn calls_from_many_threads_are_each_answered_once_with_their_own_answer() {
        let (app, _shared) = FakeApp::new();
        let engine = Arc::new(Engine::start(app, GpuChoice::CpuOnly).unwrap());
        let workers: Vec<_> = (0..8)
            .map(|worker| {
                let engine = engine.clone();
                thread::spawn(move || {
                    (0..25)
                        .filter(|n| {
                            let value = worker * 100 + n;
                            // `echo` answers with its own params: an answer reaching the wrong
                            // caller, or not reaching its caller at all, fails right here.
                            engine.request("echo", json!({ "v": value })).ok().filter(|answered| *answered == json!({ "v": value })).is_some()
                        })
                        .count()
                })
            })
            .collect();
        let answered: usize = workers.into_iter().map(|worker| worker.join().unwrap_or(0)).sum();
        assert_eq!(answered, 8 * 25);
        engine.close().unwrap();
    }

    /// Calls made while the engine is busy wait for the running call and then run in the order they
    /// were made: the engine's log shows the running call first, then each queued call in turn —
    /// never newest first — and none was answered while the engine was inside the running call (L1).
    #[test]
    fn calls_queued_behind_a_running_call_run_in_the_order_they_were_made() {
        let (app, shared) = FakeApp::new();
        let engine = Arc::new(Engine::start(app, GpuChoice::CpuOnly).unwrap());
        let blocked = busy(&engine, &shared);
        let queued: Vec<_> = (0..5).map(|n| queue_call(&engine, "echo", json!({ "n": n }))).collect();
        assert!(queued.iter().all(|answer| answer.try_recv().is_err()), "a queued call was answered while the engine was inside the running call");
        shared.released.open();
        assert_eq!(blocked.join().unwrap(), Ok(Value::Null));
        for (n, answer) in queued.iter().enumerate() {
            assert_eq!(recv(answer), Ok(json!({ "n": n })), "the call queued {n} was answered as something else");
        }
        let echoes = (0..5).map(|n| format!("echo {}", json!({ "n": n })));
        let expected: Vec<String> = std::iter::once("wait null".to_string()).chain(echoes).chain(std::iter::once("log null".to_string())).collect();
        assert_eq!(call(&engine, "log").unwrap(), json!(expected));
    }

    /// A frame is a call like any other: it runs on the engine thread in the order the calls were
    /// made, behind a call still running, and each caller gets the frame its own call rendered
    /// (plan §16, L1), in the format it asked for.
    #[test]
    fn frames_run_on_the_engine_thread_in_call_order_each_answered_with_its_own() {
        let (app, shared) = FakeApp::new();
        let engine = Arc::new(Engine::start(app, GpuChoice::CpuOnly).unwrap());
        let blocked = busy(&engine, &shared);
        let waiting: Vec<_> = (1..=3_u8).map(|n| engine.submit(Message::frame(json!({ "v": n }), PixelFormat::Rgba8Straight)).unwrap()).collect();
        let echo = queue_call(&engine, "echo", json!({ "after": true }));
        assert!(waiting.iter().all(|answer| answer.try_recv().is_err()), "a frame was answered while the engine was inside the running call");
        shared.released.open();
        assert_eq!(blocked.join().unwrap(), Ok(Value::Null));
        for (n, answer) in (1..=3_u8).zip(&waiting) {
            assert_eq!(recv(answer), FrameBytes::new(1, 1, PixelFormat::Rgba8Straight, vec![n, 0, 0, 255]), "frame {n} was answered as another call's");
        }
        assert_eq!(recv(&echo), Ok(json!({ "after": true })));
        let log = call(&engine, "log").unwrap();
        assert_eq!(log, json!(["wait null", "frame {\"v\":1}", "frame {\"v\":2}", "frame {\"v\":3}", "echo {\"after\":true}", "log null"]));
        engine.close().unwrap();
    }

    /// The format the caller asked for reaches the app and shapes what comes back, through the one
    /// `FrameBytes::new` the app calls: premultiplied BGRA for the format that asks for it.
    #[test]
    fn a_frame_is_answered_in_the_format_it_was_asked_in() {
        let (app, _shared) = FakeApp::new();
        let engine = Engine::start(app, GpuChoice::CpuOnly).unwrap();
        let straight = engine.frame(json!({ "v": 200 }), PixelFormat::Rgba8Straight).unwrap();
        assert_eq!((straight.width, straight.height, straight.format, straight.data), (1, 1, PixelFormat::Rgba8Straight, vec![200, 0, 0, 255]));
        let bgra = engine.frame(json!({ "v": 200 }), PixelFormat::Bgra8Premultiplied).unwrap();
        assert_eq!((bgra.format, bgra.data), (PixelFormat::Bgra8Premultiplied, vec![0, 0, 200, 255]));
        engine.close().unwrap();
    }

    /// A failure of the app's frame is the call's answer and the session goes on: the core's size
    /// check of the bytes, a panic as `Internal` with the document kept (plan §14, §16).
    #[test]
    fn a_failed_frame_is_answered_and_the_session_stays() {
        let (app, _shared) = FakeApp::new();
        let engine = Engine::start(app, GpuChoice::CpuOnly).unwrap();
        engine.request("value_set", json!({ "v": 5 })).unwrap();
        let refused = engine.frame(json!({ "how": "short" }), PixelFormat::Rgba8Straight).unwrap_err();
        assert_eq!(refused.to_string(), "frame 2x2 needs 16 raw bytes (width x height x 4), the buffer holds 4");
        assert_eq!(engine.frame(json!({ "how": "panic" }), PixelFormat::Png), Err(CraftError::Internal { message: "boom in frame".to_string() }));
        assert_eq!(call(&engine, "value_get").unwrap(), Value::from(5));
        assert!(engine.frame(json!({ "v": 1 }), PixelFormat::Png).is_ok(), "the engine stopped answering frames after a failed one");
        engine.close().unwrap();
    }

    /// An MCP line is a call like any other: it runs on the engine's thread in the order the calls
    /// were made, on the one session the requests act on — the reply carries the value a request
    /// set — a line that needs no reply answers `Ok(None)`, and a panic in the app answers
    /// `Internal` with the session kept, not as a reply.
    #[test]
    fn an_mcp_line_reaches_the_session_a_request_set_and_a_panic_keeps_it() {
        let (app, _shared) = FakeApp::new();
        let engine = Engine::start(app, GpuChoice::CpuOnly).unwrap();
        engine.request("value_set", json!({ "v": 11 })).unwrap();
        assert_eq!(engine.mcp("ping").unwrap(), Some("ping@craftbridge-engine:11".to_string()));
        assert_eq!(engine.mcp("").unwrap(), None, "a line that needs no reply is not a failure");
        assert_eq!(engine.mcp("panic"), Err(CraftError::Internal { message: "mcp boom".to_string() }));
        assert_eq!(engine.mcp("again").unwrap(), Some("again@craftbridge-engine:11".to_string()), "the session the panic hit still answers");
        engine.close().unwrap();
    }

    /// An MCP line is refused as every other call is: from inside one of the engine's own calls,
    /// where it would wait for the call that made it, and after close — as an error, never as a
    /// reply line the app never wrote.
    #[test]
    fn an_mcp_line_is_refused_after_close_and_from_inside_a_call() {
        let (engine, _) = self_aware_engine(GpuChoice::CpuOnly);
        let reentered = from_another_thread(&engine, |engine| engine.mcp("reenter"));
        assert_eq!(reentered, Ok(Ok(Some(REENTERED.to_string()))), "an mcp line waited for itself");
        engine.close().unwrap();
        assert_eq!(engine.mcp("ping"), Err(CraftError::Internal { message: "engine is closed".to_string() }));
    }

    /// An app that keeps the trait's default has no frames: `Unsupported`, and the engine serves on.
    #[test]
    fn an_app_without_frames_answers_unsupported_and_keeps_serving() {
        let engine = Engine::start(EchoApp, GpuChoice::CpuOnly).unwrap();
        assert_eq!(engine.frame(Value::Null, PixelFormat::Png), Err(CraftError::unsupported("this app renders no frames")));
        assert_eq!(engine.request("echo", json!({ "n": 1 })), Ok(json!({ "n": 1 })));
        engine.close().unwrap();
    }

    /// An app that answers only `request`, echoing its params, and takes the device it is handed so a
    /// preview can be attached: every other call keeps the trait's default.
    struct EchoApp;
    impl CraftApp for EchoApp {
        fn attach_gpu(&mut self, _gpu: &crate::gpu::GpuDevice) -> Result<()> {
            Ok(())
        }

        fn request(&mut self, _method: &str, params: Value) -> Result<Value> {
            Ok(params)
        }
    }

    /// An app with no MCP endpoint keeps the trait's default: no line it is handed has a reply, and
    /// none is a failure.
    #[test]
    fn an_app_without_an_mcp_endpoint_replies_to_no_line() {
        let engine = Engine::start(EchoApp, GpuChoice::CpuOnly).unwrap();
        assert_eq!(engine.mcp(r#"{"jsonrpc": "2.0", "id": 1, "method": "ping"}"#), Ok(None));
        assert_eq!(engine.request("echo", json!({ "after": "the line" })), Ok(json!({ "after": "the line" })), "the session still answers");
        engine.close().unwrap();
    }

    /// A frame after close is refused as every call is, and one made from inside one of the engine's
    /// own calls is refused at once rather than waiting for itself.
    #[test]
    fn a_frame_after_close_or_from_inside_a_call_is_refused() {
        let (engine, _) = self_aware_engine(GpuChoice::CpuOnly);
        let reentered = from_another_thread(&engine, |engine| engine.frame(json!({ "how": "reenter" }), PixelFormat::Png));
        assert_eq!(reentered.map(|answer| answer.map(|_| ())), Ok(Err(CraftError::Internal { message: REENTERED.to_string() })));
        engine.close().unwrap();
        assert_eq!(engine.frame(json!({ "v": 1 }), PixelFormat::Png), Err(closed()));
    }

    /// A test surface attached the way a platform attaches one: a script reporting `size`.
    fn attach_script(engine: &Engine, size: (u32, u32)) {
        attach_acquisitions(engine, size, []);
    }

    /// The same surface, scripted to answer its first acquires with `acquisitions` — the script a
    /// present that timed out, or found the surface covered, is shown by.
    fn attach_acquisitions(engine: &Engine, size: (u32, u32), acquisitions: impl IntoIterator<Item = wgpu::CurrentSurfaceTexture>) {
        engine.attach_preview(Scripted::new(size, acquisitions).maker()).expect("a scripted surface attaches to the host's device");
    }

    /// §17's empty answer: `present` with nothing attached on the device the engine holds, and
    /// `detach_preview` on an engine that never attached or already detached, without touching the
    /// session; after close the present is refused as every call is.
    #[test]
    fn a_present_without_a_surface_answers_gpu_and_keeps_the_session() {
        let (app, _shared) = FakeApp::new();
        let engine = Engine::start(app, GpuChoice::Preferred).unwrap();
        // §17's own words for the empty answer, written out rather than read from a constant.
        assert_eq!(engine.present(Value::Null), Err(CraftError::gpu("no surface")));
        assert_eq!(call(&engine, "echo"), Ok(Value::Null), "the refused present left the session untouched");
        engine.detach_preview().unwrap();
        assert_eq!(engine.detach_preview(), Ok(()), "detaching what was never attached answers Ok, as detaching twice does");
        engine.close().unwrap();
        assert_eq!(engine.present(Value::Null), Err(closed()));
    }

    /// Attaching runs the platform's call on the engine thread and puts its surface in the slot;
    /// `present` reaches the app with it — sized as the platform's handle reports — and after a
    /// `detach_preview` the same present is the empty answer again (§16, §17).
    #[test]
    fn an_attached_surface_is_what_present_draws_into_until_detached() {
        let (app, _shared) = FakeApp::new();
        let engine = Engine::start(app, GpuChoice::Preferred).unwrap();
        attach_script(&engine, (16, 16));
        engine.present(json!({ "how": "size" })).unwrap();
        let log = call(&engine, "log").unwrap();
        assert_eq!(log, json!([r#"present {"how":"size"}"#, "surface (16, 16)", "log null"]), "the app drew into the attached surface at its size");
        engine.detach_preview().unwrap();
        assert_eq!(engine.present(Value::Null), Err(CraftError::gpu("no surface")), "after detach the slot is empty");
        engine.detach_preview().unwrap();
        assert_eq!(call(&engine, "echo"), Ok(Value::Null), "the detach kept the session");
        engine.close().unwrap();
    }

    /// `present_shown` answers what the surface did with the frame the app drew, and `present` answers
    /// the frame away: a surface with no size skips the frame it is given, an acquire that timed out
    /// skips it, and an app that draws nothing shows nothing — each answers `Skipped` to the call that
    /// asks, and `Ok` to the call that does not, which is the answer it has always given (§16, §17).
    /// With nothing attached the new call answers `Gpu` the way every present does, and after a close
    /// it is refused as every call is.
    #[test]
    fn a_present_answers_whether_the_frame_was_shown() {
        let (app, _shared) = FakeApp::new();
        let engine = Engine::start(app, GpuChoice::Preferred).unwrap();
        assert_eq!(
            engine.present_shown(json!({ "how": "draw" })),
            Err(CraftError::gpu("no surface")),
            "with nothing attached the new call answers as every present does",
        );
        attach_acquisitions(&engine, (16, 16), [wgpu::CurrentSurfaceTexture::Timeout, wgpu::CurrentSurfaceTexture::Timeout]);
        assert_eq!(engine.present_shown(json!({ "how": "draw" })).unwrap(), Presented::Skipped, "a frame whose acquire timed out was taken by no surface");
        assert_eq!(engine.present(json!({ "how": "draw" })), Ok(()), "the call that asks nothing answers as it did");
        // The frame before is no answer to this one: an app that draws nothing has shown nothing.
        assert_eq!(engine.present_shown(Value::Null).unwrap(), Presented::Skipped, "an app that drew nothing showed nothing");
        engine.detach_preview().unwrap();
        // A surface with no size, as a view not yet laid out reports it: nothing there can show a frame.
        attach_script(&engine, (0, 0));
        assert_eq!(engine.present_shown(json!({ "how": "draw" })).unwrap(), Presented::Skipped, "a surface with no size shows no frame");
        assert_eq!(engine.present(json!({ "how": "draw" })), Ok(()), "the skipped frame leaves the old answer as it was");
        engine.close().unwrap();
        assert_eq!(engine.present_shown(Value::Null), Err(closed()), "a closed engine refuses the new call as it refuses every call");
    }

    /// The report a preview call reads: no surface until one is attached, a surface from the
    /// attach until a detach gives it up, and nothing held once the GPU went with it — on a
    /// suspend, which drops it with no notice to anyone, and after a resume, which brings the
    /// device back but never the surface with it.
    #[test]
    fn the_engine_reports_the_preview_surface_it_holds() {
        let (app, _shared) = FakeApp::new();
        let engine = Engine::start(app, GpuChoice::Preferred).unwrap();
        assert_eq!(engine.has_preview_surface(), Ok(false), "nothing is attached yet");
        attach_script(&engine, (16, 16));
        assert_eq!(engine.has_preview_surface(), Ok(true), "the attached surface is held");
        engine.suspend_gpu().unwrap();
        assert_eq!(engine.has_preview_surface(), Ok(false), "the surface went with the device");
        engine.resume_gpu().unwrap();
        assert_eq!(engine.has_preview_surface(), Ok(false), "the device coming back brings no surface back");
        attach_script(&engine, (16, 16));
        assert_eq!(engine.has_preview_surface(), Ok(true), "attaching again is held again");
        engine.detach_preview().unwrap();
        assert_eq!(engine.has_preview_surface(), Ok(false), "the detach gave the surface up");
        engine.close().unwrap();
        assert_eq!(engine.has_preview_surface(), Err(closed()), "after close the query is refused as every call is");
    }

    /// A present waits its turn behind a call that has the engine, in either turn, since no call but a
    /// long job's is a job: handed over while the engine is busy it is unanswered until the busy call
    /// ends, and runs before anything made after it (plan §13, L3).
    #[test]
    fn a_present_waits_its_turn_as_every_call_does() {
        for turn in [PreviewTurn::InOrder, PreviewTurn::UnlessBusy] {
            let (app, shared) = FakeApp::new();
            let engine = Arc::new(Engine::start(app, GpuChoice::Preferred).unwrap());
            attach_script(&engine, (8, 8));
            let blocked = busy(&engine, &shared);
            let waiting = engine.submit(Message::preview_present(Value::Null, turn)).unwrap();
            assert!(waiting.within(DEADLINE / 4).is_none(), "the present jumped the call the engine was running ({turn:?})");
            shared.released.open();
            blocked.join().unwrap().unwrap();
            assert_eq!(recv(&waiting), Ok(()), "the present ran once the engine was free ({turn:?})");
            engine.request("echo", Value::Null).unwrap();
            let log = call(&engine, "log").unwrap();
            let entries = log.as_array().unwrap();
            assert_eq!(
                &entries[entries.len() - 3..entries.len() - 1],
                [json!(r#"present null"#), json!("echo null")],
                "the present ran in the order it was made"
            );
            engine.close().unwrap();
        }
    }

    /// With no long job running, a preview call or a request that asked not to wait answers as one that waits,
    /// call for call: the same answers, the same surface held, and the same calls of the app.
    #[test]
    fn a_call_that_does_not_wait_answers_as_one_that_waits_with_no_job_running() {
        for turn in [PreviewTurn::InOrder, PreviewTurn::UnlessBusy] {
            let (app, _shared) = FakeApp::new();
            let engine = Engine::start(app, GpuChoice::Preferred).unwrap();
            let size = || json!({ "how": "size" });
            assert_eq!(engine.send_request("echo", size(), turn).and_then(Answer::wait), Ok(size()), "{turn:?}");
            assert_eq!(engine.send_present(size(), turn).and_then(Answer::wait), Err(CraftError::gpu("no surface")), "{turn:?}");
            let scripted = Scripted::new((16, 16), []);
            assert_eq!(engine.send_attach_preview(scripted.clone().maker(), turn).and_then(Answer::wait), Ok(()), "{turn:?}");
            assert_eq!(engine.send_has_preview_surface(turn).and_then(Answer::wait), Ok(true), "{turn:?}");
            assert_eq!(engine.send_present(size(), turn).and_then(Answer::wait), Ok(()), "{turn:?}");
            assert_eq!(engine.send_present_shown(size(), turn).and_then(Answer::wait), Ok(Presented::Skipped), "{turn:?}");
            assert_eq!(engine.send_detach_preview(turn).and_then(Answer::wait), Ok(()), "{turn:?}");
            assert_eq!(engine.send_has_preview_surface(turn).and_then(Answer::wait), Ok(false), "{turn:?}");
            assert_eq!(scripted.holders(), 1, "the detach let the surface go ({turn:?})");
            let drew =
                json!([r#"echo {"how":"size"}"#, r#"present {"how":"size"}"#, "surface (16, 16)", r#"present {"how":"size"}"#, "surface (16, 16)", "log null"]);
            assert_eq!(call(&engine, "log"), Ok(drew), "{turn:?}");
            engine.close().unwrap();
        }
    }

    /// A panic inside the app's present is `Internal` with the session kept — §17: nothing a frame
    /// or a surface does ends the session — and a present made from inside one of the engine's own
    /// calls is refused at once rather than waiting for itself.
    #[test]
    fn a_panicking_present_keeps_the_session_and_a_reentered_one_is_refused() {
        let (app, _shared) = FakeApp::new();
        let engine = Engine::start(app, GpuChoice::Preferred).unwrap();
        engine.request("value_set", json!({ "v": 9 })).unwrap();
        attach_script(&engine, (16, 16));
        assert_eq!(engine.present(json!({ "how": "panic" })), Err(CraftError::Internal { message: "boom in present".to_string() }));
        assert_eq!(call(&engine, "value_get").unwrap(), Value::from(9), "the session the present panicked in still answers");
        engine.close().unwrap();
        let (engine, _) = self_aware_engine(GpuChoice::Preferred);
        attach_script(&engine, (8, 8));
        let reentered = from_another_thread(&engine, |engine| engine.present(json!({ "how": "reenter" })));
        assert_eq!(reentered, Ok(Err(CraftError::Internal { message: REENTERED.to_string() })));
    }

    /// A surface whose drop panics at close is the close's answer, `Internal` with the panic's words, and
    /// the session is dropped all the same: the close drops the preview behind the guard every call
    /// runs behind, as a detach does.
    #[test]
    fn a_surface_that_panics_as_the_close_drops_it_is_the_close_s_answer() {
        let (app, shared) = FakeApp::new();
        let engine = Engine::start(app, GpuChoice::Preferred).unwrap();
        let scripted = Scripted::new((8, 8), []);
        scripted.panic_when_dropped();
        engine.attach_preview(scripted.maker()).unwrap();
        assert_eq!(engine.close(), Err(CraftError::Internal { message: "the scripted surface panicked as it was dropped".to_string() }));
        assert!(shared.dropped.load(Ordering::SeqCst), "the session was dropped after the surface");
    }

    /// A handled attach whose caller stopped waiting before the engine answered it lets its slot go in the
    /// same step: its maker ran and configured the surface, yet no slot holds it by the time the next call
    /// runs, while the slot attached before it holds its own and draws.
    #[test]
    fn a_handled_attach_nobody_waits_for_leaves_no_slot_and_its_sibling_drawing() {
        let (app, shared) = FakeApp::new();
        let engine = Arc::new(Engine::start(app, GpuChoice::Preferred).unwrap());
        let sibling = sibling_slot(&engine);
        let unclaimed = Scripted::new((16, 12), []);
        let blocked = busy(&engine, &shared);
        // Handed over while the engine is inside another call, and its answer let go before the engine can send it.
        drop(engine.send_attach_preview_slot(unclaimed.clone().maker(), PreviewTurn::InOrder).unwrap());
        shared.released.open();
        assert_eq!(blocked.join().unwrap(), Ok(Value::Null));
        assert_sibling_draws(&engine, &sibling);
        assert_eq!((unclaimed.configured(), unclaimed.holders()), (vec![(16, 12)], 1), "the attach never ran, or a slot kept its surface");
    }

    /// A slot attached by handle beside those a test lets go, whose script answers one present.
    fn sibling_slot(engine: &Engine) -> (PreviewHandle, Scripted) {
        let script = Scripted::new((8, 8), [wgpu::CurrentSurfaceTexture::Timeout]);
        let handle = engine.send_attach_preview_slot(script.clone().maker(), PreviewTurn::InOrder).and_then(Answer::wait).unwrap();
        (handle, script)
    }

    /// The sibling slot draws: a present into it reaches its own surface, which it still holds.
    fn assert_sibling_draws(engine: &Engine, (handle, script): &(PreviewHandle, Scripted)) {
        let drew = engine.send_present_shown_slot(*handle, json!({ "how": "draw" }), PreviewTurn::InOrder).and_then(Answer::wait);
        assert_eq!((drew, script.acquired(), script.holders()), (Ok(Presented::Skipped), 1, 2), "the sibling slot stopped drawing");
    }

    /// A handled attach's answer the engine sent and its caller then let go unread hands the engine a
    /// detach of its slot, which the next call finds done, while the slot attached before it holds its own
    /// and draws; an answer read, waited for or awaited, leaves its slot the caller's.
    #[test]
    fn an_answer_let_go_unread_lets_its_slot_go_and_one_read_keeps_it() {
        let (app, _shared) = FakeApp::new();
        let engine = Engine::start(app, GpuChoice::Preferred).unwrap();
        let sibling = sibling_slot(&engine);
        let (unread, read) = (Scripted::new((16, 12), []), Scripted::new((4, 6), []));
        let answer = engine.send_attach_preview_slot(unread.clone().maker(), PreviewTurn::InOrder).unwrap();
        // The call after the attach is answered only once the attach's answer was sent.
        assert_eq!(call(&engine, "echo"), Ok(Value::Null));
        assert_eq!(unread.holders(), 2, "the attach's slot went before its answer was let go");
        drop(answer);
        assert_sibling_draws(&engine, &sibling);
        assert_eq!(unread.holders(), 1, "the slot of an answer let go unread kept its surface");
        let awaited = engine.send_attach_preview_slot(read.clone().maker(), PreviewTurn::InOrder).unwrap();
        let handle = pollster::block_on(awaited.answered()).unwrap();
        assert_eq!(call(&engine, "echo"), Ok(Value::Null));
        let still = engine.send_has_preview_surface_slot(handle, PreviewTurn::InOrder).and_then(Answer::wait);
        assert_eq!((still, read.holders()), (Ok(true), 2), "the slot of an answer read was let go");
    }

    /// A handled attach answered as its receipt holds its slot while the receipt lives, unread, and hands the
    /// engine a detach of the slot when the receipt is dropped, which the next call finds done, while the slot
    /// attached before it draws on.
    #[test]
    fn a_receipt_answered_holds_its_slot_until_it_is_dropped() {
        let (app, _shared) = FakeApp::new();
        let engine = Engine::start(app, GpuChoice::Preferred).unwrap();
        let sibling = sibling_slot(&engine);
        let held = Scripted::new((16, 12), []);
        let receipt = engine.send_attach_preview_slot_receipt_of(held.clone().maker().into(), PreviewTurn::InOrder).and_then(Answer::wait).unwrap();
        let handle = receipt.handle();
        let holds = || engine.send_has_preview_surface_slot(handle, PreviewTurn::InOrder).and_then(Answer::wait);
        assert_eq!((holds(), held.holders()), (Ok(true), 2), "the receipt's slot holds its surface while the receipt lives");
        drop(receipt);
        assert_sibling_draws(&engine, &sibling);
        assert_eq!((holds(), held.holders()), (Ok(false), 1), "the dropped receipt let its slot go");
    }

    /// A refused attach lets its maker go through the disposer, so a maker that panics as it goes leaves
    /// the caller's thread with the refusal every call then gets: after close, and through a sender taken
    /// before the close, once the engine has stopped. Both attaches, the default and a handled one.
    #[test]
    fn a_refused_attach_lets_its_maker_go_and_answers_the_refusal() {
        let (app, _shared) = FakeApp::new();
        let engine = Engine::start(app, GpuChoice::Preferred).unwrap();
        let racer = engine.racer().unwrap();
        engine.close().unwrap();
        let turn = PreviewTurn::InOrder;
        assert_eq!(engine.send_attach_preview(maker_that_panics_as_it_goes(), turn).err(), Some(closed()), "the default attach after close");
        assert_eq!(engine.send_attach_preview_slot(maker_that_panics_as_it_goes(), turn).err(), Some(closed()), "a handled attach after close");
        assert_eq!(hand_over(&racer, Message::preview_attach(maker_that_panics_as_it_goes(), turn)).err(), Some(closed()), "the default attach sent");
        assert_eq!(hand_over(&racer, Message::preview_attach_slot(maker_that_panics_as_it_goes(), turn)).err(), Some(closed()), "a handled attach sent");
    }

    /// Attaches queued behind a close, whose makers panic as they are let go, each go through the disposer
    /// as the engine ends: the close answers the first such panic, and the end goes on to the session's
    /// drop. Both attaches, the default and a handled one.
    #[test]
    fn attaches_discarded_at_close_go_through_the_disposer_and_the_end_goes_on() {
        let (app, shared) = FakeApp::new();
        let engine = Arc::new(Engine::start(app, GpuChoice::Preferred).unwrap());
        let racer = engine.racer().unwrap();
        let blocked = busy(&engine, &shared);
        let closer = close_begun(&engine);
        let turn = PreviewTurn::InOrder;
        // Sent through a sender taken before the close, so each lands behind the close's own message.
        assert!(hand_over(&racer, Message::preview_attach(maker_that_panics_as_it_goes(), turn)).is_ok());
        assert!(hand_over(&racer, Message::preview_attach_slot(maker_that_panics_as_it_goes(), turn)).is_ok());
        shared.released.open();
        assert_eq!(closer.join().unwrap(), Err(CraftError::internal(HANDED_IN_PANIC)), "the close's answer");
        assert!(shared.dropped.load(Ordering::SeqCst), "the end stopped before the session's drop");
        assert_eq!(blocked.join().unwrap(), Ok(Value::Null));
    }

    /// A sender taken before a close lands nothing once the engine's end has shut its inbox: a call sent
    /// between the end's drain and the inbox's drop is refused at its sender as every call after close is,
    /// its maker let go there through the disposer, and no answer is left behind for anyone to wait on.
    #[test]
    fn a_call_sent_between_the_end_s_drain_and_the_inbox_s_drop_is_refused_at_its_sender() {
        let (app, _shared) = FakeApp::new();
        let engine = Engine::start(app, GpuChoice::Preferred).unwrap();
        let racer = engine.racer().unwrap();
        let (sent, refused) = mpsc::channel();
        let late = racer.clone();
        racer.run_between_drain_and_drop(Box::new(move || {
            for _ in 0..2 {
                let attach = Message::preview_attach_slot(maker_that_panics_as_it_goes(), PreviewTurn::InOrder);
                let _ = sent.send(hand_over(&late, attach).err());
            }
        }));
        assert_eq!(engine.close(), Ok(()), "the close");
        let refusals = [refused.recv_timeout(DEADLINE), refused.recv_timeout(DEADLINE)];
        assert_eq!(refusals, [Ok(Some(closed())), Ok(Some(closed()))], "a call landed in the inbox after its drain");
    }

    /// Every attach that takes a maker takes a closure boxed where it is written, its argument untyped, as it
    /// always has, and runs it on the engine's device.
    #[test]
    fn every_attach_that_takes_a_maker_takes_a_boxed_closure() {
        let (app, _shared) = FakeApp::new();
        let engine = Engine::start(app, GpuChoice::Preferred).unwrap();
        let unavailable = Err(CraftError::gpu("unavailable"));
        assert_eq!(engine.attach_preview(Box::new(|_| Err(CraftError::gpu("unavailable")))), unavailable, "attach_preview");
        let sent = engine.send_attach_preview(Box::new(|_| Err(CraftError::gpu("unavailable"))), PreviewTurn::InOrder).and_then(Answer::wait);
        assert_eq!(sent, unavailable, "send_attach_preview");
        let slot = engine.send_attach_preview_slot(Box::new(|_| Err(CraftError::gpu("unavailable"))), PreviewTurn::InOrder).and_then(Answer::wait);
        assert_eq!(slot.map(drop), unavailable, "send_attach_preview_slot");
    }

    /// An app that keeps the trait's default previews nothing: `Unsupported`, and the engine serves on.
    #[test]
    fn an_app_without_previews_answers_unsupported_and_keeps_serving() {
        let engine = Engine::start(EchoApp, GpuChoice::Preferred).unwrap();
        attach_script(&engine, (8, 8));
        assert_eq!(engine.present(Value::Null), Err(CraftError::unsupported("this app previews no frames")));
        assert_eq!(engine.request("echo", json!({ "n": 1 })), Ok(json!({ "n": 1 })));
        engine.close().unwrap();
    }

    /// A panic inside the app becomes `Internal` — carrying the panic's message — and the session is
    /// intact: the value set before the panics is still there, and the engine answers calls on.
    #[test]
    fn a_panic_becomes_internal_and_the_session_stays() {
        let (app, _shared) = FakeApp::new();
        let engine = Engine::start(app, GpuChoice::CpuOnly).unwrap();
        engine.request("value_set", json!({ "v": 7 })).unwrap();
        for (method, expected) in [("panic_str", "boom"), ("panic_fmt", "boom 7")] {
            assert_eq!(call(&engine, method), Err(CraftError::Internal { message: expected.to_string() }), "{method}");
        }
        // A payload that is neither `&str` nor `String` answers what the error mapping makes of it.
        assert_eq!(call(&engine, "panic_value"), Err(CraftError::from_panic(Box::new(42u64))));
        // A payload whose own drop panics again is caught as well, after the guard of the call.
        assert_eq!(call(&engine, "panic_payload_drop"), Err(CraftError::Internal { message: PAYLOAD_PANICKED.to_string() }));
        // The session the panics hit is the session that keeps serving: the value set before them
        // is still there, and calls run on.
        assert_eq!(call(&engine, "value_get").unwrap(), Value::from(7));
        assert_eq!(call(&engine, "echo").unwrap(), Value::Null);
        engine.close().unwrap();
    }

    /// What an Apple framework puts aside on the engine's thread is let go of as the call ends, whether it answers
    /// or panics, and not as the thread does: a preview's layer, which a drawable puts aside as it goes, is free
    /// once its detach is answered, with the engine still running.
    #[cfg(target_vendor = "apple")]
    #[test]
    fn what_a_call_puts_aside_is_let_go_of_as_the_call_ends() {
        use objc2::rc::{Retained, Weak};
        use objc2::runtime::NSObject;

        for panics in [false, true] {
            let mut aside = Weak::default();
            let ended = guarded(|| {
                let object = NSObject::new();
                aside = Weak::from_retained(&object);
                let _ = Retained::autorelease_ptr(object);
                assert!(aside.load().is_some(), "the object was let go of at once, so nothing was put aside");
                assert!(!panics, "the call's own panic");
            });
            assert_eq!(ended.is_err(), panics, "{ended:?}");
            assert!(aside.load().is_none(), "the object is held past the call that put it aside");
        }
    }

    /// A panic that lands in the middle of a mutation leaves the session as the panic left it — the
    /// document is kept, not rolled back and not lost — and the engine keeps answering.
    #[test]
    fn a_panic_mid_mutation_keeps_the_document_as_it_stood() {
        let (app, _shared) = FakeApp::new();
        let engine = Engine::start(app, GpuChoice::CpuOnly).unwrap();
        engine.request("value_set", json!({ "v": 3 })).unwrap();
        // This call writes and then panics: the write is part of the kept document.
        let answer = engine.request("panic_after_write", json!({ "v": 4 }));
        assert!(matches!(answer, Err(CraftError::Internal { .. })), "panic mid-write answered {answer:?}");
        assert_eq!(call(&engine, "value_get").unwrap(), Value::from(4));
        engine.request("value_set", json!({ "v": 5 })).unwrap();
        assert_eq!(call(&engine, "value_get").unwrap(), Value::from(5));
        engine.close().unwrap();
    }

    /// After `close` every call answers `Internal` naming the close, without waiting for anything;
    /// a second close answers `Ok`, and closes racing each other all answer `Ok` without joining
    /// the same thread twice.
    #[test]
    fn calls_after_close_answer_internal_and_close_is_idempotent() {
        let (app, _shared) = FakeApp::new();
        let engine = Engine::start(app, GpuChoice::CpuOnly).unwrap();
        engine.close().unwrap();
        // Plan §16's own words for a call after close, written out rather than read from the
        // constant, so a reworded refusal fails here.
        assert_eq!(call(&engine, "echo"), Err(CraftError::Internal { message: "engine is closed".to_string() }));
        engine.close().unwrap();
        // Four closes racing each other: exactly one takes the thread and joins it, the rest
        // answer `Ok` once it has, and none of them panics or hangs.
        let (app, _shared) = FakeApp::new();
        let engine = Arc::new(Engine::start(app, GpuChoice::CpuOnly).unwrap());
        let closers: Vec<_> = (0..4)
            .map(|_| {
                let engine = engine.clone();
                thread::spawn(move || engine.close())
            })
            .collect();
        for closer in closers {
            let answer = closer.join().unwrap_or_else(|_| panic!("a closer panicked"));
            assert!(answer.is_ok(), "a racing close answered {answer:?}");
        }
    }

    /// `close` waits for the call in flight: it answers only after the blocked call reached its
    /// own end, so nothing is joined mid-call.
    #[test]
    fn close_waits_for_the_call_in_flight() {
        let (app, shared) = FakeApp::new();
        let engine = Arc::new(Engine::start(app, GpuChoice::CpuOnly).unwrap());
        let blocked = busy(&engine, &shared);
        let closer = close_begun(&engine);
        assert!(!closer.is_finished(), "close answered before the call in flight ended");
        shared.released.open();
        assert_eq!(closer.join().unwrap(), Ok(()));
        assert_eq!(blocked.join().unwrap(), Ok(Value::Null), "the call in flight was not finished before the thread stopped");
        assert_eq!(call(&engine, "echo"), Err(closed()), "the engine answered after it was closed");
    }

    /// A freed mapping of a size the allocator has seen waits for the next block of it, and a phone counts
    /// what waits as the app's. An engine's close is where the app's largest buffers go with no export to
    /// follow them, so the close asks for what waits: an app that has closed has its memory back.
    #[cfg(all(target_vendor = "apple", target_arch = "aarch64"))]
    #[test]
    fn a_close_gives_back_what_the_sessions_freeing_left_waiting() {
        // A size no other test of this crate frees.
        crate::platform::allocator::gives_back_what_waits(6 << 20, || {
            Engine::start(EchoApp, GpuChoice::CpuOnly).expect("the engine starts").close().expect("the engine closes");
        });
    }

    /// An idle app frees and asks for nothing, so what waits stays with it until the system asks for memory. A start has
    /// the system say so to the process itself, and the word gives back what waits.
    #[cfg(all(target_vendor = "apple", target_arch = "aarch64"))]
    #[test]
    fn what_waits_goes_back_when_the_system_says_that_memory_runs_short() {
        use crate::platform::memory::pressure;

        let _engine = Engine::start(EchoApp, GpuChoice::CpuOnly).expect("the engine starts");
        assert_eq!(pressure::HEARS.get(), Some(&true), "the start left the system unasked");
        // A size no other test of this crate frees.
        crate::platform::allocator::gives_back_what_waits(7 << 20, || pressure::heard(std::ptr::null_mut()));
    }

    /// A close racing calls and another close keeps every promise `close` makes: a call handed over
    /// before the close is answered whole, a call made once the close has begun is refused at once
    /// without waiting for the engine, and a second close returns only once the session has ended.
    #[test]
    fn a_close_racing_calls_and_a_close_answers_each_as_close_promises() {
        let (app, shared) = FakeApp::new();
        let engine = Arc::new(Engine::start(app, GpuChoice::CpuOnly).unwrap());
        let blocked = busy(&engine, &shared);
        // Handed over before the close begins, so it is queued ahead of `Close`.
        let queued = queue_call(&engine, "echo", json!({ "n": 1 }));
        let first_close = close_begun(&engine);
        // Answered while the engine is still inside the call in flight, so it never waited for it.
        let (answer, refused) = mpsc::channel();
        let refusing = engine.clone();
        thread::spawn(move || answer.send(call(&refusing, "echo")));
        assert_eq!(recv(&refused), Err(closed()));
        assert!(!blocked.is_finished(), "a call made after close waited for the engine");
        // What the second close saw of the session as it returned.
        let (closing, seen) = (engine.clone(), shared.clone());
        let second_close = thread::spawn(move || (closing.close(), seen.dropped.load(Ordering::SeqCst)));
        shared.released.open();
        assert_eq!(second_close.join().unwrap(), (Ok(()), true), "a second close returned before the session ended");
        assert_eq!(recv(&queued), Ok(json!({ "n": 1 })), "a call handed over before the close was not answered whole");
        assert_eq!(first_close.join().unwrap(), Ok(()));
        assert_eq!(blocked.join().unwrap(), Ok(Value::Null));
    }

    /// A call that loses its race to a close is refused with `engine is closed`, never answered as
    /// though it ran. The racer holds the sender it took before the close took the inbox:
    /// - a call it queues behind the close is refused as soon as the engine stops, while the
    ///   session's drop is still held, and the sender it still holds does not keep the engine
    ///   running;
    /// - a call it sends once the engine has stopped is refused at once.
    #[test]
    fn a_call_that_loses_its_race_to_close_is_refused_never_answered() {
        let (app, shared) = FakeApp::new();
        let engine = Arc::new(Engine::start(app, GpuChoice::CpuOnly).unwrap());
        call(&engine, "hold_drop").unwrap();
        let racer = engine.racer().unwrap();
        let blocked = busy(&engine, &shared);
        let closer = close_begun(&engine);
        // Handed over from this thread once the close has begun and before the call in flight is
        // let go, so it is queued behind the `Close` before the engine can stop, however slowly
        // either side runs. Its answer is taken the way a public call takes its own, so what this
        // proves is the refusal the caller gets, `engine is closed`; on a thread of its own only so
        // a broken engine fails at the deadline instead of hanging the suite.
        let raced = hand_over(&racer, Message::request("value_set", json!({ "v": 1 }), PreviewTurn::InOrder)).unwrap();
        let waiter = thread::spawn(move || answer_of(raced));
        shared.released.open();
        assert!(eventually(|| waiter.is_finished()), "a call queued behind the close was never refused");
        assert_eq!(waiter.join().unwrap(), Err(closed()), "a call queued behind the close was not refused with `engine is closed`");
        assert!(!shared.dropped.load(Ordering::SeqCst), "a call queued behind the close waited for the session's drop");
        shared.drop_released.open();
        assert_eq!(closer.join().unwrap(), Ok(()));
        assert_eq!(blocked.join().unwrap(), Ok(Value::Null));
        assert_eq!(call_on(&racer, "value_set", json!({ "v": 2 })), Err(closed()), "a call sent after the engine stopped");
    }

    /// Dropping a handle without `close` closes the engine: the session has ended, and its thread
    /// has been joined, by the time the drop returns.
    #[test]
    fn dropping_the_engine_ends_the_session_before_the_drop_returns() {
        let (app, shared) = FakeApp::new();
        let engine = Engine::start(app, GpuChoice::CpuOnly).unwrap();
        // A session whose drop is held, so a handle's drop that left the thread to end on its own
        // would have returned while the session's drop is still running.
        call(&engine, "hold_drop").unwrap();
        let dropper = thread::spawn(move || drop(engine));
        assert!(shared.drop_entered.wait(), "the session's drop never began");
        assert!(!dropper.is_finished(), "the engine's drop returned while its session was still running");
        shared.drop_released.open();
        dropper.join().unwrap();
        assert!(shared.dropped.load(Ordering::SeqCst));
    }

    /// `begin_close` refuses every call made after it without waiting for the thread, so a caller that
    /// must not block leaves the wait to a later `close`: the calls handed over before it still run, in
    /// order, the thread stops only at the `close`, and a call from inside the engine's own call is
    /// told it may not wait.
    #[test]
    fn begin_close_refuses_later_calls_at_once_and_a_later_close_joins() {
        let (app, shared) = FakeApp::new();
        let engine = Arc::new(Engine::start(app, GpuChoice::CpuOnly).unwrap());
        let blocked = busy(&engine, &shared);
        let before = engine.send_request("echo", json!({ "n": 1 }), PreviewTurn::InOrder).unwrap();
        assert!(engine.begin_close(), "outside the engine's own calls the thread may be waited for");
        // Handed over, not waited for: a call that was accepted would never answer while the blocked one runs.
        assert_eq!(engine.send_request("echo", Value::Null, PreviewTurn::InOrder).err(), Some(closed()), "a call made after begin_close was accepted");
        assert!(!shared.dropped.load(Ordering::SeqCst), "begin_close waited for the session to end");
        shared.released.open();
        assert_eq!(blocked.join().unwrap(), Ok(Value::Null));
        assert_eq!(pollster::block_on(before.answered()), Ok(json!({ "n": 1 })));
        assert_eq!(engine.close(), Ok(()));
        assert!(shared.dropped.load(Ordering::SeqCst), "the close that follows begin_close did not wait for the session");

        let (engine, _shared) = self_aware_engine(GpuChoice::CpuOnly);
        assert_eq!(call(&engine, "begin_close_self"), Ok(Value::Bool(false)), "a wait from inside the engine's own call is for itself");
        assert_eq!(call(&engine, "echo"), Err(closed()));
        assert_eq!(engine.close(), Ok(()));
    }

    /// A panic in the session's own drop is caught like a panic in a call: the close answers it as
    /// `Internal` with the panic's message, and the thread has stopped in good order.
    #[test]
    fn a_panic_in_the_sessions_drop_is_the_closes_answer() {
        let (app, shared) = FakeApp::new();
        let engine = Engine::start(app, GpuChoice::CpuOnly).unwrap();
        call(&engine, "drop_panicking").unwrap();
        assert_eq!(engine.close(), Err(CraftError::Internal { message: "boom on drop".to_string() }));
        assert!(shared.dropped.load(Ordering::SeqCst));
        assert_eq!(engine.close(), Ok(()));
    }

    /// A call from inside one of the engine's own calls is refused at once rather than waiting for
    /// itself, and a close from there stops the engine after that call without joining its own
    /// thread; a close from outside then joins it.
    #[test]
    fn calls_from_inside_the_engines_own_calls_are_refused_and_never_wait() {
        let (engine, shared) = self_aware_engine(GpuChoice::CpuOnly);
        let reentered = from_another_thread(&engine, |engine| engine.request("reenter", Value::Null));
        assert_eq!(reentered, Ok(Err(CraftError::Internal { message: REENTERED.to_string() })));
        assert_eq!(call(&engine, "close_self"), Ok(Value::Null));
        assert_eq!(call(&engine, "echo"), Err(closed()));
        assert_eq!(engine.close(), Ok(()));
        assert!(shared.dropped.load(Ordering::SeqCst));
    }

    /// A `request_with_progress` from inside one of the engine's own calls is refused at once too:
    /// the export would wait behind the call that made it, which waits behind it.
    #[test]
    fn an_export_call_from_inside_the_engines_own_calls_is_refused() {
        let (engine, _) = self_aware_engine(GpuChoice::CpuOnly);
        let reentered = from_another_thread(&engine, |engine| engine.request("reenter_progress", Value::Null));
        assert_eq!(reentered, Ok(Err(CraftError::Internal { message: REENTERED.to_string() })));
        engine.close().unwrap();
    }

    /// A sent call is in the engine's queue once `send_*` returns, so calls sent one after another
    /// run in that order however their answers are waited for, and each answer, awaited, is the one
    /// the engine thread sent: awaiting needs no thread to wait on the caller's behalf.
    #[test]
    fn sent_calls_run_in_the_order_they_were_sent_and_each_awaited_answer_is_its_own() {
        let (app, shared) = FakeApp::new();
        let engine = Arc::new(Engine::start(app, GpuChoice::CpuOnly).unwrap());
        let blocked = busy(&engine, &shared);
        let requests: Vec<_> = (0..3).map(|n| engine.send_request("echo", json!({ "n": n }), PreviewTurn::InOrder).unwrap()).collect();
        let frame = engine.send_frame(json!({ "v": 7 }), PixelFormat::Rgba8Straight).unwrap();
        let line = engine.send_mcp("ping").unwrap();
        let export = engine.send_request_with_progress("echo", json!({ "export": true }), |_, _, _| {}, &CancelToken::new()).unwrap();
        shared.released.open();
        assert_eq!(blocked.join().unwrap(), Ok(Value::Null));
        // Awaited last first: the order the engine ran them in is the order they were sent. The fake
        // runs no export, so the export's own answer is the refusal after the `info` it asks first.
        assert_eq!(pollster::block_on(export.answered()), Err(CraftError::unsupported("`echo` does not run with progress in this app")));
        assert_eq!(pollster::block_on(line.answered()), Ok(Some("ping@craftbridge-engine:0".to_string())));
        assert_eq!(pollster::block_on(frame.answered()), FrameBytes::new(1, 1, PixelFormat::Rgba8Straight, vec![7, 0, 0, 255]));
        let echoes: Vec<_> = requests.into_iter().rev().map(|answer| pollster::block_on(answer.answered())).collect();
        assert_eq!(echoes, [Ok(json!({ "n": 2 })), Ok(json!({ "n": 1 })), Ok(json!({ "n": 0 }))]);
        let log = call(&engine, "log").unwrap();
        assert_eq!(log, json!(["wait null", "echo {\"n\":0}", "echo {\"n\":1}", "echo {\"n\":2}", "frame {\"v\":7}", "info null", "log null"]));
        engine.close().unwrap();
    }

    /// A call the engine dropped unrun, behind a close, answers `engine is closed` however its answer
    /// is waited for, never as though it ran.
    #[test]
    fn an_answer_the_engine_never_sent_is_engine_is_closed_awaited_or_waited_for() {
        for awaited in [true, false] {
            let (dropped, waiting) = oneshot::channel::<Result<Value>>();
            drop(dropped);
            let answer = Answer { waiting: Waiting::Plain(waiting) };
            let got = if awaited { pollster::block_on(answer.answered()) } else { answer.wait() };
            assert_eq!(got, Err(closed()), "awaited: {awaited}");
        }
    }

    /// A caller that stopped waiting costs the engine nothing: its call still runs, in order, and
    /// the engine answers the next call as usual.
    #[test]
    fn a_call_whose_caller_stopped_waiting_still_runs_and_the_engine_answers_on() {
        let (app, _shared) = FakeApp::new();
        let engine = Engine::start(app, GpuChoice::CpuOnly).unwrap();
        let (answer, waiting) = oneshot::channel();
        drop(waiting);
        let inbox = engine.racer().unwrap();
        inbox.send(Message::Request { method: "value_set".to_string(), params: json!({ "v": 9 }), turn: PreviewTurn::InOrder, answer }).unwrap();
        assert_eq!(call(&engine, "value_get"), Ok(Value::from(9)));
    }

    /// Two engines are two sessions on two threads: each thread carries the engine name, no id is
    /// shared, and one engine's calls cannot see the other's session (plan §16, edge cases).
    #[test]
    fn two_engines_have_their_own_session_and_thread() {
        let (one, _shared) = FakeApp::new();
        let (two, _shared) = FakeApp::new();
        let first = Engine::start(one, GpuChoice::CpuOnly).unwrap();
        let second = Engine::start(two, GpuChoice::CpuOnly).unwrap();
        first.request("value_set", json!({ "v": 1 })).unwrap();
        second.request("value_set", json!({ "v": 2 })).unwrap();
        assert_eq!(call(&first, "value_get").unwrap(), Value::from(1));
        assert_eq!(call(&second, "value_get").unwrap(), Value::from(2));
        assert_eq!(call(&first, "thread").unwrap(), Value::from(THREAD_NAME));
        assert_eq!(call(&second, "thread").unwrap(), Value::from(THREAD_NAME));
        assert_ne!(call(&first, "thread_id").unwrap(), call(&second, "thread_id").unwrap());
        first.close().unwrap();
        second.close().unwrap();
    }

    // The capability bits an Android arm64 phone's kernel can answer, which the cases below combine:
    // each half-precision bit alone, neither, and both.
    use crate::platform::cpu::{HWCAP_ASIMDHP as ASIMDHP, HWCAP_FPHP as FPHP};

    /// A start built through `start_in_with` on a phone whose kernel answers `hwcap`, with the
    /// constructions its builder ran, how many of them found the folders already made, and the
    /// container it was given.
    fn start_on(hwcap: Option<u64>) -> (Result<Engine>, usize, usize, tempfile::TempDir) {
        let scratch = tempfile::tempdir().unwrap();
        let folders = crate::folders::Folders::inside(scratch.path().join("container"), "");
        let built = std::sync::atomic::AtomicUsize::new(0);
        let from_made_folders = std::sync::atomic::AtomicUsize::new(0);
        let started = cpu::tests::handed_in(hwcap, || {
            Engine::start_in_with(
                &folders,
                |folders| {
                    built.fetch_add(1, Ordering::SeqCst);
                    if folders.config.is_dir() {
                        from_made_folders.fetch_add(1, Ordering::SeqCst);
                    }
                    Ok(FakeApp::new().0)
                },
                GpuChoice::CpuOnly,
            )
        });
        (started, built.load(Ordering::SeqCst), from_made_folders.load(Ordering::SeqCst), scratch)
    }

    /// A processor that lacks either half-precision bit is refused in the words that name the missing
    /// feature, before the app is built and before the folders are made: no Craft app code runs there.
    #[test]
    fn a_processor_below_the_floor_is_refused_before_the_app_is_built() {
        for bits in [0, FPHP, ASIMDHP, 0b11] {
            let (started, built, _, scratch) = start_on(Some(bits));
            let expected = cpu::require_fp16(Some(bits)).unwrap_err();
            assert!(matches!(expected, CraftError::Unsupported { .. }), "{expected:?}");
            assert_eq!(started.err(), Some(expected), "bits {bits:#x}");
            assert_eq!(built, 0, "bits {bits:#x}: the app was built on a refused processor");
            assert!(!scratch.path().join("container").exists(), "bits {bits:#x}: a refused start touched the folders");
        }
    }

    /// The refusal names the feature the processor lacks, and only that one.
    #[test]
    fn the_refusal_names_the_missing_feature() {
        let words = |bits| match start_on(Some(bits)).0.err() {
            Some(CraftError::Unsupported { message }) => message,
            other => panic!("expected Unsupported, got {other:?}"),
        };
        let lacks_scalar = words(ASIMDHP);
        assert!(lacks_scalar.contains("HWCAP_FPHP") && !lacks_scalar.contains("HWCAP_ASIMDHP"), "{lacks_scalar}");
        let lacks_vector = words(FPHP);
        assert!(lacks_vector.contains("HWCAP_ASIMDHP") && !lacks_vector.contains("HWCAP_FPHP"), "{lacks_vector}");
        let lacks_both = words(0);
        assert!(lacks_both.contains("HWCAP_FPHP") && lacks_both.contains("HWCAP_ASIMDHP"), "{lacks_both}");
    }

    /// A processor with both bits starts, builds its app once, from folders the start has already
    /// made, and answers calls; so does a build with no floor at all (the x86_64 emulator, iOS and the
    /// desktop). An app crate leans on the folders being made first to show its app is built inside
    /// the start, after the check, and not before the start began.
    #[test]
    fn a_processor_with_both_bits_and_a_build_with_no_floor_start() {
        for hwcap in [Some(FPHP | ASIMDHP), Some(u64::MAX), None] {
            let (started, built, from_made_folders, _scratch) = start_on(hwcap);
            let engine = started.unwrap_or_else(|error| panic!("{hwcap:?} refused: {error}"));
            assert_eq!(built, 1, "{hwcap:?}");
            assert_eq!(from_made_folders, 1, "{hwcap:?}: the app was built before the start made its folders");
            assert_eq!(call(&engine, "value_get"), Ok(Value::from(0)), "{hwcap:?}");
            engine.close().unwrap();
        }
    }

    /// The other two starts go through the same check, so no way into the engine skips it: an app
    /// already built is refused and its folders are left alone.
    #[test]
    fn every_start_is_refused_below_the_floor() {
        let scratch = tempfile::tempdir().unwrap();
        let folders = crate::folders::Folders::inside(scratch.path().join("container"), "");
        let refused = cpu::require_fp16(Some(0)).unwrap_err();
        cpu::tests::handed_in(Some(0), || {
            assert_eq!(Engine::start(FakeApp::new().0, GpuChoice::CpuOnly).err(), Some(refused.clone()));
            assert_eq!(Engine::start_in(&folders, FakeApp::new().0, GpuChoice::CpuOnly).err(), Some(refused.clone()));
        });
        assert!(!scratch.path().join("container").exists(), "a refused start touched the folders");
    }

    /// Every way into the engine registers the hardware decoders, with hardware decoding on, so no app
    /// starts one that decodes every stream in software because it reached the engine another way. A
    /// registration the start did not make would leave the `Off` this test registers first.
    #[test]
    fn every_start_registers_the_hardware_decoders() {
        let scratch = tempfile::tempdir().unwrap();
        let folders = crate::folders::Folders::inside(scratch.path().join("container"), "");
        let registered = |start: &dyn Fn() -> Result<Engine>| {
            craftbridge_media::register(false);
            let engine = start().unwrap();
            let found = craftbridge_media::availability();
            engine.close().unwrap();
            found
        };
        let starts: [(&str, &dyn Fn() -> Result<Engine>); 3] = [
            ("start", &|| Engine::start(FakeApp::new().0, GpuChoice::CpuOnly)),
            ("start_in", &|| Engine::start_in(&folders, FakeApp::new().0, GpuChoice::CpuOnly)),
            ("start_in_with", &|| Engine::start_in_with(&folders, |_| Ok(FakeApp::new().0), GpuChoice::CpuOnly)),
        ];
        for (name, start) in starts {
            let found = registered(start);
            assert!(found.is_some() && found != Some(craftbridge_media::Availability::Off), "{name} left hardware decoding {found:?}");
        }
    }
}
