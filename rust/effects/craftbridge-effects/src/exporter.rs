//! CraftBridge's exporter (AD7): EffectCraft's own file exporter, run on a thread pool the phone's
//! memory can feed.
//!
//! An export renders frames in parallel and holds every frame in flight at once. EffectCraft keeps
//! that number under what the system has free, but it reads the free memory through a call with no
//! branch for iOS or Android, so on a phone it has no figure and takes the frames in flight from the
//! pool's thread count alone: a long export at a large size then outgrows the app's memory and the
//! system ends the app. The exporter here gives each job a pool of the size the figure the core reads
//! ([`available_memory`]) can hold beside the caches' part ([`CACHES_PART`]), or beside what they keep
//! ([`Frame::drawn_within`]), and EffectCraft's own rule does the rest, since it follows the pool's size.
//!
//! A frame the memory cannot hold at all is different from a frame it merely holds fewer of at once:
//! the floor of one thread renders a frame larger than the phone's whole memory, and the system ends
//! the app mid-render. So before a job renders, the export compares what its frames need — the copies
//! its compositor and its output hold of them, [`frames_need`], the same need the pool's size is built
//! from — with what the platform reports, and refuses a frame that cannot fit in words naming the
//! frame and the memory, before a pixel is written. A platform whose figure cannot be read fails the
//! export with its reason: a guess in its place could let the system end the app.
//!
//! What the session's caches hold is memory the platform does not count as available, and they may hold
//! most of what the app may have: they are there to save work, never to stop it. So a frame that lacks
//! only what they can let go of is not refused: they make it room, for as long as its export runs, and it
//! renders once the platform, where its figure shows that at all, reports as much as it needs. The caches
//! count what they cannot let go of as well, and the app's allocator keeps some of what they do
//! ([`give_back_freed_memory`]).
//!
//! An export holds little of its memory as it is let in, and may take all of it at any frame. So beside every
//! export, whether they made it room or not, the caches keep no more than there is past all it may take
//! ([`Room`]), whatever their budget: an export that began beside empty caches would fill them itself, and the
//! system would end the app. That is never less than they held as it was let in, and more once the figure shows
//! what an export before it or beside it has left, up to what there was known to be ([`Sums::known`]). Beside an
//! export on the GPU it is half of that, since the GPU holds a copy of each layer they do ([`Sums::left`]). An export
//! takes a second thread, and each after it, only of what leaves the caches their part ([`CACHES_PART`]), or every layer of
//! its frames with room for one frame more ([`Frame::drawn_within`]). Its own caches have all layers of a frame until the
//! next one has drawn its first, whoever asks them for room. Where those are more than is left to the caches, or are let
//! go of there for the pictures they are made from, they have that for their budget while it runs ([`OwnCaches`]).
//!
//! Of two engines' exports the platform's figure shows what each holds as it is read, and not what its next
//! frame takes. So every export that renders is listed with all it may take ([`Place`]), and another runs
//! beside it where the figure holds that one's frame less all of it, or waits for it to end. The caches are
//! asked for the memory of an export under way alone. The caller of an export that waits can stop it.
//!
//! Nor are they asked while another engine previews, whose frames would take more than they give
//! ([`crate::previews`]). An export that lacks memory then waits a few seconds for the preview to end, and is
//! refused in words that name it. Between two frames of the preview the figure has what the next one takes, so
//! the export goes by the least there is as a whole frame is drawn, and leaves the caches the layers of both.
//! One that begins its preview later finds room for a plain frame of the export's size: an export takes a
//! second thread only of what is left past that.
//!
//! An export that has ended leaves its memory with the allocator for a while too, and the platform counts
//! it as the app's as it does what the caches let go of. So for as long as that may take after either, an
//! export whose frame has no room yet looks again, and is refused only after it: an app that exports twice
//! in a row, or begins an export after one that was stopped or refused, is refused nothing for want of the
//! memory that came with the first.
//!
//! A job the memory does not hold back runs on the threads its caller already has, exactly as
//! EffectCraft's exporter alone runs it. A smaller pool is kept from job to job rather than started
//! for each: EffectCraft keeps state on every thread it renders on (each builds an expression runtime
//! once and never frees it, as it expects its threads to live on), so a pool started for every job
//! would build that state again for each job and leave it behind when its threads end.

use std::cell::Cell;
use std::collections::BTreeMap;
use std::sync::mpsc;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::Duration;

use craftbridge_core::{BesideTheAllocator, FREED_MEMORY_SHOWS_WITHIN, available_memory, give_back_freed_memory};
use effectcraft_engine::project::Project;
use effectcraft_engine::project::render_queue::{OutputFormat, RenderQueueItem, RenderSettings};
use effectcraft_engine::render_queue::{CANCELLED, ExportJob, ExportResult, Exporter, LocalFuture, RunCaches};
use effectcraft_engine::time::Tick;
use effectcraft_render::memory::{Accountant, Candidate, MemoryHolder, TRIM_TO};
use effectcraft_render::{FootageSource, LayerCache};

use crate::clock::{Instant, sleep};
use crate::frame_need::{Cached, KEPT_BY_THE_GPU, past_a_plain_frame};
use crate::hardware::derived;
use crate::previews;

/// The bytes a pixel of a frame takes in the compositors: four `f32` channels, the number EffectCraft's
/// own rule for its frames in flight counts by.
pub(crate) const BYTES_PER_PIXEL: u64 = 16;

/// The compositor a job's frames render on, which decides how many copies of a frame are held at once.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Compositor {
    Cpu,
    Gpu,
}

/// The copies of a frame in flight that are alive at once on the CPU (`Compositor::copies` says why
/// four). The device checks read it, times the frame's bytes a pixel, from the refusal's own words, so no
/// other language spells it.
pub(crate) const CPU_COPIES: u64 = 4;

/// The copies of a frame in flight that are alive at once on the GPU.
pub(crate) const GPU_COPIES: u64 = 10;

/// The copies of a frame that are held of one the GPU has finished, until it is written: the frame itself, and what the
/// output makes of it ([`frames_need`] says why three).
const FINISHED_COPIES: u64 = 3;

/// How many frames EffectCraft renders at once on the GPU at the most where the job does not say
/// (`crates/export/src/pipeline.rs`, `auto_gpu_frames`): one where the device cannot tell what its memory holds, which
/// Metal's cannot, and its own limit on any other.
const GPU_AT_ONCE: usize = if cfg!(target_vendor = "apple") { 1 } else { effectcraft_export::GPU_INFLIGHT_MAX };

/// The variable of the environment that has EffectCraft draw so many at once whatever a job says
/// (`crates/export/src/pipeline.rs`, `GPU_INFLIGHT_ENV`).
const GPU_AT_ONCE_SET_BY: &str = "EFFECTCRAFT_GPU_INFLIGHT";

/// The threads from which on EffectCraft draws the first frames of a job on the GPU on both compositors, to go on with the faster one
/// (`crates/export/src/pipeline.rs`, `Cx::probe`).
const COMPARES: usize = 3;

/// How many frames EffectCraft draws at once on the GPU.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AtOnce {
    /// So many, as it is told.
    Told(usize),
    /// As many as it finds that the GPU's memory holds once it has drawn the first, and so many at the most. It does not say
    /// how many it found, so the most are counted.
    UpTo(usize),
}

impl AtOnce {
    fn most(self) -> usize {
        match self {
            Self::Told(frames) | Self::UpTo(frames) => frames,
        }
    }

    /// What a job has to say for it.
    fn told(self) -> Option<usize> {
        match self {
            Self::Told(frames) => Some(frames),
            Self::UpTo(_) => None,
        }
    }
}

/// How many frames EffectCraft draws at once on the GPU for a job that `said` so many, where the environment has `set` so
/// many. EffectCraft keeps its own rule to itself (`crates/export/src/pipeline.rs`, `resolve_gpu_frames`): the environment,
/// then the job, each only where it names one frame or more, and then what the device's memory holds.
fn gpu_at_once(set: Option<&str>, said: Option<usize>) -> AtOnce {
    let set = set.and_then(|frames| frames.trim().parse().ok());
    [set, said].into_iter().flatten().find(|frames| *frames > 0).map_or(AtOnce::UpTo(GPU_AT_ONCE), AtOnce::Told)
}

impl Compositor {
    /// The compositor EffectCraft's exporter renders a job on: the GPU's when the project asks for GPU
    /// acceleration and the job has an accelerator, the CPU's otherwise.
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
    /// whole number above the most measured.
    ///
    /// That is a plain frame. What a composition holds past it is counted from the composition
    /// ([`past_a_plain_frame`]). These are the most that was measured of each kind on a Mac, of up to ten frames written as
    /// PNGs on one thread, beside what it is counted at. A layer is as large as its frame, which is a 4K one unless it
    /// says otherwise, and a blur of it is large at 200 pixels and small at 10:
    ///
    /// | | CPU measured | counted | GPU measured | counted |
    /// |---|---|---|---|---|
    /// | One layer | 2.5 | 4 | 7.5 | 10 |
    /// | Gaussian blur, small | 5.6 | 7.1 | 11.7 | 17.1 |
    /// | Gaussian blur, large | 6.9 | 8.4 | 16.4 | 19.4 |
    /// | Three layers, each blurred so | 6.9 | 8.4 | 18.6 | 22.3 |
    /// | Fast box blur, large | 6.9 | 9.9 | 16.6 | 19.4 |
    /// | Directional blur, large | 6.2 | 7.7 | 16.4 | 19.4 |
    /// | Channel blur, large | 7.6 | 9.9 | 19.2 | 22.4 |
    /// | Compound blur, large | 14.5 | 17.3 | 16 | 17.3 |
    /// | Camera lens blur, large | 9.3 | 10.5 | 15.4 | 18.6 |
    /// | Cross blur, large | 8.4 | 9.9 | 18.1 | 20.9 |
    /// | Fast radial blur at its most | 10.5 | 12 | 29.7 | 32 |
    /// | Glow, large | 8.4 | 9.9 | 18.1 | 20.9 |
    /// | Drop shadow, large | 8.4 | 10 | 18.3 | 21 |
    /// | A nested composition, two deep | 4.5 | 6 | 8.6 | 12 |
    /// | Four deep | 6.5 | 8 | 8.6 | 12 |
    /// | Four deep, with a layer in each and a large blur in the last | 10.9 | 12.4 | 24.4 | 30.4 |
    /// | One that keeps its resolution, exported at half the size | 9.5 | 11 | 28.7 | 33 |
    /// | The same with a large blur in it | 27.2 | 28.7 | 64.6 | 67.6 |
    /// | Collapsed transformations | 2.5 | 4 | 7.5 | 10 |
    /// | Collapsed, and multiplied | 3.5 | 5 | 8.6 | 11 |
    /// | Motion blur | 3.5 | 5 | 8.6 | 11 |
    /// | Of a shape that has an effect, moved by less than a pixel a frame | 20.7 | 23.1 | 29.5 | 34.2 |
    /// | Of such a shape in a collapsed composition that moves too | 23.2 | 25.1 | 59.6 | 97.7 |
    /// | Of a text that its animator moves, on a third of the frame | 6.7 | 9.6 | 6.2 | 15.6 |
    /// | A track matte | 5.5 | 7 | 12.8 | 17 |
    /// | A track matte, both layers blurred | 9.9 | 11.9 | 21 | 22.8 |
    /// | A blur on an adjustment layer | 6.5 | 8 | 14 | 19 |
    /// | A layer that keeps the transparency below it | 3.5 | 5 | 12.1 | 15 |
    /// | A drop shadow as a layer style, on four fifths of the frame | 6.6 | 8.1 | 13.6 | 16.7 |
    /// | Three 3D layers, each blurred | 9.9 | 11.4 | 27.4 | 30.7 |
    /// | Echo, of five | 21.5 | 23 | 45.8 | 50 |
    /// | Four layers, blurred by radii that are animated | 5.1 | 8.6 | 37.4 | 49.7 |
    /// | At 1080p: a compound blur, a glow and a lens blur on three layers | 25.1 | 29.8 | 32.8 | 45.1 |
    /// | At 1080p: eight layers, each of a blur of another radius | 33.8 | 35.3 | 53.5 | 59.9 |
    ///
    /// A text or a shape that changes while the shutter is open is held once for every sample a frame, of which a new
    /// composition has 16 and any has 64 at the most. Where its composition moves too, the GPU holds a drawing of it for
    /// every sample of the farthest way it goes, of which there may be 256.
    ///
    /// A Mac's allocator keeps the buffers it is given back for the next of their size, up to 128 MiB each or, with 32 GiB of
    /// memory or more, 512 MiB. The first is in what is counted here, and in no count on a phone. Of the second four
    /// layers of animated radii at 1080p came to 55 copies in ten frames, so what such take on the CPU was measured with
    /// nothing kept.
    ///
    /// A shape that has an effect is placed into a buffer that reaches over all the way it goes while the shutter is open,
    /// and over the whole composition where an effect needs that. So where it moves, its buffers are of another size on every
    /// frame. The GPU's compositor has a texture serve again at its own size alone, and one it drops is still there as the
    /// next frame's pictures are drawn. These came to so many copies on the GPU at 1080p, in ten frames or twenty:
    ///
    /// | | GPU measured | counted |
    /// |---|---|---|
    /// | A plain effect, moved by 8 pixels a frame | 37.7 | 46.6 |
    /// | Moved by half the frame | 51.6 | 65 |
    /// | A large channel blur, moved by 8 pixels a frame | 49.8 | 56.7 |
    /// | Moved by half the frame | 100.2 | 141.5 |
    /// | A plain effect in a collapsed composition, each moved by an eighth of the frame, of 16 samples | 141.3 | 190.7 |
    ///
    /// EffectCraft draws such a buffer smaller rather than larger than 16 million pixels, before what its effects grow it by.
    ///
    /// An iPhone 12 Pro came to so many copies as it made three of the 4K frames on one thread, or six of a picture that
    /// changes, with all the app took meanwhile but the layers in its caches, which are weighed beside the frame. What is
    /// counted is an export of as many: a longer one of a shape that moves comes to two or three copies more on the GPU. The
    /// app may have 24 such copies there, so a frame counted at more is refused:
    ///
    /// | | CPU measured | counted | GPU measured | counted |
    /// |---|---|---|---|---|
    /// | One layer | on four threads | 4 | 7.5 | 10 |
    /// | Gaussian blur, large | on two threads | 7.4 | 10.6 | 18.4 |
    /// | The same as the layer changes from frame to frame | not measured | 7.4 | 14 | 18.4 |
    /// | Two such layers | not measured | 7.4 | 18 | 20.9 |
    /// | One, as the blur itself changes | not measured | 7.4 | 14.1 | 18.1 |
    /// | Two | not measured | 7.4 | 15 | 20.1 |
    /// | One of 60 pixels that changes | not measured | 6.4 | 12.3 | 16.5 |
    /// | Of 10 | not measured | 6.1 | 13.3 | 16.1 |
    /// | Three layers, each blurred so | on two threads | 7.4 | 17.9 | 21.3 |
    /// | Compound blur, large | 13.2 | 16.3 | 13.2 | 16.3 |
    /// | Drop shadow, large | 7 | 9 | 12.1 | 20 |
    /// | A track matte, both layers blurred | 6.4 | 10.9 | 18.4 | 21.8 |
    /// | A shape that has an effect, moved by less than a pixel a frame | 18.1 | 20.1 | refused | 27.1 |
    /// | Such a shape of 8 samples a frame | 10.5 | 12 | 17.1 | 19.1 |
    /// | Of 16, in a collapsed composition that moves too | 20.1 | 23.1 | refused | 77.5 |
    /// | Echo, of five | 20 | 23 | refused | 50 |
    /// | Six plain layers | on four threads | 4 | 21.5 | 23 |
    /// | Seven | not measured | 4 | refused | 26 |
    ///
    /// Let in, the seven had the system end the app: a frame of many layers copies them to the GPU while those of the frame
    /// before are not given back yet.
    ///
    /// On the CPU a Mac's allocator may keep every one of those sizes. A shape with a large blur, moved by 8 pixels a frame at
    /// 1080p, came to 81 copies in ten frames, where 28.5 are counted and no more than 18.2 were alive at once.
    ///
    /// The other formats write in up to 0.9 of a frame more than a PNG. What an encoder keeps from frame to frame is in
    /// none of these: the software HEVC encoder's comes to 2.3 frames at 1080p, once an export.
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

/// One frame the export holds: the size it is at, its bytes at the compositor's bytes a pixel, the bytes the CPU
/// holds as it draws the job's heaviest frame past what it holds of a plain one, what there is to know of the GPU
/// where the job renders on it, and the bytes its layers take in the caches.
#[derive(Clone, Copy)]
pub(crate) struct Frame {
    width: u32,
    height: u32,
    bytes: u64,
    past: u64,
    on_the_gpu: Option<OnTheGpu>,
    layers: u64,
    /// What the caches have of them.
    cached: Cached,
}

/// The frames of a job that renders on the GPU.
#[derive(Clone, Copy, PartialEq)]
struct OnTheGpu {
    /// The bytes one holds there past what a plain frame does.
    past: u64,
    /// How many are rendered at once.
    at_once: AtOnce,
}

impl Frame {
    /// The compositor that renders it.
    fn on(&self) -> Compositor {
        if self.on_the_gpu.is_some() { Compositor::Gpu } else { Compositor::Cpu }
    }

    /// What it needs on `compositor`, `past` a plain frame.
    fn need(&self, compositor: Compositor, past: u64) -> u64 {
        self.bytes.saturating_mul(compositor.copies()).saturating_add(past)
    }

    /// The bytes its layers take in the caches.
    pub(crate) fn layers(&self) -> u64 {
        self.layers
    }

    /// What the caches have a second time of its frames on so many `threads`: the layers, where EffectCraft draws the first frames on both
    /// compositors, each of which has a cache of its own. Those of the slower one are read no more, but the accountant frees layers in use
    /// before them where they are said to have cost more, and every frame draws its own again then.
    fn layers_again(&self, threads: usize) -> u64 {
        if self.on_the_gpu.is_some() && threads >= COMPARES { self.cached.layers.in_flight(threads) } else { 0 }
    }

    /// The frame as an export draws it that has `available` bytes for its frames, `beside` the others and the caches, and may run on so
    /// many `cores`; and its threads.
    ///
    /// It has as many threads as leave the caches their part ([`for_frames`]). It has more only where the caches then still keep every
    /// layer of its frames in flight, with the pictures those are made from, and there is room for one frame more: for the preview of an
    /// engine that starts later, and for what no count has, as the pictures a movie's decoder holds. It has fewer only where that alone
    /// keeps the finished layers that stand still, which every frame would draw again. The pictures of footage are no reason for fewer where
    /// what is made of them is not kept, since a thread more saves more than it costs to decode them again. The layers that both compositors
    /// draw count twice ([`Frame::layers_again`]).
    ///
    /// Where EffectCraft finds itself how many frames it draws at once on the GPU, the most it may find are counted, each as the heaviest
    /// frame of the job. One at a time is weighed beside that in the same way, and it is told to draw so where that gives the export at
    /// least half as many threads again, or keeps those layers on as many. The threads it gains may neither cost one of them its place nor
    /// have the export's own caches held ([`OwnCaches`]), which then take in no large layer. A thread more on many saves less than the frames
    /// at once it is paid for with, and on fewer than three EffectCraft does not look whether the CPU is the faster of the two: a phone with
    /// a Snapdragon 8 Elite Gen 5 took 74 ms a frame of its demo project on two threads with up to three at once, and 24 on eight with one.
    fn drawn_within(&self, available: u64, beside: &Beside, cores: usize) -> (Self, usize) {
        let one_at_a_time = self.on_the_gpu.filter(|gpu| matches!(gpu.at_once, AtOnce::UpTo(_))).map(|gpu| OnTheGpu { at_once: AtOnce::Told(1), ..gpu });
        let one_at_a_time = one_at_a_time.map(|gpu| Self { on_the_gpu: Some(gpu), ..*self });
        let most = |frame: &Self, may: &dyn Fn(usize) -> bool| (1..=pool_size(available, frame, cores)).rev().find(|threads| may(*threads));
        let still = self.cached.still;
        let keeps_still = |frame: &Self, threads| still == 0 || beside.keeps(frame, threads, still.saturating_add(frame.layers_again(threads)), 0);
        let part = for_frames(beside.sums.all, beside.budget);
        let has_room = |frame: &Self, threads| {
            let Claim { layers, pictures, .. } = Claim::of(frame, threads, 0);
            let all = layers.saturating_add(pictures).saturating_add(frame.layers_again(threads));
            frames_need(frame, threads) <= part || beside.keeps(frame, threads, all, frame_need(frame))
        };
        let threads = most(self, &|threads| has_room(self, threads)).unwrap_or(1);
        let held = beside.crowded(self, threads);
        let may = |one: &Self, more| 2 * more >= 3 * threads && has_room(one, more) && keeps_still(one, more) && (held || !beside.crowded(one, more));
        let gains = one_at_a_time.and_then(|one| Some((one, most(&one, &|more| may(&one, more))?)));
        let (frame, threads) = gains.unwrap_or((*self, threads));
        if keeps_still(&frame, threads) {
            return (frame, threads);
        }
        let keeping = [Some(frame), one_at_a_time].into_iter().flatten();
        let keeping = keeping.filter_map(|frame| Some((frame, most(&frame, &|fewer| fewer <= threads && keeps_still(&frame, fewer))?)));
        // Of two with as many threads the one that leaves the number to EffectCraft.
        keeping.reduce(|one, other| if other.1 > one.1 { other } else { one }).unwrap_or((frame, threads))
    }
}

/// So many bytes as the sums count them.
fn to_u64(bytes: usize) -> u64 {
    u64::try_from(bytes).unwrap_or(u64::MAX)
}

/// What the accountant of caches of that `budget` has them let go of past what they have to, so that it does not trim them as often.
fn freed_with_a_trim(budget: usize) -> u64 {
    to_u64(budget.saturating_sub((budget as f64 * TRIM_TO) as usize))
}

/// So many `times` a number of bytes.
fn times(bytes: u64, times: usize) -> u64 {
    bytes.saturating_mul(to_u64(times))
}

/// What the frames of an export hold between them on so many `threads`. The pool's size is the most of them whose
/// frames the memory holds, and [`refusal`] compares it with the memory as it is: the one definition of what an
/// export needs, so a job the pool can hold a frame of is never refused, and a frame no pool can hold is.
///
/// On the CPU every thread draws a frame of its own, and all of them may be at its heaviest at once: each needs its bytes
/// as many times as compositor and output hold them of a plain frame, and what its composition holds past that.
///
/// On the GPU EffectCraft draws one frame at a time, or a few ([`GPU_AT_ONCE`]), whatever the threads: those then write
/// what is finished. Such a frame waits for the others of its batch first, so there is one a thread. These are the most
/// copies that a plain 4K frame came to in an export on the GPU of a Mac:
///
/// | Threads | 1 | 2 | 4 | 6 | A thread more, at the most |
/// |---|---|---|---|---|---|
/// | PNG | 9.0 | 9.5 | 12.4 | 15.2 | 1.4 |
/// | ProRes | 9.6 | 10.6 | 14.4 | 16.6 | 1.9 |
/// | H.264 | 7.8 | 7.8 | 8.1 | 8.6 | 0.2 |
/// | OpenEXR | 9.2 | 11.8 | 17.2 | 22.3 | 2.7 |
///
/// Such a job may be drawn on the CPU all the same, on every thread at once: EffectCraft draws some of its first frames on
/// both compositors and goes on with the faster one, and has the CPU draw the rest once the GPU is lost. What the GPU's
/// compositor keeps for its next frame is still there then ([`KEPT_BY_THE_GPU`]). On fewer than [`COMPARES`] threads it compares nothing.
pub(crate) fn frames_need(frame: &Frame, threads: usize) -> u64 {
    let on_the_cpu = times(frame.need(Compositor::Cpu, frame.past), threads);
    let Some(OnTheGpu { past, at_once }) = frame.on_the_gpu else { return on_the_cpu };
    let at_once = at_once.most();
    let drawn = times(frame.need(Compositor::Gpu, past), threads.min(at_once));
    let finished = times(frame.bytes.saturating_mul(FINISHED_COPIES), threads.saturating_sub(at_once));
    let kept = if threads > 1 { drawn.min(KEPT_BY_THE_GPU) } else { 0 };
    drawn.saturating_add(finished).max(on_the_cpu.saturating_add(kept))
}

/// What one frame in flight needs: the least any export of the job does.
pub(crate) fn frame_need(frame: &Frame) -> u64 {
    frames_need(frame, 1)
}

/// The copies of a frame that are alive at once as the GPU draws one of a preview, of which no file is made. A plain 4K one
/// came to 7.3 on an iPhone 12 Pro where the app has its pixels, and to 5.9 where it is shown.
pub(crate) const PREVIEW_COPIES: u64 = 8;

/// The copies more of a frame that `changes` from the one before where the app has the pixels of both: what the one before was
/// read back through and into is still there as the effects of the next one run.
const PIXELS_BEFORE: u64 = 3;

/// What drawing `frame` as a preview takes on its compositor. The app has the pixels of one that `changes`, or it is counted as
/// one that is only shown. A 4K layer that changes under a blur of 10, 60 and 200 pixels came to 11.2, 11.9 and 13.7 copies on
/// an iPhone 12 Pro where it was shown, of 12.1, 12.8 and 14.9 counted, and to 14.5, 15.1 and 16.7 where the app had its
/// pixels, of 15.1, 15.8 and 17.9.
pub(crate) fn preview_need(frame: &Frame, changes: bool) -> u64 {
    let before = if changes { frame.bytes.saturating_mul(PIXELS_BEFORE) } else { 0 };
    frame.on_the_gpu.map_or_else(|| frame_need(frame), |gpu| plain_preview(frame).saturating_add(gpu.past).saturating_add(before))
}

/// What a plain one of its size takes on the GPU.
fn plain_preview(frame: &Frame) -> u64 {
    frame.bytes.saturating_mul(PREVIEW_COPIES)
}

/// The number of threads an export may run on: the most whose frames `available` bytes hold ([`frames_need`]), at least
/// one and at most `cores`.
pub(crate) fn pool_size(available: u64, frame: &Frame, cores: usize) -> usize {
    (1..=cores).rev().find(|threads| frames_need(frame, *threads) <= available).unwrap_or(1)
}

/// What the caches have beside an export on more than one thread, unless they keep every layer without it: one part in so many
/// of what there is for both. Where the layers of a picture that stands still find no place there, each frame renders every one
/// of them again, which costs far more time than the threads this takes from the export would save. Their budget is more than
/// half of what there is on some phones, and less than this part on others, where they have it whole ([`for_frames`]).
const CACHES_PART: u64 = 3;

/// What frames in flight may take of the `all` bytes there are for them and for caches of that `budget`, where there is
/// more than one: past their budget the caches have no use for any.
fn for_frames(all: u64, budget: usize) -> u64 {
    all.saturating_sub((all / CACHES_PART).min(to_u64(budget)))
}

/// The refusal of a job whose frames do not fit: `None` when what an export of `frame` holds on so many
/// `threads` ([`frames_need`]) fits in `available` bytes, and the words that say why it does not when it
/// does not, naming the frame's size, what one needs, its compositor and the memory the platform
/// reports. The number a platform reports is never more than `u64::MAX`, so a frame whose need passes
/// that number, from a size too large to count, fits nowhere and is refused everywhere.
fn refusal(available: u64, frame: &Frame, threads: usize) -> Option<String> {
    (frames_need(frame, threads) > available).then(|| {
        format!(
            "a frame of {}x{} needs {} bytes to render on {} and write, and the device reports {available} bytes available",
            frame.width,
            frame.height,
            frame_need(frame),
            frame.on().words()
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
///
/// Looks at every frame the job writes ([`past_a_plain_frame`]), so it is asked once for a job, and a long job's caller
/// can stop it meanwhile through `progress`. A preview is drawn at a time between two of them as well, so it says which it
/// is `at`.
pub(crate) fn frame_of(job: &ExportJob, at: Option<&[Tick]>, progress: &mut dyn FnMut(u64, u64) -> bool) -> Result<Option<Frame>, String> {
    frame_on(job, Compositor::of(job.project.settings.gpu_acceleration, job.accel.is_some()), at, progress)
}

/// [`frame_of`] a job that `on` renders.
fn frame_on(job: &ExportJob, on: Compositor, at: Option<&[Tick]>, progress: &mut dyn FnMut(u64, u64) -> bool) -> Result<Option<Frame>, String> {
    let Some(comp) = job.project.comp(job.item.comp).filter(|_| !job.item.output.format.is_audio_only()) else { return Ok(None) };
    let pixels = |(width, height): (u32, u32)| u64::from(width).saturating_mul(u64::from(height));
    let rendered = job.item.settings.output_size(comp);
    let written = job.item.output.output_size(comp, &job.item.settings);
    let (width, height) = if pixels(written) > pixels(rendered) { written } else { rendered };
    let bytes = pixels((width, height)).saturating_mul(BYTES_PER_PIXEL);
    let past = past_a_plain_frame(job, on == Compositor::Gpu, at, &mut now_and_then(progress))?;
    let [held, on_the_cpu, layers] = [past.held, past.on_the_cpu, past.layers].map(|pixels| pixels.saturating_mul(BYTES_PER_PIXEL));
    let at_once = gpu_at_once(std::env::var(GPU_AT_ONCE_SET_BY).ok().as_deref(), job.gpu_frames);
    let on_the_gpu = (on == Compositor::Gpu).then_some(OnTheGpu { past: held, at_once });
    Ok(Some(Frame { width, height, bytes, past: on_the_cpu, on_the_gpu, layers, cached: past.cached.of_pixels(BYTES_PER_PIXEL) }))
}

/// A job that renders `item` of `project` and has nothing else of a session or of a render queue.
pub(crate) fn job_alone<'a>(project: &'a Project, footage: &'a dyn FootageSource, item: &'a RenderQueueItem, path: &'a str) -> ExportJob<'a> {
    ExportJob {
        strict_footage: false,
        stop: None,
        project,
        footage,
        expr: None,
        staged_timeline: false,
        item,
        accel: None,
        path,
        storage: None,
        label: String::new(),
        nested_switches: false,
        caches: None,
        renderer: None,
        gpu_frames: None,
        cache_budget: None,
    }
}

/// What each of the two layer caches of `job` may hold.
pub(crate) fn cache_budget(job: &ExportJob) -> usize {
    job.caches.map(|caches| caches.cpu.budget()).or(job.cache_budget).unwrap_or_else(|| LayerCache::default().budget())
}

/// The bytes of the largest layer that one of such a `budget` takes in.
pub(crate) fn largest_layer(budget: usize) -> u64 {
    to_u64(budget / LAYER_PART)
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

/// The name a [`Room`] has among the accountant's holders.
const ROOM: &str = "export frames";

/// What the exports under way beside some caches may take, and the previews that go on. The caches may keep what there is past
/// that, whatever budget an engine of the process sets meanwhile: the accountant counts the rest of the budget as memory in
/// use. It lasts as long as one of those exports or, with none under way, as a preview whose place it was found to have or
/// which the CPU has worked for, since the list and the accountant both hold it weakly.
pub(crate) struct Room {
    caches: &'static Accountant,
    /// Under one lock, so that no one finds an export let in and not the memory it was let in on: the caches would let go of
    /// layers for that moment, and each is rendered again. Nothing is asked of the caches under it, who ask for it.
    sums: Mutex<Sums>,
}

/// The sums of a [`Room`].
#[derive(Clone, Default)]
struct Sums {
    /// How many exports are under way. With none, `all` is what there is for the previews and the caches, and no more is noted.
    under_way: u64,
    /// Whether the caches are to come within what a frame leaves them that the CPU begins with no export under way.
    makes_room: bool,
    /// What all of its exports may take between them.
    claimed: u64,
    /// What the layers of their frames in flight take in the caches.
    layers: u64,
    /// What the pictures of footage that those are made from take in the footage's.
    pictures: u64,
    /// What those layers take where no frame has any of another.
    apart: u64,
    /// Whether one of them renders, or has rendered, on the GPU. That has a texture of each layer it draws from the caches,
    /// as large as the layer and for as long as they hold it (`crates/gpu/src/context.rs`, `GpuContext::upload_buf`), of which
    /// neither they nor their accountant know.
    on_the_gpu: bool,
    /// What there is for them, the previews and the caches, as far as it has shown, or what the caches are asked to come
    /// within for one that waits. A compositor holds what it keeps of a preview, which the platform's figure lacks: it is
    /// counted in, as it is in the preview's place ([`previews::places`]).
    all: u64,
    /// What there is for them and the caches beside the previews as those drew when the last export was let in, from which goes what
    /// each takes more since. A place is what a frame is counted at, which is more than it takes: by `all` and the places alone
    /// the caches would let go of layers as an export is let in that fits beside them.
    beside: u64,
    /// The most there was found to be as one of them was let in, or one before them whose memory may not have shown since.
    /// What an export held as another was let in, or left as it ended, is missing from `all` and not from this: `all` rises
    /// to this as that shows, and no further, since whatever shows beyond it some other part of the app has let go of, and
    /// may take again. Below it the figure cannot tell the two apart: what some other part lets go of while an export's
    /// memory is missing counts for that memory, and until it shows the caches may keep that much too much. What some other
    /// part takes for good never shows, so that stays possible along exports that follow one another closely, until one is let
    /// in with none before it whose memory may be missing. This does not come down sooner: what the export under way holds
    /// itself is missing as well, and is there beside the next.
    known: u64,
    /// How many of its exports have ended.
    ended: u64,
    /// The most the caches held as a preview was weighed beside them, or one of them beside a preview: the layers it shows,
    /// the GPU's copies of which are in what it takes.
    shown: u64,
}

impl Sums {
    /// The bytes that the exports leave the caches beside the `places` of previews ([`previews::places`]), of which they have so
    /// much more `since` the last was let in.
    fn unclaimed(&self, (places, since): (u64, u64)) -> u64 {
        self.all.saturating_sub(places).max(self.beside.saturating_sub(since)).saturating_sub(self.claimed)
    }

    /// The bytes of those the caches may keep: all or, where the GPU has a copy of each layer, half of what is past the
    /// layers of a preview. One whose layers they let go of renders them again with every frame.
    fn left(&self, places: (u64, u64)) -> u64 {
        let rest = self.unclaimed(places);
        let shown = if self.on_the_gpu { self.shown.min(rest) } else { rest };
        shown.saturating_add(rest.saturating_sub(shown) / 2)
    }

    /// One more export has its `claim`.
    fn take(&mut self, claim: &Claim) {
        self.claimed = self.claimed.saturating_add(claim.bytes);
        self.layers = self.layers.saturating_add(claim.layers);
        self.pictures = self.pictures.saturating_add(claim.pictures);
        self.apart = self.apart.saturating_add(claim.apart);
        self.on_the_gpu |= claim.on == Compositor::Gpu;
    }

    /// Whether so many bytes `more` have their room beside what the exports take, and the caches, of such a `budget`, still keep the layers
    /// of every frame in flight and of a preview. Where they do not, a layer that stands still is drawn again for every frame.
    fn layers_kept(&self, places: (u64, u64), budget: usize, more: u64) -> bool {
        let left = Self { claimed: self.claimed.saturating_add(more), ..self.clone() }.left(places);
        more <= self.unclaimed(places) && self.layers.saturating_add(self.pictures).saturating_add(self.shown) <= left.min(to_u64(budget))
    }

    /// Whether the layers of the frames in flight have no place to stay in what is `left` to the caches of that `budget`: they take more
    /// than that or, where they do so with their pictures, more than the accountant leaves there as it makes room for those. They are the
    /// layers of the heaviest moment, and a film that is light but for that would draw a large one anew on every frame. So where each frame
    /// in flight has its room with all of its layers, they have it.
    fn crowded(&self, left: u64, budget: usize) -> bool {
        let trimmed = self.layers.saturating_add(self.pictures) > left && self.apart > left;
        self.layers.saturating_add(if trimmed { freed_with_a_trim(budget) } else { 0 }) > left
    }
}

/// What an export that is weighed finds beside its frames.
struct Beside {
    /// The sums of its room without it, `all` being what there is for its frames and the caches.
    sums: Sums,
    /// The budget of the caches.
    budget: usize,
}

impl Beside {
    /// [`Sums::layers_kept`] beside an export of `frame` on so many `threads`, which shows `layers` of so many bytes.
    fn keeps(&self, frame: &Frame, threads: usize, layers: u64, more: u64) -> bool {
        self.with(&Claim { layers, pictures: 0, ..Claim::of(frame, threads, 0) }).layers_kept((0, 0), self.budget, more)
    }

    /// [`Sums::crowded`] beside an export of `frame` on so many `threads`.
    fn crowded(&self, frame: &Frame, threads: usize) -> bool {
        let sums = self.with(&Claim::of(frame, threads, 0));
        sums.crowded(sums.left((0, 0)), self.budget)
    }

    /// The sums with the `claim` of the export that is weighed.
    fn with(&self, claim: &Claim) -> Sums {
        let mut sums = self.sums.clone();
        sums.take(claim);
        sums
    }
}

impl Room {
    fn sums(&self) -> MutexGuard<'_, Sums> {
        self.sums.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// [`Sums::unclaimed`] beside the previews there are. Their places are read under the sums, so none is granted meanwhile.
    fn unclaimed(&self) -> u64 {
        let sums = self.sums();
        sums.unclaimed(previews::places(self.caches, None))
    }

    /// [`Sums::left`] beside them. With no export under way that is all, but beside a preview that goes on, whose layers the GPU
    /// has as well.
    fn left(&self) -> u64 {
        let sums = self.sums();
        if sums.under_way > 0 || sums.makes_room {
            return sums.left(previews::places(self.caches, None));
        }
        let Some((places, shown)) = previews::go_on_with(self.caches) else { return u64::MAX };
        Sums { all: sums.all, shown, on_the_gpu: true, ..Sums::default() }.left((places, 0))
    }
}

/// What there is as an export is let in or the caches are asked for its memory: [`Sums::all`] and [`Sums::beside`].
#[derive(Clone, Copy, Debug, Default)]
struct There {
    all: u64,
    beside: u64,
}

impl There {
    fn less(self, bytes: u64) -> Self {
        Self { all: self.all.saturating_sub(bytes), beside: self.beside.saturating_sub(bytes) }
    }
}

/// What an export may take.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Claim {
    /// All the memory it may take: what its frames need on all of its threads, and what it holds beside them. Between two
    /// frames it holds a part of that and the platform reports the rest as available, so no other export may count on any of
    /// it.
    bytes: u64,
    /// What the layers of its frames in flight take in its own caches.
    layers: u64,
    /// What the pictures of footage that those are made from take in the footage's.
    pictures: u64,
    /// What those layers take where no frame has any of another.
    apart: u64,
    on: Compositor,
    /// How many frames EffectCraft has to be told to draw at once on the GPU for the export to take no more than that.
    gpu_frames: Option<usize>,
}

impl Claim {
    /// That of an export on so many `threads` that holds `lasting` bytes beside its frames.
    fn of(frame: &Frame, threads: usize, lasting: u64) -> Self {
        Self {
            bytes: frames_need(frame, threads).saturating_add(lasting),
            layers: frame.cached.layers.in_flight(threads),
            pictures: frame.cached.pictures.in_flight(threads),
            apart: times(frame.layers, threads),
            on: frame.on(),
            gpu_frames: frame.on_the_gpu.and_then(|gpu| gpu.at_once.told()),
        }
    }
}

/// The place of an export among those under way: its own from the moment it is let in, or the caches are asked for
/// its memory, to its end, however it ends.
struct Place {
    room: Arc<Room>,
    claim: Claim,
    /// Whether the export was let in. One that never was has held nothing: what the caches let go of for it is noted as
    /// they do.
    let_in: bool,
}

/// What an export leaves the caches is theirs once it shows ([`PooledExporter::look_again`]), and not as it ends: the platform
/// may count it as the app's for a while yet, and the exports that are left may take all their claims meanwhile.
impl Drop for Place {
    fn drop(&mut self) {
        // Before its claim goes, so an export that no longer finds this one under way finds when it ended.
        if self.let_in {
            let_go(&self.room);
        }
        let mut sums = self.room.sums();
        sums.under_way = sums.under_way.saturating_sub(1);
        if sums.under_way == 0 {
            previews::ask_again(self.room.caches);
        }
        sums.claimed = sums.claimed.saturating_sub(self.claim.bytes);
        sums.layers = sums.layers.saturating_sub(self.claim.layers);
        sums.pictures = sums.pictures.saturating_sub(self.claim.pictures);
        sums.apart = sums.apart.saturating_sub(self.claim.apart);
        sums.all = sums.all.saturating_sub(self.claim.bytes);
        sums.beside = sums.beside.saturating_sub(self.claim.bytes);
        sums.ended += 1;
    }
}

/// EffectCraft's layer cache takes in no layer larger than one part in so many of its budget (`crates/render/src/cache.rs`,
/// `LayerCache::insert_mem`).
const LAYER_PART: usize = 4;

/// The layer caches of a job under way, each with its own budget, which it has again as the job ends: the jobs after it in
/// the same run have the same caches.
///
/// They take in every layer as it is drawn, and the accountant has them let go of others only then, of those no frame uses.
/// So while a frame draws its first layer they still hold all of the frame before it, however little is left to them. Where
/// they have no room for that they keep to what is left themselves, which has them take in no layer that needs more than a
/// quarter of it. Where they have it, that would only cost the layers that stand still. Where the pictures those are made from
/// have the accountant let go of some, they have it only if the layers outlast that ([`Sums::crowded`]).
struct OwnCaches<'a> {
    caches: [(&'a LayerCache, usize); 2],
    /// Whether they were found to have no room for the layers of a frame.
    held: Cell<bool>,
}

impl<'a> OwnCaches<'a> {
    fn new(caches: &'a RunCaches, room: &Room) -> Self {
        let own = Self { caches: [&caches.gpu, &caches.cpu].map(|cache| (&**cache, cache.budget())), held: Cell::default() };
        let left = room.left();
        let crowded = room.sums().crowded(left, room.caches.budget());
        own.hold(crowded, left);
        own
    }

    /// What they hold. Between two frames that is all of the last one's layers.
    fn bytes(&self) -> u64 {
        self.caches.iter().fold(0, |bytes, (cache, _)| bytes.saturating_add(to_u64(cache.stats().bytes)))
    }

    /// Holds them to what is `left` for them now, where the layers of a frame are found `crowded` there, or were before.
    fn hold(&self, crowded: bool, left: u64) {
        self.held.set(self.held.get() || crowded);
        for (cache, budget) in self.caches {
            cache.set_budget(if self.held.get() { usize::try_from(left).map_or(budget, |left| budget.min(left)) } else { budget });
        }
    }
}

impl Drop for OwnCaches<'_> {
    fn drop(&mut self) {
        self.caches.iter().for_each(|(cache, budget)| cache.set_budget(*budget));
    }
}

/// The rooms of the exports under way and of the previews that go on. An export is weighed and takes its place under one lock, so no two are let in on
/// one memory.
static ROOMS: Mutex<Vec<Weak<Room>>> = Mutex::new(Vec::new());

/// When memory was last let go of beside some caches, by an export as it ended or by them for the room of one, and the most
/// there was known to be then ([`Sums::known`]), by the address of the accountant that counts them. It has a lock of its
/// own, which nothing else is taken under, so that an export may end wherever its last holder lets go of it.
static LET_GO: Mutex<BTreeMap<usize, (Instant, u64)>> = Mutex::new(BTreeMap::new());

/// Notes that memory has been let go of beside the caches of `room`.
fn let_go(room: &Room) {
    let known = room.sums().known;
    LET_GO.lock().unwrap_or_else(PoisonError::into_inner).insert(std::ptr::from_ref(room.caches).addr(), (Instant::now(), known));
}

/// When memory was last let go of beside `caches`, and the most there was known to be then.
fn last_let_go(caches: &Accountant) -> Option<(Instant, u64)> {
    LET_GO.lock().unwrap_or_else(PoisonError::into_inner).get(&std::ptr::from_ref(caches).addr()).copied()
}

/// The rooms that stand still, those left out whose exports have ended and whose previews rest.
fn rooms() -> MutexGuard<'static, Vec<Weak<Room>>> {
    let mut rooms = ROOMS.lock().unwrap_or_else(PoisonError::into_inner);
    rooms.retain(|room| room.strong_count() > 0);
    rooms
}

/// The room beside `caches`, while an export or a preview has it.
fn room_beside(rooms: &[Weak<Room>], caches: &Accountant) -> Option<Arc<Room>> {
    rooms.iter().filter_map(Weak::upgrade).find(|room| std::ptr::eq(room.caches, caches))
}

/// The room beside the caches of a preview that `asks` for its place there, or for the CPU to work in, which it is the first to
/// where `rooms` has none, with the bytes that the caches hold and those the platform reports.
fn as_a_preview_asks(rooms: &mut Vec<Weak<Room>>, asks: &previews::Drawn) -> (Arc<Room>, u64, u64) {
    let caches = asks.caches;
    let room = room_beside(rooms, caches).unwrap_or_else(|| {
        let room = Room::beside(caches, Sums::default());
        rooms.push(Arc::downgrade(&room));
        room
    });
    let (held, reported) = (held_by(caches), (asks.memory)().unwrap_or(u64::MAX));
    let mut sums = room.sums();
    if sums.under_way == 0 {
        // Of what a compositor holds between two frames there is no more to tell than that it is a part of the largest. So what
        // there was found to be stands for as long as the figure does not say otherwise.
        let there = held.saturating_add(reported);
        let (kept, most) = previews::held(caches, asks);
        *sums = Sums { all: sums.all.max(there.saturating_add(kept)).min(there.saturating_add(most)), ..Sums::default() };
    }
    drop(sums);
    (room, held, reported)
}

/// What a preview may take of a [`Room`], as it asks for a place there.
pub(crate) struct Asked {
    /// The bytes nobody takes and the caches do not keep, unless there are fewer already than others may take.
    pub(crate) left: Option<u64>,
    /// What the platform reports, where that has a say.
    pub(crate) reported: Option<u64>,
}

/// Whether a frame of the preview that `asks`, whose `layers` take so many bytes in the caches, has its room beside them, and
/// beside the exports under way and what other previews take, whose memory the platform's figure may have as available. `takes`
/// answers whether the preview has the place for it now. No export is let in meanwhile, so none is let in on what this one takes. A
/// figure the platform cannot give holds back no frame.
///
/// The caches are not asked for the memory beside an export. With none under way they let go of what they keep past the layers of
/// the frame, and stay off its place for as long as what this answers is held.
pub(crate) fn beside_exports(asks: &previews::Drawn, layers: u64, takes: impl FnOnce(Asked) -> bool) -> Option<Option<Arc<Room>>> {
    let (caches, mut rooms) = (asks.caches, rooms());
    let (room, held, reported) = as_a_preview_asks(&mut rooms, asks);
    // Nobody finds what is left as this one is weighed and not its place.
    let mut sums = room.sums();
    let places = previews::places(caches, Some(asks));
    if sums.under_way > 0 {
        let shown = held.max(layers);
        if !takes(Asked { left: sums.unclaimed(places).checked_sub(shown), reported: Some(reported) }) {
            return None;
        }
        sums.shown = sums.shown.max(shown);
        return Some(None);
    }
    if !takes(Asked { left: sums.all.checked_sub(places.0.saturating_add(layers)), reported: None }) {
        return None;
    }
    drop(sums);
    caches.balance();
    // A render may hold what they would let go of.
    (held_by(caches) <= room.left()).then_some(Some(room))
}

/// Has the caches of the preview that `asks` leave the CPU, which works in `layers` of theirs, all they can. `begins` hears
/// whether an export is under way, and notes that the CPU does, before any other preview or export is weighed. What there is now
/// stands for as long as what this answers is held.
pub(crate) fn make_room(asks: &previews::Drawn, layers: u64, begins: impl FnOnce(bool)) -> Arc<Room> {
    let mut rooms = rooms();
    let (room, ..) = as_a_preview_asks(&mut rooms, asks);
    {
        let mut sums = room.sums();
        sums.makes_room = sums.under_way == 0;
        begins(!sums.makes_room);
        sums.shown = sums.shown.max(layers);
    }
    asks.caches.balance();
    // They keep what they will from then on.
    room.sums().makes_room = false;
    room
}

/// How long an export waits before each look at whether the caches have made its room. The first look follows a
/// freeing on the export's own thread, and settles it unless another thread is freeing them already, which then makes
/// this room as well, or a render holds what they would let go of. The looks are few, so an export whose room never
/// comes is refused soon.
const LOOKS: [Duration; 4] = [Duration::ZERO, Duration::from_millis(10), Duration::from_millis(40), Duration::from_millis(160)];

/// How often an export that waits, for its memory or for another export, looks again, and how often one whose frames are
/// being counted looks whether it is still wanted.
const LOOKS_AGAIN: Duration = Duration::from_millis(50);

/// Fails once the export's caller has stopped it: `progress` is the way it is told of a cancel, and no frame is done yet.
fn wanted(progress: &mut dyn FnMut(u64, u64) -> bool) -> Result<(), String> {
    if progress(0, 0) { Ok(()) } else { Err(CANCELLED.into()) }
}

/// The same for what is done again and again: whoever listens is woken by every report, and none of it takes as long as that
/// is worth.
fn now_and_then(progress: &mut dyn FnMut(u64, u64) -> bool) -> impl FnMut() -> Result<(), String> {
    let mut asked = Instant::now();
    move || {
        if asked.elapsed() < LOOKS_AGAIN {
            return Ok(());
        }
        asked = Instant::now();
        wanted(progress)
    }
}

/// Stands still for `time`, unless the export's caller stops it first.
fn pause(time: Duration, progress: &mut dyn FnMut(u64, u64) -> bool) -> Result<(), String> {
    wanted(progress)?;
    sleep(time);
    Ok(())
}

impl Room {
    /// The one beside `caches`, with such sums to begin with.
    fn beside(caches: &'static Accountant, sums: Sums) -> Arc<Self> {
        let room = Arc::new(Self { caches, sums: Mutex::new(sums) });
        let holder: Arc<dyn MemoryHolder> = room.clone();
        caches.register(&holder);
        room
    }
}

/// What the caches `caches` counts hold. What an export's room takes of the budget is nothing a cache could give.
fn held_by(caches: &Accountant) -> u64 {
    caches.holdings().into_iter().filter(|(name, _)| *name != ROOM).fold(0, |held, (_, bytes)| held.saturating_add(u64::try_from(bytes).unwrap_or(u64::MAX)))
}

impl MemoryHolder for Room {
    fn name(&self) -> &'static str {
        ROOM
    }
    fn bytes(&self) -> usize {
        // More than an address space holds is more than a budget.
        usize::try_from(self.left()).map_or(0, |left| self.caches.budget().saturating_sub(left))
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

/// What the caches hold and what the platform reports, each read twice, in turn: another thread may have the caches let
/// go of memory or take some on at any moment. Nothing locks count and figure together. Where the caches let go of memory
/// after each count and have it again between the first figure and the second count, a few microseconds apart, what there
/// is comes out too high by what they wrote in that time, and they may keep that much too much. No frame is let in by it,
/// since that goes by the figure alone.
struct Reading {
    held: u64,
    first: u64,
    holds: u64,
    second: u64,
    /// What the compositors of previews kept both before and after that, which the figures lack.
    kept: u64,
    /// What they let go of meanwhile, which the figures may have as available.
    let_go: u64,
    /// The second figure where no preview drew a frame as it was read, so that it has none in it.
    between: Option<u64>,
}

impl Reading {
    /// The figure an export is let in on: the lesser of the two.
    fn reported(&self) -> u64 {
        self.first.min(self.second)
    }

    /// What there is for an export and the caches: the least that count and figure come to. What the caches let go of and
    /// have again between the two counts is in neither, and makes the first figure too high.
    fn least(&self) -> u64 {
        self.held.min(self.holds).saturating_add(self.first).min(self.holds.saturating_add(self.second))
    }

    /// Whether the caches are asked goes by this, the most that a count and the figure after it come to, so that no one
    /// move of theirs just then has a frame refused that fits. That is more than there is only where the figure shows at
    /// once what they let go of, and such a figure must hold the frame before it is let in.
    fn most(&self) -> u64 {
        self.held.saturating_add(self.first).max(self.holds.saturating_add(self.second))
    }

    /// What there is for the previews too.
    fn all(&self) -> u64 {
        self.least().saturating_add(self.kept)
    }

    /// The same with no figure above `figure`.
    fn no_more_than(&self, figure: u64) -> Self {
        Self { first: self.first.min(figure), second: self.second.min(figure), ..*self }
    }
}

/// What an export was let in with, for every job made of it. Its drop is the export's end.
struct Admitted {
    /// The pool its frames render on, or `None` where they render on its caller's own threads.
    pool: Option<Arc<rayon::ThreadPool>>,
    /// What it was let in to hold beside its frames ([`PooledExporter::admit`]): the most it may hold, at any
    /// moment from before the first until it ends.
    lasting: u64,
    place: Place,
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
    /// What the one export this exporter runs was let in with ([`Self::admit`]).
    admitted: Option<Arc<Admitted>>,
}

impl PooledExporter {
    /// EffectCraft's file exporter, the one the command line exports through, on the memory the phone
    /// reports.
    pub(crate) fn new() -> Self {
        Self::beside(Accountant::global(), Arc::new(effectcraft_host::FileExporter::default()), available_memory, FREED_MEMORY_SHOWS_WITHIN)
    }

    /// `inner` on the memory `memory` reports, which counts what the caches `caches` counts let go of `shows_within` that
    /// time.
    pub(crate) fn beside(caches: &'static Accountant, inner: Arc<dyn Exporter>, memory: fn() -> Result<u64, String>, shows_within: Option<Duration>) -> Self {
        Self { inner, memory, shows_within, caches, kept: Arc::default(), admitted: None }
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

    /// The exporter that runs `job`, and whatever jobs are made of it, or why it may not run at all, decided before
    /// anything of it renders or is written at an output. Nothing of the export is weighed again after this, so nothing
    /// that waits for memory or is refused for want of it leaves an output half written. All there can be of it by then
    /// is its own folder, with the empty files that stand for the frames a sequence keeps. `progress` can stop it while
    /// it waits. A job that renders no frame has nothing to hold to the memory.
    ///
    /// `lasting` bytes are the most the export would take past what a frame needs, at any moment from before the first
    /// until its end. One whose frame has room only without them is let in without, and must then run in a way that holds
    /// none ([`Self::may_hold`]), so no export is refused for what another way of making it does not need.
    pub(crate) fn admit(&self, frame: Option<&Frame>, lasting: u64, progress: &mut dyn FnMut(u64, u64) -> bool) -> Result<Self, String> {
        let admitted = frame.map(|frame| self.let_in(frame, lasting, progress)).transpose()?;
        Ok(Self { admitted, ..self.clone() })
    }

    /// Whether the export this exporter was let in for may hold `lasting` bytes beside its frames ([`Self::admit`]).
    pub(crate) fn may_hold(&self, lasting: u64) -> bool {
        self.admitted.as_ref().is_some_and(|admitted| admitted.lasting >= lasting)
    }

    /// What an export of `frame` runs with, once the memory holds it.
    fn let_in(&self, frame: &Frame, lasting: u64, progress: &mut dyn FnMut(u64, u64) -> bool) -> Result<Arc<Admitted>, String> {
        // The pool's ceiling is the size of the pool a thread outside any pool would run on, which is
        // what EffectCraft's own rule counts threads in: the machine's cores, or the count rayon's
        // environment variables set.
        let cores = rayon::current_num_threads();
        let (threads, lasting, mut place) = self.weigh(frame, lasting, cores, progress)?;
        // The caller's own pool already has as many threads as cores, so a job the memory does not hold back runs
        // there, as EffectCraft's exporter alone runs it, and keeps what EffectCraft keeps on them.
        let pool = (threads != cores).then(|| self.pool(threads)).transpose()?;
        place.let_in = true;
        Ok(Arc::new(Admitted { pool, lasting, place }))
    }

    /// The threads, `cores` at most, that `frame` may render on, how much of `lasting` the export may hold beside its
    /// frames, all or nothing, and its place among the others; or why it may not run at all: the frame must fit the
    /// memory before a pixel of it is painted, since a floor of one thread would otherwise render a frame larger than
    /// the phone's whole memory, and the system would end the app mid-render — losing the user's work in the app, not
    /// just the export. A figure the platform cannot give fails the export with the platform's reason. An export that
    /// waits is weighed afresh at every look, by this one rule whether the caches have made it a room or not.
    fn weigh(&self, frame: &Frame, lasting: u64, cores: usize, progress: &mut dyn FnMut(u64, u64) -> bool) -> Result<(usize, u64, Place), String> {
        let need = frame_need(frame);
        let mut begun = Instant::now();
        let mut lasting = lasting;
        // Its place once the caches were asked for its memory, whether they have made the whole of its room or a part, and
        // whether they were asked again.
        let mut asked: Option<(Place, bool)> = None;
        // The previews that go on as they last drew a frame, and whether that was looked at since the last weighing.
        let (mut seen, mut afresh): (Option<previews::Watched>, bool) = (None, false);
        // Since when nothing was on its way that a look at them would have missed, and what the other exports claimed then.
        let (mut looks_from, mut claimed_then) = (begun, 0);
        // The longest that the figure took to come.
        let mut slowest = Duration::ZERO;
        loop {
            let mut rooms = rooms();
            // Before the figure is read, since a preview that rests gives up its place for this one.
            let playing = previews::go_on_as_one_is_weighed(self.caches);
            let previewed = playing.is_some();
            // All but its own claim, which its place stands for.
            let sums = room_beside(&rooms, self.caches).map(|room| room.sums().clone()).unwrap_or_default();
            let claimed = sums.claimed;
            let others = claimed.saturating_sub(asked.as_ref().map_or(0, |(place, _)| place.claim.bytes));
            // What was seen as another export held its memory is less than there is now by that, and more by what the caches took on
            // meanwhile, which may have been minutes.
            if others < claimed_then {
                (seen, afresh) = (None, false);
            }
            let may_show = self.known_before().is_some();
            if others < claimed_then || may_show {
                looks_from = Instant::now();
            }
            claimed_then = others;
            // The platform counts as the app's the freed memory its allocator keeps. It is asked for that after the count,
            // so that no memory is in neither, and once: it has nothing more to give for the second figure.
            let asks = Instant::now();
            let reading = self.read(give_back_freed_memory).map_err(|why| unread(frame, &why))?;
            // What the slowest figure took to come is no time that was waited, since it does not have what there is only since then. That
            // of them all would have no bound, where each has a frame in it.
            let took = asks.elapsed();
            let later = took.saturating_sub(slowest);
            slowest = slowest.max(took);
            begun += later;
            looks_from += later;
            let all = reading.all();
            // Between two frames of a preview the platform reports what the next one takes as available.
            let reading = match playing {
                Some(takes) => reading.no_more_than(match &seen {
                    Some(seen) => seen.leave(reading.between),
                    None => reading.between.unwrap_or_else(|| reading.reported()).saturating_sub(takes.saturating_add(reading.let_go)),
                }),
                None => reading,
            };
            let (reported, least, most) = (reading.reported(), reading.least(), reading.most());
            // What the frames of this one may not take. The figure leaves out what the others hold of their claims already,
            // so what is left may be less than there is.
            let taken = others.saturating_add(lasting);
            // Beside a preview that goes on the caches must have room for the layers of this one too, and the GPU for its copies:
            // they would let go of the preview's for them, which it renders again with every frame then.
            let own_layers = if previewed { times(frame.layers, if frame.on() == Compositor::Gpu { 2 } else { 1 }) } else { 0 };
            let available = reported.saturating_sub(taken).saturating_sub(own_layers);
            // An export takes a thread more to end sooner. Where another engine may preview it leaves the GPU room for a frame
            // as large as its own, since one that has none is several times as slow. That makes no export wait or fail: its
            // first thread is weighed without it.
            let may_play = previews::may_play(self.caches);
            let for_all = least.saturating_sub(taken).saturating_sub(if may_play { plain_preview(frame) } else { 0 });
            let shown = if previewed { reading.held.min(reading.holds) } else { 0 };
            let budget = self.caches.budget();
            // The layers of such a preview, or of one that goes on without a GPU, have their place in the caches' part, whatever the
            // export needs of it.
            let within = available.min(if may_play || previewed { for_frames(for_all, budget) } else { for_all });
            // What the others claim is not in it.
            let beside = Beside { sums: Sums { all: for_all, beside: 0, claimed: 0, shown, ..sums }, budget };
            // One the caches were asked for runs on one thread, so what of their layers is its own is not told apart here.
            let (frame, threads) = frame.drawn_within(within, &beside, asked.as_ref().map_or(cores, |_| 1));
            let frame = &frame;
            let fits = refusal(available, frame, threads).is_none();
            // Where it cannot tell yet what they take, one that was drawn as the figure was read may have been taken off twice. Its end tells.
            let showed = seen.as_ref().is_some_and(|seen| seen.may_lack() == 0);
            let at_most = if fits || showed { previews::ENDS_WITHIN } else { 2 * previews::ENDS_WITHIN };
            let ends_within = if reading.between.is_some() { previews::ENDS_WITHIN } else { at_most };
            // Where not every thread has its room beside the most a frame of theirs may take, what one does take decides.
            if previewed && !std::mem::take(&mut afresh) && !(fits && threads == cores) && looks_from.elapsed() < ends_within {
                drop(rooms);
                (seen, afresh) = (self.seen_as_previews_draw(frame, looks_from, at_most, progress)?.or(seen), true);
                continue;
            }
            if fits {
                // Let in on what smaller frames left, it leaves none for a larger one: such a preview is weighed by its place, or
                // looked at once more.
                if previewed && seen.take_if(|seen| !seen.hold(self.caches)).is_some() {
                    continue;
                }
                return Ok((threads, lasting, self.place(&mut rooms, asked, Claim::of(frame, threads, lasting), There { all, beside: least }, claimed, shown)));
            }
            // The least the export may take: one frame, and what lasts beside it.
            let least_claim = need.saturating_add(lasting);
            // A preview leaves its memory as it ends, which one that plays may never do.
            let on_its_way = may_show || self.known_before().is_some() || previewed && begun.elapsed() < ends_within;
            // The figure may rise by less than the caches let go of, as something else takes some of it, and a render may
            // hold a part of the room. So they are asked once more where nothing is on its way that might do, and for all
            // they hold: each asking may take the whole time a figure has to show it, so there is no third.
            let there = match &asked {
                _ if previewed => None,
                None => (least_claim <= most).then_some(There { all, beside: least }),
                Some((_, true)) => None,
                // No figure rises here, so what they let go of at first counts towards the same room.
                Some((place, _)) if self.shows_within.is_none() => {
                    let sums = place.room.sums();
                    Some(There { all: sums.all, beside: sums.beside })
                }
                Some(_) => (least_claim <= most && !on_its_way).then(There::default),
            };
            if others == 0
                && let Some(there) = there
            {
                let again = asked.is_some();
                let place = self.place(&mut rooms, asked, Claim::of(frame, 1, lasting), there, claimed, 0);
                drop(rooms);
                // Where the figure never shows what the caches let go of, that they have is all there is to go by.
                if self.made(&place, reading.held.max(reading.holds), progress)? && self.shows_within.is_none() {
                    return Ok((1, lasting, place));
                }
                // What there is once they have been asked decides, and not what there was before.
                asked = Some((place, again));
                continue;
            }
            drop(rooms);
            if !on_its_way {
                // What the frame lacks may be another export's, which gives it as it ends.
                if (others == 0 || least_claim > most.saturating_add(others))
                    && let Some(refused) = refusal(reported.saturating_sub(lasting).saturating_sub(own_layers), frame, 1)
                {
                    if lasting == 0 {
                        return Err(if previewed { format!("{refused} while another engine previews") } else { refused });
                    }
                    // The frame may still have its room without it, and is weighed as if it had never been asked for.
                    (lasting, asked) = (0, None);
                    continue;
                }
                // Another export is all there is left to wait for. That is done without a place, so none waits for one that
                // waits, and the caches are asked as at first once it has ended.
                asked = None;
            }
            pause(LOOKS_AGAIN, progress)?;
        }
    }

    /// The previews that go on as each draws a whole frame, or `None` where one has not by the time an export waits for it that
    /// looks at them since `begun`, or within `at_most` where a frame is drawn by then.
    fn seen_as_previews_draw(
        &self,
        frame: &Frame,
        begun: Instant,
        at_most: Duration,
        progress: &mut dyn FnMut(u64, u64) -> bool,
    ) -> Result<Option<previews::Watched>, String> {
        let mut wants = now_and_then(progress);
        previews::as_they_draw(self.caches, begun, at_most, || {
            let reported = (self.memory)().map_err(|why| unread(frame, &why))?;
            wants().map(|()| reported)
        })
    }

    /// What there was known to be before the memory that was let go of last, for as long as the platform may still count that
    /// as the app's.
    fn known_before(&self) -> Option<u64> {
        let within = self.shows_within.unwrap_or_default();
        last_let_go(self.caches).filter(|(gone, _)| gone.elapsed() < within).map(|(_, known)| known)
    }

    /// What the caches hold and the platform reports now, with `counted` called once the caches are first counted.
    fn read(&self, counted: impl FnOnce()) -> Result<Reading, String> {
        let (held, before) = (held_by(self.caches), previews::kept(self.caches));
        counted();
        let first = (self.memory)()?;
        let (holds, drawn) = (held_by(self.caches), previews::between_frames(self.caches));
        let second = (self.memory)()?;
        let between = drawn.filter(|_| drawn == previews::between_frames(self.caches)).map(|_| second);
        let kept = before.min(previews::kept(self.caches));
        Ok(Reading { held, first, holds, second, kept, let_go: before - kept, between })
    }

    /// Leaves the caches what has shown of the memory that was missing as the last export beside `room` was let in, or that
    /// one has left since: an export may run for minutes. Less than was there says nothing, since what the exports under way
    /// hold is in neither count nor figure.
    fn look_again(&self, room: &Room) {
        let (missing, ended) = {
            let sums = room.sums();
            (sums.all < sums.known, sums.ended)
        };
        if missing && let Ok(reading) = self.read(|| ()) {
            let mut sums = room.sums();
            // One that has ended since may have taken its memory after the reading, which then has it as available. The next
            // report reads again.
            if sums.ended == ended {
                sums.all = reading.all().min(sums.known).max(sums.all);
            }
        }
    }

    /// The place among those of `rooms` of an export that may take its `claim`, where `there` is so much: the one it has
    /// already, where the caches were `asked` for its memory. As that was read, all places together had `claimed`, that one among
    /// them, and a preview that goes on had its copies of the `shown` bytes the caches held.
    fn place(&self, rooms: &mut Vec<Weak<Room>>, asked: Option<(Place, bool)>, claim: Claim, there: There, claimed: u64, shown: u64) -> Place {
        let room = room_beside(rooms, self.caches).unwrap_or_else(|| {
            let room = Room::beside(self.caches, Sums::default());
            rooms.push(Arc::downgrade(&room));
            room
        });
        {
            let mut sums = room.sums();
            if sums.under_way == 0 {
                *sums = Sums { known: self.known_before().unwrap_or_default(), ..Sums::default() };
            }
            // None is let in meanwhile, but one may have ended, and have taken its memory after the reading: its claim is not there
            // until it shows.
            There { all: sums.all, beside: sums.beside } = there.less(claimed.saturating_sub(sums.claimed));
            if asked.is_none() {
                sums.under_way += 1;
                sums.take(&claim);
            }
            previews::one_is_let_in(self.caches);
            sums.known = sums.known.max(there.all);
            sums.shown = sums.shown.max(shown);
        }
        asked.map_or_else(|| Place { room, claim, let_in: false }, |(place, _)| place)
    }

    /// Whether the caches, which held up to `held`, come within what `place` leaves them. Each look that finds they have
    /// let go of some is noted, the whole room or a part of it, since this export or the next may lack no more than that.
    fn made(&self, place: &Place, held: u64, progress: &mut dyn FnMut(u64, u64) -> bool) -> Result<bool, String> {
        // What they have taken on since then goes with the rest, and is no less on its way.
        let held = held.max(held_by(self.caches));
        for wait in LOOKS {
            pause(wait, progress)?;
            self.caches.balance();
            let holds = held_by(self.caches);
            if holds < held {
                let_go(&place.room);
            }
            if holds <= place.room.unclaimed() {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// `job` through `inner`, on the pool the memory allows: the one place a job's pool is chosen, so the
    /// exports CraftBridge makes of its own (plan §18) are held to the memory as EffectCraft's are.
    pub(crate) fn run(&self, inner: &dyn Exporter, job: &ExportJob, progress: &mut dyn FnMut(u64, u64) -> bool) -> Result<ExportResult, String> {
        // A job of sound alone keeps every core, whatever its export's frames were let in with.
        if job.item.output.format.is_audio_only() {
            return inner.export(job, progress);
        }
        // Named, so the export has its place until it has ended.
        let admitted = match &self.admitted {
            Some(admitted) => Arc::clone(admitted),
            None => {
                let Some(frame) = frame_of(job, None, progress)? else { return inner.export(job, progress) };
                self.let_in(&frame, 0, progress)?
            }
        };
        // For as long as the export runs. Part of the claim is taken already at any moment, or as a block is mapped: which
        // part that is was never counted, and a buffer made anew costs little.
        let _told = BesideTheAllocator::up_to(admitted.place.claim.bytes);
        let own;
        let caches = match job.caches {
            Some(caches) => caches,
            None => {
                own = RunCaches::new(cache_budget(job));
                &own
            }
        };
        let own_caches = OwnCaches::new(caches, &admitted.place.room);
        let gpu_frames = admitted.place.claim.gpu_frames.or(job.gpu_frames);
        let job = &ExportJob { caches: Some(caches), gpu_frames, ..derived(job, job.item, job.path) };
        let progress = &mut |done, total| {
            self.look_again(&admitted.place.room);
            let left = admitted.place.room.left();
            own_caches.hold(own_caches.bytes() > left, left);
            progress(done, total)
        };
        let Some(pool) = &admitted.pool else { return inner.export(job, progress) };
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
    use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
    use std::sync::{Once, OnceLock};
    use std::thread::ThreadId;

    use effectcraft_automation::Backend;
    use effectcraft_engine::Session;
    use effectcraft_engine::effects::Buf;
    use effectcraft_engine::project::render_queue::{OutputModule, RenderQueueItem};
    use effectcraft_engine::project::{ItemId, Project};
    use effectcraft_engine::render_queue::CANCELLED;
    use effectcraft_media::MediaPool;
    use effectcraft_render::Image;
    use effectcraft_render::memory::{Candidate, MemoryHolder};

    use crate::clock::of_a_test as clock;
    use crate::frame_need::tests::{layers, vector};
    use crate::session::MediaImporter;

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

    /// A frame of no size that needs so many bytes on `on`, and as many on the CPU where that is the GPU's.
    pub(crate) fn bare(on: Compositor, past: u64, layers: u64) -> Frame {
        let on_the_gpu = (on == Compositor::Gpu).then_some(OnTheGpu { past, at_once: AtOnce::Told(1) });
        Frame { width: 16, height: 16, bytes: 0, past, on_the_gpu, layers, cached: Cached::of(0, layers) }
    }

    /// A frame of the CPU's that needs so many bytes.
    fn needing(bytes: u64) -> Frame {
        bare(Compositor::Cpu, bytes, 0)
    }

    /// A plain 1080p frame.
    fn full_hd(on_the_gpu: Option<OnTheGpu>) -> Frame {
        Frame { width: 1920, height: 1080, bytes: FULL_HD, past: 0, on_the_gpu, layers: 0, cached: Cached::default() }
    }

    #[test]
    fn the_pool_holds_as_many_frames_in_flight_as_the_memory_holds_needs() {
        assert_eq!(pool_size(4 * GIB, &needing(32 * MIB), 256), 128);
        assert_eq!(pool_size(4 * GIB, &needing(512 * MIB), 128), 8);
        // A 1080p frame in flight needs 126.6 MiB on the CPU: 6 GiB holds 48 of them.
        assert_eq!(pool_size(6 * GIB, &needing(FULL_HD_NEED), 128), 48);
    }

    #[test]
    fn the_pool_rounds_down_at_the_edge_of_a_frame() {
        assert_eq!(pool_size(3 * MIB, &needing(MIB), 16), 3);
        assert_eq!(pool_size(3 * MIB - 1, &needing(MIB), 16), 2);
        assert_eq!(pool_size(4 * MIB - 1, &needing(MIB), 16), 3);
    }

    #[test]
    fn the_pool_never_has_fewer_than_one_thread() {
        assert_eq!(pool_size(0, &needing(MIB), 8), 1);
        assert_eq!(pool_size(MIB, &needing(GIB), 8), 1);
        assert_eq!(pool_size(GIB - 1, &needing(GIB), 8), 1);
        assert_eq!(pool_size(GIB, &needing(1), 0), 1, "a count of no cores is one");
        assert_eq!(pool_size(GIB, &needing(u64::MAX), 8), 1, "a frame whose need passes every number is the floor of one");
        assert_eq!(pool_size(0, &needing(0), 0), 1);
    }

    #[test]
    fn the_pool_never_has_more_threads_than_cores() {
        assert_eq!(pool_size(64 * GIB, &needing(MIB), 6), 6);
        assert_eq!(pool_size(u64::MAX, &needing(1), 6), 6);
        assert_eq!(pool_size(6 * MIB, &needing(MIB), 6), 6, "exactly as many frames as cores");
        assert_eq!(pool_size(7 * MIB, &needing(MIB), 6), 6);
        assert_eq!(pool_size(GIB, &needing(0), 8), 8, "a need of no bytes holds nothing back");
    }

    impl PooledExporter {
        /// `inner` on the memory `memory` reports, with no caches beside it and no other export, so that no test empties
        /// another's caches or waits for another's export.
        pub(crate) fn over(inner: Arc<dyn Exporter>, memory: fn() -> Result<u64, String>) -> Self {
            Self::beside(Box::leak(Box::new(Accountant::new(usize::MAX))), inner, memory, None)
        }
    }

    /// The pieces of an export job: a project holding one composition `width` by `height`, and a queue
    /// item that renders it, for the test to change before it builds the job.
    pub(crate) fn project_with_comp(width: u32, height: u32) -> (Arc<Project>, RenderQueueItem) {
        project_of([("comp.new", serde_json::json!({"name": "A", "width": width, "height": height, "duration": 1, "frameRate": 10}))])
    }

    /// A command of EffectCraft's and its parameters.
    pub(crate) type Step = (&'static str, serde_json::Value);

    pub(crate) fn run(backend: &mut Backend, steps: impl IntoIterator<Item = Step>) {
        for (command, params) in steps {
            backend.exec(command, params).unwrap_or_else(|refused| panic!("{command}: {refused:?}"));
        }
    }

    /// The project `steps` make, and a queue item that renders the composition they leave active.
    pub(crate) fn project_of(steps: impl IntoIterator<Item = Step>) -> (Arc<Project>, RenderQueueItem) {
        let mut session = Session::default();
        session.importer = Some(MediaImporter::over(&session));
        let mut backend = Backend::headless(session);
        run(&mut backend, steps);
        let session = backend.session().expect("a session");
        (session.project.clone(), RenderQueueItem::new(1, session.active_comp_id().expect("a composition")))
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
        body(&ExportJob { accel, label: "#1 A".into(), ..job_alone(project, &footage, item, path) })
    }

    /// The job's frame, for a caller that never stops the count.
    pub(crate) fn counted(job: &ExportJob) -> Option<Frame> {
        frame_of(job, None, &mut |_, _| true).expect("nothing stops the count")
    }

    fn frame_in(project: &Project, item: &RenderQueueItem) -> Option<(u32, u32, u64, Compositor)> {
        with_job(project, item, |job| counted(job).map(|frame| (frame.width, frame.height, frame.bytes, frame.on())))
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
    fn a_frame_carries_what_its_layers_take_in_the_caches() {
        let of = |steps| {
            let (project, item) = project_of(steps);
            with_job(&project, &item, |job| counted(job).map(|frame| frame.layers))
        };
        let invert: (&str, &[(&str, f64)]) = ("ec.channel.invert", &[]);
        assert_eq!(of(layers((1920, 1080), &[invert; 2])), Some(2 * FULL_HD));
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
        assert_eq!(with_job_at(&project, &item, Some(&gpu), "out.mp4", |job| counted(job).map(|frame| frame.on())), Some(Compositor::Gpu));
    }

    #[test]
    fn a_frame_in_flight_needs_its_bytes_as_often_as_its_compositor_holds_them() {
        assert_eq!(frame_need(&full_hd(None)), 4 * FULL_HD);
        assert_eq!(frame_need(&full_hd(Some(OnTheGpu { past: 0, at_once: AtOnce::Told(1) }))), 10 * FULL_HD);
        assert_eq!(frame_need(&Frame { width: u32::MAX, height: u32::MAX, bytes: u64::MAX, ..full_hd(None) }), u64::MAX, "a need too large to count");
    }

    /// EffectCraft draws one frame at a time on the GPU of an iPhone, and has the CPU draw one on every thread where that is
    /// the faster of the two or the GPU is lost.
    #[test]
    fn on_the_gpu_a_thread_more_holds_a_finished_frame_and_not_another_one_drawn() {
        const HALF: u64 = FULL_HD / 2;
        let need = |on_the_cpu, past, at_once, threads| {
            frames_need(&Frame { past: on_the_cpu * HALF, ..full_hd(Some(OnTheGpu { past: past * HALF, at_once: AtOnce::UpTo(at_once) })) }, threads) as f64
                / FULL_HD as f64
        };
        // What the GPU's compositor keeps, in copies of the frame.
        let kept = KEPT_BY_THE_GPU as f64 / FULL_HD as f64;
        for (name, on_the_cpu, past, at_once, needs) in [
            ("drawn one at a time", 0, 60, 1, [(1, 40.0), (2, 43.0), (6, 55.0)]),
            ("drawn three at a time", 0, 60, 3, [(1, 40.0), (3, 120.0), (6, 129.0)]),
            ("drawn on the CPU after the GPU", 0, 0, 1, [(1, 10.0), (2, 18.0), (6, 34.0)]),
            ("heavy on both", 13, 60, 1, [(1, 40.0), (2, 21.0 + kept), (6, 63.0 + kept)]),
        ] {
            assert_eq!(needs.map(|(threads, _)| (threads, need(on_the_cpu, past, at_once, threads))), needs, "{name}");
        }
    }

    /// Its frames are heavy where the GPU draws them and light on the CPU: with one at a time on the GPU, six threads take less than the two
    /// thirds of a phone's 3 GiB that are there for them. So they all run where EffectCraft may draw three at once as well, as on Android.
    #[test]
    fn effectcrafts_demo_has_all_threads_of_a_phone_that_has_the_room() {
        let (project, item) = project_of([("file.openDemoProject", serde_json::json!({}))]);
        let frame = with_job(&project, &item, |job| frame_on(job, Compositor::Gpu, None, &mut |_, _| true)).expect("nothing stops the count").expect("a frame");
        let one = frame_need(&frame);
        assert!(one > 20 * FULL_HD, "{one} bytes is no heavy frame");
        let gpu = frame.on_the_gpu.expect("one on the GPU");
        for most in [1, 3] {
            let frame = Frame { on_the_gpu: Some(OnTheGpu { at_once: AtOnce::UpTo(most), ..gpu }), ..frame };
            let threads = |all| frame.drawn_within(all, &Beside { sums: Sums { all, ..Sums::default() }, budget: usize::MAX }, 6).1;
            assert_eq!(threads(3 * GIB), 6, "up to {most} at once: {} bytes on six threads", frames_need(&frame, 6));
            // Half the room holds one on a Mac alone, whose allocator keeps freed buffers that are counted there.
            assert_eq!(threads(GIB), 1, "up to {most} at once: a third of the room holds no more than one");
        }
    }

    /// A frame of 30 copies on the GPU, three of which EffectCraft may draw at once for a job that does not say, as on Android,
    /// whichever machine this runs on.
    #[test]
    fn an_export_has_one_frame_at_a_time_drawn_on_the_gpu_where_three_would_cost_it_a_third_of_its_threads() {
        let (project, item) = project_with_comp(1920, 1080);
        // On six threads the frames take 46 copies with one at a time, and 99 with three. A third of this is the caches'.
        let (short, plenty): (fn() -> _, fn() -> _) = (|| Ok(72 * FULL_HD), || Ok(150 * FULL_HD));
        // With three at once this holds four threads and this five, and one frame more beside them.
        let (for_four, for_five): (fn() -> _, fn() -> _) = (|| Ok(124 * FULL_HD), || Ok(127 * FULL_HD));
        for (name, at_once, memory, still, expected) in [
            ("three leave no room for the threads", AtOnce::UpTo(3), short, 0, (6, 46, Some(1))),
            ("one gives half as many threads again", AtOnce::UpTo(3), for_four, 0, (6, 46, Some(1))),
            ("one gives no more than a fifth again", AtOnce::UpTo(3), for_five, 0, (5, 96, None)),
            ("three have their room, if so many are drawn", AtOnce::UpTo(3), plenty, 0, (6, 99, None)),
            ("three leave none for the layers that stand still", AtOnce::UpTo(3), plenty, 20, (6, 46, Some(1))),
            ("one leaves them none there twice", AtOnce::UpTo(3), plenty, 30, (2, 60, None)),
            ("one on all threads would leave none for them either", AtOnce::UpTo(3), short, 20, (1, 30, None)),
            ("the app says three", AtOnce::Told(3), short, 0, (1, 30, Some(3))),
            ("EffectCraft draws no more than one", AtOnce::UpTo(1), short, 0, (6, 46, None)),
        ] {
            let frame = Frame { cached: Cached::of(still * FULL_HD, 0), ..full_hd(Some(OnTheGpu { past: 20 * FULL_HD, at_once })) };
            let inner = recording(1);
            let claimed = build_pool(6).expect("the threads").install(|| {
                let exporter = PooledExporter::over(inner.clone(), memory).admit(Some(&frame), 0, &mut |_, _| true).expect("it has its room");
                with_job(&project, &item, |job| exporter.export(job, &mut |_, _| true)).expect("the export");
                exporter.admitted.expect("one was let in").place.claim.bytes / FULL_HD
            });
            assert_eq!((inner.last().0, claimed, inner.told()), expected, "{name}: the threads, the copies claimed and what the job says");
        }
    }

    /// Of 72 copies of a frame one on the GPU takes 30 and leaves the caches 21, and each thread more with one at a time takes 3.2, half of
    /// which the caches lack then. Every frame in flight shows other layers.
    #[test]
    fn one_frame_at_a_time_gives_an_export_no_threads_that_have_its_own_caches_held() {
        for (name, layers, expected) in [
            ("those of six frames have their room", 2, (6, Some(1))),
            ("those of four do", 3, (4, Some(1))),
            ("those of one do, and of two do not", 11, (1, None)),
            ("those of one have none either", 22, (6, Some(1))),
        ] {
            let frame = Frame { cached: Cached::of(0, layers * FULL_HD), ..full_hd(Some(OnTheGpu { past: 20 * FULL_HD, at_once: AtOnce::UpTo(3) })) };
            let all = 72 * FULL_HD;
            let (drawn, threads) = frame.drawn_within(all, &Beside { sums: Sums { all, ..Sums::default() }, budget: 2 << 30 }, 6);
            assert_eq!((threads, drawn.on_the_gpu.and_then(|gpu| gpu.at_once.told())), expected, "{name}");
        }
    }

    #[test]
    fn the_environment_says_before_the_job_how_many_frames_the_gpu_draws_at_once() {
        // EffectCraft takes none, and what is no number, as a word for as many as it finds best.
        let (unsaid, told) = (AtOnce::UpTo(GPU_AT_ONCE), AtOnce::Told);
        let kinds = [(None, None, unsaid), (None, Some(2), told(2)), (None, Some(0), unsaid), (Some("3"), Some(2), told(3)), (Some(" 4 "), None, told(4))];
        let unread = [Some("0"), Some("-1"), Some("two"), Some("")].map(|set| (set, Some(2), told(2)));
        for (set, said, at_once) in kinds.into_iter().chain(unread) {
            assert_eq!(gpu_at_once(set, said), at_once, "{set:?} in the environment, and {said:?} by the job");
        }
    }

    /// EffectCraft tells how many frames it draws at once only by drawing them, and a variable of the environment may say it as
    /// well as the job, so each is counted in a process that has it set. (An iPhone starts no process.)
    #[cfg(not(target_os = "ios"))]
    #[test]
    fn as_many_frames_are_counted_at_once_as_effectcraft_draws_whoever_says_how_many() {
        for set in ["3", " 2 ", "0", "-1", "two"] {
            let child = "exporter::tests::child_that_draws_on_an_accelerator_of_its_own";
            craftbridge_process::rerun(child, &[(GPU_AT_ONCE_SET_BY, set.as_ref())], &format!("{set:?} is counted otherwise than it is drawn")).unwrap();
        }
    }

    #[cfg(not(target_os = "ios"))]
    #[test]
    #[ignore = "run by as_many_frames_are_counted_at_once_as_effectcraft_draws_whoever_says_how_many, once for each value of the variable"]
    fn child_that_draws_on_an_accelerator_of_its_own() {
        /// Draws nothing, and notes how many frames are asked of it at once. Each waits for as many as are looked for, since a busy
        /// machine may come to the second long after the first.
        #[derive(Default)]
        struct Noting {
            looked_for: AtomicUsize,
            /// How many there are now, and how many there were at the most.
            at_once: Mutex<(usize, usize)>,
            another: std::sync::Condvar,
        }
        impl effectcraft_render::Accelerator for Noting {
            fn name(&self) -> String {
                "a test's".into()
            }
            fn comp_frame(&self, _: &effectcraft_render::Renderer, _: ItemId, _: effectcraft_engine::time::Tick) -> Option<Image> {
                let looked_for = self.looked_for.load(Ordering::SeqCst);
                let mut at_once = self.at_once.lock().unwrap();
                at_once.0 += 1;
                at_once.1 = at_once.1.max(at_once.0);
                self.another.notify_all();
                drop(self.another.wait_timeout_while(at_once, Duration::from_secs(10), |at_once| at_once.1 < looked_for).unwrap());
                // One more than are looked for has the time to come in.
                std::thread::sleep(Duration::from_millis(30));
                self.at_once.lock().unwrap().0 -= 1;
                Some(Image::new(16, 16))
            }
            fn supports_effect(&self, _: &str) -> bool {
                false
            }
            fn effects(&self, _: &[effectcraft_render::FxStep], buffer: &Buf, _: Option<f32>) -> Option<Buf> {
                Some(buffer.clone())
            }
        }
        let (mut project, mut item) = project_with_comp(16, 16);
        Arc::make_mut(&mut project).settings.gpu_acceleration = true;
        item.output.format = OutputFormat::PngSequence;
        let folder = tempfile::tempdir().expect("a folder");
        for said in [None, Some(0), Some(1), Some(2)] {
            let (accelerator, path) = (Noting::default(), folder.path().join("frame_[####].png").display().to_string());
            let set = std::env::var(GPU_AT_ONCE_SET_BY).ok().and_then(|set| set.trim().parse().ok());
            let named = [set, said].into_iter().flatten().any(|frames| frames > 0);
            let counted = with_job_at(&project, &item, Some(&accelerator), &path, |job| {
                let job = ExportJob { gpu_frames: said, ..derived(job, &item, &path) };
                let frame = frame_on(&job, Compositor::Gpu, None, &mut |_, _| true).expect("nothing stops the count").expect("a frame");
                let counted = frame.on_the_gpu.expect("one on the GPU").at_once.most();
                accelerator.looked_for.store(if named { counted } else { 1 }, Ordering::SeqCst);
                build_pool(6).expect("the threads").install(|| effectcraft_host::FileExporter::default().export(&job, &mut |_, _| true)).expect("the export");
                counted
            });
            let (_, drawn) = accelerator.at_once.into_inner().unwrap();
            // Where nobody says how many, it is as many as the device's memory holds, up to so many: here nothing tells of that.
            assert!(if named { drawn == counted } else { (1..=counted).contains(&drawn) }, "{said:?}: {drawn} are drawn at once, and {counted} counted");
        }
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
        let on_the_gpu = Frame { bytes: 4096, ..bare(Compositor::Gpu, 0, 0) };
        assert_eq!(
            refusal(40_959, &on_the_gpu, 1).as_deref(),
            Some("a frame of 16x16 needs 40960 bytes to render on the GPU and write, and the device reports 40959 bytes available")
        );
        assert_eq!(refusal(40_960, &on_the_gpu, 1), None);
    }

    /// Three 4K layers with a large blur were measured to take 6.9 copies of the frame on a thread.
    #[test]
    fn an_export_of_heavy_frames_runs_as_many_of_them_as_the_memory_holds_or_is_refused() {
        const FOUR_K: u64 = 3840 * 2160 * BYTES_PER_PIXEL;
        let blur: (&str, &[(&str, f64)]) = ("ec.blur.gaussian", &[("blurriness", 200.0)]);
        let (project, item) = project_of(layers((3840, 2160), &[blur; 3]));
        let need = with_job(&project, &item, |job| frame_need(&counted(job).expect("a frame")));
        assert!(need > 7 * FOUR_K - FOUR_K / 10, "{need} bytes for a frame of {FOUR_K}");

        let inner = recording(1);
        let export = |memory| with_job(&project, &item, |job| PooledExporter::over(inner.clone(), memory).export(job, &mut |_, _| true));
        let refused = export(|| Ok(6 * FOUR_K)).expect_err("a plain frame has its room there, and this one has not");
        assert_eq!(
            refused,
            format!("a frame of 3840x2160 needs {need} bytes to render on the CPU and write, and the device reports {} bytes available", 6 * FOUR_K),
            "the words of every frame that does not fit"
        );
        assert!(inner.runs.lock().unwrap().is_empty(), "a refused export reached nothing that could write");
        // An iPhone with 3 GiB for the app holds 24 copies of the frame, a third of them the caches'.
        export(|| Ok(24 * FOUR_K)).expect("one frame fits");
        assert_eq!(
            inner.last().0,
            usize::try_from(16 * FOUR_K / need).unwrap().min(rayon::current_num_threads()),
            "where four plain frames would be in flight"
        );
    }

    /// Its picture would take five times what a phone has for an app. The export says itself what becomes of a picture that is
    /// not there, or goes on without it where it is asked to, so it is not for the memory to refuse it.
    #[test]
    fn an_export_that_shows_a_vector_too_large_to_draw_is_let_in_on_a_phone() {
        let scratch = tempfile::tempdir().expect("a scratch folder");
        let art = scratch.path().join("art.svg");
        std::fs::write(&art, vector((30_000, 30_000))).expect("a vector");
        let (project, item) = project_of([
            ("comp.new", serde_json::json!({"name": "Main", "width": 1920, "height": 1080, "duration": 2, "frameRate": 10})),
            ("file.import", serde_json::json!({"paths": [art.display().to_string()]})),
            ("layer.addItem", serde_json::json!({"comp": "Main", "item": "art.svg", "time": 1.0})),
        ]);
        for on in [Compositor::Cpu, Compositor::Gpu] {
            let frame = with_job(&project, &item, |job| frame_on(job, on, None, &mut |_, _| true)).expect("nothing stops the count").expect("a frame");
            let exporter = PooledExporter::over(recording(1), || Ok(3 * GIB)).admit(Some(&frame), 0, &mut |_, _| true);
            assert_eq!(exporter.map(|_| frame_need(&frame)), Ok(on.copies() * FULL_HD), "{on:?}: a plain frame");
        }
    }

    /// A cache of `items` items, each a quarter of what a 16 by 16 frame needs, `in_use` of which a render holds, so
    /// it cannot let go of them, and all of which a playing preview shows next where they are `protected`.
    pub(crate) struct Cache {
        items: AtomicUsize,
        in_use: AtomicUsize,
        protected: bool,
    }

    /// What an item of a [`Cache`] holds.
    pub(crate) const ITEM: usize = SMALLEST_NEED as usize / 4;

    impl Cache {
        /// A cache of `items` items, which `caches` counts.
        pub(crate) fn of(items: usize, caches: &Accountant) -> Arc<Self> {
            Self::with(items, 0, false, caches)
        }

        pub(crate) fn with(items: usize, in_use: usize, protected: bool, caches: &Accountant) -> Arc<Self> {
            let cache = Arc::new(Self { items: items.into(), in_use: in_use.into(), protected });
            let holder: Arc<dyn MemoryHolder> = cache.clone();
            caches.register(&holder);
            cache
        }

        pub(crate) fn items(&self) -> usize {
            self.items.load(Ordering::SeqCst)
        }

        /// The most of 40 items that `caches` leaves it as it takes on one after the other.
        pub(crate) fn most(&self, caches: &Accountant) -> usize {
            let kept = (self.items()..=40).map(|items| {
                self.items.store(items, Ordering::SeqCst);
                caches.balance();
                self.items()
            });
            kept.max().unwrap_or_default()
        }

        /// Whether `caches` leave it one item more.
        pub(crate) fn takes_on_another(&self, caches: &Accountant) -> bool {
            let before = self.items.fetch_add(1, Ordering::SeqCst);
            caches.balance();
            self.items() > before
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
            (self.items() > self.in_use.load(Ordering::SeqCst)).then(|| Candidate { protected: self.protected, ..Candidate::new(0, ITEM, 1) })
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

    /// How long a wait goes on before a test takes it for one with no end. Seconds would do on a machine at rest, and
    /// one shared by several builds takes many times as long for the same export, so only a wait that hangs meets it.
    pub(crate) const HANGS_AFTER: Duration = Duration::from_secs(300);

    /// `progress`, which also stops an export that waits for [`HANGS_AFTER`], so that a wait with no end fails its test.
    pub(crate) fn ending(progress: &mut dyn FnMut(u64, u64) -> bool) -> impl FnMut(u64, u64) -> bool {
        let begun = Instant::now();
        move |done, total| begun.elapsed() < HANGS_AFTER && progress(done, total)
    }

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
        let time = clock::Time::here();
        let export = move |progress: &mut dyn FnMut(u64, u64) -> bool| {
            let _goes_by = time.taken_on();
            export(progress)
        };
        let exporter = PooledExporter::beside(caches, Arc::new(Doing(Mutex::new(Some(export)))), memory, shows_within);
        let (project, item) = project_with_comp(width, height);
        with_job(&project, &item, |job| exporter.export(job, &mut ending(progress)))
    }

    /// The platform has back whatever was let go of beside `caches`.
    pub(crate) fn settle(caches: &Accountant) {
        LET_GO.lock().unwrap().remove(&std::ptr::from_ref(caches).addr());
    }

    /// Whether an export waits for the platform to have back what `caches` let go of for it.
    fn one_waits(caches: &Accountant) -> bool {
        room_beside(&rooms(), caches).is_some_and(|room| held_by(caches) <= room.left())
    }

    pub(crate) fn until(what: &str, so: impl Fn() -> bool) {
        let begun = Instant::now();
        while !so() {
            assert!(begun.elapsed() < HANGS_AFTER, "it never came to be that {what}");
            sleep(Duration::from_millis(1));
        }
    }

    /// The exporter let in for a frame 16 pixels wide that needs `items`, on the memory `memory` shows within `SOON`: its
    /// room stands until it is dropped.
    pub(crate) fn let_in(
        caches: &'static Accountant,
        memory: fn() -> Result<u64, String>,
        items: u32,
        progress: &mut dyn FnMut(u64, u64) -> bool,
    ) -> Result<PooledExporter, String> {
        let_in_with(caches, memory, items, 0, progress)
    }

    /// [`let_in`] where the export would hold `lasting` bytes beside its frames.
    fn let_in_with(
        caches: &'static Accountant,
        memory: fn() -> Result<u64, String>,
        items: u32,
        lasting: usize,
        progress: &mut dyn FnMut(u64, u64) -> bool,
    ) -> Result<PooledExporter, String> {
        let exporter = PooledExporter::beside(caches, recording(1), memory, Some(SOON));
        let (project, item) = project_with_comp(16, 4 * items);
        with_job(&project, &item, |job| exporter.admit(counted(job).as_ref(), lasting as u64, &mut ending(progress)))
    }

    /// The export of `frame` let in beside `caches` on what `memory` shows `shows_within` a time, or refused; it is stopped
    /// where it would wait for another.
    pub(crate) fn admit(
        caches: &'static Accountant,
        memory: fn() -> Result<u64, String>,
        shows_within: Option<Duration>,
        frame: &Frame,
    ) -> Result<PooledExporter, String> {
        let goes_on = room_beside(&rooms(), caches).is_none_or(|room| room.sums().under_way == 0);
        PooledExporter::beside(caches, recording(1), memory, shows_within).admit(Some(frame), 0, &mut ending(&mut |_, _| goes_on))
    }

    /// The same for a frame of the CPU's that needs so many items, for as long as `progress` has it wait.
    pub(crate) fn admit_while(
        caches: &'static Accountant,
        memory: fn() -> Result<u64, String>,
        shows_within: Option<Duration>,
        items: usize,
        progress: &mut dyn FnMut(u64, u64) -> bool,
    ) -> Result<PooledExporter, String> {
        PooledExporter::beside(caches, recording(1), memory, shows_within).admit(Some(&needing((items * ITEM) as u64)), 0, progress)
    }

    /// Has the export `exporter` was let in for look at the memory as it does with each frame.
    pub(crate) fn look_again(exporter: &PooledExporter) {
        exporter.look_again(&exporter.admitted.as_ref().expect("it was let in").place.room);
    }

    /// The bytes the exports under way beside `caches` and the previews that go on leave those, where there is one.
    pub(crate) fn left_beside(caches: &Accountant) -> Option<u64> {
        room_beside(&rooms(), caches).map(|room| room.left()).filter(|left| *left < u64::MAX)
    }

    /// The GPU has a texture of every layer it draws from the caches, for as long as they hold it.
    #[test]
    fn beside_an_export_on_the_gpu_the_caches_keep_half_of_what_it_leaves() {
        static CACHES: Accountant = Accountant::new(40 * ITEM);
        let runs = |on| admit(&CACHES, || phone(40, &CACHES), WITHIN, &bare(on, 16 * ITEM as u64, 0)).expect("there is memory for it");
        let cache = Cache::of(0, &CACHES);
        let kept = || {
            cache.fill(&CACHES);
            CACHES.balance();
            let kept = cache.items();
            cache.items.store(0, Ordering::SeqCst);
            kept
        };
        let on_the_cpu = runs(Compositor::Cpu);
        let whole = kept();
        assert!((20..=24).contains(&whole), "{whole} of the 24 items it leaves");
        drop(on_the_cpu);
        settle(&CACHES);
        let on_the_gpu = runs(Compositor::Gpu);
        let half = kept();
        assert!((8..=12).contains(&half), "{half} of the 24 items it leaves");
        drop(on_the_gpu);
        settle(&CACHES);
        let next = runs(Compositor::Cpu);
        assert_eq!(kept(), whole, "the next one alone is on the CPU");
        drop(next);
    }

    /// The textures of what a render holds were there before the figure was read. So caches that make an export its room, and
    /// cannot come within half of the rest, hold up nothing.
    #[test]
    fn caches_that_make_an_export_on_the_gpu_its_room_let_it_in_whatever_else_they_keep() {
        static CACHES: Accountant = Accountant::new(40 * ITEM);
        let frame = bare(Compositor::Gpu, 18 * ITEM as u64, 0);
        for (in_use, runs) in [(22, true), (23, false)] {
            let cache = Cache::with(36, in_use, false, &CACHES);
            let export = admit(&CACHES, || Ok(4 * ITEM as u64), None, &frame).map(drop);
            assert_eq!((export.is_ok(), cache.items()), (runs, in_use), "{export:?}");
        }
    }

    /// An exporter of two frames that keeps a layer of so many bytes in a cache of its job as it draws the first, and notes
    /// what the two caches may keep before each frame and after the last.
    struct Draws {
        layer: usize,
        budgets: Mutex<Vec<[usize; 2]>>,
    }

    impl Exporter for Draws {
        fn formats(&self) -> Vec<OutputFormat> {
            Vec::new()
        }
        fn export(&self, job: &ExportJob, progress: &mut dyn FnMut(u64, u64) -> bool) -> Result<ExportResult, String> {
            let caches = job.caches.expect("every export has caches of its own");
            let note = || self.budgets.lock().unwrap().push([caches.gpu.budget(), caches.cpu.budget()]);
            note();
            let img = Image::new(u32::try_from(self.layer as u64 / BYTES_PER_PIXEL).unwrap(), 1);
            caches.cpu.insert(1, Arc::new(Buf { img, offset: [0.0; 2], scale: 1.0 }), Arc::default());
            for frame in 1..=2 {
                assert!(progress(frame, 2), "nobody stops it");
                note();
            }
            Ok(ExportResult::default())
        }
    }

    /// Between two frames the caches have all layers of the last one, so an export that leaves them no room for those would
    /// take more than there is. Where they have it, they keep as large a layer as ever.
    #[test]
    fn an_exports_own_caches_keep_to_what_it_leaves_them_where_a_frames_layers_have_no_room_there() {
        static CACHES: Accountant = Accountant::new(1000 << 10);
        const KIB: u64 = 1 << 10;
        let frame = |on, layers: u64| bare(on, 600 * KIB, layers * KIB);
        let (project, item) = project_with_comp(16, 16);
        let runs = |frame: &Frame, layer: usize, caches: Option<&RunCaches>| {
            let draws = Arc::new(Draws { layer: layer << 10, budgets: Mutex::default() });
            let export = PooledExporter::beside(&CACHES, draws.clone(), || Ok(900 * KIB), WITHIN).admit(Some(frame), 0, &mut |_, _| true).expect("it fits");
            // More shows once the first frame is done.
            let more = |done, _| {
                export.admitted.as_ref().unwrap().place.room.sums().all += if done == 1 { 80 * KIB } else { 0 };
                true
            };
            with_job(&project, &item, |job| export.export(&ExportJob { caches, cache_budget: Some(4 << 20), ..derived(job, &item, job.path) }, &mut { more }))
                .expect("it runs");
            drop(export);
            settle(&CACHES);
            let budgets = draws.budgets.lock().unwrap();
            budgets.iter().map(|budgets| budgets.map(|budget| budget >> 10)).collect::<Vec<_>>()
        };
        const WHOLE: [usize; 2] = [4096; 2];
        let pictures = Cached::of(0, 300 * KIB).layers;
        let with_pictures = |layers, apart| Frame { layers: apart * KIB, cached: Cached { pictures, ..Cached::of(0, layers) }, ..frame(Compositor::Cpu, 0) };
        for (name, frame, layer, budgets) in [
            ("layers with a room", frame(Compositor::Cpu, 300), 300, [WHOLE; 3]),
            ("layers that are still there once their pictures have a tenth of the budget freed", with_pictures(200 * KIB, 301), 0, [WHOLE; 3]),
            ("layers a byte too large for that", with_pictures(200 * KIB + 1, 301), 0, [[300; 2], [300; 2], [380; 2]]),
            ("the same of frames that have their room with all of them", with_pictures(200 * KIB + 1, 300), 0, [WHOLE; 3]),
            ("layers a byte too large", Frame { cached: Cached::of(0, 300 * KIB + 1), ..frame(Compositor::Cpu, 0) }, 0, [[300; 2], [300; 2], [380; 2]]),
            ("layers too large for half of it", frame(Compositor::Gpu, 151), 0, [[150; 2], [150; 2], [190; 2]]),
            ("layers found to be larger than was counted", frame(Compositor::Cpu, 0), 301, [WHOLE, [300; 2], [380; 2]]),
        ] {
            assert_eq!(runs(&frame, layer, None), budgets, "{name}");
        }
        let of_the_run = RunCaches::new(4 << 20);
        of_the_run.gpu.set_budget(100 << 10);
        assert_eq!(runs(&frame(Compositor::Cpu, 301), 0, Some(&of_the_run)), [[100, 300], [100, 300], [100, 380]], "none has more than its own budget");
        assert_eq!([&of_the_run.gpu, &of_the_run.cpu].map(|cache| cache.budget() >> 10), [100, 4096], "the next job of the run has the budgets");
    }

    /// The GPU's memory is taken with no call to the app's allocator, and a block's only as it is written. The allocator would
    /// have freed blocks wait in the room of either. So it is told of all the frames an export may hold at once, whether the
    /// export has a pool of its own or the memory for one on each of its caller's threads, and then runs on those.
    #[test]
    fn the_apps_allocator_is_told_what_an_export_may_take_until_it_ends() {
        static CACHES: Accountant = Accountant::new(usize::MAX);
        // More than all other exports of these tests may take together, which are told of meanwhile.
        const ONE: u64 = 1 << 50;
        type Memory = fn() -> Result<u64, String>;
        let one: Memory = || Ok(ONE);
        let plenty: Memory = || Ok(1024 * ONE);
        let cores = rayon::current_num_threads();
        let (project, item) = project_with_comp(16, 16);
        for (name, frame, memory, threads, frames) in [
            ("one frame on the CPU", bare(Compositor::Cpu, ONE, 0), one, 1, 1),
            ("one on the GPU", bare(Compositor::Gpu, ONE, 0), one, 1, 1),
            ("one on every thread", bare(Compositor::Cpu, ONE, 0), plenty, cores, cores),
            ("one the GPU draws at a time, for every thread to write", Frame { past: 0, ..bare(Compositor::Gpu, ONE, 0) }, plenty, cores, 1),
        ] {
            let export = PooledExporter::beside(&CACHES, recording(2), memory, WITHIN).admit(Some(&frame), 0, &mut |_, _| true).expect("it fits");
            let has_a_pool = export.admitted.as_ref().is_some_and(|admitted| admitted.pool.is_some());
            assert_eq!((threads_of(&export), has_a_pool), (threads, threads != cores), "{name}");
            let is_told = || BesideTheAllocator::in_all() / ONE == frames as u64;
            let mut heard = Vec::new();
            with_job(&project, &item, |job| {
                export.export(job, &mut |_, _| {
                    heard.push(is_told());
                    true
                })
            })
            .expect("it runs");
            assert!(!heard.is_empty() && heard.iter().all(|heard| *heard), "{name}: {heard:?}");
            assert_eq!(BesideTheAllocator::in_all() / ONE, 0, "{name}, once it has ended");
            drop(export);
            settle(&CACHES);
        }
    }

    /// The caches keep what stands still where the layers of every frame in flight have their room in what the exports leave, which on the
    /// GPU is half of it, and in the caches' budget.
    #[test]
    fn the_caches_keep_the_layers_that_have_their_room() {
        let of = |on_the_gpu| Sums { all: 1000, claimed: 200, layers: 300, on_the_gpu, ..Sums::default() };
        let (cpu, gpu) = (of(false), of(true));
        for (name, sums, budget, most) in [
            ("on the CPU", cpu.clone(), 1000, Some(500)),
            ("on the GPU, which has a copy of each", gpu.clone(), 1000, Some(200)),
            ("beside the layers of a preview", Sums { shown: 100, ..gpu.clone() }, 1000, Some(100)),
            ("beside the pictures of another export", Sums { pictures: 50, ..of(false) }, 1000, Some(450)),
            ("in a budget that holds just them", cpu, 300, Some(500)),
            ("in one a byte less", gpu, 299, None),
        ] {
            assert_eq!((0..=1000).rev().find(|more| sums.layers_kept((0, 0), budget, *more)), most, "{name}");
        }
    }

    /// Of 900 bytes each thread takes 100, and on the GPU 100 more are kept there. Past the third that is the caches' part six have their
    /// room, or five on the GPU. From three threads on the caches have the layers of a job on the GPU twice.
    #[test]
    fn an_export_has_other_threads_than_leave_the_caches_their_part_only_where_they_keep_its_layers() {
        let (cpu, gpu, ample) = (Compositor::Cpu, Compositor::Gpu, 2000);
        let pictures = |bytes| Cached { pictures: Cached::of(bytes, 0).layers, ..Cached::default() };
        for (name, on, cached, budget, others, expected) in [
            ("no layers, which leaves one frame more its room", cpu, Cached::of(0, 0), ample, 0, 8),
            ("as many as leave one frame more its room", cpu, Cached::of(100, 0), ample, 0, 7),
            ("a byte more", cpu, Cached::of(101, 0), ample, 0, 6),
            ("the same beside those of another export", cpu, Cached::of(100, 0), ample, 1, 6),
            ("on the GPU, which has a copy of each, and the CPU's cache too", gpu, Cached::of(25, 0), ample, 0, 6),
            ("a byte more there", gpu, Cached::of(26, 0), ample, 0, 5),
            ("the whole part", cpu, Cached::of(300, 0), ample, 0, 6),
            ("a byte more than that", cpu, Cached::of(301, 0), ample, 0, 5),
            ("a byte more than the part on the GPU", gpu, Cached::of(76, 0), ample, 0, 4),
            ("a byte more than three threads leave there, where two draw none on the CPU", gpu, Cached::of(126, 0), ample, 0, 2),
            ("all that one thread leaves", cpu, Cached::of(800, 0), ample, 0, 1),
            ("a byte more than one leaves", cpu, Cached::of(801, 0), ample, 0, 6),
            ("finished ones that lose no place to others that change", cpu, Cached::of(300, 60), ample, 0, 6),
            ("a byte more", cpu, Cached::of(301, 60), ample, 0, 5),
            ("none but those that change", cpu, Cached::of(0, 100), ample, 0, 6),
            ("none but decoded pictures", cpu, pictures(301), ample, 0, 6),
            ("as many as leave one frame more its room", cpu, pictures(100), ample, 0, 7),
            ("a byte more", cpu, pictures(101), ample, 0, 6),
            ("on the GPU, where both compositors draw from the same ones", gpu, pictures(50), ample, 0, 6),
            ("a byte more there", gpu, pictures(51), ample, 0, 5),
            ("more than the caches' budget, which is less than their part", cpu, Cached::of(201, 0), 200, 0, 7),
        ] {
            let (frame, sums) = (Frame { cached, ..bare(on, 100, 0) }, Sums { all: 900, layers: others, ..Sums::default() });
            assert_eq!(frame.drawn_within(900, &Beside { sums, budget }, 8).1, expected, "{name}");
        }
    }

    /// What is weighed is what the export is let in with, and the layers of every export have to have their room.
    #[test]
    fn an_export_is_let_in_on_the_threads_that_keep_its_layers() {
        static CACHES: Accountant = Accountant::new(usize::MAX);
        let let_in = |cores, memory: fn() -> Result<u64, String>, frame: &Frame| {
            build_pool(cores).expect("the threads").install(|| admit(&CACHES, memory, WITHIN, frame)).expect("it fits")
        };
        let still = |need, still| Frame { cached: Cached::of(still * MIB, 0), ..needing(need * MIB) };
        let first = let_in(12, || Ok(1000 * MIB), &still(100, 450));
        assert_eq!(threads_of(&first), 5, "a sixth would leave them no more than 400 MiB");
        let second = let_in(12, || Ok(1000 * MIB), &still(50, 10));
        assert_eq!(threads_of(&second), 6, "of the 500 MiB that the first leaves it has two thirds, and the layers of both find no place in the rest");
        drop((first, second));
        let first = let_in(4, || Ok(1000 * MIB), &still(100, 0));
        assert_eq!(claimed(&first) as u64, 400 * MIB);
        let second = let_in(12, || Ok(1000 * MIB), &still(50, 0));
        assert_eq!(threads_of(&second), 11, "the first takes its 400 MiB once, and one frame more has its room");
        drop((first, second));
        // Of 72 copies of a frame one on the GPU leaves the caches 21, and each thread more with one at a time a copy and a half less. Two
        // threads' layers fit there beside the pictures of the first export, and for those of a third the accountant makes room.
        let first = let_in(
            1,
            || Ok(82 * FULL_HD),
            &Frame { layers: 21 * FULL_HD, cached: Cached { pictures: Cached::of(0, 15 * FULL_HD).layers, ..Cached::default() }, ..needing(10 * FULL_HD) },
        );
        let second = let_in(
            6,
            || Ok(82 * FULL_HD),
            &Frame { cached: Cached::of(0, 2 * FULL_HD), ..full_hd(Some(OnTheGpu { past: 20 * FULL_HD, at_once: AtOnce::UpTo(3) })) },
        );
        assert_eq!(threads_of(&second), 2, "what the first one's layers take where no frame has any of another is among what has the caches held");
        drop(first);
    }

    /// Every frame in flight has its layers in the caches, of whichever export.
    #[test]
    fn the_layers_of_all_frames_in_flight_have_to_have_room_in_the_caches() {
        static CACHES: Accountant = Accountant::new(usize::MAX);
        let cached = Cached { pictures: Cached::of(0, 5).layers, ..Cached::of(0, 7) };
        let frame = Frame { bytes: 100 * MIB, past: 200 * MIB, layers: 9, cached, ..full_hd(None) };
        let Claim { layers, pictures, apart, .. } = Claim::of(&frame, 3, 0);
        assert_eq!((layers, pictures, apart), (21, 15, 27));
        let in_flight = |export: &PooledExporter| {
            let sums = export.admitted.as_ref().unwrap().place.room.sums();
            (sums.layers, sums.pictures, sums.apart)
        };
        let first = admit(&CACHES, || Ok(1000 * MIB), WITHIN, &frame).expect("one frame fits");
        assert_eq!(in_flight(&first), (7, 5, 9));
        let second = admit(&CACHES, || Ok(1300 * MIB), WITHIN, &frame).expect("one fits beside it");
        assert_eq!(in_flight(&first), (14, 10, 18));
        drop(first);
        assert_eq!(in_flight(&second), (7, 5, 9));
    }

    /// The claim of an export on the CPU of a composition with no layer.
    fn plain(bytes: u64) -> Claim {
        Claim { bytes, layers: 0, pictures: 0, apart: 0, on: Compositor::Cpu, gpu_frames: None }
    }

    /// What an export holds for a whole look as it is weighed, whose drop is the end of that.
    pub(crate) fn as_one_is_weighed() -> impl Sized {
        rooms()
    }

    /// What the export `exporter` was let in for has claimed.
    pub(crate) fn claimed(exporter: &PooledExporter) -> usize {
        exporter.admitted.as_ref().expect("it was let in").place.claim.bytes as usize
    }

    /// How long a phone may count freed memory as the app's still, and how long this one does: longer than it takes to ask
    /// the caches once.
    const SHOWS_LATE: Option<Duration> = Some(Duration::from_secs(1));
    const LATE: Duration = Duration::from_millis(600);

    /// The time a phone of these tests has where its memory never comes.
    const SOON: Duration = Duration::from_millis(300);

    /// `body` while an export waits beside `caches` for memory that never comes, until its caller stops it.
    fn while_one_waits(caches: &'static Accountant, body: impl FnOnce()) {
        let goes_on = AtomicBool::new(true);
        std::thread::scope(|together| {
            let first = together
                .spawn(clock::beside(|| export_within(Some(HANGS_AFTER), caches, two_short, (16, 16), &mut |_, _| goes_on.load(Ordering::SeqCst), |_| Ok(()))));
            until("an export waits for its memory", || one_waits(caches));
            body();
            goes_on.store(false, Ordering::SeqCst);
            assert_eq!(clock::end_of(first).expect("the first export ends").map(drop), Err(CANCELLED.to_string()));
        });
    }

    /// The figure of a phone of `items` items that the caches `caches` counts alone take from.
    pub(crate) fn phone(items: usize, caches: &Accountant) -> Result<u64, String> {
        Ok(((items * ITEM) as u64).saturating_sub(held_by(caches)))
    }

    /// The figure of a platform where a 16 by 16 frame lacks two of its four items, whatever the caches let go of.
    fn two_short() -> Result<u64, String> {
        Ok(2 * ITEM as u64)
    }

    /// How an export ends, and a render that ends so.
    const ENDS: [(&str, fn() -> Result<(), String>); 3] =
        [("is done", || Ok(())), ("failed or was cancelled", || Err(CANCELLED.into())), ("panicked", || panic!("the render fails"))];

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
        for (end, export) in ENDS {
            let _ = std::panic::catch_unwind(|| export_beside(&CACHES, || phone(38, &CACHES), (16, 16), export));
            assert_eq!(cache.items(), 30, "the caches made room for the export, which {end}");
            assert_eq!(cache.fill(&CACHES), 36, "the export {end}");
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
        // The frame leaves the caches 34 of their 36 items. The one let in is the last, so that none waits for its memory.
        for (caches, available, in_use, made) in
            [(&CACHES, beside_caches, 35, false), (&UNBOUNDED, beside_unbounded, 0, false), (&CACHES, beside_caches, 34, true)]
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

    /// Whether the caches are asked for room goes by the least the export can run on: one frame, and what lasts beside it.
    /// Where there is less than that with all they hold, they are asked for nothing, and the export gives up what would last.
    #[test]
    fn the_caches_are_not_asked_for_room_that_an_export_and_what_lasts_beside_it_would_not_fit_in() {
        static CACHES: Accountant = Accountant::new(40 * ITEM);
        let cache = Cache::of(1, &CACHES);
        // The device has four items and the caches a fifth. The frame needs four, and two more would last beside it.
        let exporter = PooledExporter::beside(&CACHES, recording(1), || Ok(4 * ITEM as u64), Some(SOON));
        let mut looks = 0;
        let looked = &mut |_, _| {
            looks += 1;
            true
        };
        let export = exporter.admit(Some(&needing(4 * ITEM as u64)), 2 * ITEM as u64, looked).expect("the frame has its room alone");
        assert_eq!(looks, 0, "there was nothing to wait for");
        assert_eq!((claimed(&export), export.may_hold(1)), (4 * ITEM, false), "the frame alone");
        assert_eq!(cache.items(), 1, "the caches keep what they hold");
    }

    /// Another app may free memory while a render holds what the caches are asked for.
    #[test]
    fn a_frame_whose_room_the_caches_cannot_make_begins_on_what_there_is_once_they_were_asked() {
        static CACHES: Accountant = Accountant::new(40 * ITEM);
        static READINGS: AtomicUsize = AtomicUsize::new(0);
        let _cache = Cache::with(36, 36, false, &CACHES);
        let figure = || Ok(if READINGS.fetch_add(1, Ordering::SeqCst) == 0 { 2 } else { 4 } * ITEM as u64);
        let_in(&CACHES, figure, 4, &mut |_, _| true).map(drop).expect("there is memory for the frame now");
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

    /// The caches are asked what they hold before the figure is read and after it, and another thread may have them let go
    /// of some or take some on at any moment of that. Whatever it makes of the sum, no frame is let in that does not fit,
    /// and none refused that does.
    #[test]
    fn what_the_caches_let_go_of_or_take_on_as_the_figure_is_read_lets_no_frame_in_that_does_not_fit() {
        static CACHES: Accountant = Accountant::new(40 * ITEM);
        static CACHE: OnceLock<Arc<Cache>> = OnceLock::new();
        static WHILE_READ: AtomicUsize = AtomicUsize::new(0);
        static AFTER: AtomicUsize = AtomicUsize::new(0);
        fn come_to(items: &AtomicUsize) {
            let items = items.swap(0, Ordering::SeqCst);
            if items > 0 {
                CACHE.get().expect("the test made it").items.store(items, Ordering::SeqCst);
            }
        }
        let cache = CACHE.get_or_init(|| Cache::of(36, &CACHES));
        let figure = || {
            come_to(&WHILE_READ);
            let shown = phone(40, &CACHES);
            come_to(&AFTER);
            shown
        };
        for (before, while_read, after, items, fits) in [
            (36, 28, 28, 45, false),
            (36, 28, 36, 45, false),
            (36, 28, 28, 16, true),
            (36, 36, 28, 35, true),
            (28, 28, 36, 16, true),
            (28, 28, 36, 35, true),
            (28, 36, 36, 35, true),
            (28, 36, 28, 35, true),
            (36, 28, 36, 16, true),
            (36, 20, 36, 16, true),
        ] {
            cache.items.store(before, Ordering::SeqCst);
            // A frame that waits for the memory of the case before is weighed twice, whatever the first look made of it.
            settle(&CACHES);
            WHILE_READ.store(while_read, Ordering::SeqCst);
            AFTER.store(after, Ordering::SeqCst);
            let export = let_in(&CACHES, figure, items, &mut |_, _| true);
            let what = format!("a frame of {items} items beside caches of {before}, {while_read}, {after}");
            assert_eq!(export.is_ok(), fits, "{what}: {:?}", export.as_ref().err());
            assert!(!fits || cache.items() + items as usize <= 40, "{what}, which keep {}", cache.items());
        }
    }

    /// The threads an admitted export renders its frames on.
    fn threads_of(admitted: &PooledExporter) -> usize {
        admitted.admitted.as_ref().and_then(|admitted| admitted.pool.as_ref()).map_or_else(rayon::current_num_threads, |pool| pool.current_num_threads())
    }

    /// What an admitted export does at each report of its frames.
    fn looks(admitted: &PooledExporter) {
        admitted.look_again(&admitted.admitted.as_ref().expect("it was let in").place.room);
    }

    /// Between two frames an export holds a part of what each takes, on each of its threads, and the platform reports
    /// the rest as available: another counts on none of it, and the caches make up for none of it.
    #[test]
    fn an_export_runs_beside_others_on_what_they_may_not_take_and_waits_where_that_is_too_little() {
        static CACHES: Accountant = Accountant::new(40 * ITEM);
        let cache = Cache::of(36, &CACHES);
        // Fifteen items are available, whatever has been let in: no export has taken any of its memory yet.
        let figure = || Ok(15 * ITEM as u64);
        let runs = |items| {
            let mut unasked = |_, _| panic!("there is memory beside the others: there is nothing to wait for");
            let_in(&CACHES, figure, items, &mut unasked).expect("there is memory beside the others")
        };
        let waits = |items| {
            let mut looks = 0;
            let mut hook = |_, _| {
                looks += 1;
                looks < 4
            };
            let_in(&CACHES, figure, items, &mut hook).map(drop) == Err(CANCELLED.to_string())
        };
        let first = runs(6);
        assert_eq!(threads_of(&first), 2, "a frame of six items on each of two threads: the export may take 12 of the 15");
        assert!(waits(4), "the first export leaves three");
        assert!(waits(16), "what the frame lacks is the first export's to give, and not the caches'");
        let second = runs(1);
        assert_eq!(threads_of(&second), 3, "as many frames of one item as the first export leaves");
        assert!(waits(1), "the two may take all 15");
        drop(first);
        assert_eq!(threads_of(&runs(4)), 3, "the first export has ended, and leaves its 12");
        drop(second);
        assert_eq!(cache.items(), 36, "nothing is asked of the caches for an export beside another");
    }

    /// An export lets the caches take on what there is past all it may take, and no more: it holds little of that as it
    /// begins, and all of it at once later. What they held as it was let in they keep, and where there is memory for it
    /// and their whole budget, they have that.
    #[test]
    fn the_caches_take_nothing_of_what_an_export_may_take_though_they_were_asked_for_none() {
        static CACHES: Accountant = Accountant::new(40 * ITEM);
        static PHONE: AtomicUsize = AtomicUsize::new(0);
        let figure = || phone(PHONE.load(Ordering::SeqCst), &CACHES);
        let cache = Cache::of(0, &CACHES);
        for (items, held, need, most) in [(40, 0, 25, 15), (40, 10, 16, 24), (40, 36, 4, 36), (40, 24, 16, 24), (100, 36, 51, 40), (90, 0, 51, 39)] {
            PHONE.store(items, Ordering::SeqCst);
            cache.items.store(held, Ordering::SeqCst);
            let export = let_in(&CACHES, figure, need, &mut |_, _| panic!("there is memory for it")).expect("there is memory for it");
            let what = format!("beside a frame of {need} items on a phone of {items}, where they held {held}");
            assert_eq!(threads_of(&export), 1, "{what}");
            CACHES.balance();
            assert_eq!(cache.items(), held, "the caches let go of some {what}");
            assert_eq!(cache.most(&CACHES), most, "{what}");
            drop(export);
            assert_eq!(cache.most(&CACHES), 40, "they have their budget again");
        }
    }

    /// Where the memory holds more frames in flight than one, those whose layers find no room in the caches leave them their part of it.
    #[test]
    fn an_export_takes_no_second_thread_out_of_the_caches_part() {
        static CACHES: Accountant = Accountant::new(40 * ITEM);
        static PHONE: AtomicUsize = AtomicUsize::new(0);
        let figure = || phone(PHONE.load(Ordering::SeqCst), &CACHES);
        let cores = rayon::current_num_threads();
        let shows = |items: usize| bare(Compositor::Cpu, (items * ITEM) as u64, 40 * ITEM as u64);
        let runs = |items| admit(&CACHES, figure, Some(SOON), &shows(items)).expect("there is memory for it");
        let cache = Cache::of(0, &CACHES);
        // Beside caches that are full already, what is available may be less than the rest of it.
        // A third of 164 items is more than the caches' whole budget.
        for (items, held, need, threads) in
            [(90, 0, 10, 6), (90, 30, 10, 6), (90, 40, 10, 5), (28, 0, 10, 1), (30, 0, 10, 2), (14, 0, 10, 1), (164, 0, 62, 2), (163, 0, 62, 1)]
        {
            PHONE.store(items, Ordering::SeqCst);
            cache.items.store(held, Ordering::SeqCst);
            let export = runs(need);
            let threads = threads.min(cores);
            let what = format!("frames of {need} items on a phone of {items}, where the caches held {held}");
            assert_eq!(threads_of(&export), threads, "{what}");
            assert_eq!(cache.most(&CACHES), (items - need * threads).min(40), "{what}");
        }
        PHONE.store(90, Ordering::SeqCst);
        cache.items.store(0, Ordering::SeqCst);
        let (_first, second) = (runs(31), runs(10));
        assert_eq!(threads_of(&second), 3.min(cores), "their part is of the 59 items the first export leaves, and not of all 90");
    }

    /// Of a composition whose frame needs ten items on the CPU a preview takes twenty on the GPU.
    #[test]
    fn an_export_takes_no_second_thread_out_of_the_room_of_a_preview_another_engine_may_begin() {
        static CACHES: Accountant = Accountant::new(40 * ITEM);
        static PHONE: AtomicUsize = AtomicUsize::new(0);
        let runs = |items| {
            PHONE.store(items, Ordering::SeqCst);
            let figure = || phone(PHONE.load(Ordering::SeqCst), &CACHES);
            threads_of(&let_in(&CACHES, figure, 10, &mut |_, _| panic!("there is memory for it")).expect("there is memory for it"))
        };
        let all = [90, 60, 30, 10].map(runs);
        let cores = rayon::current_num_threads();
        assert_eq!(all, [8, 5, 2, 1].map(|threads: usize| threads.min(cores)), "with no other engine");

        let previews = previews::tests::on(&CACHES, || phone(PHONE.load(Ordering::SeqCst), &CACHES));
        assert_eq!([90, 60, 30, 10].map(runs), all, "the other engine has no GPU");
        previews.begin(|| {});
        let beside = [4, 2, 1, 1].map(|threads: usize| threads.min(cores));
        assert_eq!([90, 60, 30, 10].map(runs), beside, "of what a preview leaves, less the caches' part");
        let exports = previews.rest();
        assert_eq!([90, 60, 30, 10].map(runs), all, "the other engine exports too");
        drop(exports);
        assert_eq!([90, 60, 30, 10].map(runs), beside, "its export has ended");
        previews.end();
        assert_eq!([90, 60, 30, 10].map(runs), all, "its GPU is gone");
    }

    /// The caches have the memory of either again once the figure shows it, and not as the export ends: until then a render
    /// may take all the claim of the one that is left, and the phone still counts what the other held as the app's.
    #[test]
    fn beside_two_exports_the_caches_keep_what_both_leave_whichever_ends_first() {
        static CACHES: Accountant = Accountant::new(40 * ITEM);
        // What the phone of 43 items counts as the exports', whether they hold it or have left it.
        static TAKEN: AtomicUsize = AtomicUsize::new(0);
        let figure = || phone(43 - TAKEN.load(Ordering::SeqCst), &CACHES);
        let cache = Cache::of(6, &CACHES);
        for (first_ends_first, left) in [(true, 8), (false, 19)] {
            cache.items.store(6, Ordering::SeqCst);
            TAKEN.store(0, Ordering::SeqCst);
            settle(&CACHES);
            let runs = |items| let_in(&CACHES, figure, items, &mut |_, _| panic!("there is memory for both")).expect("there is memory for both");
            let first = runs(19);
            assert_eq!(cache.most(&CACHES), 24, "beside the first");
            cache.items.store(6, Ordering::SeqCst);
            TAKEN.store(3, Ordering::SeqCst);
            let second = runs(8);
            // Which of its memory the first has is not known, so the three it has are left out as well.
            assert_eq!((threads_of(&second), cache.most(&CACHES)), (1, 13), "beside both");
            let (ends, stays) = if first_ends_first { (first, second) } else { (second, first) };
            TAKEN.store(27, Ordering::SeqCst);
            drop(ends);
            assert_eq!(cache.most(&CACHES), 13, "one has ended");
            for (taken, most) in [(27, 13), (10, 33 - left), (0, 43 - left)] {
                if taken == 0 {
                    // An export whose frames take long reports none until long after the memory has shown.
                    sleep(SOON);
                }
                TAKEN.store(taken, Ordering::SeqCst);
                cache.items.store(6, Ordering::SeqCst);
                looks(&stays);
                assert_eq!(cache.most(&CACHES), most.max(13), "one of {left} is left, and {taken} are counted as theirs");
            }
            drop(stays);
            assert_eq!((cache.most(&CACHES), CACHES.holdings().len()), (40, 1), "both have ended");
        }
    }

    /// An export begun right after another is let in while the phone still counts that one's memory as the app's. The caches
    /// have that memory once it shows, and lose none of it to what the export takes.
    #[test]
    fn the_caches_have_the_memory_that_shows_while_an_export_runs() {
        static CACHES: Accountant = Accountant::new(40 * ITEM);
        static PHONE: Late = Late::of(40, LATE);
        let _time = clock::of_its_own();
        let figure = || PHONE.figure(held_by(&CACHES));
        let cache = Cache::of(0, &CACHES);
        let before = let_in(&CACHES, figure, 34, &mut |_, _| true).expect("there is memory for it");
        PHONE.taken(34, 0);
        drop(before);
        PHONE.taken(0, 0);
        let mut hook = |_, _| true;
        export_within(SHOWS_LATE, &CACHES, figure, (16, 16), &mut hook, move |progress| {
            let mut keep = |what: &str, most| {
                progress(0, 3);
                assert_eq!(cache.most(&CACHES), most, "{what}");
                cache.items.store(10, Ordering::SeqCst);
            };
            keep("six items are available, and four of them the export's", 2);
            sleep(LATE);
            keep("the memory of the one before has shown", 36);
            PHONE.taken(4, held_by(&CACHES));
            keep("the export has taken its four", 36);
            Ok(())
        })
        .expect("there is memory for it");
    }

    /// What an export holds itself never shows while it runs. That there is less than was known, however long after, is so no
    /// sign that something else has taken the rest: one that holds much would leave the caches too little beside the next.
    #[test]
    fn the_caches_have_what_an_export_held_beside_the_next() {
        static CACHES: Accountant = Accountant::new(40 * ITEM);
        // What the phone of fifty items counts as the exports', whether they hold it or have left it.
        static TAKEN: AtomicUsize = AtomicUsize::new(0);
        let _time = clock::of_its_own();
        let figure = || phone(50 - TAKEN.load(Ordering::SeqCst), &CACHES);
        let cache = Cache::of(0, &CACHES);
        let mut before = None;
        for (left, holds, most) in [(0, 5, 32), (5, 10, 27), (10, 1, 31)] {
            TAKEN.store(left, Ordering::SeqCst);
            drop(before.take());
            cache.items.store(0, Ordering::SeqCst);
            let export = let_in(&CACHES, figure, 18, &mut |_, _| true).expect("there is memory for it");
            sleep(SOON);
            TAKEN.store(holds, Ordering::SeqCst);
            looks(&export);
            assert_eq!(cache.most(&CACHES), most, "it holds {holds}, after one that left {left}");
            before = Some(export);
        }
    }

    /// More may be there as an export is let in than there was for the one beside it, and the caches have that beside the one
    /// that is left as well.
    #[test]
    fn the_caches_have_the_more_a_second_export_found_once_it_has_ended() {
        static CACHES: Accountant = Accountant::new(40 * ITEM);
        // What the phone of fifty items counts as something else's.
        static USED: AtomicUsize = AtomicUsize::new(20);
        let cache = Cache::of(0, &CACHES);
        let runs = || let_in(&CACHES, || phone(50 - USED.load(Ordering::SeqCst), &CACHES), 18, &mut |_, _| true).expect("there is memory for it");
        let first = runs();
        assert_eq!(cache.most(&CACHES), 12, "beside the first, on thirty");
        cache.items.store(0, Ordering::SeqCst);
        USED.store(0, Ordering::SeqCst);
        let second = runs();
        assert_eq!(cache.most(&CACHES), 14, "beside both, on fifty");
        drop(second);
        looks(&first);
        assert_eq!(cache.most(&CACHES), 32, "beside the first again");
    }

    /// An export may take its memory and end just after another has read the figure, as that one is let in, at once or after it
    /// waited in its place, or looks again. The reading then still has that memory as available, and the caches would have it
    /// beside those that are left, one of which may have been let in since on as much as the one that ended.
    #[test]
    fn a_reading_from_before_another_export_ended_leaves_the_caches_no_more() {
        static CACHES: Accountant = Accountant::new(40 * ITEM);
        // What the phone of fifty items counts as the exports', whether they hold it or have left it, or as something else's.
        static TAKEN: AtomicUsize = AtomicUsize::new(0);
        // What happens once the figure has been read twice, as each look reads it.
        static THEN: Mutex<Option<Box<dyn FnOnce() + Send>>> = Mutex::new(None);
        static READINGS: AtomicUsize = AtomicUsize::new(usize::MAX);
        fn figure() -> Result<u64, String> {
            let shown = phone(50 - TAKEN.load(Ordering::SeqCst), &CACHES);
            if READINGS.fetch_sub(1, Ordering::SeqCst) == 1 {
                let then = THEN.lock().unwrap().take();
                then.expect("something happens")();
            }
            shown
        }
        fn runs(items: u32) -> PooledExporter {
            let_in(&CACHES, figure, items, &mut |_, _| true).expect("there is memory for it")
        }
        fn after_a_look(then: impl FnOnce() + Send + 'static) {
            *THEN.lock().unwrap() = Some(Box::new(then));
            READINGS.store(2, Ordering::SeqCst);
        }
        // An export takes its eighteen and ends, and the phone counts them for a while yet.
        fn ends(export: PooledExporter) {
            TAKEN.store(18, Ordering::SeqCst);
            drop(export);
        }
        static NEXT: Mutex<Option<PooledExporter>> = Mutex::new(None);
        let cache = Cache::of(0, &CACHES);
        for (when, most, counted, shown) in [
            ("another is let in", 20, 20, 38),
            ("another that waited is let in", 20, 20, 38),
            ("another looks", 15, 20, 38),
            ("another looks, and one like it begins", 15, 15, 20),
        ] {
            TAKEN.store(0, Ordering::SeqCst);
            cache.items.store(0, Ordering::SeqCst);
            settle(&CACHES);
            let stays = if when == "another is let in" {
                // More is there by then than there was for the one that ends.
                TAKEN.store(10, Ordering::SeqCst);
                let first = runs(18);
                TAKEN.store(0, Ordering::SeqCst);
                after_a_look(|| ends(first));
                runs(12)
            } else if when == "another that waited is let in" {
                // The caches are asked for its room, and then something else lets go of thirty and the one that ends begins.
                TAKEN.store(30, Ordering::SeqCst);
                cache.items.store(20, Ordering::SeqCst);
                let mut begun = false;
                let mut hook = |_, _| {
                    if !std::mem::replace(&mut begun, true) {
                        TAKEN.store(0, Ordering::SeqCst);
                        let first = runs(18);
                        after_a_look(|| ends(first));
                    }
                    true
                };
                let_in(&CACHES, figure, 12, &mut hook).expect("there is memory for it")
            } else {
                let first = runs(18);
                // The one that ends holds five by then, and lets go of them before it takes all it may.
                TAKEN.store(5, Ordering::SeqCst);
                let stays = runs(12);
                TAKEN.store(0, Ordering::SeqCst);
                let another = when != "another looks";
                after_a_look(move || {
                    ends(first);
                    if another {
                        // All but five of the eighteen have shown.
                        TAKEN.store(5, Ordering::SeqCst);
                        *NEXT.lock().unwrap() = Some(runs(18));
                    }
                });
                looks(&stays);
                stays
            };
            assert_eq!(cache.most(&CACHES), most, "it ended as {when}");
            looks(&stays);
            assert_eq!(cache.most(&CACHES), counted, "what it left is still counted, as {when}");
            TAKEN.store(0, Ordering::SeqCst);
            looks(&stays);
            assert_eq!(cache.most(&CACHES), shown, "what it left has shown, as {when}");
            drop(NEXT.lock().unwrap().take());
        }
    }

    /// Some other part of the app may let go of memory for a moment, and take it again: an export may run for minutes, and
    /// the caches would have the most that ever showed. Whenever that is, as the export begins or later, and whether or not
    /// an export has ended whose memory may show, they have no more than there was.
    #[test]
    fn the_caches_have_nothing_of_what_something_else_lets_go_of_for_a_moment() {
        static CACHES: Accountant = Accountant::new(40 * ITEM);
        // What a phone of fifty items counts as neither the caches' nor available: ten of them something else's.
        static USED: AtomicUsize = AtomicUsize::new(10);
        let _time = clock::of_its_own();
        let figure = || phone(50 - USED.load(Ordering::SeqCst), &CACHES);
        let cache = Cache::of(0, &CACHES);
        let keep = |export: &PooledExporter, steps: &[(usize, usize, &str)]| {
            for (used, most, what) in steps {
                USED.store(*used, Ordering::SeqCst);
                cache.items.store(0, Ordering::SeqCst);
                looks(export);
                assert_eq!(cache.most(&CACHES), *most, "{what}");
            }
        };
        let runs = |items| let_in(&CACHES, figure, items, &mut |_, _| true).expect("there is memory for it");
        let alone = runs(25);
        keep(&alone, &[(10, 15, "alone"), (0, 15, "something else lets go of its ten as the export begins"), (10, 15, "and has them again")]);
        USED.store(10 + 20, Ordering::SeqCst);
        drop(alone);
        cache.items.store(0, Ordering::SeqCst);
        let next = runs(8);
        keep(
            &next,
            &[
                (10 + 20, 12, "the one before has left twenty"),
                (20, 22, "ten of them show, or something else's"),
                (0, 32, "all of them show, and something else's"),
                (10, 32, "something else has its ten again"),
            ],
        );
        sleep(SOON);
        keep(&next, &[(0, 32, "something else lets go of them long after")]);
        drop(next);
        // Once the memory of the last has had its time to show, what there is then is all there is.
        sleep(SOON);
        USED.store(20, Ordering::SeqCst);
        cache.items.store(0, Ordering::SeqCst);
        keep(&runs(12), &[(20, 18, "something else has taken ten more"), (10, 18, "and lets go of them")]);
    }

    /// Nor have they more for what they take on themselves, where the figure does not follow that.
    #[test]
    fn the_caches_have_no_more_as_they_fill_where_the_figure_shows_none_of_it() {
        static CACHES: Accountant = Accountant::new(40 * ITEM);
        let cache = Cache::of(0, &CACHES);
        export_within(
            None,
            &CACHES,
            || Ok(30 * ITEM as u64),
            (16, 64),
            &mut |_, _| true,
            move |progress| {
                for done in 0..3 {
                    progress(done, 3);
                    assert_eq!(cache.most(&CACHES), 14, "once {done} frames are done");
                }
                Ok(())
            },
        )
        .expect("there is memory for it");
    }

    /// The accountant may ask at any moment what the exports leave the caches, also as one more is let in, which here takes
    /// just what there is more for it.
    #[test]
    fn as_an_export_is_let_in_beside_others_the_caches_are_never_left_less() {
        static CACHES: Accountant = Accountant::new(usize::MAX);
        let there = |bytes| There { all: bytes, beside: bytes };
        let exporter = PooledExporter::beside(&CACHES, recording(1), two_short, Some(SOON));
        let first = exporter.place(&mut rooms(), None, plain(4), there(10), 0, 0);
        let goes_on = AtomicBool::new(true);
        std::thread::scope(|together| {
            let least = together.spawn(|| {
                let mut least = first.room.left();
                while goes_on.load(Ordering::SeqCst) {
                    least = least.min(first.room.left());
                }
                least
            });
            let others: Vec<_> = (1..10_000).map(|others| exporter.place(&mut rooms(), None, plain(4), there(10 + 4 * others), 4 * others, 0)).collect();
            goes_on.store(false, Ordering::SeqCst);
            assert_eq!((least.join().unwrap(), first.room.left()), (6, 6), "beside {} exports", others.len());
        });
    }

    /// Nor does it count on what the caches have let go of for one that waits for it, and they take back nothing of what
    /// either was let in on.
    #[test]
    fn an_export_beside_one_that_waits_for_its_memory_runs_only_where_there_is_memory_for_both() {
        static CACHES: Accountant = Accountant::new(40 * ITEM);
        static ITEMS: AtomicUsize = AtomicUsize::new(7);
        let _time = clock::of_its_own();
        let figure = || Ok((ITEMS.load(Ordering::SeqCst) * ITEM) as u64);
        let cache = Cache::of(36, &CACHES);
        let (mut looks, mut second) = (0, None);
        let mut hook = |_, _| {
            looks += 1;
            if looks == 3 {
                assert!(one_waits(&CACHES), "the caches have made the first export its room");
                for (items, runs) in [(19, false), (20, true)] {
                    ITEMS.store(items, Ordering::SeqCst);
                    second = let_in(&CACHES, figure, 4, &mut |_, _| false).ok();
                    assert_eq!(second.is_some(), runs, "a frame of four items beside one of 16, where {items} are available");
                }
                ITEMS.store(22, Ordering::SeqCst);
            }
            true
        };
        let _first = let_in(&CACHES, figure, 16, &mut hook).expect("there is memory for both");
        let kept = cache.items();
        assert_eq!(cache.most(&CACHES), kept + 2, "the two may take 20 of the 22 items available beside the {kept} kept");
    }

    /// One let in beside an export that waits in its room may take its memory at its next frame, whatever another app has
    /// taken since: the one that waits counts on none of it and asks the caches for none. It is weighed again as the
    /// other ends, and what it lacks then the caches are asked for as at first.
    #[test]
    fn an_export_waits_in_its_room_for_the_memory_of_one_let_in_beside_it_too() {
        static CACHES: Accountant = Accountant::new(40 * ITEM);
        static ITEMS: AtomicUsize = AtomicUsize::new(7);
        // What the caches keep as the second export ends: what they let go of after that is available.
        static KEPT: AtomicUsize = AtomicUsize::new(0);
        let _time = clock::of_its_own();
        let figure = || Ok((ITEMS.load(Ordering::SeqCst) * ITEM) as u64 + ((KEPT.load(Ordering::SeqCst) * ITEM) as u64).saturating_sub(held_by(&CACHES)));
        let cache = Cache::of(36, &CACHES);
        let (mut looks, mut second, mut kept) = (0, None, 0);
        let mut hook = |_, _| {
            looks += 1;
            if looks == 3 {
                ITEMS.store(20, Ordering::SeqCst);
                let begun = let_in(&CACHES, figure, 4, &mut |_, _| false).expect("there is memory for both");
                ITEMS.store(18, Ordering::SeqCst);
                (second, kept) = (Some((begun, Instant::now())), cache.items());
            }
            if looks == 5 {
                assert!(one_waits(&CACHES), "the first export has its room while its memory may still come");
                // Four too few for its frame alone.
                ITEMS.store(12, Ordering::SeqCst);
            }
            // Longer than the first has for its memory to show.
            if second.as_ref().is_some_and(|(_, begun)| begun.elapsed() > 2 * SOON) {
                assert_eq!(cache.items(), kept, "the caches were asked for what the second export may take");
                KEPT.store(kept, Ordering::SeqCst);
                // It lacks more than the nine it was given its room for.
                ITEMS.store(5, Ordering::SeqCst);
                second = None;
            }
            looks < 200
        };
        let first = let_in(&CACHES, figure, 16, &mut hook).map(drop);
        assert_eq!((first, second.is_some()), (Ok(()), false), "a frame of 16 items beside one of four on 18, then alone on five and the caches'");
        assert_eq!(cache.items(), 8, "the caches were asked for what the frame lacked, and not for all they held");
    }

    /// The caches may fill again up to what an export's room leaves them, and its frame has its memory still, whatever
    /// became of the memory while the room was made.
    #[test]
    fn the_caches_take_back_nothing_of_what_a_frame_was_let_in_on() {
        static CACHES: Accountant = Accountant::new(40 * ITEM);
        static CACHE: OnceLock<Arc<Cache>> = OnceLock::new();
        // For each reading of the figure to come, the last first: the phone's items, and what the caches let go of just
        // before it and take on just after it.
        static READINGS: Mutex<Vec<(usize, usize, usize)>> = Mutex::new(Vec::new());
        let cache = CACHE.get_or_init(|| Cache::of(36, &CACHES));
        let figure = || {
            let (all, less, more) = READINGS.lock().unwrap().pop().expect("the frame is weighed once and let in at the next look");
            let items = &CACHE.get().unwrap().items;
            items.fetch_sub(less, Ordering::SeqCst);
            let figure = phone(all, &CACHES);
            items.fetch_add(more, Ordering::SeqCst);
            figure
        };
        for (what, weighed, let_in_on, and_on) in [
            ("another app takes two items", (40, 0, 0), (38, 0, 0), (38, 0, 0)),
            ("the caches let go of two items as the frame is weighed, and have them again", (40, 2, 2), (40, 0, 0), (40, 0, 0)),
            ("another app takes two items, and the caches let go of two as the frame is let in", (40, 0, 0), (38, 2, 0), (38, 0, 0)),
            ("another app takes two items, and the caches take on two as the frame is let in", (40, 0, 0), (38, 0, 2), (38, 0, 0)),
            ("the caches let go of two items as the frame is let in, and have them again", (40, 0, 0), (40, 2, 2), (40, 0, 0)),
            ("the caches do so at the second of the figures it is let in on", (40, 0, 0), (40, 0, 0), (40, 2, 2)),
            ("the caches let go of two items before each of those figures", (40, 0, 0), (40, 2, 0), (40, 2, 0)),
        ] {
            *READINGS.lock().unwrap() = vec![and_on, let_in_on, (40, 0, 0), weighed];
            cache.items.store(36, Ordering::SeqCst);
            let export = let_in(&CACHES, figure, 16, &mut |_, _| true).expect(what);
            // The same moves as a frame looks again leave them no more.
            *READINGS.lock().unwrap() = vec![and_on, let_in_on];
            cache.items.store(10, Ordering::SeqCst);
            looks(&export);
            assert_eq!(cache.most(&CACHES), let_in_on.0 - 16, "{what}: 16 of the phone's {} items are the frame's", let_in_on.0);
        }
    }

    /// What it lacked beside the other is not held against it: it is weighed again as the other ends, however that ends.
    #[test]
    fn an_export_that_waited_for_another_runs_once_that_one_has_ended() {
        static CACHES: Accountant = Accountant::new(40 * ITEM);
        static UNDER_WAY: AtomicBool = AtomicBool::new(false);
        static MAY_END: AtomicBool = AtomicBool::new(false);
        let _time = clock::of_its_own();
        // Either frame needs four of the six items.
        let figure = || Ok(6 * ITEM as u64);
        for (end, export) in ENDS {
            MAY_END.store(false, Ordering::SeqCst);
            std::thread::scope(|together| {
                let first = together.spawn(clock::beside(move || {
                    export_beside(&CACHES, figure, (16, 16), move || {
                        UNDER_WAY.store(true, Ordering::SeqCst);
                        until("the first export may end", || MAY_END.load(Ordering::SeqCst));
                        UNDER_WAY.store(false, Ordering::SeqCst);
                        export()
                    })
                }));
                until("the first export begins", || UNDER_WAY.load(Ordering::SeqCst));
                let mut looks = 0;
                let mut hook = |done, total| {
                    looks += 1;
                    assert_eq!((done, total), (0, 0));
                    MAY_END.fetch_or(looks == 3, Ordering::SeqCst);
                    looks < 200
                };
                let second = export_within(WITHIN, &CACHES, figure, (16, 16), &mut hook, |_| {
                    assert!(!UNDER_WAY.load(Ordering::SeqCst), "it began beside the first");
                    Ok(())
                });
                MAY_END.store(true, Ordering::SeqCst);
                let _ = clock::end_of(first);
                assert!(second.is_ok(), "the first export {end}: {second:?} after {looks} looks");
                assert!(looks >= 3, "it waited for the first");
            });
        }
    }

    /// A phone of `items` items that counts as the app's, for `late` after, the most it has held, as an iPhone does.
    struct Late {
        items: u64,
        late: Duration,
        /// What an export under way takes.
        taken: AtomicU64,
        held: Mutex<Vec<(Instant, u64)>>,
    }

    impl Late {
        const fn of(items: u64, late: Duration) -> Self {
            Self { items: items * ITEM as u64, late, taken: AtomicU64::new(0), held: Mutex::new(Vec::new()) }
        }

        /// Its figure while the caches hold `cached`.
        fn figure(&self, cached: u64) -> Result<u64, String> {
            let mut held = self.held.lock().unwrap();
            held.retain(|(at, _)| at.elapsed() < self.late);
            held.push((Instant::now(), cached + self.taken.load(Ordering::SeqCst)));
            Ok(self.items.saturating_sub(held.iter().map(|(_, held)| *held).max().unwrap_or_default()))
        }

        /// An export takes `items` more items while the caches hold `cached`, or has ended and takes none.
        fn taken(&self, items: u64, cached: u64) {
            let _ = self.figure(cached);
            self.taken.store(items * ITEM as u64, Ordering::SeqCst);
        }
    }

    /// Runs an export of a frame of four items beside `caches`, on `figure`, which is what `phone`, of six items, shows,
    /// where another that takes four ends as the first is at its look `at`, or just before it begins where that is none.
    /// The caches have nothing to give for it, and then nothing they can.
    fn runs_after_another(caches: &'static Accountant, phone: &Late, figure: fn() -> Result<u64, String>, at: usize) {
        for in_use in [0, 36] {
            let _cache = Cache::with(in_use, in_use, false, caches);
            let mut first = Some(let_in(caches, || Ok(6 * ITEM as u64), 4, &mut |_, _| true).expect("there is memory for one"));
            phone.taken(4, 0);
            let mut looks = 0;
            let mut ends_at = |look| {
                if look == at {
                    first = None;
                    phone.taken(0, 0);
                }
                true
            };
            ends_at(looks);
            let mut hook = |_, _| {
                looks += 1;
                ends_at(looks)
            };
            let second = export_within(WITHIN, caches, figure, (16, 16), &mut hook, move |_| figure().map(|shown| assert_eq!(shown, 6 * ITEM as u64)));
            second.unwrap_or_else(|why| panic!("beside caches of {in_use} items in use: {why}"));
        }
    }

    #[test]
    fn an_export_that_waited_for_another_waits_for_that_ones_memory_to_show_too() {
        static CACHES: Accountant = Accountant::new(40 * ITEM);
        static PHONE: Late = Late::of(6, Duration::from_millis(150));
        let _time = clock::of_its_own();
        runs_after_another(&CACHES, &PHONE, || PHONE.figure(0), 3);
    }

    #[test]
    fn an_export_begun_right_after_another_waits_for_that_ones_memory_to_show() {
        static CACHES: Accountant = Accountant::new(40 * ITEM);
        static PHONE: Late = Late::of(6, Duration::from_millis(150));
        let _time = clock::of_its_own();
        runs_after_another(&CACHES, &PHONE, || PHONE.figure(0), 0);
    }

    /// The caches let go of memory for an export that never began, and that is as long in coming: one stopped in its room,
    /// or as they were asked for it, or refused since a render held the rest of it.
    #[test]
    fn an_export_begun_after_one_that_never_began_waits_for_what_the_caches_let_go_of() {
        static CACHES: Accountant = Accountant::new(40 * ITEM);
        static PHONE: Late = Late::of(38, LATE);
        let _time = clock::of_its_own();
        let figure = || PHONE.figure(held_by(&CACHES));
        for (in_use, stopped_at, why, kept) in [(0, 3, CANCELLED, 4), (10, 2, CANCELLED, 10), (10, usize::MAX, " bytes available", 10)] {
            // Nothing of the case before is on its way.
            PHONE.held.lock().unwrap().clear();
            settle(&CACHES);
            let cache = Cache::with(36, in_use, false, &CACHES);
            let mut looks = 0;
            let mut hook = |_, _| {
                looks += 1;
                looks < stopped_at
            };
            let first = export_within(SHOWS_LATE, &CACHES, figure, (16, 120), &mut hook, |_| Ok(())).map(drop).expect_err("it never begins");
            assert!(first.ends_with(why), "{first}");
            assert_eq!(cache.items(), kept, "what the caches kept, where a render used {in_use} items");
            let second = export_within(SHOWS_LATE, &CACHES, figure, (16, 108), &mut |_, _| true, |_| Ok(()));
            assert!(second.is_ok(), "a frame of 27 items after one of 30 that ended with {first}: {second:?}");
        }
    }

    /// They are asked while the memory of an export before is still coming, and let go of a part of the room, which with
    /// that is enough. Their part comes later than the time that began with that export's end, and is not theirs to have
    /// again, though a preview would fill them all the while.
    #[test]
    fn an_export_waits_for_a_part_of_its_room_as_for_the_whole() {
        static CACHES: Accountant = Accountant::new(40 * ITEM);
        static PHONE: Late = Late::of(40, LATE);
        let _time = clock::of_its_own();
        let figure = || PHONE.figure(held_by(&CACHES));
        // A render uses four items, of which the frame's room leaves one.
        let cache = Cache::with(20, 4, false, &CACHES);
        let before = let_in(&CACHES, || Ok(4 * ITEM as u64), 4, &mut |_, _| true).expect("there is memory for it");
        PHONE.taken(4, held_by(&CACHES));
        drop(before);
        PHONE.taken(0, held_by(&CACHES));
        sleep(LATE - Duration::from_millis(100));
        let (mut looks, preview) = (0, cache.clone());
        let mut hook = |_, _| {
            looks += 1;
            preview.fill(&CACHES);
            true
        };
        let ended = export_within(SHOWS_LATE, &CACHES, figure, (16, 140), &mut hook, move |_| {
            assert_eq!((cache.items(), cache.most(&CACHES)), (4, 5), "what the render uses, and what 36 items hold past the frame");
            Ok(())
        });
        assert!(ended.is_ok(), "a frame of 35 items, where 36 come in the end: {ended:?}");
        assert!(looks > LOOKS.len(), "the caches cannot make the whole room, so the frame waits for a part");
    }

    /// The caches may take memory on or let go of some at any step of a look. A phone refuses no frame that fits for that:
    /// what goes again as they are asked is on its way, and so is what went by itself. A Mac's figure never rises, so the
    /// room they make is all that lets a frame in: it is no larger for what they took on.
    #[test]
    fn an_export_is_weighed_by_what_there_is_though_the_caches_move_meanwhile() {
        static CACHES: Accountant = Accountant::new(40 * ITEM);
        static PHONE: Late = Late::of(40, LATE);
        static MAC: Late = Late::of(40, Duration::MAX);
        static AT_ONCE: Late = Late::of(40, Duration::ZERO);
        static DEVICE: Mutex<&Late> = Mutex::new(&PHONE);
        static CACHE: OnceLock<Arc<Cache>> = OnceLock::new();
        // The steps are the beginning and the end of each reading, and the second count comes between the second and third.
        const FIRST_READ: usize = 1;
        const COUNTED: usize = 2;
        const SECOND_READ: usize = 3;
        const NEXT_LOOK: usize = 4;
        static STEP: AtomicUsize = AtomicUsize::new(0);
        // At which step they come to how many items, and how many of those a render uses.
        static MOVES: Mutex<&[(usize, usize, usize)]> = Mutex::new(&[]);
        let cache = CACHE.get_or_init(|| Cache::of(28, &CACHES));
        let figure = || {
            let step = || {
                let at = STEP.fetch_add(1, Ordering::SeqCst);
                if let Some((_, items, in_use)) = MOVES.lock().unwrap().iter().find(|(step, ..)| *step == at) {
                    let cache = CACHE.get().expect("the test made it");
                    cache.items.store(*items, Ordering::SeqCst);
                    cache.in_use.store(*in_use, Ordering::SeqCst);
                }
            };
            step();
            let figure = DEVICE.lock().unwrap().figure(held_by(&CACHES));
            step();
            figure
        };
        let (phone, mac) = (("a phone", &PHONE, SHOWS_LATE), ("a Mac", &MAC, None));
        // Nothing is on its way there, so the caches are asked again at the next look.
        let at_once = ("a phone that shows it at once", &AT_ONCE, Some(Duration::ZERO));
        let cases: [(_, &'static [(usize, usize, usize)], u32, bool); 10] = [
            (phone, &[(FIRST_READ, 36, 30)], 10, true),
            (phone, &[(COUNTED, 36, 30)], 10, true),
            (phone, &[(FIRST_READ, 36, 28), (SECOND_READ, 28, 28)], 10, true),
            (phone, &[(FIRST_READ, 20, 0)], 35, true),
            (phone, &[(COUNTED, 36, 0)], 35, true),
            (at_once, &[(FIRST_READ, 36, 30), (NEXT_LOOK, 38, 0)], 35, true),
            (mac, &[(FIRST_READ, 36, 30)], 10, true),
            (mac, &[(FIRST_READ, 20, 0)], 35, true),
            (mac, &[(FIRST_READ, 36, 0)], 45, false),
            (mac, &[(COUNTED, 36, 0)], 45, false),
        ];
        for ((on, device, shows_within), moves, need, fits) in cases {
            settle(&CACHES);
            device.held.lock().unwrap().clear();
            *DEVICE.lock().unwrap() = device;
            STEP.store(0, Ordering::SeqCst);
            *MOVES.lock().unwrap() = moves;
            cache.items.store(28, Ordering::SeqCst);
            cache.in_use.store(0, Ordering::SeqCst);
            let ended = export_within(shows_within, &CACHES, figure, (16, 4 * need), &mut |_, _| true, |_| Ok(()));
            assert_eq!(ended.is_ok(), fits, "{need} items beside caches of 28 with the moves {moves:?}, on {on}: {ended:?}");
        }
    }

    /// What another export gives back as it ends may be all that a frame lacks, though the caches take memory on as it is
    /// weighed.
    #[test]
    fn an_export_waits_for_another_by_what_there_is_though_the_caches_move_meanwhile() {
        static CACHES: Accountant = Accountant::new(40 * ITEM);
        static CACHE: OnceLock<Arc<Cache>> = OnceLock::new();
        // What the caches take on after the first count and before the first figure.
        static TAKEN_ON: AtomicUsize = AtomicUsize::new(0);
        let cache = CACHE.get_or_init(|| Cache::of(36, &CACHES));
        let figure = || {
            CACHE.get().expect("the test made it").items.fetch_add(TAKEN_ON.swap(0, Ordering::SeqCst), Ordering::SeqCst);
            phone(40, &CACHES)
        };
        let mut other = Some(let_in(&CACHES, figure, 4, &mut |_, _| true).expect("there are four items for it"));
        cache.items.store(28, Ordering::SeqCst);
        TAKEN_ON.store(8, Ordering::SeqCst);
        let mut hook = |_, _| {
            drop(other.take());
            true
        };
        let ended = let_in(&CACHES, figure, 38, &mut hook).map(drop);
        assert!(ended.is_ok(), "38 of 40 items, once the other export has ended: {ended:?}");
    }

    /// A preview fills the caches again whenever they are asked, and the figure rises by next to nothing: neither puts off a
    /// refusal for more than the time that follows two askings.
    #[test]
    fn a_frame_that_never_fits_is_refused_in_time_though_the_caches_let_go_of_a_part_of_its_room_each_time() {
        static CACHES: Accountant = Accountant::new(40 * ITEM);
        static READINGS: AtomicU64 = AtomicU64::new(0);
        let _time = clock::of_its_own();
        let cache = Cache::with(36, 30, false, &CACHES);
        let figure = || Ok(2 * ITEM as u64 + READINGS.fetch_add(1, Ordering::SeqCst));
        let (mut emptied, begun) = (0, Instant::now());
        let mut hook = |_, _| {
            emptied += usize::from(cache.items.swap(36, Ordering::SeqCst) < 36);
            true
        };
        let refused = let_in(&CACHES, figure, 16, &mut hook).map(drop).expect_err("a render uses what its frame lacks");
        assert!(refused.ends_with(" bytes available"), "{refused}");
        assert!((SOON..10 * SOON).contains(&begun.elapsed()), "it was refused after {:?}", begun.elapsed());
        assert!((1..=2 * LOOKS.len()).contains(&emptied), "the caches were asked twice, and let go of a part {emptied} times");
    }

    /// The memory of an export that ended may be a while in coming, and what the caches can let go of is there.
    #[test]
    fn an_export_begun_right_after_another_has_what_the_caches_can_give_first() {
        static CACHES: Accountant = Accountant::new(40 * ITEM);
        let _cache = Cache::of(36, &CACHES);
        drop(let_in(&CACHES, || Ok(4 * ITEM as u64), 4, &mut |_, _| true).expect("there is memory for one"));
        let mut looks = 0;
        let mut hook = |_, _| {
            looks += 1;
            true
        };
        export_within(WITHIN, &CACHES, || phone(38, &CACHES), (16, 16), &mut hook, |_| Ok(())).expect("the caches make the frame its room");
        assert_eq!(looks, 1, "looks at whether the caches have made the room");
    }

    /// An export that was refused held nothing whose memory could still come, so the next is not kept waiting for it.
    #[test]
    fn a_frame_that_never_fits_is_refused_at_once_or_soon_after_another_exports_end() {
        static CACHES: Accountant = Accountant::new(40 * ITEM);
        let _time = clock::of_its_own();
        let _cache = Cache::with(36, 36, false, &CACHES);
        let looks_at = |exporter: &PooledExporter, items: u32| {
            let mut looks = 0;
            let (project, item) = project_with_comp(16, 4 * items);
            let mut hook = |_, _| {
                looks += 1;
                // A wait without an end is a failure here, and not a test that never ends.
                looks < 400
            };
            let refused = with_job(&project, &item, |job| exporter.admit(counted(job).as_ref(), 0, &mut hook)).map(drop).expect_err("it never fits");
            assert!(refused.ends_with(" and the device reports 8192 bytes available"), "{refused}");
            looks
        };
        let shows_within = |time| PooledExporter::beside(&CACHES, recording(1), two_short, time);
        let ends = || drop(let_in(&CACHES, || Ok(4 * ITEM as u64), 4, &mut |_, _| true).expect("there is memory for it"));
        // Longer than it takes to find once that the caches cannot make the room.
        let soon = 3 * SOON;
        // A frame that lacks more than the caches hold, and one whose room they are asked for twice and cannot make.
        for (items, looks) in [(39, 0), (4, 2 * LOOKS.len())] {
            for _ in 0..2 {
                assert_eq!(looks_at(&shows_within(Some(soon)), items), looks, "looks at a frame of {items} items where no export has ended");
            }
            ends();
            assert_eq!(looks_at(&shows_within(None), items), looks, "looks at one of {items} where the figure never shows it");
            let begun = Instant::now();
            ends();
            assert!(looks_at(&shows_within(Some(soon)), items) > looks, "a frame of {items} items was refused at once after an export's end");
            assert!((soon..10 * soon).contains(&begun.elapsed()), "a frame of {items} items was refused after {:?}", begun.elapsed());
        }
    }

    /// The memory on its way to an export that waits for it is in no figure, and is counted all the same. The caches let
    /// go of more for it than it lacks, which may be another's in a while.
    #[test]
    fn a_frame_larger_than_all_there_is_is_refused_beside_another_export_without_a_wait() {
        static CACHES: Accountant = Accountant::new(40 * ITEM);
        let _time = clock::of_its_own();
        let _cache = Cache::of(36, &CACHES);
        while_one_waits(&CACHES, || {
            // Two items are available, the caches keep 30, and the export that waits may take four. Longer than the memory
            // the caches let go of may take to show, no more has come.
            for (after, items, looks, why) in
                [(Duration::ZERO, 37, 1, CANCELLED), (2 * SOON, 36, 1, CANCELLED), (2 * SOON, 37, 0, " and the device reports 8192 bytes available")]
            {
                until("the caches let go of memory that long ago", || last_let_go(&CACHES).is_some_and(|(gone, _)| gone.elapsed() >= after));
                let mut asked = 0;
                let mut hook = |_, _| {
                    asked += 1;
                    false
                };
                let ended = let_in(&CACHES, two_short, items, &mut hook).map(drop).expect_err("it never has its memory");
                assert!(ended.ends_with(why), "{ended}");
                assert_eq!(asked, looks, "looks at a frame of {items} items");
            }
        });
    }

    /// Two engines' exports begun together, whose room the caches cannot make, since a render holds what they would let
    /// go of: neither waits for the other without an end, and neither keeps a room it was refused.
    #[test]
    fn two_exports_whose_rooms_never_come_are_both_refused_and_both_end() {
        static CACHES: Accountant = Accountant::new(20 * ITEM);
        let cache = Cache::with(21, 21, false, &CACHES);
        let refused = || export_beside(&CACHES, two_short, (16, 16), || Ok(())).expect_err("the caches cannot make the room");
        std::thread::scope(|together| {
            let both = [together.spawn(refused), together.spawn(refused)];
            for refused in both.map(|one| one.join().expect("it ends")) {
                assert!(refused.ends_with("the device reports 8192 bytes available"), "{refused}");
            }
        });
        assert_eq!((cache.items(), CACHES.holdings().len()), (21, 1));
    }

    /// A phone with the memory for both, and an ordinary pair begun beside each other: a 1080p frame and a 4K one.
    #[test]
    fn two_exports_run_side_by_side_where_there_is_memory_for_both() {
        static CACHES: Accountant = Accountant::new(usize::MAX);
        let phone = || Ok(5 * PLENTY);
        // Each export says it has begun and waits to hear the same of the other, so one that waited for the other to
        // end would never begin, and the wait for it would not end.
        fn say_and_wait(says: mpsc::Sender<()>, hears: mpsc::Receiver<()>) -> Result<(), String> {
            says.send(()).map_err(|_| "the other export ended before it began".to_string())?;
            hears.recv_timeout(HANGS_AFTER).map_err(|_| "the other export was never let in beside this one".to_string())
        }
        let (hd_begun, hd_heard) = mpsc::channel();
        let (uhd_begun, uhd_heard) = mpsc::channel();
        let (hd, uhd) = std::thread::scope(|together| {
            let hd = together.spawn(|| export_beside(&CACHES, phone, (1920, 1080), || say_and_wait(hd_begun, uhd_heard)));
            let uhd = together.spawn(|| export_beside(&CACHES, phone, (3840, 2160), || say_and_wait(uhd_begun, hd_heard)));
            (hd.join().expect("the 1080p export ends"), uhd.join().expect("the 4K export ends"))
        });
        assert!(hd.is_ok(), "a 1080p frame: {hd:?}");
        assert!(uhd.is_ok(), "a 4K frame: {uhd:?}");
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

    /// The phone has 40 items, 30 of which another export had, more than the twelve it claimed. It ended before this one is weighed, or
    /// ends as the platform answers what there was before. That takes longer than an export waits for them to show.
    #[test]
    fn an_export_is_not_refused_by_a_figure_from_before_the_memory_of_another_showed() {
        static CACHES: Accountant = Accountant::new(40 * ITEM);
        static HELD: AtomicUsize = AtomicUsize::new(0);
        static ASKED: AtomicUsize = AtomicUsize::new(0);
        static OTHER: Mutex<Option<PooledExporter>> = Mutex::new(None);
        let _time = clock::of_its_own();
        let figure = || {
            let figure = phone(40 - HELD.load(Ordering::SeqCst), &CACHES);
            // The second of the two that it is weighed by.
            if ASKED.fetch_add(1, Ordering::SeqCst) == 1 {
                sleep(2 * SOON);
                drop(OTHER.lock().unwrap().take());
                HELD.store(0, Ordering::SeqCst);
            }
            figure
        };
        let let_in = |items| admit_while(&CACHES, figure, Some(SOON), items, &mut |_, _| true);
        // None had ended before the first.
        for ended in [false, true] {
            *OTHER.lock().unwrap() = Some(let_in(12).expect("there is memory for it"));
            drop(ended.then(|| OTHER.lock().unwrap().take()));
            HELD.store(30, Ordering::SeqCst);
            ASKED.store(0, Ordering::SeqCst);
            assert_eq!(let_in(40).as_ref().map(claimed), Ok(40 * ITEM), "it had ended: {ended}");
        }
    }

    /// The allocator keeps what the caches let go of for a while, and the platform counts it as the app's: a frame that
    /// rendered sooner would take the app past its limit.
    #[test]
    fn a_frame_is_let_in_only_once_the_platform_has_back_what_the_caches_let_go_of() {
        static CACHES: Accountant = Accountant::new(40 * ITEM);
        static READINGS: AtomicUsize = AtomicUsize::new(0);
        let _time = clock::of_its_own();
        let cache = Cache::of(36, &CACHES);
        let kept = cache.clone();
        // Each look reads the figure twice: weighed at the first, and the memory back in part at the third and whole at the
        // fourth.
        let figure = || match READINGS.fetch_add(1, Ordering::SeqCst) {
            0..=3 => two_short(),
            4 | 5 => two_short().map(|short| short + ITEM as u64),
            _ => phone(38, &CACHES),
        };
        export_beside(&CACHES, figure, (16, 16), move || {
            assert_eq!((READINGS.load(Ordering::SeqCst), kept.items()), (8, 30));
            Ok(())
        })
        .expect("the frame waits for its memory");
    }

    /// Either of the two figures of a look may be too high by what the caches let go of and have again.
    #[test]
    fn a_frame_that_only_one_of_two_figures_holds_is_not_let_in() {
        static CACHES: Accountant = Accountant::new(40 * ITEM);
        static READINGS: AtomicUsize = AtomicUsize::new(0);
        let _cache = Cache::of(36, &CACHES);
        // Every other figure is of four items, all the frame needs.
        let figure = || two_short().map(|short| short << (READINGS.fetch_add(1, Ordering::SeqCst) % 2));
        for (first, which) in [(1, "first"), (0, "second")] {
            READINGS.store(first, Ordering::SeqCst);
            let refused = let_in(&CACHES, figure, 4, &mut |_, _| true).map(drop).expect_err(which);
            assert!(refused.ends_with(&format!("reports {} bytes available", 2 * ITEM)), "{which}: {refused}");
        }
    }

    #[test]
    fn a_frame_whose_memory_never_comes_back_is_refused_and_the_caches_have_their_budget_again() {
        static CACHES: Accountant = Accountant::new(40 * ITEM);
        static AT_FIRST: AtomicUsize = AtomicUsize::new(0);
        let _time = clock::of_its_own();
        let cache = Cache::of(36, &CACHES);
        let figure = || match AT_FIRST.swap(0, Ordering::SeqCst) {
            0 => two_short(),
            items => Ok((items * ITEM) as u64),
        };
        // The figure stays where it was, or another app takes one of three items as the export begins to wait.
        for at_first in [2, 3] {
            AT_FIRST.store(at_first, Ordering::SeqCst);
            let begun = Instant::now();
            let refused =
                export_within(Some(SOON), &CACHES, figure, (16, 16), &mut |_, _| true, |_| Ok(())).expect_err("the platform never has the frame's memory");
            assert!(refused.ends_with("the device reports 8192 bytes available"), "the figure of the end of the wait: {refused}");
            assert!((2 * SOON..10 * SOON).contains(&begun.elapsed()), "the export waited {:?}", begun.elapsed());
            assert_eq!(cache.items(), 0, "the caches were asked for all they hold before the frame was refused");
            assert_eq!(cache.fill(&CACHES), 36);
        }
    }

    /// Another app may take some of what the caches let go of, and memory the system had compressed gives back less
    /// than it holds.
    #[test]
    fn the_caches_are_asked_again_while_the_platform_has_back_less_than_they_let_go_of() {
        static CACHES: Accountant = Accountant::new(40 * ITEM);
        let _cache = Cache::of(36, &CACHES);
        // Half of what they let go of comes back: ten items for the frame of sixteen at first.
        let half = || -> Result<u64, String> { Ok(((36 * ITEM) as u64 - held_by(&CACHES)) / 2) };
        export_within(Some(Duration::from_millis(100)), &CACHES, half, (32, 32), &mut |_, _| true, move |_| {
            assert!(half()? >= 16 * ITEM as u64, "{:?} bytes available", half());
            Ok(())
        })
        .expect("the caches hold what the frame lacks");
    }

    /// They hold what the frame lacks still, though that is most of what it lacked at first: a render held it as they were
    /// asked, or something else in the app has taken it since. A preview fills them again as soon as they are empty, and they
    /// keep that only once the frame has its memory. Where they no longer hold what it lacks, they keep what they do hold.
    /// The very first figure of each is too high, by what they let go of as it was read and had again: that costs it neither
    /// asking.
    #[test]
    fn the_caches_are_asked_again_for_what_a_render_held_or_something_else_took() {
        static CACHES: Accountant = Accountant::new(40 * ITEM);
        static PHONE: Late = Late::of(38, LATE);
        static TOO_HIGH: AtomicU64 = AtomicU64::new(0);
        let _time = clock::of_its_own();
        let figure = || PHONE.figure(held_by(&CACHES)).map(|figure| figure + TOO_HIGH.swap(0, Ordering::SeqCst));
        // What the phone has past the frame, where it fits. The third lacks at first all that the caches hold.
        for (items, in_use, taken, past) in [(30, 26, 0, Some(8)), (6, 0, 8, Some(24)), (38, 26, 0, Some(0)), (30, 0, 20, None)] {
            PHONE.taken(0, 0);
            PHONE.held.lock().unwrap().clear();
            settle(&CACHES);
            TOO_HIGH.store((36 * ITEM) as u64, Ordering::SeqCst);
            let cache = Cache::with(36, in_use, false, &CACHES);
            // After the first asking, and before anything it let go of shows.
            let (begun, mut taken) = (Instant::now(), Some(taken));
            let mut hook = |_, _| {
                if begun.elapsed() > LATE / 2
                    && let Some(taken) = taken.take()
                {
                    cache.in_use.store(0, Ordering::SeqCst);
                    PHONE.taken(taken, held_by(&CACHES));
                }
                if cache.items() == 0 {
                    cache.fill(&CACHES);
                }
                true
            };
            let kept = cache.clone();
            let ended = export_within(SHOWS_LATE, &CACHES, figure, (16, 4 * items), &mut hook, move |_| {
                assert_eq!(Some(kept.most(&CACHES)), past, "what the caches may keep beside a frame of {items} items");
                Ok(())
            });
            assert_eq!(ended.is_ok(), past.is_some(), "a frame of {items} items where a render held {in_use}: {ended:?}");
            assert!(past.is_some() || cache.items() > 0, "the caches were asked for more than they held");
        }
    }

    /// A Mac's figure stays where it was whatever the caches let go of, and says nothing for or against the frame. Its
    /// room is the same however late a render lets go of the last of it and however little that is, and the caches keep
    /// the rest.
    #[test]
    fn a_frame_begins_as_the_caches_have_made_its_room_where_the_platform_never_shows_it() {
        static CACHES: Accountant = Accountant::new(40 * ITEM);
        // The frame leaves the caches so many of their 36 items. The last lacks more than they hold once they were asked.
        for (items, leaves, in_use, then, kept) in [(4, 34, 0, 0, 30), (4, 34, 35, 34, 34), (4, 34, 35, 0, 30), (32, 6, 25, 0, 2)] {
            let cache = Cache::with(36, in_use, false, &CACHES);
            let mut looks = 0;
            let mut hook = |_, _| {
                looks += 1;
                if looks == LOOKS.len() + 1 {
                    cache.in_use.store(then, Ordering::SeqCst);
                }
                true
            };
            let export = export_within(None, &CACHES, two_short, (16, 4 * items), &mut hook, {
                let cache = cache.clone();
                move |_| {
                    assert_eq!((cache.items(), cache.most(&CACHES)), (kept, leaves));
                    Ok(())
                }
            });
            assert!(export.is_ok(), "a frame of {items} items where a render used {in_use} and then {then}: {export:?}");
        }
    }

    /// The caller can stop an export wherever it waits: for the caches, for the platform, for another export and for what
    /// one that has ended held.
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
            let stopped = export_within(Some(HANGS_AFTER), &CACHES, two_short, (16, 16), &mut hook, |_| panic!("a stopped export renders nothing"));
            assert_eq!((stopped.expect_err("the hook stops it"), asked), (CANCELLED.to_string(), look));
            assert!(begun.elapsed() < HANGS_AFTER / 2, "the stop was answered after {:?}", begun.elapsed());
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
        cache.items.store(0, Ordering::SeqCst);
        drop(let_in(&CACHES, || Ok(4 * ITEM as u64), 4, &mut |_, _| true).expect("there is memory for one"));
        stopped_at(3);
    }

    /// Frames that need four items, in the memory for twelve: what lasts beside them is taken from it first, for the
    /// export itself and for the next, and the caches come within what is left.
    #[test]
    fn what_lasts_beside_an_exports_frames_is_weighed_with_them() {
        static CACHES: Accountant = Accountant::new(40 * ITEM);
        let figure = || Ok(12 * ITEM as u64);
        let cores = rayon::current_num_threads();
        let with = |lasting| let_in_with(&CACHES, figure, 4, lasting, &mut |_, _| true).expect("there is memory for a frame");
        let alone = with(0);
        assert_eq!((claimed(&alone), alone.may_hold(0), alone.may_hold(1)), (4 * 2.min(cores) * ITEM, true, false));
        drop(alone);
        settle(&CACHES);
        let export = with(3 * ITEM);
        assert_eq!(claimed(&export), 7 * ITEM, "a second frame in flight would take of the caches' part of the nine that are left");
        assert!(export.may_hold(3 * ITEM as u64));
        let cache = Cache::of(0, &CACHES);
        cache.fill(&CACHES);
        CACHES.balance();
        assert!((1..=5).contains(&cache.items()), "the caches keep {} items beside the seven", cache.items());
        // The figure is one of an export that has taken none of its claim yet.
        let next = let_in_with(&CACHES, figure, 8, 0, &mut |_, _| false).map(drop);
        assert_eq!(next, Err(CANCELLED.to_string()), "of twelve items there are five beside it");
    }

    /// The caches make room for the whole of what an export may take, and not for its frame alone.
    #[test]
    fn the_caches_make_room_for_what_lasts_beside_the_frames_too() {
        static CACHES: Accountant = Accountant::new(40 * ITEM);
        let cache = Cache::of(36, &CACHES);
        let export = let_in_with(&CACHES, || phone(38, &CACHES), 4, 8 * ITEM, &mut |_, _| true).expect("the caches make its room");
        assert_eq!((claimed(&export), export.may_hold(8 * ITEM as u64)), (12 * ITEM, true));
        assert!((1..=26).contains(&cache.fill(&CACHES)), "{} items kept of 38, twelve of which are the export's", cache.items());
    }

    /// An export whose frame fits is never refused for what would last beside it: at the byte where both fit it has both,
    /// and below it the frame alone.
    #[test]
    fn an_export_whose_frame_alone_fits_runs_without_what_would_last_beside_it() {
        static CACHES: Accountant = Accountant::new(40 * ITEM);
        let figure = || Ok(5 * ITEM as u64);
        for (lasting, holds) in [(ITEM, true), (ITEM + 1, false), (100 * ITEM, false)] {
            let export = let_in_with(&CACHES, figure, 4, lasting, &mut |_, _| true).expect("the frame fits");
            assert_eq!(export.may_hold(lasting as u64), holds, "{lasting} bytes beside the frame");
            assert_eq!(claimed(&export), if holds { 4 * ITEM + lasting } else { 4 * ITEM }, "{lasting} bytes beside the frame");
            drop(export);
            settle(&CACHES);
        }
        let refused = |lasting| let_in_with(&CACHES, figure, 6, lasting, &mut |_, _| true).map(drop).expect_err("the frame does not fit");
        assert_eq!(refused(ITEM), refused(0), "the refusal is the frame's own");
    }

    /// One whose room the caches could not make is weighed afresh for its frames alone: it has the threads of an export that
    /// never asked for more, and not the one thread of an export the caches made a room for.
    #[test]
    fn an_export_let_in_without_what_would_last_beside_it_has_its_threads() {
        static CACHES: Accountant = Accountant::new(40 * ITEM);
        let cache = Cache::of(20, &CACHES);
        let figure = || Ok(12 * ITEM as u64);
        let export = let_in_with(&CACHES, figure, 4, 20 * ITEM, &mut |_, _| true).expect("the frame fits");
        assert!(cache.items() < 20, "the caches were asked first");
        assert_eq!((claimed(&export), export.may_hold(1)), (4 * 3.min(rayon::current_num_threads()) * ITEM, false));
    }

    /// What lasts beside the frames is given up only where the export would be refused for it: one that finds another under
    /// way, which has taken all it may, waits for that one's memory.
    #[test]
    fn an_export_waits_for_anothers_memory_before_it_runs_without_what_would_last_beside_it() {
        static CACHES: Accountant = Accountant::new(40 * ITEM);
        static TAKEN: AtomicUsize = AtomicUsize::new(0);
        let figure = || Ok((12 - TAKEN.load(Ordering::SeqCst)) as u64 * ITEM as u64);
        let mut other = Some(let_in(&CACHES, figure, 8, &mut |_, _| true).expect("there is memory for one"));
        TAKEN.store(8, Ordering::SeqCst);
        let mut looks = 0;
        let mut hook = |_, _| {
            looks += 1;
            if looks == 3 {
                TAKEN.store(0, Ordering::SeqCst);
                drop(other.take());
            }
            true
        };
        let export = let_in_with(&CACHES, figure, 4, ITEM, &mut hook).expect("the other has ended");
        assert!(export.may_hold(ITEM as u64), "it was let in without what lasts beside its frame");
        assert!(looks >= 3, "it was let in beside the other, on {looks} looks");
    }

    #[test]
    fn the_sound_of_an_export_in_a_room_keeps_every_core() {
        static CACHES: Accountant = Accountant::new(40 * ITEM);
        let _cache = Cache::of(36, &CACHES);
        let inner = recording(1);
        let exporter = PooledExporter::beside(&CACHES, inner.clone(), || phone(38, &CACHES), WITHIN);
        let (project, mut item) = project_with_comp(16, 16);
        let admitted = with_job(&project, &item, |job| exporter.admit(counted(job).as_ref(), 0, &mut |_, _| true)).expect("the caches make the frame its room");
        let mut threads = |format| {
            item.output.format = format;
            with_job(&project, &item, |job| admitted.export(job, &mut |_, _| true)).expect("it was let in");
            inner.last().0
        };
        assert_eq!((threads(OutputFormat::PngSequence), threads(OutputFormat::Wav)), (1, rayon::current_num_threads()));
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
        let figure = || available_memory().inspect(|&figure| LAST.store(figure, Ordering::SeqCst));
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

    /// A panic while an export is weighed poisons the lock on the list. The export it stopped had no place yet, so the
    /// list is whole, and the next export is weighed as if nothing had happened.
    #[test]
    fn a_panic_as_an_export_is_weighed_costs_no_export_after_it() {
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
        let uncountable = Frame { width: u32::MAX, height: u32::MAX, bytes: u64::MAX, ..full_hd(None) };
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
        let small = Frame { width: 4, height: 4, bytes: 256, ..full_hd(None) };
        assert_eq!(refusal(1024, &small, 1), None, "memory exactly one need holds one frame in flight");
        assert!(refusal(1024, &small, 2).is_some(), "two frames in flight need two needs");
    }

    /// An exporter that records, for each export, the size of the pool it ran on, the thread it ran on and how many frames
    /// its job says are drawn at once on the GPU, and reports `frames` frames of progress.
    pub(crate) struct Recording {
        runs: Mutex<Vec<(usize, ThreadId, Option<usize>)>>,
        frames: u64,
    }

    impl Recording {
        /// How many exports it was handed.
        pub(crate) fn exports(&self) -> usize {
            self.runs.lock().unwrap().len()
        }

        /// The pool size and thread of the last export.
        fn last(&self) -> (usize, ThreadId) {
            let (threads, thread, _) = self.last_run();
            (threads, thread)
        }

        /// How many frames the last export's job says are drawn at once on the GPU.
        fn told(&self) -> Option<usize> {
            self.last_run().2
        }

        fn last_run(&self) -> (usize, ThreadId, Option<usize>) {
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
            self.runs.lock().unwrap().push((rayon::current_num_threads(), std::thread::current().id(), job.gpu_frames));
            for done in 0..self.frames {
                if !progress(done, self.frames) {
                    return Err(CANCELLED.into());
                }
            }
            Ok(ExportResult { path: job.path.to_string(), frames: self.frames, ..Default::default() })
        }
    }

    pub(crate) fn recording(frames: u64) -> Arc<Recording> {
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
        // One part in three is the caches'.
        assert_eq!(threads_for(|| Ok(3 * FULL_HD_NEED - CACHES_PART)), 1, "a second frame in flight would take of the caches' part");
        assert_eq!(threads_for(|| Ok(3 * FULL_HD_NEED)), 2.min(cores));
        // A pool between one thread and the cores is its own size: a ceiling below the cores would show. The caches have no layer to
        // keep, so what is past the room of one frame more is the export's.
        assert_eq!(threads_for(|| Ok(11 * FULL_HD_NEED)), 10.min(cores));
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
        // Two thirds of this figure hold one 4K frame in flight, and two of the half-width comp, so the 4K job gets
        // the floor of one thread and the other a pool of two; the machines the tests run on have more
        // than two cores, so both jobs are held back.
        let inner = recording(1);
        let exporter = PooledExporter::over(inner.clone(), || Ok(6 * FULL_HD_NEED));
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
            let frame = Frame { width, height, bytes: u64::from(width) * u64::from(height) * BYTES_PER_PIXEL, ..full_hd(None) };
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
            let beside = |all| Beside { sums: Sums { all, ..Sums::default() }, budget: exporter.caches.budget() };
            let of = |available| frame.drawn_within(available, &beside(available), cores).1;
            let (one, other) = (of(before), of(after));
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
