//! CraftBridge's exporter (AD7): EffectCraft's own file exporter, run on a thread pool the phone's
//! memory can feed.
//!
//! An export renders frames in parallel and holds every frame in flight at once. EffectCraft keeps
//! that number under what the system has free, but it reads the free memory through a call with no
//! branch for iOS or Android, so on a phone it has no figure and takes the frames in flight from the
//! pool's thread count alone: a long export at a large size then outgrows the app's memory and the
//! system ends the app. The exporter here gives each job a pool of the size the figure the core reads
//! ([`available_memory`]) can hold, and EffectCraft's own rule does the rest, since it follows the
//! pool's size.
//!
//! A frame the memory cannot hold at all is different from a frame it merely holds fewer of at once:
//! the floor of one thread renders a frame larger than the phone's whole memory, and the system ends
//! the app mid-render. So before a job renders, the export compares what its frame needs — the copies
//! its compositor and its output hold of it, [`frame_need`], the same need the pool's size is built
//! from — with what the platform reports, and refuses a frame that cannot fit in words naming the
//! frame and the memory, before a pixel is written. A platform whose figure cannot be read fails the
//! export with its reason: a guess in its place could let the system end the app.
//!
//! What the session's caches hold is memory the platform does not count as available, and they may hold
//! most of what the app may have: they are there to save work, never to stop it. So a frame that lacks
//! only what they can let go of is not refused: they make it room, for as long as its export runs ([`Room`]).
//! It renders once they have made it and the platform, where its figure shows that at all, counts it as available,
//! and not before: they count what they cannot let go of as well, and the app's allocator keeps some of what they do
//! ([`memory_left`]). Its caller can stop it while it waits, and it holds no other export up that fits beside it. The
//! memory it was let in on is no other export's until it ends.
//!
//! A job the memory does not hold back runs on the threads its caller already has, exactly as
//! EffectCraft's exporter alone runs it. A smaller pool is kept from job to job rather than started
//! for each: EffectCraft keeps state on every thread it renders on (each builds an expression runtime
//! once and never frees it, as it expects its threads to live on), so a pool started for every job
//! would build that state again for each job and leave it behind when its threads end.

use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::{Duration, Instant};

use craftbridge_core::{FREED_MEMORY_SHOWS_WITHIN, available_memory, give_back_freed_memory};
use effectcraft_engine::project::render_queue::{OutputFormat, RenderSettings};
use effectcraft_engine::render_queue::{CANCELLED, ExportJob, ExportResult, Exporter, LocalFuture};
use effectcraft_render::memory::{Accountant, Candidate, MemoryHolder};

/// The bytes a pixel of a frame takes in the compositors: four `f32` channels, the number EffectCraft's
/// own rule for its frames in flight counts by.
const BYTES_PER_PIXEL: u64 = 16;

/// The compositor a job's frames render on, which decides how many copies of a frame are held at once.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Compositor {
    Cpu,
    Gpu,
}

/// The copies of a frame in flight that are alive at once on the CPU (`Compositor::copies` says why
/// four). The device checks read it, times the frame's bytes a pixel, from the refusal's own words, so no
/// other language spells it.
const CPU_COPIES: u64 = 4;

/// The copies of a frame in flight that are alive at once on the GPU.
const GPU_COPIES: u64 = 10;

impl Compositor {
    /// The compositor EffectCraft's exporter renders a job on: the GPU's when the project asks for GPU
    /// acceleration and the job has an accelerator, the CPU's otherwise. A job on the GPU may still
    /// render some frames on the CPU, as its compositor is measured; it is counted at the GPU's need,
    /// the larger.
    fn of(gpu_acceleration: bool, accelerated: bool) -> Self {
        if gpu_acceleration && accelerated { Self::Gpu } else { Self::Cpu }
    }

    /// How many times a frame's bytes one frame in flight holds, at the pin, measured as the most memory
    /// a one-frame export of a full-frame layer held above what the process held before it, for every
    /// format EffectCraft writes that was measured. On the CPU: the canvas the comp is drawn on, the
    /// frame of the layer drawn onto it, and what the output makes of the finished frame — its 8-bit
    /// pixels and the writer's or encoder's own buffers — from 2.2 frames (OpenEXR) through 2.4 (PNG,
    /// JPEG), 2.5 (TIFF) and 2.8 (Targa, H.264) to 3.3 (ProRes). On the GPU, its working textures and the
    /// frame read back from them besides: 6.5 frames (PNG at 5K and 8K) to 9.3 (ProRes at 1080p and 4K),
    /// on a Mac's Metal device, which shares the app's memory as a phone's GPU does. Each count is the
    /// whole number above the most measured; a comp with more effects can need more, so the count is a
    /// floor the refusal holds a frame to, never a promise that a frame above it fits.
    fn copies(self) -> u64 {
        match self {
            Self::Cpu => CPU_COPIES,
            Self::Gpu => GPU_COPIES,
        }
    }

    /// The compositor, as the refusal names it.
    fn words(self) -> &'static str {
        match self {
            Self::Cpu => "the CPU",
            Self::Gpu => "the GPU",
        }
    }
}

/// One frame the export holds: the size it is at, its bytes at the compositor's bytes a pixel, and the
/// compositor that renders it.
struct Frame {
    width: u32,
    height: u32,
    bytes: u64,
    on: Compositor,
}

/// What one frame in flight needs: its bytes as many times as its compositor and output hold them. The
/// pool's size divides the memory by this, and [`refusal`] compares it with the memory as it is: the one
/// definition of a frame's need, so a job the pool can hold a frame of is never refused, and a frame no
/// pool can hold is.
fn frame_need(frame: &Frame) -> u64 {
    frame.bytes.saturating_mul(frame.on.copies())
}

/// The number of threads an export may run on: as many as `available` bytes hold frames in flight of
/// `need` bytes each ([`frame_need`]), at least one and at most `cores`. Every thread may hold a frame in
/// flight; on the GPU fewer render at once, so the count errs towards fewer threads, the side that keeps
/// the app alive.
pub(crate) fn pool_size(available: u64, need: u64, cores: usize) -> usize {
    let cores = cores.max(1);
    // A need of no bytes, which no frame has, holds nothing back.
    available.checked_div(need).map_or(cores, |frames| usize::try_from(frames).unwrap_or(usize::MAX).clamp(1, cores))
}

/// The refusal of a job whose frames do not fit: `None` when `threads` frames in flight of `frame`, one
/// per thread of its pool, fit in `available` bytes at [`frame_need`] each, and the words that say why
/// it does not when they do not, naming the frame's size, its compositor and the memory the platform
/// reports. The number a platform reports is never more than `u64::MAX`, so a frame whose need passes
/// that number, from a size too large to count, fits nowhere and is refused everywhere.
fn refusal(available: u64, frame: &Frame, threads: usize) -> Option<String> {
    let need = frame_need(frame);
    (need.saturating_mul(u64::try_from(threads).unwrap_or(u64::MAX)) > available).then(|| {
        format!(
            "a frame of {}x{} needs {need} bytes to render on {} and write, and the device reports {available} bytes available",
            frame.width,
            frame.height,
            frame.on.words()
        )
    })
}

/// The failure of a job whose frame cannot be held to the memory, because the platform's figure could
/// not be read: `why` is the platform's reason.
fn unread(frame: &Frame, why: &str) -> String {
    format!("a frame of {}x{} cannot be checked against the device's memory: {why}", frame.width, frame.height)
}

/// The largest frame the job holds at once: the frame the compositor renders, or the frame the job's
/// output module writes after its crop and resize, whichever is larger. A queue item's other output
/// modules are not counted: EffectCraft hands each module to the exporter as a job of its own, which
/// writes only its own. `None` when the job renders no frame: one that names no composition, which the
/// export itself refuses in its own words, and one whose output is sound alone, which EffectCraft mixes
/// without rendering a picture.
fn frame_of(job: &ExportJob) -> Option<Frame> {
    if job.item.output.format.is_audio_only() {
        return None;
    }
    let comp = job.project.comp(job.item.comp)?;
    let pixels = |(width, height): (u32, u32)| u64::from(width).saturating_mul(u64::from(height));
    let rendered = job.item.settings.output_size(comp);
    let written = job.item.output.output_size(comp, &job.item.settings);
    let (width, height) = if pixels(written) > pixels(rendered) { written } else { rendered };
    let on = Compositor::of(job.project.settings.gpu_acceleration, job.accel.is_some());
    Some(Frame { width, height, bytes: pixels((width, height)).saturating_mul(BYTES_PER_PIXEL), on })
}

/// The pool an export runs on: `threads` threads, named so a debugger or a crash report shows whose they are.
fn build_pool(threads: usize) -> Result<rayon::ThreadPool, String> {
    started(rayon::ThreadPoolBuilder::new().num_threads(threads).thread_name(|index| format!("craftbridge-export-{index}")).build())
}

/// What a pool's start comes to: a pool that cannot start fails the export, which would otherwise run on
/// more threads than the memory holds.
fn started(pool: Result<rayon::ThreadPool, rayon::ThreadPoolBuildError>) -> Result<rayon::ThreadPool, String> {
    pool.map_err(|error| format!("the export's threads could not start: {error}"))
}

/// The name every [`Room`] has among the accountant's holders.
const ROOM: &str = "export frames";

/// The room the caches make for an export's frame: all of the budget but the `left` bytes they may keep, which
/// the accountant counts as memory in use while this lives, so they stay within those whatever budget an engine
/// of the process sets meanwhile. The accountant holds it weakly: as the export lets go of it, however it ends,
/// the caches have the whole budget again. Of two exports at once each has a room of its own.
struct Room {
    caches: &'static Accountant,
    left: AtomicUsize,
    /// What there is for the caches and the exports with a room together, as the last reading for this one has it.
    all: AtomicU64,
    /// What the frame needs, all of it memory the export is let in on, and no other export's for as long as this one
    /// runs: between two frames it holds a part of it, so the platform reports as available what the next frame takes.
    need: u64,
    /// Whether the export still waits for that memory. One waits at a time beside the same caches.
    waits: AtomicBool,
}

/// The rooms of the exports under way, locked for each reading of the platform's figure, so that no two exports are
/// let in on one memory, and never while one waits.
static ROOMS: Mutex<Vec<Weak<Room>>> = Mutex::new(Vec::new());

/// The rooms, those of the exports that have ended left out.
fn rooms() -> MutexGuard<'static, Vec<Weak<Room>>> {
    let mut rooms = ROOMS.lock().unwrap_or_else(PoisonError::into_inner);
    rooms.retain(|room| room.strong_count() > 0);
    rooms
}

/// The rooms that `caches` make.
fn beside<'a>(rooms: &'a [Weak<Room>], caches: &'a Accountant) -> impl Iterator<Item = Arc<Room>> + 'a {
    rooms.iter().filter_map(Weak::upgrade).filter(move |room| std::ptr::eq(room.caches, caches))
}

/// What the exports beside `caches` need that are let in, or the one that `waits`: no other export's, whatever the
/// platform reports.
fn spoken_for(rooms: &[Weak<Room>], caches: &Accountant, waits: bool) -> u64 {
    beside(rooms, caches).filter(|room| room.waits.load(Ordering::SeqCst) == waits).fold(0, |all, room| all.saturating_add(room.need))
}

/// The last room that `caches` make, where there is one: it was made with the whole need of the others counted.
fn last_beside(rooms: &[Weak<Room>], caches: &Accountant) -> Option<Arc<Room>> {
    beside(rooms, caches).last()
}

/// One reading of the memory there is for an export.
struct Reading {
    /// What the platform reports as available.
    reported: u64,
    /// That and what the caches hold: all there is, but for what the exports let in hold of their need already.
    found: u64,
}

impl Reading {
    /// What the caches may keep of what they hold where there is `all` and the exports need `needed`, or `None` where that
    /// is more. As far as they can, they make up for what an export holds already as well, so that the platform's figure,
    /// which leaves it out, comes to show the need of all.
    fn left(&self, all: u64, needed: u64) -> Option<usize> {
        let left = self.found.checked_sub(needed).or_else(|| all.checked_sub(needed))?;
        // More than an address space holds is more than they could hold.
        Some(usize::try_from(left.min(self.found.saturating_sub(self.reported))).unwrap_or(usize::MAX))
    }
}

/// How long an export waits before each look at whether the caches have made its room. The first look follows a
/// freeing on the export's own thread, and settles it unless another thread is freeing them already, which then makes
/// this room as well, or a render holds what they would let go of. The looks are few, so an export whose room never
/// comes is refused soon.
const LOOKS: [Duration; 4] = [Duration::ZERO, Duration::from_millis(10), Duration::from_millis(40), Duration::from_millis(160)];

/// How often an export that waits for memory looks for it.
const LOOKS_AGAIN: Duration = Duration::from_millis(50);

/// Stands still for `time`, unless the export's caller stops it first: `progress` is the way it is told of a cancel, and
/// no frame is counted yet.
fn pause(time: Duration, progress: &mut dyn FnMut(u64, u64) -> bool) -> Result<(), String> {
    if !progress(0, 0) {
        return Err(CANCELLED.into());
    }
    std::thread::sleep(time);
    Ok(())
}

/// The platform's figure, with the allocator asked for the freed memory it keeps, which the platform counts as the
/// app's.
fn memory_left() -> Result<u64, String> {
    give_back_freed_memory();
    available_memory()
}

/// What the caches `caches` counts hold. What an export's room takes of the budget is nothing a cache could give.
fn held_by(caches: &Accountant) -> usize {
    caches.holdings().into_iter().filter(|(name, _)| *name != ROOM).fold(0, |held: usize, (_, bytes)| held.saturating_add(bytes))
}

impl MemoryHolder for Room {
    fn name(&self) -> &'static str {
        ROOM
    }
    fn bytes(&self) -> usize {
        self.caches.budget().saturating_sub(self.left.load(Ordering::SeqCst))
    }
    fn oldest(&self) -> Option<Candidate> {
        None
    }
    fn drop_oldest(&self) -> usize {
        0
    }
    fn refills(&self) -> u64 {
        0
    }
}

/// Where an export's frame goes, as one reading of the platform's figure has it.
enum Place {
    /// In the memory there is, on so many threads: in a room where that leaves an export that waits too little, so that one
    /// counts on none of what this one takes and has the caches make up for it.
    Fits(usize, Option<Arc<Room>>),
    /// In this room, once the caches have made it and the platform has back what they let go of: the bytes the frame
    /// lacks, and the refusal where they do not come.
    Waits(Arc<Room>, u64, String),
    /// Nowhere yet: another export waits for its memory, and what this one lacks beside it is known once that one has it.
    Later,
}

/// The exporter a session holds: every job goes to `inner` inside a pool of the size [`pool_size`]
/// gives for the memory `memory` reports as the job starts, or is refused before it starts.
#[derive(Clone)]
pub(crate) struct PooledExporter {
    inner: Arc<dyn Exporter>,
    memory: fn() -> Result<u64, String>,
    /// How long `memory` may take to count what the caches let go of, or `None` where it never shows it.
    shows_within: Option<Duration>,
    /// Who counts the caches that make room for a frame they leave none.
    caches: &'static Accountant,
    /// The pool the last job the memory held back ran on, for the next job that needs one of its size.
    /// Only the last is kept, so at most one pool's threads wait beside the caller's own.
    kept: Arc<Mutex<Option<Arc<rayon::ThreadPool>>>>,
    /// The room the caches made for the one export this exporter runs, where they had to ([`Self::admit`]).
    room: Option<Arc<Room>>,
}

impl PooledExporter {
    /// EffectCraft's file exporter, the one the command line exports through, on the memory the phone
    /// reports.
    pub(crate) fn new() -> Self {
        Self::beside(Accountant::global(), Arc::new(effectcraft_host::FileExporter::default()), memory_left, FREED_MEMORY_SHOWS_WITHIN)
    }

    /// `inner` on the memory `memory` reports, which counts what the caches `caches` counts let go of `shows_within` that
    /// time.
    pub(crate) fn beside(caches: &'static Accountant, inner: Arc<dyn Exporter>, memory: fn() -> Result<u64, String>, shows_within: Option<Duration>) -> Self {
        Self { inner, memory, shows_within, caches, kept: Arc::default(), room: None }
    }

    /// A pool of `threads` threads: the kept one when it has that many, or a new one, kept in its place.
    fn pool(&self, threads: usize) -> Result<Arc<rayon::ThreadPool>, String> {
        let mut kept = self.kept.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(pool) = kept.as_ref().filter(|pool| pool.current_num_threads() == threads) {
            return Ok(Arc::clone(pool));
        }
        let pool = Arc::new(build_pool(threads)?);
        *kept = Some(Arc::clone(&pool));
        Ok(pool)
    }

    /// The exporter that runs `job`, and whatever jobs are made of it, in the room the caches made for its frame
    /// where they had to; or why it may not run at all, decided before anything of it renders or is written.
    /// `progress` can stop it while it waits for that room.
    pub(crate) fn admit(&self, job: &ExportJob, progress: &mut dyn FnMut(u64, u64) -> bool) -> Result<Self, String> {
        self.weigh(job, progress).map(|(_, room)| Self { room, ..self.clone() })
    }

    /// The threads `job` may run on, with the room the caches made where its frame lacked no more than they
    /// could give, or why it may not run at all: the frame must fit the memory before a pixel of it is painted,
    /// since a floor of one thread would otherwise render a frame larger than the phone's whole memory,
    /// and the system would end the app mid-render — losing the user's work in the app, not just the
    /// export. A job that renders no frame has nothing to hold to the memory and keeps every core; for one
    /// that does, a figure the platform cannot give fails the job with the platform's reason.
    fn weigh(&self, job: &ExportJob, progress: &mut dyn FnMut(u64, u64) -> bool) -> Result<(usize, Option<Arc<Room>>), String> {
        // The pool's ceiling is the size of the pool a thread outside any pool would run on, which is
        // what EffectCraft's own rule counts threads in: the machine's cores, or the count rayon's
        // environment variables set.
        let cores = rayon::current_num_threads();
        let Some(frame) = frame_of(job) else { return Ok((cores, None)) };
        if self.room.is_some() {
            // The room is one frame's need, and it is made: a second weighing would ask the caches for it again.
            return Ok((1, self.room.clone()));
        }
        loop {
            match self.place(&frame, cores)? {
                Place::Fits(threads, room) => return Ok((threads, room)),
                Place::Waits(room, lacks, refused) => return self.wait(&frame, &room, lacks, refused, progress).map(|()| (1, Some(room))),
                Place::Later => pause(LOOKS_AGAIN, progress)?,
            }
        }
    }

    /// The memory as `frame` is weighed.
    fn read(&self, frame: &Frame) -> Result<Reading, String> {
        let before = held_by(self.caches);
        let reported = (self.memory)().map_err(|why| unread(frame, &why))?;
        // The lesser of what they held before the figure and after it, so nothing they let go of or took on
        // between the two is counted twice.
        let held = held_by(self.caches).min(before);
        Ok(Reading { reported, found: reported.saturating_add(u64::try_from(held).unwrap_or(u64::MAX)) })
    }

    /// Where `frame` goes by the platform's figure as it is now, on `cores` threads at most, or why it goes nowhere.
    fn place(&self, frame: &Frame, cores: usize) -> Result<Place, String> {
        let need = frame_need(frame);
        let mut rooms = rooms();
        let reading = self.read(frame)?;
        let (theirs, awaited) = (spoken_for(&rooms, self.caches, false), spoken_for(&rooms, self.caches, true));
        let others = theirs.saturating_add(awaited);
        let available = reading.reported.saturating_sub(others);
        let threads = pool_size(available, need, cores);
        let Some(mut refused) = refusal(available, frame, threads) else { return Ok(Place::Fits(threads, None)) };
        if others > 0 {
            refused.push_str(" beside the frame of another export");
        }
        // This reading leaves out what the others hold of their need, and what is on its way back to the platform for the
        // one that waits. There is as much more, as far as the last room's reading found it.
        let most = last_beside(&rooms, self.caches).map_or(0, |room| room.all.load(Ordering::SeqCst)).max(reading.found);
        let all = most.min(reading.found.saturating_add(others));
        let needed = others.saturating_add(need);
        if awaited > 0 && (needed > all || theirs.saturating_add(need) > reading.reported) {
            // What neither reading has memory for is not worth the wait.
            return if need > most { Err(refused) } else { Ok(Place::Later) };
        }
        let Some(left) = reading.left(all, needed) else { return Err(refused) };
        let room = Arc::new(Room { caches: self.caches, left: left.into(), all: all.into(), need, waits: (awaited == 0).into() });
        let holder: Arc<dyn MemoryHolder> = room.clone();
        self.caches.register(&holder);
        rooms.push(Arc::downgrade(&room));
        Ok(if awaited > 0 { Place::Fits(1, Some(room)) } else { Place::Waits(room, needed.saturating_sub(reading.reported), refused) })
    }

    /// Whether the caches come within what the rooms beside them leave.
    fn made(&self, progress: &mut dyn FnMut(u64, u64) -> bool) -> Result<bool, String> {
        for wait in LOOKS {
            pause(wait, progress)?;
            self.caches.balance();
            if last_beside(&rooms(), self.caches).is_none_or(|room| held_by(self.caches) <= room.left.load(Ordering::SeqCst)) {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Waits until the platform has the memory for `frame`, which lacks `lacks` bytes, and lets the export in as it has,
    /// or answers why it does not run.
    fn wait(&self, frame: &Frame, room: &Room, mut lacks: u64, refused: String, progress: &mut dyn FnMut(u64, u64) -> bool) -> Result<(), String> {
        loop {
            // Read before the caches are asked, so that they make up for an export let in meanwhile.
            let mut others = spoken_for(&rooms(), self.caches, false);
            if !self.made(progress)? {
                return Err(refused);
            }
            let made = Instant::now();
            lacks = loop {
                {
                    let rooms = rooms();
                    let reading = self.read(frame)?;
                    let theirs = spoken_for(&rooms, self.caches, false);
                    let needed = theirs.saturating_add(room.need);
                    let still = needed.saturating_sub(reading.reported);
                    // Once the time is over the platform counts what the caches let go of, and what its figure lacks still
                    // may be what the others hold of their need. No figure tells that from what something else has taken
                    // since the room was made. Where that is so, and the others are between two frames at this look, the
                    // exports come to as much past what there is: at the very worst to all that the others need, 506 MiB
                    // for each 4K export on the CPU and 1,266 MiB for each on the GPU.
                    let over = theirs <= others && self.shows_within.is_none_or(|within| made.elapsed() >= within);
                    if still == 0 || self.shows_within.is_none() || (over && still <= theirs) {
                        room.waits.store(false, Ordering::SeqCst);
                        return Ok(());
                    }
                    if theirs > others {
                        // Another export has begun beside this one: the caches make up for what it takes, and that has its
                        // whole time to come as well.
                        break still;
                    }
                    if over {
                        // The figure may rise by less than the caches let go of, as another app takes some of it, so they
                        // are asked again for what is lacking still: as long as they hold it, and as asking them helps.
                        let all = reading.found.saturating_add(theirs);
                        let Some(left) = reading.left(all, needed).filter(|_| still < lacks) else { return Err(refused) };
                        room.left.store(left, Ordering::SeqCst);
                        room.all.store(all, Ordering::SeqCst);
                        break still;
                    }
                    others = theirs;
                }
                pause(LOOKS_AGAIN, progress)?;
            };
        }
    }

    /// `job` through `inner`, on the pool the memory allows: the one place a job's pool is chosen, so the
    /// exports CraftBridge makes of its own (plan §18) are held to the memory as EffectCraft's are.
    pub(crate) fn run(&self, inner: &dyn Exporter, job: &ExportJob, progress: &mut dyn FnMut(u64, u64) -> bool) -> Result<ExportResult, String> {
        // Named, so the room stands until the export has ended.
        let (threads, _room) = self.weigh(job, progress)?;
        if threads == rayon::current_num_threads() {
            // The caller's own pool already has that many threads, so the job runs there, as
            // EffectCraft's exporter alone runs it: a job the memory does not hold back keeps its
            // threads and what EffectCraft keeps on them.
            return inner.export(job, progress);
        }
        let pool = self.pool(threads)?;
        // The caller's progress hook is not `Send`, so it cannot move onto the pool. The export runs on
        // the pool and asks this thread to call the hook, waiting for the answer, which is the one
        // thread the hook has always been called on.
        let (asks, hears) = mpsc::channel::<(u64, u64, mpsc::Sender<bool>)>();
        let mut outcome = None;
        pool.in_place_scope(|scope| {
            let slot = &mut outcome;
            scope.spawn(move |_| {
                *slot = Some(inner.export(job, &mut |done, total| {
                    let (answer, reply) = mpsc::channel();
                    // A hook that cannot be reached cannot say to go on: the export stops.
                    asks.send((done, total, answer)).is_ok() && reply.recv().unwrap_or(false)
                }));
            });
            while let Ok((done, total, answer)) = hears.recv() {
                let _ = answer.send(progress(done, total));
            }
        });
        outcome.unwrap_or_else(|| Err("the export's threads ended without an answer".into()))
    }
}

impl Exporter for PooledExporter {
    fn formats(&self) -> Vec<OutputFormat> {
        self.inner.formats()
    }

    fn supports_skip_existing(&self, settings: &RenderSettings) -> bool {
        self.inner.supports_skip_existing(settings)
    }

    fn export(&self, job: &ExportJob, progress: &mut dyn FnMut(u64, u64) -> bool) -> Result<ExportResult, String> {
        self.run(&*self.inner, job, progress)
    }

    /// The pool's threads render while this one waits for them, so there is nothing to await.
    fn export_async<'a>(&'a self, job: &'a ExportJob<'a>, progress: &'a mut dyn FnMut(u64, u64) -> bool) -> LocalFuture<'a, Result<ExportResult, String>> {
        Box::pin(async move { self.export(job, progress) })
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::sync::{Once, OnceLock};
    use std::thread::ThreadId;

    use effectcraft_automation::Backend;
    use effectcraft_engine::Session;
    use effectcraft_engine::project::render_queue::{OutputModule, RenderQueueItem};
    use effectcraft_engine::project::{ItemId, Project};
    use effectcraft_engine::render_queue::CANCELLED;
    use effectcraft_media::MediaPool;
    use effectcraft_render::memory::{Candidate, MemoryHolder};

    const MIB: u64 = 1 << 20;
    const GIB: u64 = 1 << 30;

    /// A 1920 by 1080 frame at 16 bytes a pixel.
    const FULL_HD: u64 = 1920 * 1080 * BYTES_PER_PIXEL;

    /// What a 1080p frame in flight needs on the CPU: four copies of its bytes.
    const FULL_HD_NEED: u64 = 4 * FULL_HD;

    /// What a 16 by 16 frame in flight needs on the CPU: four copies of its 4096 bytes.
    const SMALLEST_NEED: u64 = 4 * 16 * 16 * BYTES_PER_PIXEL;

    /// Memory that holds 256 1080p frames in flight: more than any machine the tests run on has cores,
    /// and few enough that an export test with a broken ceiling starts a pool the machine can bear, where
    /// the largest figure would ask for billions of threads.
    const PLENTY: u64 = 256 * FULL_HD_NEED;

    #[test]
    fn the_pool_holds_as_many_frames_in_flight_as_the_memory_holds_needs() {
        assert_eq!(pool_size(4 * GIB, 32 * MIB, 256), 128);
        assert_eq!(pool_size(4 * GIB, 512 * MIB, 128), 8);
        // A 1080p frame in flight needs 126.6 MiB on the CPU: 6 GiB holds 48 of them.
        assert_eq!(pool_size(6 * GIB, FULL_HD_NEED, 128), 48);
    }

    #[test]
    fn the_pool_rounds_down_at_the_edge_of_a_frame() {
        assert_eq!(pool_size(3 * MIB, MIB, 16), 3);
        assert_eq!(pool_size(3 * MIB - 1, MIB, 16), 2);
        assert_eq!(pool_size(4 * MIB - 1, MIB, 16), 3);
    }

    #[test]
    fn the_pool_never_has_fewer_than_one_thread() {
        assert_eq!(pool_size(0, MIB, 8), 1);
        assert_eq!(pool_size(MIB, GIB, 8), 1);
        assert_eq!(pool_size(GIB - 1, GIB, 8), 1);
        assert_eq!(pool_size(GIB, 1, 0), 1, "a count of no cores is one");
        assert_eq!(pool_size(GIB, u64::MAX, 8), 1, "a frame whose need passes every number is the floor of one");
        assert_eq!(pool_size(0, 0, 0), 1);
    }

    #[test]
    fn the_pool_never_has_more_threads_than_cores() {
        assert_eq!(pool_size(64 * GIB, MIB, 6), 6);
        assert_eq!(pool_size(u64::MAX, 1, 6), 6);
        assert_eq!(pool_size(6 * MIB, MIB, 6), 6, "exactly as many frames as cores");
        assert_eq!(pool_size(7 * MIB, MIB, 6), 6);
        assert_eq!(pool_size(GIB, 0, 8), 8, "a need of no bytes holds nothing back");
    }

    impl PooledExporter {
        /// `inner` on the memory `memory` reports, with no caches beside it, so that no test empties another's.
        pub(crate) fn over(inner: Arc<dyn Exporter>, memory: fn() -> Result<u64, String>) -> Self {
            static NONE: Accountant = Accountant::new(usize::MAX);
            Self::beside(&NONE, inner, memory, None)
        }
    }

    /// The pieces of an export job: a project holding one composition `width` by `height`, and a queue
    /// item that renders it, for the test to change before it builds the job.
    pub(crate) fn project_with_comp(width: u32, height: u32) -> (Arc<Project>, RenderQueueItem) {
        let mut backend = Backend::headless(Session::default());
        let params = serde_json::json!({"name": "A", "width": width, "height": height, "duration": 1, "frameRate": 10});
        backend.exec("comp.new", params).expect("the composition is made");
        let project = backend.session().expect("a session").project.clone();
        let comp = project.items.keys().copied().next().expect("the composition's id");
        (project, RenderQueueItem::new(1, comp))
    }

    /// `body` with a job for `item` over `project`, which writes to `out.mp4` and has no accelerator.
    pub(crate) fn with_job<R>(project: &Project, item: &RenderQueueItem, body: impl FnOnce(&ExportJob) -> R) -> R {
        with_job_at(project, item, None, "out.mp4", body)
    }

    /// `body` with a job for `item` over `project`, which writes to `path` and renders with `accel`.
    pub(crate) fn with_job_at<R>(
        project: &Project,
        item: &RenderQueueItem,
        accel: Option<&dyn effectcraft_render::Accelerator>,
        path: &str,
        body: impl FnOnce(&ExportJob) -> R,
    ) -> R {
        let footage = MediaPool::new();
        let job = ExportJob {
            strict_footage: false,
            stop: None,
            project,
            footage: &footage,
            expr: None,
            staged_timeline: false,
            item,
            accel,
            path,
            storage: None,
            label: "#1 A".into(),
            nested_switches: false,
            caches: None,
            renderer: None,
            gpu_frames: None,
            cache_budget: None,
        };
        body(&job)
    }

    fn frame_in(project: &Project, item: &RenderQueueItem) -> Option<(u32, u32, u64, Compositor)> {
        with_job(project, item, |job| frame_of(job).map(|frame| (frame.width, frame.height, frame.bytes, frame.on)))
    }

    fn bytes_of(project: &Project, item: &RenderQueueItem) -> Option<u64> {
        frame_in(project, item).map(|(_, _, bytes, _)| bytes)
    }

    #[test]
    fn a_frame_is_the_size_the_comp_renders_at_sixteen_bytes_a_pixel() {
        let (project, item) = project_with_comp(1920, 1080);
        assert_eq!(frame_in(&project, &item), Some((1920, 1080, FULL_HD, Compositor::Cpu)), "the frame is the size of the comp");
        let (project, mut item) = project_with_comp(1920, 1080);
        item.settings.resolution = 0.5;
        assert_eq!(bytes_of(&project, &item), Some(960 * 540 * 16), "half the render scale is a quarter of the pixels");
    }

    #[test]
    fn a_frame_is_the_larger_of_what_is_rendered_and_what_is_written() {
        let (project, mut item) = project_with_comp(640, 360);
        item.output.resize.enabled = true;
        item.output.resize.lock_aspect = false;
        item.output.resize.width = 3840;
        item.output.resize.height = 2160;
        assert_eq!(frame_in(&project, &item), Some((3840, 2160, 3840 * 2160 * 16, Compositor::Cpu)), "an enlarging resize holds the larger frame");
        let (project, mut item) = project_with_comp(3840, 2160);
        item.output.resize.enabled = true;
        item.output.resize.lock_aspect = false;
        item.output.resize.width = 640;
        item.output.resize.height = 360;
        assert_eq!(frame_in(&project, &item), Some((3840, 2160, 3840 * 2160 * 16, Compositor::Cpu)), "a shrinking resize still renders the full frame");
    }

    #[test]
    fn another_output_module_is_another_jobs_frame() {
        let (project, mut item) = project_with_comp(640, 360);
        let mut larger = OutputModule::default();
        larger.resize.enabled = true;
        larger.resize.lock_aspect = false;
        larger.resize.width = 1280;
        larger.resize.height = 720;
        item.extra_outputs.push(larger.clone());
        assert_eq!(bytes_of(&project, &item), Some(640 * 360 * 16), "the main module's job writes only its own frames");
        // EffectCraft gives the other module a job of its own: the item, with that module as its output.
        item.output = larger;
        assert_eq!(bytes_of(&project, &item), Some(1280 * 720 * 16));
    }

    #[test]
    fn a_job_without_its_comp_has_no_frame() {
        let (project, _) = project_with_comp(16, 16);
        let missing = RenderQueueItem::new(1, ItemId(9999));
        assert_eq!(bytes_of(&project, &missing), None);
    }

    #[test]
    fn a_job_that_writes_sound_alone_renders_no_frame() {
        for format in OutputFormat::ALL {
            let (project, mut item) = project_with_comp(7680, 4320);
            item.output.format = format;
            let sound_alone = matches!(format, OutputFormat::Wav | OutputFormat::Aiff);
            assert_eq!(bytes_of(&project, &item).is_none(), sound_alone, "{format:?}");
        }
    }

    #[test]
    fn a_frame_renders_on_the_gpu_only_where_the_project_asks_for_it_and_the_job_has_an_accelerator() {
        assert_eq!(Compositor::of(true, true), Compositor::Gpu);
        assert_eq!(Compositor::of(true, false), Compositor::Cpu, "no accelerator, nothing to render on but the CPU");
        assert_eq!(Compositor::of(false, true), Compositor::Cpu, "a Software Only project");
        assert_eq!(Compositor::of(false, false), Compositor::Cpu);
        // The job's own accelerator, where the machine has an adapter to make one on.
        let Ok(gpu) = effectcraft_gpu::Gpu::try_headless() else {
            eprintln!("no GPU adapter here: the job with an accelerator is not built");
            return;
        };
        let (project, item) = project_with_comp(1920, 1080);
        assert!(project.settings.gpu_acceleration, "a new project asks for GPU acceleration");
        assert_eq!(with_job_at(&project, &item, Some(&gpu), "out.mp4", |job| frame_of(job).map(|frame| frame.on)), Some(Compositor::Gpu));
    }

    #[test]
    fn a_frame_in_flight_needs_its_bytes_as_often_as_its_compositor_holds_them() {
        let frame = |on| Frame { width: 1920, height: 1080, bytes: FULL_HD, on };
        assert_eq!(frame_need(&frame(Compositor::Cpu)), 4 * FULL_HD);
        assert_eq!(frame_need(&frame(Compositor::Gpu)), 10 * FULL_HD);
        assert_eq!(frame_need(&Frame { width: u32::MAX, height: u32::MAX, bytes: u64::MAX, on: Compositor::Cpu }), u64::MAX, "a need too large to count");
    }

    #[test]
    fn an_8k_export_on_a_phone_that_cannot_hold_the_frame_is_refused_in_words_before_anything_is_written() {
        // A two-gigabyte emulator with 450 MiB free, as the low-memory run leaves it: one 8K frame in
        // flight on the CPU needs four times its 531 MB, which the phone does not have to give.
        let inner = recording(1);
        let exporter = PooledExporter::over(inner.clone(), || Ok(450 * MIB));
        let (project, item) = project_with_comp(7680, 4320);
        let refused = with_job(&project, &item, |job| exporter.export(job, &mut |_, _| true)).expect_err("the frame cannot fit");
        assert_eq!(
            refused, "a frame of 7680x4320 needs 2123366400 bytes to render on the CPU and write, and the device reports 471859200 bytes available",
            "the refusal names the frame's size, its compositor and the memory the platform gave"
        );
        assert!(inner.runs.lock().unwrap().is_empty(), "a refused export reached nothing that could write");
    }

    #[test]
    fn the_refusal_is_pinned_to_its_exact_words_at_the_smallest_size_on_either_compositor() {
        // A 16x16 frame is 4096 bytes; on the CPU it needs 16384, one more than this memory has.
        let (project, item) = project_with_comp(16, 16);
        let exporter = PooledExporter::over(recording(1), || Ok(SMALLEST_NEED - 1));
        let refused = with_job(&project, &item, |job| exporter.export(job, &mut |_, _| true)).expect_err("one byte short of the frame's need");
        assert_eq!(refused, "a frame of 16x16 needs 16384 bytes to render on the CPU and write, and the device reports 16383 bytes available");
        let on_the_gpu = Frame { width: 16, height: 16, bytes: 4096, on: Compositor::Gpu };
        assert_eq!(
            refusal(40_959, &on_the_gpu, 1).as_deref(),
            Some("a frame of 16x16 needs 40960 bytes to render on the GPU and write, and the device reports 40959 bytes available")
        );
        assert_eq!(refusal(40_960, &on_the_gpu, 1), None);
    }

    /// A cache of `items` items, each a quarter of what a 16 by 16 frame needs, `in_use` of which a render holds, so
    /// it cannot let go of them, and all of which a playing preview shows next where they are `protected`.
    pub(crate) struct Cache {
        items: AtomicUsize,
        in_use: usize,
        protected: bool,
    }

    /// What an item of a [`Cache`] holds.
    pub(crate) const ITEM: usize = SMALLEST_NEED as usize / 4;

    impl Cache {
        /// A cache of `items` items, which `caches` counts.
        pub(crate) fn of(items: usize, caches: &Accountant) -> Arc<Self> {
            Self::with(items, 0, false, caches)
        }

        fn with(items: usize, in_use: usize, protected: bool, caches: &Accountant) -> Arc<Self> {
            let cache = Arc::new(Self { items: AtomicUsize::new(items), in_use, protected });
            let holder: Arc<dyn MemoryHolder> = cache.clone();
            caches.register(&holder);
            cache
        }

        fn items(&self) -> usize {
            self.items.load(Ordering::SeqCst)
        }

        /// Keep a hundred items more, as a render keeps its layers, and answer how many `caches` leave it.
        fn fill(&self, caches: &Accountant) -> usize {
            self.items.fetch_add(100, Ordering::SeqCst);
            caches.note_growth(100 * ITEM);
            self.items()
        }
    }

    impl MemoryHolder for Cache {
        fn name(&self) -> &'static str {
            "items"
        }
        fn bytes(&self) -> usize {
            self.items() * ITEM
        }
        fn oldest(&self) -> Option<Candidate> {
            (self.items() > self.in_use).then(|| Candidate { protected: self.protected, ..Candidate::new(0, ITEM, 1) })
        }
        fn drop_oldest(&self) -> usize {
            self.items.fetch_sub(1, Ordering::SeqCst);
            ITEM
        }
    }

    /// An exporter whose one export is what it holds, given the hook its frames are reported to.
    struct Doing<F>(Mutex<Option<F>>);

    impl<F: FnOnce(&mut dyn FnMut(u64, u64) -> bool) -> Result<(), String> + Send> Exporter for Doing<F> {
        fn formats(&self) -> Vec<OutputFormat> {
            Vec::new()
        }
        fn export(&self, job: &ExportJob, progress: &mut dyn FnMut(u64, u64) -> bool) -> Result<ExportResult, String> {
            let export = self.0.lock().unwrap().take().expect("one export");
            export(progress).map(|()| ExportResult { path: job.path.to_string(), ..Default::default() })
        }
    }

    /// The time a phone of these tests has to show what its caches let go of: far more than any of them takes.
    pub(crate) const WITHIN: Option<Duration> = Some(Duration::from_secs(10));

    /// The export of a `width` by `height` frame beside `caches`, on the memory `memory` reports, whose render is
    /// `export`.
    fn export_beside(
        caches: &'static Accountant,
        memory: fn() -> Result<u64, String>,
        size: (u32, u32),
        export: impl FnOnce() -> Result<(), String> + Send + 'static,
    ) -> Result<ExportResult, String> {
        export_within(WITHIN, caches, memory, size, &mut |_, _| true, move |_| export())
    }

    /// [`export_beside`] where the memory shows what the caches let go of `shows_within` that time, whose caller
    /// answers `progress` and whose render reports to the hook it is given.
    fn export_within(
        shows_within: Option<Duration>,
        caches: &'static Accountant,
        memory: fn() -> Result<u64, String>,
        (width, height): (u32, u32),
        progress: &mut dyn FnMut(u64, u64) -> bool,
        export: impl FnOnce(&mut dyn FnMut(u64, u64) -> bool) -> Result<(), String> + Send + 'static,
    ) -> Result<ExportResult, String> {
        let exporter = PooledExporter::beside(caches, Arc::new(Doing(Mutex::new(Some(export)))), memory, shows_within);
        let (project, item) = project_with_comp(width, height);
        with_job(&project, &item, |job| exporter.export(job, progress))
    }

    /// Whether an export waits for the platform to have back what `caches` let go of for it.
    pub(crate) fn one_waits(caches: &Accountant) -> bool {
        beside(&rooms(), caches).any(|room| room.waits.load(Ordering::SeqCst) && held_by(caches) <= room.left.load(Ordering::SeqCst))
    }

    /// What the last room beside `caches` leaves them, in items.
    fn items_left(caches: &Accountant) -> Option<usize> {
        last_beside(&rooms(), caches).map(|room| room.left.load(Ordering::SeqCst) / ITEM)
    }

    fn until_one_waits(caches: &'static Accountant) {
        until("an export waits for its memory", || one_waits(caches));
    }

    fn until(what: &str, so: impl Fn() -> bool) {
        let begun = Instant::now();
        while !so() {
            assert!(begun.elapsed() < Duration::from_secs(5), "it never came to be that {what}");
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    /// The exporter let in for a frame 16 pixels wide that needs `items`, on the memory `memory` shows within `SOON`: its
    /// room stands until it is dropped.
    fn let_in(
        caches: &'static Accountant,
        memory: fn() -> Result<u64, String>,
        items: u32,
        progress: &mut dyn FnMut(u64, u64) -> bool,
    ) -> Result<PooledExporter, String> {
        let exporter = PooledExporter::beside(caches, recording(1), memory, Some(SOON));
        let (project, item) = project_with_comp(16, 4 * items);
        with_job(&project, &item, |job| exporter.admit(job, progress))
    }

    /// The time a phone of these tests has where its memory never comes.
    const SOON: Duration = Duration::from_millis(300);

    /// `body` while an export waits beside `caches` for memory that never comes, until its caller stops it.
    fn while_one_waits(caches: &'static Accountant, body: impl FnOnce()) {
        let goes_on = AtomicBool::new(true);
        std::thread::scope(|together| {
            let first = together.spawn(|| export_within(WITHIN, caches, two_short, (16, 16), &mut |_, _| goes_on.load(Ordering::SeqCst), |_| Ok(())));
            until_one_waits(caches);
            body();
            goes_on.store(false, Ordering::SeqCst);
            assert_eq!(first.join().expect("the first export ends").map(drop), Err(CANCELLED.to_string()));
        });
    }

    /// The figure of a phone of `items` items that the caches `caches` counts alone take from.
    pub(crate) fn phone(items: usize, caches: &Accountant) -> Result<u64, String> {
        Ok((items * ITEM).saturating_sub(held_by(caches)) as u64)
    }

    /// The figure of a platform where a 16 by 16 frame lacks two of its four items, whatever the caches let go of.
    fn two_short() -> Result<u64, String> {
        Ok(2 * ITEM as u64)
    }

    #[test]
    fn a_frame_that_lacks_only_what_the_caches_hold_has_its_room_whatever_budget_an_engine_sets_while_it_renders() {
        static CACHES: Accountant = Accountant::new(40 * ITEM);
        let cache = Cache::of(36, &CACHES);
        let kept = cache.clone();
        export_beside(
            &CACHES,
            || phone(38, &CACHES),
            (16, 16),
            move || {
                assert_eq!(kept.items(), 30, "two items have gone, and the tenth of its budget the accountant frees with them");
                for budget in [40, 20, 80] {
                    CACHES.set_budget(budget * ITEM);
                    let kept = kept.fill(&CACHES);
                    assert!((1..=budget.min(34)).contains(&kept), "{kept} items kept of a budget of {budget}, where the frame left 34");
                }
                Ok(())
            },
        )
        .expect("the caches make the frame its room");
        assert_eq!((CACHES.budget(), cache.fill(&CACHES)), (80 * ITEM, 72), "the budget is the engine's, and the caches have all of it again");
    }

    #[test]
    fn the_caches_have_their_budget_again_however_an_export_ends() {
        static CACHES: Accountant = Accountant::new(40 * ITEM);
        let cache = Cache::of(36, &CACHES);
        let ends: [(&str, fn() -> Result<(), String>); 3] =
            [("done", || Ok(())), ("failed or cancelled", || Err(CANCELLED.into())), ("panicked", || panic!("the render fails"))];
        for (end, export) in ends {
            let _ = std::panic::catch_unwind(|| export_beside(&CACHES, || phone(38, &CACHES), (16, 16), export));
            assert_eq!(cache.items(), 30, "the caches made room for the export that {end}");
            assert_eq!(cache.fill(&CACHES), 36, "{end}");
        }
    }

    #[test]
    fn caches_that_cannot_make_the_room_keep_what_they_hold() {
        static CACHES: Accountant = Accountant::new(40 * ITEM);
        let cache = Cache::of(2, &CACHES);
        let refused = export_beside(&CACHES, || Ok(ITEM as u64), (16, 16), || Ok(())).expect_err("the frame lacks an item more than they hold");
        assert!(refused.ends_with("the device reports 4096 bytes available"), "{refused}");
        assert_eq!((cache.items(), CACHES.holdings().len()), (2, 1));
    }

    /// Holding the room is not giving it: the caches count what a render holds, and what no budget has them let go of.
    #[test]
    fn a_frame_is_let_in_only_once_the_caches_have_made_its_room() {
        static CACHES: Accountant = Accountant::new(40 * ITEM);
        static UNBOUNDED: Accountant = Accountant::new(usize::MAX);
        type Figure = fn() -> Result<u64, String>;
        let (beside_caches, beside_unbounded): (Figure, Figure) = (|| phone(38, &CACHES), || phone(38, &UNBOUNDED));
        // The frame leaves the caches 34 of their 36 items.
        for (caches, available, in_use, made) in
            [(&CACHES, beside_caches, 34, true), (&CACHES, beside_caches, 35, false), (&UNBOUNDED, beside_unbounded, 0, false)]
        {
            let cache = Cache::with(36, in_use, false, caches);
            let kept = cache.clone();
            let export = export_beside(caches, available, (16, 16), move || {
                assert_eq!(kept.items(), 34);
                Ok(())
            });
            assert_eq!(export.is_ok(), made, "{in_use} items in use under a budget of {}: {export:?}", caches.budget());
            assert_eq!(caches.holdings().len(), 1, "the export let go of its room");
        }
    }

    /// EffectCraft keeps the frames a playing preview shows next a little over the budget, and no further.
    #[test]
    fn a_frame_that_lacks_all_that_a_playing_preview_shows_next_has_it() {
        static CACHES: Accountant = Accountant::new(40 * ITEM);
        let cache = Cache::with(36, 0, true, &CACHES);
        // A frame of 64 by 64 needs 64 items, all the phone has.
        export_beside(
            &CACHES,
            || phone(64, &CACHES),
            (64, 64),
            move || {
                assert_eq!(cache.items(), 0);
                Ok(())
            },
        )
        .expect("the preview's frames make the export's its room");
    }

    #[test]
    fn what_the_caches_take_on_as_the_figure_is_read_is_not_theirs_to_keep() {
        static CACHES: Accountant = Accountant::new(40 * ITEM);
        static CACHE: OnceLock<Arc<Cache>> = OnceLock::new();
        let cache = CACHE.get_or_init(|| Cache::of(30, &CACHES));
        static TAKEN_ON: Once = Once::new();
        let figure = || {
            let figure = phone(32, &CACHES);
            TAKEN_ON.call_once(|| {
                CACHE.get().unwrap().items.fetch_add(5, Ordering::SeqCst);
            });
            figure
        };
        export_beside(&CACHES, figure, (16, 16), || {
            assert!(cache.items() <= 28, "{} items kept, where they held 30 as two were available and the frame needs four", cache.items());
            Ok(())
        })
        .expect("the caches make the frame its room");
    }

    #[test]
    fn what_the_caches_let_go_of_as_the_figure_is_read_is_not_counted_in_both() {
        static CACHES: Accountant = Accountant::new(40 * ITEM);
        let cache = Cache::of(2, &CACHES);
        let figure = || {
            CACHES.set_budget(1);
            two_short()
        };
        export_beside(&CACHES, figure, (16, 16), || Ok(())).expect_err("the two items the frame lacks are in the figure already");
        assert_eq!(cache.items(), 0);
    }

    /// Another export's room is counted beside the caches and is not theirs to give.
    #[test]
    fn of_two_exports_at_once_each_has_its_own_room_and_lets_go_of_no_other() {
        static CACHES: Accountant = Accountant::new(40 * ITEM);
        // Two items are available as each export is weighed: the frames before it have taken the rest.
        static ITEMS: AtomicUsize = AtomicUsize::new(38);
        let available = || phone(ITEMS.load(Ordering::SeqCst), &CACHES);
        let cache = Cache::of(36, &CACHES);
        let kept = cache.clone();
        export_beside(&CACHES, available, (16, 16), move || {
            assert_eq!(kept.items(), 30);
            ITEMS.store(32, Ordering::SeqCst);
            let beside_both = kept.clone();
            export_beside(&CACHES, available, (16, 16), move || {
                let kept = beside_both.fill(&CACHES);
                assert!((1..=24).contains(&kept), "{kept} items kept of 32, beside the four each frame needs");
                assert_eq!(items_left(&CACHES), Some(24));
                Ok(())
            })?;
            assert_eq!(kept.fill(&CACHES), 30, "the first export's room stands once the second has ended");
            kept.items.store(1, Ordering::SeqCst);
            ITEMS.store(3, Ordering::SeqCst);
            let mut unasked = |_, _| panic!("a frame lacks two items, and the caches hold one: there is nothing to wait for");
            export_within(WITHIN, &CACHES, available, (16, 16), &mut unasked, |_| Ok(())).expect_err("the frame has no memory");
            Ok(())
        })
        .expect("the caches make each export its room");
        assert_eq!(cache.fill(&CACHES), 36);
    }

    /// The memory the caches let go of for one export is available to the platform until its frame takes it.
    #[test]
    fn no_export_is_let_in_on_the_memory_the_caches_made_room_in_for_another() {
        static CACHES: Accountant = Accountant::new(40 * ITEM);
        // Frames of 32 by 32 need 16 items.
        let cache = Cache::of(36, &CACHES);
        let available = || phone(50, &CACHES);
        export_beside(&CACHES, available, (32, 32), move || {
            assert_eq!(available(), Ok(20 * ITEM as u64), "as much as a second frame needs");
            export_beside(&CACHES, available, (32, 32), move || {
                assert!(cache.items() + 2 * 16 <= 50, "{} items kept beside two frames", cache.items());
                Ok(())
            })?;
            let refused = export_beside(&CACHES, available, (64, 64), || Ok(())).expect_err("a frame of 64 items");
            assert!(refused.ends_with(" bytes available beside the frame of another export"), "{refused}");
            Ok(())
        })
        .expect("the caches make each export its room");
    }

    /// A holder of nothing that stops the thread freeing the caches where it is asked for its oldest item, and has it
    /// go on, to its end, once the export has read what they hold as often as `reads` says.
    #[derive(Default)]
    struct Held {
        stop: Mutex<Option<(mpsc::Sender<()>, mpsc::Receiver<()>)>>,
        reads: Mutex<Option<(usize, mpsc::Sender<()>, std::thread::JoinHandle<()>)>>,
    }

    impl MemoryHolder for Held {
        fn name(&self) -> &'static str {
            "held"
        }
        fn bytes(&self) -> usize {
            let read = self.reads.lock().unwrap().take();
            match read {
                Some((0, go, freeing)) => {
                    drop(go);
                    freeing.join().expect("the other thread ends");
                }
                Some((more, go, freeing)) => *self.reads.lock().unwrap() = Some((more - 1, go, freeing)),
                None => {}
            }
            0
        }
        fn oldest(&self) -> Option<Candidate> {
            let (asked, answer) = self.stop.lock().unwrap().take()?;
            drop(asked);
            let _ = answer.recv();
            None
        }
        fn drop_oldest(&self) -> usize {
            0
        }
    }

    #[test]
    fn an_export_is_not_refused_while_another_thread_frees_the_caches_and_begins_once_it_has() {
        static CACHES: Accountant = Accountant::new(20 * ITEM);
        let cache = Cache::of(21, &CACHES);
        let ((asked, is_asked), (go, goes)) = (mpsc::channel(), mpsc::channel());
        let held = Arc::new(Held { stop: Mutex::new(Some((asked, goes))), ..Default::default() });
        let holder: Arc<dyn MemoryHolder> = held.clone();
        CACHES.register(&holder);
        let freeing = std::thread::spawn(|| CACHES.balance());
        is_asked.recv().expect_err("the other thread stands where it asks what may go");
        // The export reads what they hold before the platform's figure, in this phone's figure, after it, and at its
        // first look for the room.
        *held.reads.lock().unwrap() = Some((3, go, freeing));
        export_beside(
            &CACHES,
            || phone(21, &CACHES),
            (16, 16),
            move || {
                // The budget alone lets the caches keep 18.
                assert!((1..=17).contains(&cache.items()), "{} items kept, where the frame left 17", cache.items());
                Ok(())
            },
        )
        .expect("the frame is not refused for what another thread is doing");
    }

    /// The allocator keeps what the caches let go of for a while, and the platform counts it as the app's: a frame that
    /// rendered sooner would take the app past its limit.
    #[test]
    fn a_frame_is_let_in_only_once_the_platform_has_back_what_the_caches_let_go_of() {
        static CACHES: Accountant = Accountant::new(40 * ITEM);
        static LOOKS: AtomicUsize = AtomicUsize::new(0);
        let cache = Cache::of(36, &CACHES);
        let kept = cache.clone();
        // Weighed at the first look, and the memory back in part at the third and whole at the fourth.
        let figure = || match LOOKS.fetch_add(1, Ordering::SeqCst) {
            0 | 1 => two_short(),
            2 => two_short().map(|short| short + ITEM as u64),
            _ => phone(38, &CACHES),
        };
        export_beside(&CACHES, figure, (16, 16), move || {
            assert_eq!((LOOKS.load(Ordering::SeqCst), kept.items()), (4, 30));
            Ok(())
        })
        .expect("the frame waits for its memory");
    }

    #[test]
    fn a_frame_whose_memory_never_comes_back_is_refused_and_the_caches_have_their_budget_again() {
        static CACHES: Accountant = Accountant::new(40 * ITEM);
        let cache = Cache::of(36, &CACHES);
        let begun = Instant::now();
        let refused =
            export_within(Some(SOON), &CACHES, two_short, (16, 16), &mut |_, _| true, |_| Ok(())).expect_err("the platform never has the frame's memory");
        assert!(refused.ends_with("the device reports 8192 bytes available"), "{refused}");
        assert!((SOON..10 * SOON).contains(&begun.elapsed()), "the export waited {:?}", begun.elapsed());
        assert_eq!(cache.items(), 30, "asking the caches brought nothing, so they were asked once");
        assert_eq!(cache.fill(&CACHES), 36);
    }

    /// Another app may take some of what the caches let go of, and memory the system had compressed gives back less
    /// than it holds.
    #[test]
    fn the_caches_are_asked_again_while_the_platform_has_back_less_than_they_let_go_of() {
        static CACHES: Accountant = Accountant::new(40 * ITEM);
        let _cache = Cache::of(36, &CACHES);
        // Half of what they let go of comes back: ten items for the frame of sixteen at first.
        let half = || -> Result<u64, String> { Ok((36 * ITEM - held_by(&CACHES)) as u64 / 2) };
        export_within(Some(Duration::from_millis(100)), &CACHES, half, (32, 32), &mut |_, _| true, move |_| {
            assert!(half()? >= 16 * ITEM as u64, "{:?} bytes available", half());
            Ok(())
        })
        .expect("the caches hold what the frame lacks");
    }

    /// A Mac's figure stays where it was whatever the caches let go of, and says nothing for or against the frame.
    #[test]
    fn a_frame_begins_as_the_caches_have_made_its_room_where_the_platform_never_shows_it() {
        static CACHES: Accountant = Accountant::new(40 * ITEM);
        let cache = Cache::of(36, &CACHES);
        export_within(None, &CACHES, two_short, (16, 16), &mut |_, _| true, move |_| {
            assert_eq!(cache.items(), 30);
            // A second one waits for the caches alone as well, not for the first to end.
            let mut looks = 0;
            let mut hook = |_, _| {
                looks += 1;
                looks < 20
            };
            export_within(None, &CACHES, two_short, (16, 16), &mut hook, |_| Ok(())).map(drop)
        })
        .expect("the caches made each frame its room");
    }

    /// What an export lacks beside one that waits for its memory is known once that one has it: this one neither begins on
    /// memory that is not there yet nor is refused for want of it.
    #[test]
    fn an_export_weighed_while_another_waits_for_its_memory_is_not_refused_for_what_is_on_its_way() {
        static CACHES: Accountant = Accountant::new(40 * ITEM);
        static ITEMS: AtomicUsize = AtomicUsize::new(0);
        let figure = || Ok((ITEMS.load(Ordering::SeqCst) * ITEM) as u64);
        // The first frame, the caches, what is available beside them and what is once the memory is back: two items, which
        // do not hold the second frame, and then ten, which do, but the caches have none left to make up for them.
        for (size, held, there, back) in [((16, 16), 12, 2, 8), ((32, 32), 7, 10, 20)] {
            ITEMS.store(there, Ordering::SeqCst);
            let _cache = Cache::of(held, &CACHES);
            let (first, second) = std::thread::scope(|together| {
                let first = together.spawn(move || export_beside(&CACHES, figure, size, || Ok(())));
                until_one_waits(&CACHES);
                let mut looks = 0;
                let mut hook = |_, _| {
                    looks += 1;
                    ITEMS.store(if looks < 3 { there } else { back }, Ordering::SeqCst);
                    true
                };
                let second = export_within(WITHIN, &CACHES, figure, (16, 16), &mut hook, move |_| {
                    assert_eq!(ITEMS.load(Ordering::SeqCst), back);
                    Ok(())
                });
                (first.join().expect("the first export ends"), second)
            });
            first.expect("the first frame has its memory");
            second.expect("the second frame has its memory");
        }
    }

    /// Whatever fits runs, as it would were no export waiting: what it takes of the waiting one's memory the caches make
    /// up for, and the waiting one counts on none of it and has its whole time again for that memory to come.
    #[test]
    fn an_export_that_fits_begins_while_another_waits_for_its_memory() {
        static CACHES: Accountant = Accountant::new(40 * ITEM);
        static OTHERS: Accountant = Accountant::new(40 * ITEM);
        static ITEMS: AtomicUsize = AtomicUsize::new(9);
        let figure = || Ok((ITEMS.load(Ordering::SeqCst) * ITEM) as u64);
        let cache = Cache::of(36, &CACHES);
        let _others = Cache::of(36, &OTHERS);
        let (begun, begins) = mpsc::channel();
        std::thread::scope(|together| {
            // A frame of 32 by 32 needs 16 items.
            let waiting = together.spawn(move || {
                export_within(Some(Duration::from_secs(3)), &CACHES, figure, (32, 32), &mut |_, _| true, move |_| {
                    let _ = begun.send(ITEMS.load(Ordering::SeqCst));
                    Ok(())
                })
            });
            until_one_waits(&CACHES);
            std::thread::sleep(Duration::from_secs(2));
            let kept = cache.items();
            export_beside(&OTHERS, || phone(38, &OTHERS), (16, 16), || Ok(())).expect("an export beside other caches has nothing to wait for");
            export_beside(&CACHES, figure, (16, 16), move || {
                assert_eq!(rayon::current_num_threads(), 1, "it takes one frame's memory of nine items, for four each");
                until("the caches make up for the four items it takes", || cache.items() + 4 <= kept);
                let timeout = Err(mpsc::RecvTimeoutError::Timeout);
                // Past the three seconds the waiting one had as it began, and within those it has since this one did.
                assert_eq!(begins.recv_timeout(Duration::from_secs(2)), timeout, "the waiting export ended before its time");
                ITEMS.store(19, Ordering::SeqCst);
                assert_eq!(begins.recv_timeout(Duration::from_millis(200)), timeout, "it began on the four items this one is about to take");
                ITEMS.store(20, Ordering::SeqCst);
                assert_eq!(begins.recv_timeout(Duration::from_secs(5)), Ok(20));
                Ok(())
            })
            .expect("the frame fits");
            waiting.join().expect("the waiting export ends").expect("it has its memory");
        });
    }

    /// The caller can stop an export wherever it waits: for the caches, for the platform and for another export.
    #[test]
    fn an_export_stopped_while_it_waits_ends_there_and_the_caches_have_their_budget_again() {
        static CACHES: Accountant = Accountant::new(40 * ITEM);
        let stopped_at = |look: usize| {
            let (mut asked, begun) = (0, Instant::now());
            let mut hook = |done, total| {
                asked += 1;
                assert_eq!((done, total), (0, 0));
                asked < look
            };
            let stopped = export_within(WITHIN, &CACHES, two_short, (16, 16), &mut hook, |_| panic!("a stopped export renders nothing"));
            assert_eq!((stopped.expect_err("the hook stops it"), asked), (CANCELLED.to_string(), look));
            assert!(begun.elapsed() < Duration::from_secs(5), "the stop was answered after {:?}", begun.elapsed());
        };
        let in_use = Cache::with(36, 36, false, &CACHES);
        for look in 1..=LOOKS.len() {
            stopped_at(look);
        }
        drop(in_use);
        let cache = Cache::of(36, &CACHES);
        for look in 1..=4 {
            stopped_at(look);
        }
        assert_eq!(cache.fill(&CACHES), 36);
        cache.items.store(4, Ordering::SeqCst);
        while_one_waits(&CACHES, || stopped_at(3));
        assert_eq!(cache.fill(&CACHES), 36);
    }

    /// Between two frames an export holds a part of what each takes, and the platform reports the rest as available.
    #[test]
    fn no_export_is_let_in_on_what_another_ones_next_frame_takes() {
        static CACHES: Accountant = Accountant::new(40 * ITEM);
        static HOLDS: AtomicUsize = AtomicUsize::new(0);
        // Frames of 32 by 32 need 16 items.
        let figure = || phone(50 - HOLDS.load(Ordering::SeqCst), &CACHES);
        let cache = Cache::of(36, &CACHES);
        let first = move |progress: &mut dyn FnMut(u64, u64) -> bool| {
            HOLDS.store(4, Ordering::SeqCst);
            assert!(progress(1, 2));
            assert_eq!(figure(), Ok(16 * ITEM as u64), "as much as a second frame needs, with one of the first's out");
            export_beside(&CACHES, figure, (32, 32), move || {
                assert!(cache.items() + 2 * 16 <= 50, "{} items kept beside two frames", cache.items());
                Ok(())
            })
            .map(drop)
        };
        export_within(WITHIN, &CACHES, figure, (32, 32), &mut |_, _| true, first).expect("the caches make each export its room");
    }

    /// The figure leaves out what an export holds of its need, so another beside it is let in where the caches have made up
    /// for both, though the figure never shows as much; and is refused where it does not show this one's need either.
    #[test]
    fn an_export_is_not_refused_for_what_another_holds_already() {
        static CACHES: Accountant = Accountant::new(40 * ITEM);
        static TAKEN: AtomicUsize = AtomicUsize::new(0);
        // Frames of 32 by 32 need 16 items, and there are 38 of them.
        let figure = || phone(38 - TAKEN.load(Ordering::SeqCst), &CACHES);
        // The first frame has taken ten of its own, or all 16, or another app has seven as well.
        for (taken, runs) in [(10, true), (16, true), (23, false)] {
            TAKEN.store(0, Ordering::SeqCst);
            let cache = Cache::of(36, &CACHES);
            export_beside(&CACHES, figure, (32, 32), move || {
                TAKEN.store(taken, Ordering::SeqCst);
                let begun = Instant::now();
                let second = export_within(Some(SOON), &CACHES, figure, (32, 32), &mut |_, _| true, move |_| {
                    assert!(cache.items() + 2 * 16 <= 38, "{} items kept beside two frames", cache.items());
                    assert_eq!(items_left(&CACHES), Some(6));
                    Ok(())
                });
                assert_eq!(second.is_ok(), runs, "with {taken} items taken: {second:?}");
                assert!(begun.elapsed() >= SOON, "what the caches let go of had {:?} to come back", begun.elapsed());
                Ok(())
            })
            .expect("the caches make the first export its room");
        }
    }

    /// What a render holds is counted among the caches, and is not theirs to let go of. An export that fits begins all the
    /// same, as it would were no other waiting, and the one that waits begins on none of what that one has yet to take.
    #[test]
    fn an_export_that_fits_and_one_that_waits_both_come_to_their_end_though_a_render_holds_what_the_caches_would_give() {
        static CACHES: Accountant = Accountant::new(40 * ITEM);
        static ITEMS: AtomicUsize = AtomicUsize::new(9);
        let figure = || Ok((ITEMS.load(Ordering::SeqCst) * ITEM) as u64);
        // A frame of 32 by 32 lacks seven of its 16 items, and leaves the caches the 29 that a render holds.
        let _cache = Cache::with(36, 29, false, &CACHES);
        let (ended, ends) = mpsc::channel();
        std::thread::scope(|together| {
            together.spawn(move || {
                let begun = Instant::now();
                let waiting = export_within(Some(SOON), &CACHES, figure, (32, 32), &mut |_, _| begun.elapsed() < 10 * SOON, |_| Ok(()));
                let _ = ended.send(waiting.map(drop));
            });
            until_one_waits(&CACHES);
            let mut unasked = |_, _| panic!("the frame fits: there is nothing to wait for");
            export_within(WITHIN, &CACHES, figure, (16, 16), &mut unasked, move |_| {
                // The other's 16, four of which this one is about to take.
                ITEMS.store(16, Ordering::SeqCst);
                let refused = ends.recv_timeout(Duration::from_secs(5)).expect("the waiting export ends").expect_err("it has 12 items of its own");
                assert!(refused.ends_with("the device reports 36864 bytes available"), "{refused}");
                Ok(())
            })
            .expect("the frame fits");
        });
    }

    /// One that begins just as the time of the one that waits is over has taken nothing yet of what the figure shows.
    #[test]
    fn an_export_that_waits_has_its_whole_time_again_though_another_begins_as_it_is_over() {
        static CACHES: Accountant = Accountant::new(40 * ITEM);
        static ITEMS: AtomicUsize = AtomicUsize::new(9);
        let figure = || Ok((ITEMS.load(Ordering::SeqCst) * ITEM) as u64);
        let _cache = Cache::of(36, &CACHES);
        let (mut looks, mut beside) = (0, None);
        let mut hook = |_, _| {
            looks += 1;
            if looks == 2 {
                std::thread::sleep(SOON);
                let other = let_in(&CACHES, figure, 4, &mut |_, _| true).expect("the frame fits");
                ITEMS.store(16, Ordering::SeqCst);
                beside = Some((other, Instant::now()));
            }
            true
        };
        let _waited = let_in(&CACHES, figure, 16, &mut hook).expect("the figure holds the frame");
        let (_other, begun) = beside.expect("another export began");
        assert!(begun.elapsed() >= SOON, "it was let in {:?} after the other began", begun.elapsed());
    }

    /// Three exports, the first of which ends while the second runs: the third has all but what the second needs.
    #[test]
    fn an_export_that_has_ended_takes_nothing_from_the_ones_after_it() {
        static CACHES: Accountant = Accountant::new(40 * ITEM);
        static TAKEN: AtomicUsize = AtomicUsize::new(0);
        let figure = || phone(40 - TAKEN.load(Ordering::SeqCst), &CACHES);
        let cache = Cache::of(36, &CACHES);
        let first = let_in(&CACHES, figure, 16, &mut |_, _| true).expect("the caches make the first export its room");
        TAKEN.store(16, Ordering::SeqCst);
        let _second = let_in(&CACHES, figure, 4, &mut |_, _| true).expect("the caches make the second export its room");
        drop(first);
        TAKEN.store(4, Ordering::SeqCst);
        // The 40 there are hold it beside the second one's four, which the figure leaves out.
        let _third = let_in(&CACHES, figure, 33, &mut |_, _| true).expect("the caches make the third export its room");
        assert_eq!((items_left(&CACHES), cache.items()), (Some(0), 0), "the caches keep none of the three that are left: they hold none");
    }

    /// Nor does it hold any of what the figure lacks.
    #[test]
    fn an_export_that_ends_beside_one_that_waits_holds_nothing_of_what_that_one_lacks() {
        static CACHES: Accountant = Accountant::new(40 * ITEM);
        static TAKEN: AtomicUsize = AtomicUsize::new(0);
        let figure = || phone(40 - TAKEN.load(Ordering::SeqCst), &CACHES);
        let _cache = Cache::of(36, &CACHES);
        let mut first = Some(let_in(&CACHES, figure, 16, &mut |_, _| true).expect("the caches make the first export its room"));
        TAKEN.store(16, Ordering::SeqCst);
        let mut looks = 0;
        let mut ends = |_, _| {
            looks += 1;
            if looks == 3 {
                first = None;
                // Another app has the first one's memory, and more.
                TAKEN.store(30, Ordering::SeqCst);
            }
            true
        };
        let refused = let_in(&CACHES, figure, 16, &mut ends).map(drop).expect_err("ten items are left for a frame of 16");
        assert!(refused.ends_with(" bytes available beside the frame of another export"), "{refused}");
    }

    /// Of what the figure lacks when the time is over, the caches are asked for what the other exports cannot hold of it.
    #[test]
    fn the_caches_are_asked_again_beside_another_export_for_what_that_one_cannot_hold() {
        static CACHES: Accountant = Accountant::new(30 * ITEM);
        static TAKEN: AtomicUsize = AtomicUsize::new(0);
        let figure = || phone(42 - TAKEN.load(Ordering::SeqCst), &CACHES);
        let cache = Cache::of(30, &CACHES);
        let _first = let_in(&CACHES, figure, 16, &mut |_, _| true).expect("the caches make the first export its room");
        TAKEN.store(16, Ordering::SeqCst);
        let mut looks = 0;
        let mut takes = |_, _| {
            looks += 1;
            if looks == 3 {
                // The caches have made the room, and another app takes eight of the 23 items there are for the frame of 16.
                assert_eq!((items_left(&CACHES), cache.items()), (Some(10), 3));
                TAKEN.store(24, Ordering::SeqCst);
            }
            true
        };
        let _second = let_in(&CACHES, figure, 16, &mut takes).expect("the caches hold the item it lacks");
        assert_eq!((items_left(&CACHES), figure()), (Some(2), Ok(18 * ITEM as u64)));
        // There are 34 items beside what the other app took, and the two exports need all but two.
        let mut unasked = |_, _| panic!("there is nothing to wait for");
        let_in(&CACHES, figure, 3, &mut unasked).map(drop).expect_err("two items are left for a frame of three");
    }

    /// There may be more by now than as the last room was made: a preview's frame is done, or another export.
    #[test]
    fn an_export_beside_another_has_what_there_is_now() {
        static CACHES: Accountant = Accountant::new(40 * ITEM);
        static ITEMS: AtomicUsize = AtomicUsize::new(20);
        let figure = || phone(ITEMS.load(Ordering::SeqCst), &CACHES);
        let cache = Cache::of(12, &CACHES);
        let _first = let_in(&CACHES, figure, 16, &mut |_, _| true).expect("the caches make the first export its room");
        // Of 65 the first one takes its 16, and the caches have three.
        ITEMS.store(65 - 16, Ordering::SeqCst);
        cache.items.store(3, Ordering::SeqCst);
        let _second = let_in(&CACHES, figure, 32, &mut |_, _| true).expect("the caches make the second export its room");
        assert_eq!((items_left(&CACHES), cache.items()), (Some(1), 0));
    }

    /// Nor does one that waits hold another to what there was as it began to.
    #[test]
    fn an_export_beside_one_that_waits_has_what_there_is_now() {
        static CACHES: Accountant = Accountant::new(40 * ITEM);
        static ITEMS: AtomicUsize = AtomicUsize::new(2);
        let figure = || Ok((ITEMS.load(Ordering::SeqCst) * ITEM) as u64);
        let _cache = Cache::of(36, &CACHES);
        let mut looks = 0;
        let mut hook = |_, _| {
            looks += 1;
            if looks == 3 {
                // The two and the caches' 36 were too few for both frames, and there are 62 now.
                ITEMS.store(40, Ordering::SeqCst);
                let mut unasked = |_, _| panic!("there is nothing to wait for");
                let_in(&CACHES, figure, 30, &mut unasked).map(drop).expect("there is memory for both");
            }
            looks < 3
        };
        assert_eq!(let_in(&CACHES, figure, 16, &mut hook).map(drop), Err(CANCELLED.into()));
        assert_eq!(looks, 3);
    }

    /// Another thread's render fills the caches and empties them while the platform is asked for its figure.
    #[test]
    fn what_the_caches_let_go_of_or_take_on_as_the_figure_is_read_is_counted_once() {
        static CACHES: Accountant = Accountant::new(40 * ITEM);
        static CACHE: OnceLock<Arc<Cache>> = OnceLock::new();
        let cache = CACHE.get_or_init(|| Cache::of(36, &CACHES));
        // Of 40 items the figure shows the 12 beside 28, and the caches come to that from 36, or go on to 36 from it.
        let figure = || {
            let cache = CACHE.get().expect("the test made it");
            let before = cache.items.swap(28, Ordering::SeqCst);
            let shown = phone(40, &CACHES);
            cache.items.store(36 + 28 - before, Ordering::SeqCst);
            shown
        };
        for after in [28, 36] {
            let mut unasked = |_, _| panic!("there is nothing to wait for");
            let_in(&CACHES, figure, 45, &mut unasked).map(drop).expect_err("there are 40 items for a frame of 45");
            assert_eq!(cache.items(), after);
        }
    }

    /// The memory on its way to an export that waits is in no figure, and is counted all the same.
    #[test]
    fn a_frame_larger_than_all_there_is_is_refused_while_another_waits_for_its_memory() {
        static CACHES: Accountant = Accountant::new(40 * ITEM);
        let _cache = Cache::of(36, &CACHES);
        while_one_waits(&CACHES, || {
            // The two items available and the 36 the caches held are a frame of 16 by 152, and four rows more are an item more.
            for (height, looks, why) in [(152, 3, CANCELLED), (156, 0, " bytes available beside the frame of another export")] {
                let mut asked = 0;
                let mut hook = |_, _| {
                    asked += 1;
                    asked < 3
                };
                let ended = export_within(WITHIN, &CACHES, two_short, (16, height), &mut hook, |_| Ok(())).expect_err("it never has its memory");
                assert!(ended.ends_with(why), "{ended}");
                assert_eq!(asked, looks, "looks at a frame of 16 by {height}");
            }
        });
    }

    #[test]
    fn the_sound_of_an_export_in_a_room_keeps_every_core() {
        static CACHES: Accountant = Accountant::new(40 * ITEM);
        let _cache = Cache::of(36, &CACHES);
        let exporter = PooledExporter::beside(&CACHES, recording(1), || phone(38, &CACHES), WITHIN);
        let (project, mut item) = project_with_comp(16, 16);
        let admitted = with_job(&project, &item, |job| exporter.admit(job, &mut |_, _| true)).expect("the caches make the frame its room");
        let threads = |item: &RenderQueueItem| with_job(&project, item, |job| admitted.weigh(job, &mut |_, _| true)).map(|(threads, _)| threads);
        assert_eq!(threads(&item), Ok(1));
        item.output.format = OutputFormat::Wav;
        assert_eq!(threads(&item), Ok(rayon::current_num_threads()));
    }

    /// The memory another export was let in on is reported as available until its frame takes it, and what the caches let
    /// go of for this one comes back beside it.
    #[test]
    fn a_frame_waits_for_its_own_memory_and_not_for_what_another_export_was_let_in_on() {
        static CACHES: Accountant = Accountant::new(40 * ITEM);
        static LOOKS: AtomicUsize = AtomicUsize::new(0);
        let _cache = Cache::of(36, &CACHES);
        export_beside(
            &CACHES,
            || phone(38, &CACHES),
            (16, 16),
            || {
                // The first frame's four items and none for the second, then seven and at last the eight of both.
                let figure = || Ok([4, 7, 8][LOOKS.fetch_add(1, Ordering::SeqCst).min(2)] * ITEM as u64);
                export_beside(&CACHES, figure, (16, 16), || {
                    assert_eq!(LOOKS.load(Ordering::SeqCst), 3);
                    Ok(())
                })
                .map(drop)
            },
        )
        .expect("the caches make each export its room");
    }

    /// A phone has back what the caches let go of by the time a frame is let in on it. The figure of a Mac and of a
    /// simulator is a whole percent of the machine's memory, too coarse to show it.
    #[cfg(any(target_os = "android", all(target_os = "ios", not(target_env = "sim"))))]
    #[test]
    fn a_phone_has_back_what_the_caches_let_go_of() {
        const BLOCK: usize = 8 << 20;
        /// A cache of written blocks of memory, each about the size of a layer.
        struct Blocks(Mutex<Vec<Vec<u8>>>);
        impl MemoryHolder for Blocks {
            fn name(&self) -> &'static str {
                "blocks"
            }
            fn bytes(&self) -> usize {
                self.0.lock().unwrap().len() * BLOCK
            }
            fn oldest(&self) -> Option<Candidate> {
                (self.bytes() > 0).then(|| Candidate::new(0, BLOCK, 1))
            }
            fn drop_oldest(&self) -> usize {
                self.0.lock().unwrap().pop().map_or(0, |block| block.len())
            }
        }
        static CACHES: Accountant = Accountant::new(32 * BLOCK);
        /// What the phone reported at the export's last look: what its frame was let in on, which nothing that runs
        /// beside this test moves afterwards.
        static LAST: AtomicU64 = AtomicU64::new(0);
        let figure = || memory_left().inspect(|&figure| LAST.store(figure, Ordering::SeqCst));
        let blocks = Arc::new(Blocks(Mutex::new((0..32).map(|_| vec![1; BLOCK]).collect())));
        let holder: Arc<dyn MemoryHolder> = blocks.clone();
        CACHES.register(&holder);
        let full = available_memory().unwrap();
        // A frame that lacks half of what the caches hold: 64 bytes for each pixel of rows a mebibyte long.
        let need = (full + 16 * BLOCK as u64).next_multiple_of(MIB);
        let begun = Instant::now();
        export_within(FREED_MEMORY_SHOWS_WITHIN, &CACHES, figure, (16_384, (need / MIB) as u32), &mut |_, _| true, move |_| {
            let let_in_on = LAST.load(Ordering::SeqCst);
            let kept = blocks.bytes();
            eprintln!("{full} bytes available beside 256 MiB of caches, {let_in_on} beside the {kept} they keep, after {:?}", begun.elapsed());
            assert!(let_in_on >= need, "{let_in_on} bytes of {need}");
            Ok(())
        })
        .expect("the caches make the frame its room");
    }

    /// Two engines' exports begun together, whose rooms neither cache can make, each cache holding in use more
    /// than any room may leave behind: both wait out their four looks, both are refused, and both end. Neither pays
    /// with the memory it never got.
    #[test]
    fn two_exports_on_two_engines_whose_rooms_never_come_are_both_refused_and_both_end() {
        static FIRST: Accountant = Accountant::new(20 * ITEM);
        static SECOND: Accountant = Accountant::new(20 * ITEM);
        let first = Cache::with(21, 21, false, &FIRST);
        let second = Cache::with(21, 21, false, &SECOND);
        let refused_after = |engine: &'static Accountant| {
            let begun = std::time::Instant::now();
            let refused = export_beside(engine, two_short, (16, 16), || Ok(())).is_err();
            (refused, begun.elapsed())
        };
        let (one, two) = std::thread::scope(|together| {
            let one = together.spawn(|| refused_after(&FIRST));
            let two = together.spawn(|| refused_after(&SECOND));
            (one.join().expect("the first export ends"), two.join().expect("the second export ends"))
        });
        assert!(one.0 && two.0, "neither cache could make a room: {one:?} and {two:?}");
        assert_eq!((first.items(), second.items()), (21, 21), "rooms that never came took nothing");
        // No refusal comes before its four looks are spent.
        assert!(one.1.min(two.1) >= Duration::from_millis(200), "a refusal before its looks were spent: {one:?} and {two:?}");
    }

    /// A phone that reports a gigabyte, and an ordinary pair begun beside each other: a 1080p frame and a 4K
    /// one, each of which the figure holds beside its own export's frames in flight. Each is weighed while the
    /// other already renders, and both begin: only an export that needed the caches' memory is subtracted from
    /// what the next one may count on, so a pair that fits is not held back by each other's need.
    #[test]
    fn a_pair_of_frames_each_fitting_the_figure_are_let_in_beside_one_another() {
        static CACHES: Accountant = Accountant::new(usize::MAX);
        let phone = || Ok(GIB);
        // Each export says it has begun and waits to hear the same of the other, so each weighing is done while
        // the other export is under way. One held back never begins, and the wait for it does not end.
        fn say_and_wait(says: mpsc::Sender<()>, hears: mpsc::Receiver<()>) -> Result<(), String> {
            says.send(()).map_err(|_| "the other export ended before it began".to_string())?;
            hears.recv_timeout(Duration::from_secs(10)).map_err(|_| "the other export was never let in beside this one".to_string())
        }
        let (hd_begun, hd_heard) = mpsc::channel();
        let (uhd_begun, uhd_heard) = mpsc::channel();
        let (hd, uhd) = std::thread::scope(|together| {
            let hd = together.spawn(|| export_beside(&CACHES, phone, (1920, 1080), || say_and_wait(hd_begun, uhd_heard)));
            let uhd = together.spawn(|| export_beside(&CACHES, phone, (3840, 2160), || say_and_wait(uhd_begun, hd_heard)));
            (hd.join().expect("the 1080p export ends"), uhd.join().expect("the 4K export ends"))
        });
        assert!(hd.is_ok(), "a 1080p frame beside a gigabyte: {hd:?}");
        assert!(uhd.is_ok(), "a 4K frame beside a gigabyte: {uhd:?}");
    }

    /// A holder that panics the first time it is asked what it holds, and holds nothing after.
    #[derive(Default)]
    struct Fails(AtomicBool);

    impl MemoryHolder for Fails {
        fn name(&self) -> &'static str {
            "fails"
        }
        fn bytes(&self) -> usize {
            if !self.0.swap(true, Ordering::SeqCst) {
                panic!("the holder fails as the export asks what it holds");
            }
            0
        }
        fn oldest(&self) -> Option<Candidate> {
            None
        }
        fn drop_oldest(&self) -> usize {
            0
        }
    }

    /// A panic while the rooms of other exports are weighed poisons the lock on them. The export it stopped had
    /// made no room yet, so the list is whole, and the next export is weighed as if nothing had happened.
    #[test]
    fn a_panic_as_the_rooms_are_weighed_costs_no_export_after_it() {
        static CACHES: Accountant = Accountant::new(40 * ITEM);
        let cache = Cache::of(36, &CACHES);
        let holder: Arc<dyn MemoryHolder> = Arc::new(Fails::default());
        CACHES.register(&holder);
        let stopped = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| export_beside(&CACHES, two_short, (16, 16), || Ok(()))));
        assert!(stopped.is_err(), "the holder's panic reaches the export that asked what it holds");
        drop(holder);
        let kept = cache.clone();
        export_beside(
            &CACHES,
            || phone(38, &CACHES),
            (16, 16),
            move || {
                assert_eq!(kept.items(), 30, "the export after the panic has the room the caches can make");
                Ok(())
            },
        )
        .expect("the export after the panic is weighed and runs");
    }

    #[test]
    fn a_sessions_exporter_has_its_room_from_the_process_s_caches() {
        let exporter = PooledExporter::new();
        assert!(std::ptr::eq(exporter.caches, Accountant::global()));
        assert_eq!(exporter.shows_within, FREED_MEMORY_SHOWS_WITHIN);
    }

    #[test]
    fn a_figure_the_platform_cannot_give_fails_the_export_with_its_reason_before_anything_is_written() {
        let inner = recording(1);
        let exporter = PooledExporter::over(inner.clone(), || Err("/proc/meminfo could not be read: permission denied".to_string()));
        let (project, item) = project_with_comp(1920, 1080);
        let failed = with_job(&project, &item, |job| exporter.export(job, &mut |_, _| true)).expect_err("no figure, no export");
        assert_eq!(failed, "a frame of 1920x1080 cannot be checked against the device's memory: /proc/meminfo could not be read: permission denied");
        assert!(inner.runs.lock().unwrap().is_empty(), "an export with no figure reached nothing that could write");
    }

    #[test]
    fn what_fits_is_not_refused_and_a_job_with_no_frame_asks_for_no_figure() {
        // Memory exactly one 8K frame's need holds the export, on a pool of one thread.
        let inner = recording(1);
        let exporter = PooledExporter::over(inner.clone(), || Ok(4 * 7680 * 4320 * BYTES_PER_PIXEL));
        assert_eq!(run_on(&exporter, &inner, 7680, 4320).0, 1, "memory exactly a frame's need runs it");
        // A job whose comp is gone is the export's to answer in its own words, and a job of sound alone
        // renders no picture: neither has a frame to hold to the memory, so neither asks for a figure,
        // and both run on the caller's own threads.
        let caller = std::thread::current().id();
        let inner = recording(1);
        let unreadable = PooledExporter::over(inner.clone(), || Err("no figure".to_string()));
        let (project, mut sound) = project_with_comp(7680, 4320);
        sound.output.format = OutputFormat::Wav;
        with_job(&project, &sound, |job| unreadable.export(job, &mut |_, _| true)).expect("a job of sound alone is not held to the memory");
        assert_eq!(inner.last(), (rayon::current_num_threads(), caller));
        let missing = RenderQueueItem::new(1, ItemId(9999));
        with_job(&project, &missing, |job| unreadable.export(job, &mut |_, _| true)).expect("a job with no frame is not refused by the check");
    }

    #[test]
    fn a_frame_too_large_to_count_fits_no_figure_and_each_thread_holds_a_frame() {
        let uncountable = Frame { width: u32::MAX, height: u32::MAX, bytes: u64::MAX, on: Compositor::Cpu };
        for available in [0, 1024, u64::MAX - 1] {
            assert_eq!(
                refusal(available, &uncountable, 1).as_deref(),
                Some(
                    format!(
                        "a frame of {}x{} needs {} bytes to render on the CPU and write, and the device reports {available} bytes available",
                        u32::MAX,
                        u32::MAX,
                        u64::MAX
                    )
                    .as_str()
                ),
                "a need past the largest figure fits no memory, even the largest"
            );
        }
        let small = Frame { width: 4, height: 4, bytes: 256, on: Compositor::Cpu };
        assert_eq!(refusal(1024, &small, 1), None, "memory exactly one need holds one frame in flight");
        assert!(refusal(1024, &small, 2).is_some(), "two frames in flight need two needs");
    }

    /// An exporter that records, for each export, the size of the pool it ran on and the thread it ran
    /// on, and reports `frames` frames of progress.
    struct Recording {
        runs: Mutex<Vec<(usize, ThreadId)>>,
        frames: u64,
    }

    impl Recording {
        /// The pool size and thread of the last export.
        fn last(&self) -> (usize, ThreadId) {
            *self.runs.lock().unwrap().last().expect("an export ran")
        }
    }

    impl Exporter for Recording {
        fn formats(&self) -> Vec<OutputFormat> {
            vec![OutputFormat::PngSequence]
        }
        fn supports_skip_existing(&self, _: &RenderSettings) -> bool {
            true
        }
        fn export(&self, job: &ExportJob, progress: &mut dyn FnMut(u64, u64) -> bool) -> Result<ExportResult, String> {
            self.runs.lock().unwrap().push((rayon::current_num_threads(), std::thread::current().id()));
            for done in 0..self.frames {
                if !progress(done, self.frames) {
                    return Err(CANCELLED.into());
                }
            }
            Ok(ExportResult { path: job.path.to_string(), frames: self.frames, ..Default::default() })
        }
    }

    fn recording(frames: u64) -> Arc<Recording> {
        Arc::new(Recording { runs: Mutex::new(Vec::new()), frames })
    }

    /// The pool size and thread a `width` by `height` export ran on through `exporter`, whose inner
    /// exporter is `inner`.
    fn run_on(exporter: &PooledExporter, inner: &Recording, width: u32, height: u32) -> (usize, ThreadId) {
        let (project, item) = project_with_comp(width, height);
        with_job(&project, &item, |job| exporter.export(job, &mut |_, _| true)).expect("the export runs");
        inner.last()
    }

    /// The pool a 1080p export ran on, given the memory the phone reports (a function, as the exporter
    /// reads it, so each figure is its own).
    fn threads_for(memory: fn() -> Result<u64, String>) -> usize {
        let inner = recording(1);
        run_on(&PooledExporter::over(inner.clone(), memory), &inner, 1920, 1080).0
    }

    #[test]
    fn the_export_runs_on_a_pool_that_follows_the_reported_memory() {
        let cores = rayon::current_num_threads();
        assert_eq!(threads_for(|| Ok(FULL_HD_NEED)), 1, "memory exactly one frame's need holds one frame in flight");
        assert_eq!(threads_for(|| Ok(3 * FULL_HD_NEED)), 3.min(cores));
        assert_eq!(threads_for(|| Ok(3 * FULL_HD_NEED - 1)), 2.min(cores));
        // A pool between one thread and the cores is its own size: a ceiling below the cores would show.
        assert_eq!(threads_for(|| Ok(10 * FULL_HD_NEED)), 10.min(cores));
        assert_eq!(threads_for(|| Ok(PLENTY)), cores);
    }

    #[test]
    fn a_job_the_memory_does_not_hold_back_runs_on_its_callers_own_threads() {
        let caller = std::thread::current().id();
        let inner = recording(1);
        assert_eq!(run_on(&PooledExporter::over(inner.clone(), || Ok(PLENTY)), &inner, 1920, 1080), (rayon::current_num_threads(), caller));
        let inner = recording(1);
        let held_back = run_on(&PooledExporter::over(inner.clone(), || Ok(FULL_HD_NEED)), &inner, 1920, 1080);
        assert_ne!(held_back.1, caller, "a job held back runs on its pool");
        assert_eq!(held_back.0, 1);
    }

    #[test]
    fn jobs_of_one_size_share_one_pool_and_another_size_replaces_it() {
        // This figure holds one 4K frame in flight, and two of the half-width comp, so the 4K job gets
        // the floor of one thread and the other a pool of two; the machines the tests run on have more
        // than two cores, so both jobs are held back.
        let inner = recording(1);
        let exporter = PooledExporter::over(inner.clone(), || Ok(4 * FULL_HD_NEED));
        let (one, first) = run_on(&exporter, &inner, 3840, 2160);
        assert_eq!((one, run_on(&exporter, &inner, 3840, 2160)), (1, (1, first)), "the second 4K job runs on the first one's thread");
        assert_eq!(run_on(&exporter, &inner, 1920, 2160).0, 2, "the half-width job needs a pool of two");
        let (one, again) = run_on(&exporter, &inner, 3840, 2160);
        assert_eq!(one, 1);
        assert_ne!(again, first, "the pool of one gave way to the pool of two");
    }

    /// The pool follows the figure this platform really gives, for frames from 1080p to 8K. On a phone's
    /// simulator or emulator this is the run that shows it; each figure and size goes to the run's output
    /// for the person reading it. A phone's figure moves while the test runs, so the pool is held to the
    /// sizes the figures just before and just after its export give. Where the figure cannot hold a frame
    /// in flight at all the export is refused instead, in words: that is what the phone shows when it is
    /// short, and the run shows the words and the figure they name.
    #[test]
    fn the_pool_follows_the_figure_the_platform_gives() {
        let cores = rayon::current_num_threads();
        let inner = recording(1);
        let exporter = PooledExporter::over(inner.clone(), available_memory);
        for (width, height) in [(1920, 1080), (3840, 2160), (5120, 2880), (7680, 4320)] {
            let frame = Frame { width, height, bytes: u64::from(width) * u64::from(height) * BYTES_PER_PIXEL, on: Compositor::Cpu };
            let need = frame_need(&frame);
            let (project, item) = project_with_comp(width, height);
            let before = available_memory();
            let outcome = with_job(&project, &item, |job| exporter.export(job, &mut |_, _| true));
            let after = available_memory();
            let (before, after) = match (outcome, before, after) {
                (Ok(_), Ok(before), Ok(after)) => (before, after),
                (Err(failed), Err(why), _) => {
                    eprintln!("available_memory() = {why:?}: a {width}x{height} export fails: {failed}");
                    assert_eq!(failed, unread(&frame, &why), "a platform with no figure fails the export with its reason");
                    continue;
                }
                (Err(refused), before, after) => {
                    eprintln!("available_memory() = {before:?} then {after:?}: a {width}x{height} export is refused: {refused}");
                    let said = refused
                        .strip_prefix(&format!("a frame of {width}x{height} needs {need} bytes to render on the CPU and write, and the device reports "))
                        .and_then(|said| said.strip_suffix(" bytes available"))
                        .and_then(|said| said.parse::<u64>().ok())
                        .expect("a refusal is in the promised words and names the figure it read");
                    assert!(said < need, "the refused figure {said} is not under one frame's need of {need}");
                    continue;
                }
                other => panic!("a {width}x{height} export with figures read but none used: {other:?}"),
            };
            let (threads, _) = inner.last();
            eprintln!("available_memory() = {before} then {after}, cores = {cores}, a {width}x{height} export's pool = {threads}");
            let (one, other) = (pool_size(before, need, cores), pool_size(after, need, cores));
            assert!((one.min(other)..=one.max(other)).contains(&threads), "{threads} threads, against {one} and {other}");
        }
    }

    #[test]
    fn the_hook_is_called_from_the_callers_thread_and_can_stop_the_export() {
        let (project, item) = project_with_comp(16, 16);
        let caller = std::thread::current().id();
        // A job held back runs on the pool and a job that is not runs on the caller's own threads; the
        // hook is the caller's either way. The held-back figure is exactly what the 16x16 frame needs.
        for (memory, on_the_pool) in [(|| Ok(SMALLEST_NEED)) as fn() -> Result<u64, String>, || Ok(PLENTY)].into_iter().zip([true, false]) {
            let inner = recording(5);
            let exporter = PooledExporter::over(inner.clone(), memory);
            let mut heard = Vec::new();
            let result = with_job(&project, &item, |job| {
                exporter.export(job, &mut |done, total| {
                    heard.push((done, total, std::thread::current().id() == caller));
                    done < 2
                })
            });
            assert_eq!(result.expect_err("the third answer stops it"), CANCELLED);
            assert_eq!(heard, [(0, 5, true), (1, 5, true), (2, 5, true)]);
            assert_eq!(inner.last().1 != caller, on_the_pool, "the export ran on the pool only when the memory held it back");
        }
    }

    /// An exporter that goes on reporting until the hook says to stop, counting the reports it made.
    #[derive(Default)]
    struct Counting {
        reports: AtomicU64,
    }

    impl Exporter for Counting {
        fn formats(&self) -> Vec<OutputFormat> {
            Vec::new()
        }
        fn export(&self, job: &ExportJob, progress: &mut dyn FnMut(u64, u64) -> bool) -> Result<ExportResult, String> {
            for done in 0..1000 {
                self.reports.fetch_add(1, Ordering::SeqCst);
                if !progress(done, 1000) {
                    return Err(CANCELLED.into());
                }
            }
            Ok(ExportResult { path: job.path.to_string(), ..Default::default() })
        }
    }

    #[test]
    fn a_hook_that_fails_stops_the_export_on_the_pool_instead_of_letting_it_run_on() {
        let (project, item) = project_with_comp(16, 16);
        let inner = Arc::new(Counting::default());
        let exporter = PooledExporter::over(inner.clone(), || Ok(SMALLEST_NEED));
        let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            with_job(&project, &item, |job| exporter.export(job, &mut |_, _| panic!("the hook fails")))
        }));
        assert!(caught.is_err(), "the hook's panic reaches the caller");
        assert_eq!(inner.reports.load(Ordering::SeqCst), 1, "the export stopped at the first report the hook could not answer");
    }

    /// An exporter whose first export stops the thread it runs on by panicking, saying which thread that
    /// was, and whose later exports write nothing and succeed.
    #[derive(Default)]
    struct PanicsOnce {
        panicked: std::sync::atomic::AtomicBool,
    }

    impl Exporter for PanicsOnce {
        fn formats(&self) -> Vec<OutputFormat> {
            Vec::new()
        }
        fn export(&self, job: &ExportJob, _: &mut dyn FnMut(u64, u64) -> bool) -> Result<ExportResult, String> {
            if !self.panicked.swap(true, Ordering::SeqCst) {
                std::panic::panic_any(std::thread::current().name().unwrap_or_default().to_string())
            }
            Ok(ExportResult { path: job.path.to_string(), ..Default::default() })
        }
    }

    #[test]
    fn a_panic_in_the_export_reaches_the_caller_on_its_own_thread_and_the_next_export_runs() {
        let (project, item) = project_with_comp(16, 16);
        let exporter = PooledExporter::over(Arc::new(PanicsOnce::default()), || Ok(SMALLEST_NEED));
        let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| with_job(&project, &item, |job| exporter.export(job, &mut |_, _| true))));
        let payload = caught.expect_err("the panic comes back to the caller, the process is not ended");
        assert_eq!(payload.downcast_ref::<String>().map(String::as_str), Some("craftbridge-export-0"), "it was raised on the pool's thread");
        with_job(&project, &item, |job| exporter.export(job, &mut |_, _| true)).expect("an export after the failed one runs, on the pool it kept");
    }

    #[test]
    fn a_pool_that_cannot_start_fails_the_export_in_words() {
        let failing = rayon::ThreadPoolBuilder::new().num_threads(2).spawn_handler(|_| Err(std::io::Error::other("no thread for you")));
        let error = started(failing.build()).expect_err("no thread can start");
        assert_eq!(error, "the export's threads could not start: no thread for you");
    }

    #[test]
    fn the_result_and_the_inner_exporters_answers_come_back_whole() {
        let (project, item) = project_with_comp(16, 16);
        // Once on the caller's threads, and once held back to a pool of one.
        for memory in [(|| Ok(PLENTY)) as fn() -> Result<u64, String>, || Ok(SMALLEST_NEED)] {
            let exporter = PooledExporter::over(recording(3), memory);
            let result = with_job(&project, &item, |job| exporter.export(job, &mut |_, _| true)).expect("it exports");
            assert_eq!((result.path.as_str(), result.frames), ("out.mp4", 3));
            assert_eq!(exporter.formats(), [OutputFormat::PngSequence]);
            assert!(exporter.supports_skip_existing(&RenderSettings::default()));
        }
    }

    #[test]
    fn the_session_exports_in_the_formats_of_effectcrafts_exporter() {
        assert_eq!(PooledExporter::new().formats(), effectcraft_host::FileExporter::default().formats());
    }
}
