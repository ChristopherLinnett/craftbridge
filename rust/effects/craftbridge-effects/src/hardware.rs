//! Hardware H.264 and HEVC encoding in CraftBridge's exporter (AD7, plan §18).
//!
//! EffectCraft's encoders are internal to its export crate, so for an H.264 or HEVC job whose request chose
//! hardware encoding the exporter runs the same queue item through EffectCraft's own file exporter, as a WAV for
//! each piece of its sound and then as a Targa sequence, each file handed to an in-memory sink and never written to
//! disk. Every frame is therefore still rendered by EffectCraft's pipeline, with its timing, colour and size rules. The sink
//! receives the frames from the render threads in any order; they are turned into the planes EffectCraft's
//! own encoders are fed, put back in order and encoded by the device's hardware encoder, the sound is encoded
//! as AAC by the platform's encoder, and `craftbridge-media` writes the MP4, tagged as EffectCraft tags its own.
//! A strict job stops here where EffectCraft's own export of it would, at a movie or a vector that gives no
//! picture, though the job its frames render in is not strict ([`StrictFootage`]).
//! A hardware encoder whose session is lost part way (the system takes it from an app that went to the
//! background) hands the rest of an H.264 movie to the software encoder, from the first frame it made no packet
//! for; a movie that cannot go on that way ends in an error naming the lost session, and `info.encoding`
//! counts which encoder made which pictures.
//! A finished export answers where its time went as EffectCraft's own does, the frames' job's timing made the whole
//! movie's ([`movie_timing`]).
//!
//! A job the hardware path cannot reproduce faithfully, or a device without the encoder, is declined before
//! anything renders, and goes to EffectCraft's exporter unchanged. So is one whose sound has no room, neither while it is
//! made nor, encoded, beside a frame until the movie is written: EffectCraft's exporter makes its sound along with the frames.

use std::collections::HashMap;
use std::fs::File;
use std::io::{BufWriter, Cursor};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Instant;

use craftbridge_media::{AacEncoder, AacSpec, AudioTrack, Backend, ColourCodes, EncodeError, Movie, RateControl, Resilient, VideoCodec, VideoSpec, Yuv420};
use effectcraft_engine::project::render_queue::{
    AudioOutput, Channels, CodecProfile, OutputFormat, OutputModule, RateControlMode, RenderLog, RenderQueueItem, RenderSettings, RenderTiming, TimeSpan,
    sequence_path,
};
use effectcraft_engine::project::{ColorSpace, ProjectSettings};
use effectcraft_engine::render_queue::{CANCELLED, ExportJob, ExportResult, Exporter, LocalFuture};
use effectcraft_host::FileExporter;
use effectcraft_time::{TICKS_PER_SECOND, Tick};
use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::DecoderOptions;
use symphonia::core::errors::Error as MediaError;
use symphonia::core::formats::FormatOptions;
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;

use crate::exporter::{PooledExporter, frame_need, frame_of};
use crate::strict_footage::{StrictFootage, vectors_apart};

/// Whether the request being answered chose hardware encoding: set for the length of one export, and false
/// otherwise, so an export that is not a request's (the project's own queue, a command run through `exec`)
/// never uses it.
#[derive(Clone, Default)]
pub(crate) struct HardwareChoice(Arc<AtomicBool>);

/// The choice, put back to false when it goes out of scope.
pub(crate) struct ChoiceScope<'a>(&'a HardwareChoice);

impl HardwareChoice {
    pub(crate) fn chosen(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }

    /// Makes the choice `on` until the returned scope is dropped.
    pub(crate) fn scope(&self, on: bool) -> ChoiceScope<'_> {
        self.0.store(on, Ordering::SeqCst);
        ChoiceScope(self)
    }
}

impl Drop for ChoiceScope<'_> {
    fn drop(&mut self) {
        self.0.0.store(false, Ordering::SeqCst);
    }
}

/// The names of the files the two sub-jobs are handed, which only the sink sees.
const FRAMES: &str = "craftbridge-frames-[#####].tga";
const SOUND: &str = "craftbridge-sound.wav";

/// How much of the sound is mixed and encoded at a time. An hour of its samples is over half a gigabyte, more than
/// many a phone has for the whole export, and these are a few megabytes. It is whole seconds because EffectCraft mixes
/// each second of a span by itself, counted from the span's start: a sound in such pieces is the sound of one pass,
/// sample for sample.
const PIECE: Tick = Tick(10 * TICKS_PER_SECOND);

/// The bytes that making the sound takes, for each sample frame of a second of it: what EffectCraft holds to mix a second,
/// the file of a [`PIECE`] and its samples. The most a piece was measured to hold is 157 for a tone or a file's sound, 767
/// where a layer plays a file's sound backwards through effects that look as far back as EffectCraft lets them, 30 seconds,
/// and 1437 where such a layer is in a composition played in that way itself. Compositions further inside each other may
/// take more yet, so the count is a floor, as that of a frame's copies is. No shorter piece would do in its place: one of a
/// second, the shortest there can be, still holds 25, which at 48 kHz is more than a frame of 128 by 128 needs.
const MAKING_SOUND: u64 = 1536;

/// What the hardware path does for one job, worked out from the queue item before anything renders.
#[derive(Debug, PartialEq)]
struct Plan {
    spec: VideoSpec,
    frames: u64,
    /// The comp frame number of output frame 0, which the sequence's file names follow.
    first_frame: i64,
    /// The comp time the movie shows, and its sound with it.
    span: (Tick, Tick),
    /// The sound, when the job has one.
    audio: Option<AacSpec>,
    /// The channels EffectCraft renders the movie's frames in.
    channels: Channels,
}

/// Why a job stays with EffectCraft's exporter.
type Decline = &'static str;

/// The colour code points EffectCraft tags a movie with (`output_codes` in EffectCraft's `crates/export/src/encode.rs`):
/// the matrix is BT.709 as every encoder there converts with it, and the primaries and transfer follow the
/// output space, an alpha matte being no colour at all.
fn colour_codes(settings: &ProjectSettings, channels: Channels) -> ColourCodes {
    let output = settings.working_space.and(settings.output_space).filter(|_| channels != Channels::Alpha);
    let (primaries, transfer) = match output {
        None | Some(ColorSpace::Srgb | ColorSpace::Rec709) => (1, 1),
        Some(ColorSpace::Rec2020) => (9, 1),
        Some(ColorSpace::DisplayP3) => (12, 13),
        Some(ColorSpace::Rec2100Pq) => (9, 16),
        Some(ColorSpace::Rec2100Hlg) => (9, 18),
        // H.273 has no code for the ACES primaries: unspecified, in linear light.
        Some(ColorSpace::AcesCg | ColorSpace::Aces2065) => (2, 8),
    };
    ColourCodes { primaries, transfer, matrix: 1 }
}

impl Plan {
    fn of(job: &ExportJob) -> Result<Self, Decline> {
        let (item, output) = (job.item, &job.item.output);
        let codec = match output.format {
            OutputFormat::H264 => VideoCodec::H264,
            OutputFormat::Hevc => VideoCodec::Hevc,
            _ => return Err("only H.264 and HEVC movies are encoded in hardware"),
        };
        if codec == VideoCodec::Hevc && (output.codec.profile != CodecProfile::Main || output.codec.level.is_some()) {
            return Err("the hardware encoder takes HEVC at the Main profile and the level it picks");
        }
        // These ask for something a sink cannot give: files that already exist, an overflow folder (which only a
        // session that reports free space on its storage ever uses), or a log that describes the frames' own job.
        if item.settings.skip_existing || (item.settings.storage_overflow && job.storage.is_some()) || item.log != RenderLog::ErrorsOnly {
            return Err("skipping existing files, storage overflow and a render log stay with EffectCraft's exporter");
        }
        let comp = job.project.comp(item.comp).ok_or("the job names no composition")?;
        // A job always renders at least one frame.
        let frames = item.settings.frame_count(comp);
        let rate = item.settings.rate(comp);
        let (rate_num, rate_den) =
            (u32::try_from(rate.num).map_err(|_| "the frame rate is out of range")?, u32::try_from(rate.den).map_err(|_| "the frame rate is out of range")?);
        let (width, height) = output.output_size(comp, &item.settings);
        let channels = match output.channels {
            Channels::Rgba => Channels::Rgb,
            channels => channels,
        };
        let rate_control = match (codec, output.codec.rate_control) {
            (VideoCodec::Hevc, RateControlMode::Quality) => RateControl::Quality { percent: output.codec.quality },
            _ => RateControl::Bitrate { kbps: output.bitrate_kbps },
        };
        let spec = VideoSpec {
            codec,
            width,
            height,
            rate_num,
            rate_den,
            rate_control,
            // EffectCraft's H.264 encoder keys every two seconds whatever the module says, and its HEVC encoder
            // follows the module.
            keyframe_interval: match codec {
                VideoCodec::H264 => (rate.as_f64() * 2.0).round().max(1.0) as u32,
                VideoCodec::Hevc => output.keyint(rate.as_f64()),
            },
            colour: colour_codes(&job.project.settings, channels),
        };
        spec.check().map_err(|_| "the picture or the frame rate is one the encoder cannot take")?;
        let sound = match output.audio {
            AudioOutput::On => true,
            AudioOutput::Off => false,
            AudioOutput::Auto => effectcraft_render::audio::comp_has_audio(job.project, item.comp),
        };
        let audio =
            sound.then(|| AacSpec { sample_rate: output.audio_sample_rate.clamp(8_000, 192_000), channels: if output.audio_channels == 1 { 1 } else { 2 } });
        if let Some(audio) = &audio {
            audio.check().map_err(|_| "the sound is one the AAC encoder cannot take")?;
        }
        Ok(Self { spec, frames, first_frame: item.settings.first_frame(comp), span: item.settings.span(comp), audio, channels })
    }

    /// The item as a Targa sequence of the movie's frames, with no sound.
    fn frames_item(&self, item: &RenderQueueItem) -> RenderQueueItem {
        let mut frames = item.clone();
        frames.output.format = OutputFormat::TargaSequence;
        frames.output.channels = self.channels;
        frames.output.audio = AudioOutput::Off;
        frames.extra_outputs.clear();
        frames
    }

    /// The item as a WAV of each [`PIECE`] of the movie's sound, one after the other, in the movie's rate and channels,
    /// as 16-bit samples.
    fn sound_items(&self, item: &RenderQueueItem) -> impl Iterator<Item = RenderQueueItem> {
        let mut sound = item.clone();
        sound.output.format = OutputFormat::Wav;
        sound.output.audio = AudioOutput::On;
        sound.output.audio_format = effectcraft_engine::project::render_queue::AudioFormat::S16;
        sound.extra_outputs.clear();
        let (first, end) = self.span;
        let after = |start: Tick| Tick(start.0.saturating_add(PIECE.0));
        let starts = std::iter::successors(Some(first), move |start| Some(after(*start))).take_while(move |start| *start < end);
        starts.map(move |start| {
            let mut piece = sound.clone();
            piece.settings.time_span = TimeSpan::Custom { start, end: after(start).min(end) };
            piece
        })
    }

    /// The most the movie takes for its sound past the `frame` bytes one frame needs: the sound, encoded, which it holds
    /// until its end, and what making it takes past those bytes, since there is no frame until it is made.
    fn sound_beside(&self, frame: u64) -> u64 {
        self.audio.map_or(0, |audio| {
            let sample = |at: Tick| at.to_units_floor(i64::from(audio.sample_rate));
            let (start, end) = self.span;
            let track = audio.track_bytes(u64::try_from(sample(end).saturating_sub(sample(start))).unwrap_or(0));
            track.saturating_add((MAKING_SOUND * u64::from(audio.sample_rate)).saturating_sub(frame))
        })
    }

    /// The encoder that made the movie's `frames`, the ones from `taken_over_at` on being the software encoder's:
    /// the codec and the settings `output` asks it for, then whose encoder it is. The form is the one EffectCraft
    /// gives the encoder in an export's timing, and a movie none of which the device encoded reads as EffectCraft's
    /// own do, since the software encoder is EffectCraft's.
    fn encoder_line(&self, output: &OutputModule, frames: u64, taken_over_at: Option<u64>) -> String {
        let rate = match self.spec.rate_control {
            RateControl::Bitrate { kbps } => format!("{kbps} kbps"),
            RateControl::Quality { percent } => format!("constant quality {percent}"),
        };
        let settings = match self.spec.codec {
            VideoCodec::H264 => rate,
            VideoCodec::Hevc => format!("profile {}, {rate}", output.codec.profile.label()),
        };
        let made_by = match taken_over_at {
            None => "the device's hardware encoder".to_string(),
            Some(0) => "built-in software encoder (not a hardware encoder)".to_string(),
            Some(first) => format!(
                "the device's hardware encoder for {first} of {frames} frames, then the built-in software encoder for {} of {frames}",
                frames.saturating_sub(first)
            ),
        };
        format!("{}, {settings}, {made_by}", output.format.label())
    }
}

/// Where the time of a whole movie went: the timing of the job that rendered its frames, with what that job
/// cannot know in place of its own. Its rendering stands, and holds the encoding and writing too, since its sink
/// hands each frame to the encoder and writes what comes back while the job waits, as an image sequence's timing
/// always reads. `seconds` is the whole movie's: the sound made before that job is in it, and so is the movie's end
/// after it, which writes the last pictures the encoder held and is in no stage's time.
fn movie_timing(frames_job: RenderTiming, frames: u64, seconds: f64, audio_seconds: Option<f64>, encoder: String) -> RenderTiming {
    // A clock that has not moved gives no rate, which would be no number JSON can hold.
    let frames_per_second = if seconds > 0.0 { frames as f64 / seconds } else { 0.0 };
    RenderTiming { wall_seconds: seconds, audio_seconds, frames, frames_per_second, encoder, ..frames_job }
}

/// `job`, for `item` and `path`, handed to an exporter in place of the original, with the job's stop and
/// staged timeline. The sub-job is never strict, whatever the job is: EffectCraft's exporter holds every
/// file a strict job hands a sink until the whole job has succeeded (`crates/export/src/out.rs`,
/// `Delivery::AfterSuccess`), so a strict frames job would keep every frame of the movie in memory and
/// hand the encoder none until the last had rendered, where the encoder takes each as it renders. What a
/// strict job would stop at, the frames' sub-job is watched for ([`HardwareExporter::frames`]).
fn variant<'a>(job: &'a ExportJob, item: &'a RenderQueueItem, path: &'a str) -> ExportJob<'a> {
    ExportJob { strict_footage: false, ..derived(job, item, path) }
}

/// `job` in everything but its item and its path: the one place a job is made of another, so a field
/// EffectCraft adds to its jobs is carried over in every one.
pub(crate) fn derived<'a>(job: &'a ExportJob, item: &'a RenderQueueItem, path: &'a str) -> ExportJob<'a> {
    ExportJob {
        strict_footage: job.strict_footage,
        stop: job.stop,
        project: job.project,
        footage: job.footage,
        expr: job.expr,
        staged_timeline: job.staged_timeline,
        item,
        accel: job.accel,
        path,
        storage: job.storage,
        label: job.label.clone(),
        nested_switches: job.nested_switches,
        caches: job.caches,
        renderer: job.renderer,
        gpu_frames: job.gpu_frames,
        cache_budget: job.cache_budget,
    }
}

/// An exporter that writes into memory: EffectCraft's own, with `sink` for its files.
fn into_memory(sink: Arc<dyn Fn(&str, Vec<u8>) + Send + Sync>) -> FileExporter {
    FileExporter { sink: Some(sink) }
}

/// A picture of `width` by `height` as the planes EffectCraft's encoders are fed, from the Targa frame
/// EffectCraft wrote: the frame cut or padded to the coded size as EffectCraft's own movies fit theirs (the
/// top left kept, the rest black and clear), then converted with EffectCraft's own BT.709 limited-range
/// conversion.
fn planes_of(targa: &[u8], width: u32, height: u32) -> Result<Yuv420, String> {
    let frame =
        image::load_from_memory_with_format(targa, image::ImageFormat::Tga).map_err(|error| format!("a rendered frame could not be read: {error}"))?.to_rgba8();
    let (have_w, have_h) = (frame.width() as usize, frame.height() as usize);
    let (w, h) = (width as usize, height as usize);
    let rgba = if (have_w, have_h) == (w, h) {
        frame.into_raw()
    } else {
        let mut fitted = vec![0u8; w * h * 4];
        let row = have_w.min(w) * 4;
        let source = frame.as_raw();
        for (to, from) in fitted.chunks_mut(w * 4).zip(source.chunks(have_w * 4)).take(have_h.min(h)) {
            if let (Some(to), Some(from)) = (to.get_mut(..row), from.get(..row)) {
                to.copy_from_slice(from);
            }
        }
        fitted
    };
    let (mut y, mut u, mut v) = (Vec::new(), Vec::new(), Vec::new());
    effectcraft_raster::yuv::rgba_to_yuv420(&rgba, w, h, &mut y, &mut u, &mut v);
    Ok(Yuv420 { y, u, v })
}

/// The 16-bit interleaved samples of the WAV EffectCraft wrote, which must be the rate and channels the
/// movie's sound is made in.
fn samples_of(wav: Vec<u8>, audio: &AacSpec) -> Result<Vec<i16>, String> {
    let wrong = |error: MediaError| format!("the rendered sound could not be read: {error}");
    let source = MediaSourceStream::new(Box::new(Cursor::new(wav)), Default::default());
    let mut hint = Hint::new();
    hint.with_extension("wav");
    let probed = symphonia::default::get_probe().format(&hint, source, &FormatOptions::default(), &MetadataOptions::default()).map_err(wrong)?;
    let mut reader = probed.format;
    let track = reader.default_track().ok_or("the rendered sound has no track")?;
    let (id, parameters) = (track.id, track.codec_params.clone());
    if parameters.sample_rate != Some(audio.sample_rate) || parameters.channels.map(|channels| channels.count()) != usize::try_from(audio.channels).ok() {
        return Err("the rendered sound is not in the rate and channels the movie asks for".into());
    }
    let mut decoder = symphonia::default::get_codecs().make(&parameters, &DecoderOptions::default()).map_err(wrong)?;
    let mut samples = Vec::new();
    loop {
        let packet = match reader.next_packet() {
            Ok(packet) => packet,
            Err(MediaError::IoError(error)) if error.kind() == std::io::ErrorKind::UnexpectedEof => break,
            Err(error) => return Err(wrong(error)),
        };
        if packet.track_id() != id {
            continue;
        }
        let decoded = decoder.decode(&packet).map_err(wrong)?;
        let mut buffer = SampleBuffer::<i16>::new(decoded.capacity() as u64, *decoded.spec());
        buffer.copy_interleaved_ref(decoded);
        samples.extend_from_slice(buffer.samples());
    }
    Ok(samples)
}

/// What ends the movie, met on a render thread, where it cannot be returned: by the sink, or by the
/// footage a frame reads.
#[derive(Default)]
pub(crate) struct Failure(Mutex<Option<String>>);

impl Failure {
    /// Keeps the first failure.
    pub(crate) fn set(&self, why: String) {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).get_or_insert(why);
    }

    fn is_set(&self) -> bool {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).is_some()
    }

    pub(crate) fn take(&self) -> Option<String> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).take()
    }
}

fn describe(error: EncodeError) -> String {
    error.to_string()
}

/// The movie being written: shared by the sink's render threads, and taken back when the sub-job ends.
type SharedMovie<B> = Arc<Mutex<Option<Movie<B, BufWriter<File>>>>>;

/// The movie's sound, encoded, and how long mixing and encoding it took.
struct Sound {
    track: AudioTrack,
    seconds: f64,
}

/// Hands picture `index` of `movie` to its encoder, from the Targa frame EffectCraft wrote. The planes are made
/// before the movie is held: the conversion is spread over the threads that render the frames, and one of those
/// that waits for the others takes up more of their work meanwhile. Holding the movie, it could take up another
/// frame of this export, which would wait for the movie for ever. No encoder waits for those threads either: the
/// software one, whose work is spread over threads too, sees to that itself.
fn push<B: Backend>(movie: &Mutex<Option<Movie<B, BufWriter<File>>>>, spec: &VideoSpec, index: u64, targa: &[u8]) -> Result<(), String> {
    let planes = planes_of(targa, spec.width, spec.height)?;
    match movie.lock().unwrap_or_else(PoisonError::into_inner).as_mut() {
        Some(movie) => movie.push_frame(index, planes).map_err(describe),
        None => Err("the movie was already finished".into()),
    }
}

/// The file the movie is written to, its folder made as EffectCraft makes it.
fn create(path: &str) -> Result<BufWriter<File>, String> {
    if let Some(folder) = std::path::Path::new(path).parent().filter(|folder| !folder.as_os_str().is_empty()) {
        std::fs::create_dir_all(folder).map_err(|error| error.to_string())?;
    }
    File::create(path).map(BufWriter::new).map_err(|error| error.to_string())
}

/// EffectCraft's own exporter, with the hardware encoder for the movies a request chose it for.
pub(crate) struct HardwareExporter {
    pooled: PooledExporter,
    choice: HardwareChoice,
}

impl HardwareExporter {
    pub(crate) fn new(choice: HardwareChoice) -> Self {
        Self::over(PooledExporter::new(), choice)
    }

    pub(crate) fn over(pooled: PooledExporter, choice: HardwareChoice) -> Self {
        Self { pooled, choice }
    }

    /// The job through the hardware encoder, as `plan` has it; `None` when it stays with EffectCraft's exporter, in which
    /// case nothing was written and no frame rendered for it.
    fn hardware(&self, plan: &Plan, job: &ExportJob, progress: &mut dyn FnMut(u64, u64) -> bool) -> Option<Result<ExportResult, String>> {
        let started = Instant::now();
        let encoder = Resilient::start(plan.spec).ok()?;
        // The sound first, which is cheap beside the frames: a sound the platform cannot encode declines the
        // job before any frame has rendered.
        let sound = match &plan.audio {
            Some(audio) => match self.sound(plan, audio, job, progress) {
                Ok(Some(sound)) => Some(sound),
                Ok(None) => return None,
                Err(stopped) => return Some(Err(stopped)),
            },
            None => None,
        };
        Some(self.movie(plan, encoder, sound, job, progress, started))
    }

    /// The movie's sound, encoded; `Ok(None)` where the sound cannot be had here (the platform has no AAC
    /// encoder, or EffectCraft's own export of it failed, which its exporter then reports in its own words), and
    /// the job is declined; an error only for a stop, which ends the job.
    fn sound(&self, plan: &Plan, audio: &AacSpec, job: &ExportJob, progress: &mut dyn FnMut(u64, u64) -> bool) -> Result<Option<Sound>, String> {
        let started = Instant::now();
        let encoded = AacEncoder::start(*audio).map_err(describe).and_then(|mut encoder| {
            self.each_piece(plan, audio, job, progress, |samples| encoder.push(samples).map_err(describe))?;
            encoder.finish().map_err(describe)
        });
        match encoded {
            Ok(track) => Ok(Some(Sound { track, seconds: started.elapsed().as_secs_f64() })),
            Err(stopped) if stopped == CANCELLED => Err(stopped),
            Err(_) => Ok(None),
        }
    }

    /// Hands `take` the samples of the movie's sound, a [`PIECE`] at a time, each let go of before the next is mixed.
    fn each_piece(
        &self,
        plan: &Plan,
        audio: &AacSpec,
        job: &ExportJob,
        progress: &mut dyn FnMut(u64, u64) -> bool,
        mut take: impl FnMut(&[i16]) -> Result<(), String>,
    ) -> Result<(), String> {
        let wav = Arc::new(Mutex::new(None));
        let held = wav.clone();
        let exporter = into_memory(Arc::new(move |_, bytes| *held.lock().unwrap_or_else(PoisonError::into_inner) = Some(bytes)));
        for item in plan.sound_items(job.item) {
            // The sound's job reports frames of its own; the movie's progress is its pictures', so this only asks the
            // caller whether to go on.
            self.pooled.run(&exporter, &variant(job, &item, SOUND), &mut |_, _| progress(0, plan.frames))?;
            let bytes = wav.lock().unwrap_or_else(PoisonError::into_inner).take().ok_or("the rendered sound came with no file")?;
            take(&samples_of(bytes, audio)?)?;
        }
        Ok(())
    }

    /// Renders the movie's frames into `sink`, each as it is ready, until `failure` holds one: `sink` is then
    /// handed no more, and the job stops. The footage of a strict job is watched as EffectCraft watches it, over the
    /// project that lets it tell a vector's reads from another layer's ([`vectors_apart`]), and `failure` holds the
    /// first picture it cannot give before the frame that lacks it is ready.
    fn frames(
        &self,
        plan: &Plan,
        job: &ExportJob,
        failure: &Arc<Failure>,
        sink: impl Fn(&str, Vec<u8>) + Send + Sync + 'static,
        progress: &mut dyn FnMut(u64, u64) -> bool,
    ) -> Result<ExportResult, String> {
        let ended = failure.clone();
        let sink = into_memory(Arc::new(move |path: &str, bytes| {
            if !ended.is_set() {
                sink(path, bytes);
            }
        }));
        let item = plan.frames_item(job.item);
        let watched = StrictFootage::new(job.footage, failure);
        let apart = job.strict_footage.then(|| vectors_apart(job.project));
        let frames = variant(job, &item, FRAMES);
        let frames = match &apart {
            Some(project) => ExportJob { project, footage: &watched, ..frames },
            None => frames,
        };
        self.pooled.run(&sink, &frames, &mut |done, total| progress(done, total) && !failure.is_set())
    }

    fn movie<B: Backend + Send + 'static>(
        &self,
        plan: &Plan,
        encoder: B,
        sound: Option<Sound>,
        job: &ExportJob,
        progress: &mut dyn FnMut(u64, u64) -> bool,
        started: Instant,
    ) -> Result<ExportResult, String> {
        let file = create(job.path)?;
        let (track, audio_seconds) = sound.map(|sound| (sound.track, sound.seconds)).unzip();
        let movie = Movie::new(encoder, file, plan.spec, plan.frames, track).map_err(describe)?;
        let movie: SharedMovie<B> = Arc::new(Mutex::new(Some(movie)));
        let failure = Arc::new(Failure::default());
        let names: HashMap<String, u64> =
            (0..plan.frames).map(|index| (sequence_path(FRAMES, plan.first_frame.saturating_add_unsigned(index)), index)).collect();
        let sink = {
            let (movie, failure, spec) = (movie.clone(), failure.clone(), plan.spec);
            move |path: &str, bytes: Vec<u8>| {
                let Some(&index) = names.get(path) else { return failure.set(format!("EffectCraft wrote a file the movie did not ask for: {path}")) };
                if let Err(why) = push(&movie, &spec, index, &bytes) {
                    failure.set(why);
                }
            }
        };
        let rendered = self.frames(plan, job, &failure, sink, progress);
        let finished = match (failure.take(), rendered) {
            (Some(why), _) => Err(why),
            (None, Err(why)) => Err(why),
            (None, Ok(frames)) => match movie.lock().unwrap_or_else(PoisonError::into_inner).take() {
                Some(movie) => movie.finish().map(|done| (done, frames.timing)).map_err(describe),
                None => Err("the movie was already finished".into()),
            },
        };
        match finished {
            Ok((done, timing)) => {
                let seconds = started.elapsed().as_secs_f64();
                let encoder = plan.encoder_line(&job.item.output, done.frames, done.taken_over_at);
                Ok(ExportResult {
                    path: job.path.to_string(),
                    frames: done.frames,
                    width: plan.spec.width,
                    height: plan.spec.height,
                    bytes: done.bytes,
                    seconds,
                    audio: plan.audio.is_some(),
                    timing: timing.map(|frames_job| movie_timing(frames_job, done.frames, seconds, audio_seconds, encoder)),
                    ..ExportResult::default()
                })
            }
            Err(why) => {
                // The `Exporter` contract: a job that stops or fails removes the file it opened.
                let _ = std::fs::remove_file(job.path);
                Err(if why == CANCELLED { CANCELLED.to_string() } else { why })
            }
        }
    }
}

impl Exporter for HardwareExporter {
    fn formats(&self) -> Vec<OutputFormat> {
        self.pooled.formats()
    }

    fn supports_skip_existing(&self, settings: &RenderSettings) -> bool {
        self.pooled.supports_skip_existing(settings)
    }

    fn export(&self, job: &ExportJob, progress: &mut dyn FnMut(u64, u64) -> bool) -> Result<ExportResult, String> {
        // The memory is asked before either path starts anything: the hardware path starts the device's
        // encoder, encodes the sound and makes the movie's file and folder before its frames reach the
        // pool, so a frame the memory refuses is refused here, before any of that. What its sound takes is asked for
        // with the frames, since nothing is weighed again after this: an export the device declines keeps that part
        // until it ends, unused.
        let plan = self.choice.chosen().then(|| Plan::of(job).ok()).flatten();
        let frame = frame_of(job, progress)?;
        let sound = plan.as_ref().map_or(0, |plan| plan.sound_beside(frame.as_ref().map_or(0, frame_need)));
        let admitted = Self::over(self.pooled.admit(frame.as_ref(), sound, progress)?, self.choice.clone());
        if let Some(plan) = plan.filter(|_| admitted.pooled.may_hold(sound))
            && let Some(done) = admitted.hardware(&plan, job, progress)
        {
            return done;
        }
        admitted.pooled.export(job, progress)
    }

    /// Both paths render on the pool's threads while this one waits, so there is nothing to await.
    fn export_async<'a>(&'a self, job: &'a ExportJob<'a>, progress: &'a mut dyn FnMut(u64, u64) -> bool) -> LocalFuture<'a, Result<ExportResult, String>> {
        Box::pin(async move { self.export(job, progress) })
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::sync::atomic::AtomicUsize;
    use std::sync::mpsc::Receiver;
    use std::time::Duration;

    use craftbridge_media::{Failover, Packet, Software, SoftwareEncoder};
    use effectcraft_engine::project::render_queue::{AudioFormat, ProxyUse};
    use effectcraft_engine::project::{Comp, Footage, FootageKind, FrameBlend, ItemId, ItemKind, Layer, LayerId, LayerSource, Project, Property, Proxy, Value};
    use effectcraft_render::memory::Accountant;
    use effectcraft_render::{EvalCtx, ExprHost, FootageSource, Image};
    use effectcraft_time::{FrameRate, Tick};
    use image::ImageEncoder;
    use serde_json::json;

    use super::*;
    use crate::exporter::tests::{
        Cache, HANGS_AFTER, ITEM, WITHIN, claimed, counted, ending, phone, project_of, project_with_comp, recording, with_job, with_job_at,
    };
    use crate::frame_need::tests::{Clock, layers};
    use crate::session::tests::backend_running;

    /// The plan the job for `item` over a `width` by `height` composition gets.
    fn plan_of(width: u32, height: u32, change: impl FnOnce(&mut RenderQueueItem)) -> Result<Plan, Decline> {
        let (project, mut item) = project_with_comp(width, height);
        change(&mut item);
        with_job(&project, &item, Plan::of)
    }

    #[test]
    fn an_h264_job_is_planned_from_its_item_as_effectcrafts_encoder_is_set_up() {
        let plan = plan_of(1920, 1080, |_| {}).unwrap();
        assert_eq!(
            plan.spec,
            VideoSpec {
                codec: VideoCodec::H264,
                width: 1920,
                height: 1080,
                rate_num: 10,
                rate_den: 1,
                rate_control: RateControl::Bitrate { kbps: 10_000 },
                keyframe_interval: 20,
                colour: ColourCodes { primaries: 1, transfer: 1, matrix: 1 },
            }
        );
        assert_eq!((plan.frames, plan.first_frame, plan.audio, plan.channels), (10, 0, None, Channels::Rgb));
    }

    #[test]
    fn a_frame_is_planned_at_the_coded_size_which_rounds_odd_sides_down() {
        let plan = plan_of(1921, 1081, |_| {}).unwrap();
        assert_eq!((plan.spec.width, plan.spec.height), (1920, 1080));
        let plan = plan_of(1920, 1080, |item| {
            item.settings.resolution = 0.5;
        })
        .unwrap();
        assert_eq!((plan.spec.width, plan.spec.height), (960, 540));
    }

    #[test]
    fn an_hevc_job_follows_its_rate_control_bitrate_and_key_frame_interval() {
        let bitrate = plan_of(64, 64, |item| {
            item.output.format = OutputFormat::Hevc;
            item.output.bitrate_kbps = 4000;
            item.output.keyframe_interval = 7;
        })
        .unwrap();
        assert_eq!((bitrate.spec.codec, bitrate.spec.rate_control, bitrate.spec.keyframe_interval), (VideoCodec::Hevc, RateControl::Bitrate { kbps: 4000 }, 7));
        let quality = plan_of(64, 64, |item| {
            item.output.format = OutputFormat::Hevc;
            item.output.codec.rate_control = RateControlMode::Quality;
            item.output.codec.quality = 80;
        })
        .unwrap();
        assert_eq!(quality.spec.rate_control, RateControl::Quality { percent: 80 });
        // H.264 has no constant-quality mode, so its rate control is the bit rate whatever the module says.
        let h264 = plan_of(64, 64, |item| {
            item.output.codec.rate_control = RateControlMode::Quality;
            item.output.keyframe_interval = 7;
        })
        .unwrap();
        assert_eq!(h264.spec.keyframe_interval, 20, "H.264 keys every two seconds, as EffectCraft's encoder does");
        assert_eq!(h264.spec.rate_control, RateControl::Bitrate { kbps: 10_000 });
    }

    #[test]
    fn every_format_but_h264_and_hevc_stays_with_effectcrafts_exporter() {
        for format in OutputFormat::ALL {
            match plan_of(64, 64, |item| item.output.format = format) {
                Ok(_) => assert!(matches!(format, OutputFormat::H264 | OutputFormat::Hevc), "{format:?}"),
                Err(words) => {
                    assert!(!matches!(format, OutputFormat::H264 | OutputFormat::Hevc), "{format:?}");
                    assert_eq!(words, "only H.264 and HEVC movies are encoded in hardware");
                }
            }
        }
    }

    #[test]
    fn what_the_hardware_encoder_does_not_take_stays_with_effectcrafts_exporter() {
        let hevc = |change: fn(&mut OutputModule)| {
            plan_of(64, 64, move |item| {
                item.output.format = OutputFormat::Hevc;
                change(&mut item.output);
            })
        };
        let words = "the hardware encoder takes HEVC at the Main profile and the level it picks";
        assert_eq!(hevc(|output| output.codec.profile = CodecProfile::Main10).unwrap_err(), words);
        assert_eq!(hevc(|output| output.codec.level = Some(41)).unwrap_err(), words);
        assert!(hevc(|_| {}).is_ok());
        // The Main 10 and level rules are HEVC's: H.264 reads neither.
        assert!(plan_of(64, 64, |item| item.output.codec.profile = CodecProfile::Main10).is_ok());
    }

    #[test]
    fn what_a_memory_sink_cannot_give_stays_with_effectcrafts_exporter() {
        let words = "skipping existing files, storage overflow and a render log stay with EffectCraft's exporter";
        assert_eq!(plan_of(64, 64, |item| item.settings.skip_existing = true).unwrap_err(), words);
        assert_eq!(plan_of(64, 64, |item| item.log = RenderLog::PlusSettings).unwrap_err(), words);
        assert_eq!(plan_of(64, 64, |item| item.log = RenderLog::PlusPerFrameInfo).unwrap_err(), words);
        // Overflow is on by default and only a session with a storage hook ever uses it.
        assert!(plan_of(64, 64, |item| item.settings.storage_overflow = true).is_ok());
    }

    #[test]
    fn a_job_that_asks_for_overflow_through_a_storage_hook_stays_with_effectcrafts_exporter() {
        struct Quota;
        impl effectcraft_engine::project::render_queue::StorageQuota for Quota {
            fn has_room(&self, _: &str, _: u64) -> bool {
                true
            }
        }
        let (project, item) = project_with_comp(64, 64);
        let footage = effectcraft_media::MediaPool::new();
        let job = ExportJob {
            strict_footage: false,
            stop: None,
            project: &project,
            footage: &footage,
            expr: None,
            staged_timeline: false,
            item: &item,
            accel: None,
            path: "out.mp4",
            storage: Some(&Quota),
            label: String::new(),
            nested_switches: false,
            caches: None,
            renderer: None,
            gpu_frames: None,
            cache_budget: None,
        };
        assert_eq!(Plan::of(&job).unwrap_err(), "skipping existing files, storage overflow and a render log stay with EffectCraft's exporter");
    }

    #[test]
    fn a_job_without_a_composition_stays_with_effectcrafts_exporter() {
        assert_eq!(plan_of(64, 64, |item| item.comp = effectcraft_engine::project::ItemId(9999)).unwrap_err(), "the job names no composition");
    }

    #[test]
    fn the_sound_is_planned_from_the_module_and_the_comp() {
        let on = plan_of(64, 64, |item| item.output.audio = AudioOutput::On).unwrap();
        assert_eq!(on.audio, Some(AacSpec { sample_rate: 48_000, channels: 2 }));
        let mono = plan_of(64, 64, |item| {
            item.output.audio = AudioOutput::On;
            item.output.audio_channels = 1;
            item.output.audio_sample_rate = 44_100;
        })
        .unwrap();
        assert_eq!(mono.audio, Some(AacSpec { sample_rate: 44_100, channels: 1 }));
        assert_eq!(plan_of(64, 64, |item| item.output.audio = AudioOutput::Off).unwrap().audio, None);
        assert_eq!(plan_of(64, 64, |item| item.output.audio = AudioOutput::Auto).unwrap().audio, None, "a comp with no sound has none");
        // A rate is held to EffectCraft's own range before it is checked.
        let low = plan_of(64, 64, |item| {
            item.output.audio = AudioOutput::On;
            item.output.audio_sample_rate = 100;
        })
        .unwrap();
        assert_eq!(low.audio, Some(AacSpec { sample_rate: 8_000, channels: 2 }));
    }

    #[test]
    fn a_sound_the_aac_encoder_cannot_take_stays_with_effectcrafts_exporter() {
        let odd = plan_of(64, 64, |item| {
            item.output.audio = AudioOutput::On;
            item.output.audio_sample_rate = 45_000;
        });
        assert_eq!(odd.unwrap_err(), "the sound is one the AAC encoder cannot take");
    }

    #[test]
    fn an_rgba_movie_is_rendered_as_rgb_and_an_alpha_matte_stays_one() {
        assert_eq!(plan_of(64, 64, |item| item.output.channels = Channels::Rgba).unwrap().channels, Channels::Rgb);
        assert_eq!(plan_of(64, 64, |item| item.output.channels = Channels::Alpha).unwrap().channels, Channels::Alpha);
    }

    #[test]
    fn the_colour_tags_follow_the_output_space_as_effectcrafts_movies_do() {
        let tagged = |output_space: Option<ColorSpace>, channels| {
            let settings = ProjectSettings { working_space: output_space.map(|_| ColorSpace::Srgb), output_space, ..ProjectSettings::default() };
            let codes = colour_codes(&settings, channels);
            (codes.primaries, codes.transfer, codes.matrix)
        };
        assert_eq!(tagged(None, Channels::Rgb), (1, 1, 1));
        for (space, expected) in [
            (ColorSpace::Srgb, (1, 1, 1)),
            (ColorSpace::Rec709, (1, 1, 1)),
            (ColorSpace::Rec2020, (9, 1, 1)),
            (ColorSpace::DisplayP3, (12, 13, 1)),
            (ColorSpace::Rec2100Pq, (9, 16, 1)),
            (ColorSpace::Rec2100Hlg, (9, 18, 1)),
            (ColorSpace::AcesCg, (2, 8, 1)),
            (ColorSpace::Aces2065, (2, 8, 1)),
        ] {
            assert_eq!(tagged(Some(space), Channels::Rgb), expected, "{space:?}");
        }
        assert_eq!(tagged(Some(ColorSpace::Rec2100Pq), Channels::Alpha), (1, 1, 1), "an alpha matte is not in the output space");
        let unmanaged = ProjectSettings { working_space: None, output_space: Some(ColorSpace::Rec2020), ..ProjectSettings::default() };
        assert_eq!(colour_codes(&unmanaged, Channels::Rgb).primaries, 1, "only a working space converts to the output space");
    }

    #[test]
    fn the_frames_job_is_the_item_as_a_targa_sequence_of_the_movies_channels_with_no_sound() {
        let (_, mut item) = project_with_comp(64, 64);
        item.output.audio = AudioOutput::On;
        item.output.channels = Channels::Rgba;
        item.extra_outputs.push(OutputModule::default());
        let plan = plan_of(64, 64, |_| {}).unwrap();
        let frames = plan.frames_item(&item);
        assert_eq!(frames.output.format, OutputFormat::TargaSequence);
        assert_eq!((frames.output.channels, frames.output.audio), (Channels::Rgb, AudioOutput::Off));
        assert!(frames.extra_outputs.is_empty());
        assert_eq!(
            (frames.comp, frames.settings.clone(), frames.output.crop, frames.output.resize),
            (item.comp, item.settings.clone(), item.output.crop, item.output.resize)
        );
    }

    #[test]
    fn the_sound_job_is_the_item_as_a_wav_of_sixteen_bit_samples_in_the_movies_rate_and_channels() {
        let (_, mut item) = project_with_comp(64, 64);
        item.output.audio_format = AudioFormat::F32;
        item.output.audio_sample_rate = 44_100;
        item.output.audio_channels = 1;
        item.output.audio = AudioOutput::Off;
        let sounds: Vec<_> = plan_of(64, 64, |_| {}).unwrap().sound_items(&item).collect();
        let [sound] = sounds.as_slice() else { panic!("a second of sound is one piece, not {}", sounds.len()) };
        assert_eq!((sound.output.format, sound.output.audio_format, sound.output.audio), (OutputFormat::Wav, AudioFormat::S16, AudioOutput::On));
        assert_eq!((sound.output.audio_sample_rate, sound.output.audio_channels), (44_100, 1));
        assert_eq!(sound.settings.time_span, TimeSpan::Custom { start: Tick::ZERO, end: Tick(TICKS_PER_SECOND) });
    }

    /// The samples of the movie `job` asks for, each piece of them apart.
    fn pieces_of(job: &ExportJob) -> Vec<Vec<i16>> {
        let plan = Plan::of(job).unwrap();
        let mut pieces = Vec::new();
        let exporter = HardwareExporter::new(HardwareChoice::default());
        exporter
            .each_piece(&plan, plan.audio.as_ref().unwrap(), job, &mut |_, _| true, |samples| {
                pieces.push(samples.to_vec());
                Ok(())
            })
            .unwrap();
        pieces
    }

    /// The samples of `job`, a WAV, as EffectCraft makes them in one pass.
    fn samples_in_one_pass(job: &ExportJob, audio: &AacSpec) -> Vec<i16> {
        let wav = Arc::new(Mutex::new(Vec::new()));
        let held = wav.clone();
        into_memory(Arc::new(move |_, bytes| *held.lock().unwrap() = bytes)).export(job, &mut |_, _| true).unwrap();
        let bytes = std::mem::take(&mut *wav.lock().unwrap());
        samples_of(bytes, audio).unwrap()
    }

    /// The sound is a tone through a delay whose echoes go on for longer than EffectCraft follows them back, so each
    /// sample hangs on where the second it is mixed in begins; from a time that is no whole sample to the middle of a
    /// third piece.
    #[test]
    fn a_sound_made_in_pieces_is_the_sound_of_one_pass() {
        let mut backend = backend_running([
            ("comp.new", serde_json::json!({"name": "A", "width": 16, "height": 16, "duration": 30, "frameRate": 10})),
            ("layer.newSolid", serde_json::json!({"name": "S", "color": "#336699"})),
            ("effect.apply", serde_json::json!({"comp": 1, "layers": ["S"], "effect": "ec.audio.tone"})),
            ("prop.set", serde_json::json!({"comp": 1, "layer": "S", "path": "effects/#1/level", "value": 5})),
            ("effect.apply", serde_json::json!({"comp": 1, "layers": ["S"], "effect": "ec.audio.delay"})),
            ("prop.set", serde_json::json!({"comp": 1, "layer": "S", "path": "effects/#2/feedback", "value": 90})),
        ]);
        let project = backend.session().unwrap().project.clone();
        let (start, end) = (Tick(TICKS_PER_SECOND / 3), Tick(24 * TICKS_PER_SECOND + 12_345));
        let mut item = RenderQueueItem::new(1, ItemId(1));
        item.settings.time_span = TimeSpan::Custom { start, end };
        item.output.audio_sample_rate = 44_100;
        let pieces = with_job(&project, &item, pieces_of);
        item.output.format = OutputFormat::Wav;
        item.output.audio_format = AudioFormat::S16;
        let once = with_job(&project, &item, |job| samples_in_one_pass(job, &AacSpec { sample_rate: 44_100, channels: 2 }));
        assert!(once.iter().any(|sample| sample.unsigned_abs() > 1000), "the sound is silent, so its pieces show nothing");
        assert!(pieces.concat() == once, "the pieces are not the sound of one pass");
        assert_eq!(pieces.iter().map(Vec::len).collect::<Vec<_>>(), [882_000, 882_000, once.len() - 2 * 882_000]);
    }

    #[test]
    fn a_stop_between_two_pieces_of_the_sound_ends_the_movie() {
        let (project, mut item) = project_with_comp(16, 16);
        item.output.audio = AudioOutput::On;
        let stopped = with_job(&project, &item, |job| {
            let plan = Plan::of(job).unwrap();
            HardwareExporter::new(HardwareChoice::default()).sound(&plan, &plan.audio.unwrap(), job, &mut |_, _| false).map(|sound| sound.is_some())
        });
        // Where the platform encodes no sound there is none to stop.
        let encodes = AacEncoder::start(AacSpec { sample_rate: 48_000, channels: 2 }).is_ok();
        assert_eq!(stopped, if encodes { Err(CANCELLED.to_string()) } else { Ok(false) });
    }

    /// A movie of a second of sound, which is made before its first frame, and whose track stays until its last. A small
    /// frame needs less than making the sound does, and a large one more, and the two are never there together. At the byte
    /// where the greater of them fits beside the track the device encodes the movie, and all of it is claimed, so that no
    /// other export counts on any of it. Below that byte the export goes to EffectCraft's exporter.
    #[test]
    fn a_movie_is_let_in_with_its_sound_or_goes_to_effectcrafts_exporter() {
        const MAKING: u64 = MAKING_SOUND * 48_000;
        // A frame of 1280 by 1280 holds 16 bytes a pixel four times.
        const LARGE: u64 = 1280 * 1280 * 16 * 4;
        const { assert!(MAKING < LARGE, "the large frame needs more than making the sound takes") };
        // 47 units of 1,024 samples hold a second at 48 kHz, and the encoder's priming is within three more.
        const TRACK: u64 = 50 * (854 + 427 + 64);
        type Figure = fn() -> Result<u64, String>;
        let figures: [(u32, Figure, bool); 4] = [
            (64, || Ok(MAKING + TRACK), true),
            (64, || Ok(MAKING + TRACK - 1), false),
            (1280, || Ok(LARGE + TRACK), true),
            (1280, || Ok(LARGE + TRACK - 1), false),
        ];
        let scratch = tempfile::tempdir().expect("a scratch folder");
        for (side, figure, fits) in figures {
            let (project, mut item) = project_with_comp(side, side);
            item.output.audio = AudioOutput::On;
            let plan = with_job(&project, &item, Plan::of).unwrap();
            let encodes = Resilient::start(plan.spec).is_ok() && AacEncoder::start(plan.audio.unwrap()).is_ok();
            let (inner, choice) = (recording(1), HardwareChoice::default());
            let exporter = HardwareExporter::over(PooledExporter::over(inner.clone(), figure), choice.clone());
            if fits {
                let frame = with_job(&project, &item, counted).expect("a movie has frames");
                let sound = plan.sound_beside(frame_need(&frame));
                let admitted = exporter.pooled.admit(Some(&frame), sound, &mut |_, _| true).expect("it fits");
                assert_eq!(claimed(&admitted) as u64, figure().unwrap(), "what another export finds claimed, for frames of {side}");
            }
            let _chosen = choice.scope(true);
            let path = scratch.path().join(format!("{side}-{fits}.mp4"));
            with_job_at(&project, &item, None, path.to_str().expect("a scratch path is text"), |job| exporter.export(job, &mut |_, _| true))
                .expect("a movie whose frame fits is not refused");
            let by_the_device = fits && encodes;
            assert_eq!((path.exists(), inner.exports()), (by_the_device, usize::from(!by_the_device)), "frames of {side}, where the sound fits: {fits}");
        }
        let beside = |audio, rate| plan_of(64, 64, |item| (item.output.audio, item.output.audio_sample_rate) = (audio, rate)).unwrap().sound_beside(0);
        assert_eq!(beside(AudioOutput::Off, 48_000), 0, "a movie without sound asks for none");
        assert!(beside(AudioOutput::On, 96_000) > 2 * MAKING, "a second at twice the rate takes twice as much to make");
    }

    /// `body` with each way a job comes to have its frames counted: EffectCraft's exporter alone, and the hardware path as it
    /// takes the job, leaves it to that exporter, or was never chosen. The job is of twenty frames, each of which asks
    /// `clock` once as it is counted, and it has sound, which the device has no room for where the path leaves it. What the
    /// body is given last is how many exports EffectCraft's exporter was handed.
    fn counted_by_each_path(clock: &Clock, mut body: impl FnMut(&str, &dyn Exporter, &ExportJob, &dyn Fn() -> usize)) {
        let expression = json!({"comp": "Main", "layer": "A", "path": "effects/#1/blurriness", "expression": "time * 10"});
        let (project, mut item) = project_of([layers((64, 64), &[("ec.blur.gaussian", &[])]), vec![("prop.setExpression", expression)]].concat());
        item.output.audio = AudioOutput::On;
        type Figure = fn() -> Result<u64, String>;
        let (plenty, too_little): (Figure, Figure) = (|| Ok(1 << 40), || Ok(1 << 20));
        for (path, chosen, figure) in
            [("alone", None, plenty), ("taken", Some(true), plenty), ("left", Some(true), too_little), ("not chosen", Some(false), plenty)]
        {
            let (inner, choice, scratch) = (recording(1), HardwareChoice::default(), tempfile::tempdir().expect("a scratch folder"));
            let pooled = PooledExporter::over(inner.clone(), figure);
            let hardware = HardwareExporter::over(pooled.clone(), choice.clone());
            let _chosen = choice.scope(chosen == Some(true));
            let exporter: &dyn Exporter = if chosen.is_some() { &hardware } else { &pooled };
            let movie = scratch.path().join("out.mp4");
            with_job_at(&project, &item, None, movie.to_str().expect("a scratch path is text"), |job| {
                body(path, exporter, &ExportJob { expr: Some(clock), label: job.label.clone(), ..*job }, &|| inner.exports());
            });
        }
    }

    /// A long job's frames take seconds to count, in which nothing of it is there yet that a stop could end.
    #[test]
    fn a_stop_is_heard_between_two_frames_as_they_are_counted_whichever_path_counts_them() {
        // Longer than a count goes on without looking whether it is still wanted.
        let clock = Clock::that_takes(Duration::from_millis(60));
        counted_by_each_path(&clock, |path, exporter, job, exports| {
            let (before, mut reports) = (clock.asked(), Vec::new());
            let ended = exporter.export(job, &mut |done, total| {
                reports.push((done, total));
                reports.len() < 3
            });
            assert_eq!(ended.expect_err("the third answer stops it"), CANCELLED, "{path}");
            assert_eq!((clock.asked() - before, reports), (3, vec![(0, 0); 3]), "{path}: the frames counted, and what was reported");
            assert_eq!((exports(), Path::new(job.path).exists()), (0, false), "{path}: nothing was started");
        });
    }

    #[test]
    fn the_frames_of_a_job_are_counted_once_whichever_path_makes_its_movie() {
        let clock = Clock::default();
        counted_by_each_path(&clock, |path, exporter, job, exports| {
            // A device that takes the job draws its frames, and asks again for that.
            if path == "taken" && Resilient::start(Plan::of(job).unwrap().spec).is_ok() {
                return;
            }
            let before = clock.asked();
            exporter.export(job, &mut |_, _| true).expect("the export runs");
            assert_eq!((clock.asked() - before, exports()), (20, 1), "{path}: the frames counted, and the exports of EffectCraft's exporter");
        });
    }

    /// Counting a long job takes seconds, and every asking of it is a report the app must handle. So a stop is offered
    /// about twenty times a second while the frames are counted, not once a frame however fast they are counted.
    #[test]
    fn a_long_count_offers_a_stop_about_twenty_times_a_second() {
        use std::time::Instant;
        // Two hundred frames, each of which asks the clock once and is answered three milliseconds later.
        let clock = Clock::that_takes(Duration::from_millis(3));
        let steps = vec![
            ("comp.new", json!({"name": "Main", "width": 64, "height": 64, "duration": 20, "frameRate": 10})),
            ("layer.newSolid", json!({"comp": "Main", "name": "A", "color": "#ff8040", "width": 64, "height": 64})),
            ("effect.apply", json!({"comp": "Main", "layers": ["A"], "effect": "ec.blur.gaussian"})),
            ("prop.setExpression", json!({"comp": "Main", "layer": "A", "path": "effects/#1/blurriness", "expression": "time * 10"})),
        ];
        let (project, item) = project_of(steps);
        let inner = recording(1);
        let pooled = PooledExporter::over(inner.clone(), || Ok(1u64 << 40));
        let scratch = tempfile::tempdir().expect("a scratch folder");
        let movie = scratch.path().join("long.mp4");
        let (started, mut offered) = (Instant::now(), 0);
        let answered = with_job_at(&project, &item, None, movie.to_str().expect("the scratch path is text"), |job| {
            pooled.export(&ExportJob { expr: Some(&clock), label: job.label.clone(), ..*job }, &mut |_, _| {
                offered += 1;
                true
            })
        });
        let seconds = started.elapsed().as_secs_f64();
        answered.expect("the export runs");
        assert!(seconds > 0.4, "the count ran no longer than {seconds:.2} seconds, which stops nothing testing");
        // The same again to spare over the frames, and no faster than one asking every fifty milliseconds.
        assert!((seconds * 5.0..=seconds * 25.0).contains(&(offered as f64)), "{offered} stops offered of a count of {seconds:.2} seconds");
        assert_eq!(inner.exports(), 1, "and the export ran once the count had run");
    }

    #[test]
    fn a_sub_job_is_the_job_with_another_item_and_path() {
        let (project, item) = project_with_comp(64, 64);
        let other = RenderQueueItem::new(2, item.comp);
        with_job(&project, &item, |job| {
            let sub = variant(job, &other, "elsewhere.wav");
            assert_eq!((sub.item.id, sub.path, sub.label.as_str(), sub.nested_switches), (2, "elsewhere.wav", "#1 A", false));
        });
    }

    #[test]
    fn a_sub_job_keeps_the_jobs_stop_and_timeline_and_hands_each_frame_on_as_it_renders() {
        let (project, item) = project_with_comp(64, 64);
        let stop = AtomicBool::new(false);
        with_job(&project, &item, |job| {
            let strict = ExportJob { strict_footage: true, stop: Some(&stop), staged_timeline: true, label: job.label.clone(), ..*job };
            let sub = variant(&strict, &item, FRAMES);
            assert!(sub.stop.is_some_and(|held| std::ptr::eq(held, &stop)) && sub.staged_timeline, "the sub-job lost the job's stop or its timeline");
            assert!(!sub.strict_footage, "a strict sub-job holds every frame from the encoder until it has rendered them all");
        });
    }

    /// The rate of the test movies, whose composition lasts a second.
    const TEN_A_SECOND: FrameRate = FrameRate { num: 10, den: 1 };

    /// A frame no test's movie reaches.
    const NEVER: i64 = 100;

    /// Footage that gives a white picture but at the times of the frames `gone` of a test's ten, where it gives
    /// none, `why` being its reason, and that draws no vector at a layer's own scale. With `once`, a read that
    /// fails gives its picture the second time.
    struct Fails {
        gone: std::ops::Range<i64>,
        why: Option<&'static str>,
        once: Option<Mutex<std::collections::HashSet<Tick>>>,
    }

    impl Fails {
        /// Footage that gives none from the frame `from` on.
        fn from(from: i64, why: Option<&'static str>) -> Self {
            Self { gone: from..NEVER, why, once: None }
        }
    }

    impl FootageSource for Fails {
        fn frame(&self, _: ItemId, footage: &Footage, t: Tick) -> Option<Arc<Image>> {
            let gone = TEN_A_SECOND.tick_of(self.gone.start)..TEN_A_SECOND.tick_of(self.gone.end);
            let fails = gone.contains(&t) && self.once.as_ref().is_none_or(|read| read.lock().unwrap().insert(t));
            (!fails).then(|| Arc::new(Image::filled(footage.width, footage.height, [1.0; 4])))
        }
        fn problem(&self, _: &Footage) -> Option<String> {
            self.why.map(str::to_string)
        }
    }

    /// Footage that gives nothing, whose reads are called off once two were made: as the first is made again.
    #[derive(Default)]
    struct CalledOff(AtomicUsize);

    impl FootageSource for CalledOff {
        fn frame(&self, _: ItemId, _: &Footage, _: Tick) -> Option<Arc<Image>> {
            self.0.fetch_add(1, Ordering::Relaxed);
            None
        }
        fn called_off(&self) -> bool {
            self.0.load(Ordering::Relaxed) >= 2
        }
    }

    /// A file of one second at the test movies' ten frames each.
    fn file(path: &str, kind: FootageKind, codec: &str) -> Footage {
        let duration = Tick::from_seconds_f64(1.0);
        Footage {
            path: path.into(),
            kind,
            codec: codec.into(),
            width: 64,
            height: 64,
            has_video: true,
            frame_rate: TEN_A_SECOND,
            duration,
            ..Footage::default()
        }
    }

    /// A project whose one layer shows `footage` from the frame `enters` on, continuously rasterised where
    /// `continuous`, with `proxy` in its place where there is one, and the item that renders it. EffectCraft
    /// keeps a still picture from one frame to the next, so one that must fail part way enters there.
    fn showing(footage: Footage, enters: i64, continuous: bool, proxy: Option<Footage>) -> (Project, RenderQueueItem) {
        let mut backend = effectcraft_automation::Backend::headless(effectcraft_engine::Session::default());
        backend.exec("comp.new", serde_json::json!({"name": "A", "width": 64, "height": 64, "duration": 1, "frameRate": 10})).unwrap();
        backend.exec("layer.newSolid", serde_json::json!({"name": "Shown"})).unwrap();
        let mut project = Project::clone(&backend.session().unwrap().project);
        let comp = project.comps().next().map(|(id, _)| *id).unwrap();
        let layer = &mut project.comp_mut(comp).unwrap().layers[0];
        layer.switches.collapse = continuous;
        layer.in_point = TEN_A_SECOND.tick_of(enters);
        let LayerSource::Solid { item } = layer.source else { panic!("a solid's layer shows a solid") };
        layer.source = LayerSource::Footage { item };
        let shown = project.item_mut(item).unwrap();
        shown.kind = ItemKind::Footage(footage);
        shown.proxy = proxy.map(|footage| Box::new(Proxy { footage, enabled: true }));
        let mut queued = RenderQueueItem::new(1, comp);
        queued.settings.proxy_use = ProxyUse::UseAll;
        (project, queued)
    }

    /// The job for `item` over `project`, its footage read from `footage`, `strict` or not, handed to `body`.
    fn with_footage<R>(project: &Project, item: &RenderQueueItem, footage: &dyn FootageSource, strict: bool, body: impl FnOnce(&ExportJob) -> R) -> R {
        with_job(project, item, |job| body(&ExportJob { footage, strict_footage: strict, label: job.label.clone(), ..*job }))
    }

    /// The number of the frame a test's sink is handed as `path`.
    fn number_of(path: &str) -> i64 {
        (0..10).find(|index| sequence_path(FRAMES, *index) == path).unwrap()
    }

    /// What the hardware path's frames come to: the frames its encoder is handed, by their numbers, and what
    /// ended the movie.
    fn frames_of(job: &ExportJob) -> (Vec<(i64, Vec<u8>)>, Option<String>) {
        let taken = Arc::new(Mutex::new(Vec::new()));
        let (failure, held) = (Arc::new(Failure::default()), taken.clone());
        let sink = move |path: &str, bytes| {
            held.lock().unwrap().push((number_of(path), bytes));
        };
        let exporter = HardwareExporter::new(HardwareChoice::default());
        let rendered = exporter.frames(&Plan::of(job).unwrap(), job, &failure, sink, &mut |_, _| true);
        let why = failure.take();
        assert_eq!(rendered.err(), why.as_ref().map(|_| CANCELLED.to_string()), "the frames' job stops exactly where one failed");
        let mut frames = std::mem::take(&mut *taken.lock().unwrap());
        frames.sort();
        (frames, why)
    }

    /// What EffectCraft's own encoders make of `job`.
    fn effectcrafts_export(job: &ExportJob) -> Result<ExportResult, String> {
        into_memory(Arc::new(|_, _| ())).export(job, &mut |_, _| true)
    }

    /// The refusal EffectCraft's own encoders answer `job` with, or `None` for a movie.
    fn effectcrafts_refusal(job: &ExportJob) -> Option<String> {
        effectcrafts_export(job).err()
    }

    /// Holds the frames of a strict job for `item`, whose footage gives no picture from the time of the frame
    /// `from` on, to what EffectCraft's own encoders make of the job: the refusal `words`.
    fn stops_with(words: &str, from: i64, what: &str, (project, item): &(Project, RenderQueueItem)) {
        let (whole, none) = with_footage(project, item, &Fails::from(NEVER, None), true, frames_of);
        assert_eq!((whole.len(), none), (10, None), "{what}: footage that reads is a movie");
        with_footage(project, item, &Fails::from(from, Some("it is damaged")), true, |job| {
            assert_eq!(effectcrafts_refusal(job).as_deref(), Some(words), "{what}: EffectCraft's own words");
            let (frames, why) = frames_of(job);
            assert_eq!(why.as_deref(), Some(words), "{what}: the hardware path renders on, or stops in words of its own");
            assert!(frames.iter().all(|frame| whole.contains(frame)), "{what}: the encoder was handed a frame without its picture");
        });
    }

    /// Holds the frames of a job for `item` to the whole movie EffectCraft's own encoders make of it, each of
    /// the two over a source of its own, `theirs` and `ours`. Whether every frame shows the footage.
    fn renders_on_past(what: &str, [theirs, ours]: [&dyn FootageSource; 2], strict: bool, (project, item): &(Project, RenderQueueItem)) -> bool {
        with_footage(project, item, theirs, strict, |job| assert_eq!(effectcrafts_refusal(job), None, "{what}"));
        let (whole, _) = with_footage(project, item, &Fails::from(NEVER, None), strict, frames_of);
        let (frames, why) = with_footage(project, item, ours, strict, frames_of);
        assert_eq!((frames.len(), why), (10, None), "{what}: a frame is missing");
        frames == whole
    }

    #[test]
    fn a_strict_jobs_frames_stop_at_the_picture_and_in_the_words_effectcrafts_encoders_stop_with() {
        let movie = |path| file(path, FootageKind::Video, "ProRes");
        let still = |path| file(path, FootageKind::Still, "PNG");
        let vector = || file("art.svg", FootageKind::Still, "SVG");
        for (what, footage, enters, continuous, proxy, words) in [
            ("a movie", movie("clip.mov"), 0, false, None, "Could not decode clip.mov: it is damaged"),
            ("a movie that stands for a picture", still("photo.png"), 0, false, Some(movie("proxy.mov")), "Could not decode proxy.mov: it is damaged"),
            ("a vector", vector(), 5, false, None, "Could not decode art.svg: it is damaged"),
            ("a continuously rasterised vector", vector(), 5, true, None, "Could not draw or decode art.svg"),
            ("one whose proxy is a movie", vector(), 0, true, Some(movie("proxy.mov")), "Could not draw art.svg or decode its proxy proxy.mov"),
            ("one whose proxy is a picture", vector(), 5, true, Some(still("proxy.png")), "Could not draw art.svg or decode its proxy proxy.png"),
        ] {
            stops_with(words, 5, what, &showing(footage, enters, continuous, proxy));
        }
    }

    #[test]
    fn a_blends_neighbour_and_a_compositions_proxy_stop_a_strict_jobs_frames_too() {
        let clip = || file("clip.mov", FootageKind::Video, "ProRes");
        let words = "Could not decode clip.mov: it is damaged";
        // The last frame falls between two of the footage's, at 0.875 and 1 s, and only the later fails.
        let mut blended = showing(Footage { frame_rate: FrameRate { num: 8, den: 1 }, ..clip() }, 0, false, None);
        blended.0.comp_mut(blended.1.comp).unwrap().layers[0].switches.frame_blend = FrameBlend::FrameMix;
        stops_with(words, 9, "a movie whose frames are blended", &blended);
        let mut nested = showing(clip(), 0, false, Some(clip()));
        let layer = &mut nested.0.comp_mut(nested.1.comp).unwrap().layers[0];
        let LayerSource::Footage { item } = layer.source else { panic!("the layer shows footage") };
        layer.source = LayerSource::Comp { item };
        nested.0.item_mut(item).unwrap().kind = ItemKind::Comp(Comp::new(64, 64, TEN_A_SECOND, Tick::from_seconds_f64(1.0)).into());
        stops_with(words, 5, "a movie that stands for a composition", &nested);
    }

    #[test]
    fn a_picture_that_fails_without_a_reason_is_refused_without_one() {
        let (project, item) = showing(file("clip.mov", FootageKind::Video, "ProRes"), 0, false, None);
        with_footage(&project, &item, &Fails::from(5, None), true, |job| {
            assert_eq!(effectcrafts_refusal(job).as_deref(), Some("Could not decode clip.mov"));
            assert_eq!(frames_of(job).1.as_deref(), Some("Could not decode clip.mov"));
        });
    }

    #[test]
    fn what_effectcrafts_encoders_render_on_past_the_hardware_path_renders_on_past() {
        let clip = || file("clip.mov", FootageKind::Video, "ProRes");
        let damaged = Fails::from(5, Some("it is damaged"));
        let [flaky, again] = [(); 2].map(|()| Fails { once: Some(Mutex::default()), ..Fails::from(5, None) });
        let [stopped, stopped_again] = [(); 2].map(|()| CalledOff::default());
        let cases: [(&str, Footage, i64, [&dyn FootageSource; 2], bool, bool); 5] = [
            ("a picture that cannot be read", file("photo.png", FootageKind::Still, "PNG"), 5, [&damaged, &damaged], true, false),
            ("a sequence's frame that cannot be read", file("shot.png", FootageKind::Sequence, "PNG"), 0, [&damaged, &damaged], true, false),
            ("a movie's read that fails once", clip(), 0, [&flaky, &again], true, true),
            ("a movie's read that is called off as it is made again", clip(), 9, [&stopped, &stopped_again], true, false),
            ("a damaged movie, in a job that is not strict", clip(), 0, [&damaged, &damaged], false, false),
        ];
        for (what, footage, enters, sources, strict, whole) in cases {
            let shown = showing(footage, enters, false, None);
            assert_eq!(renders_on_past(what, sources, strict, &shown), whole, "{what}: whether every frame shows the footage");
        }
    }

    /// A project whose layer, which starts `late` seconds, shows a continuously rasterised vector by the
    /// blended frames of its proxy, `proxy`.
    fn blended(proxy: Footage, late: f64) -> (Project, RenderQueueItem) {
        let mut shown = showing(file("art.svg", FootageKind::Still, "SVG"), 0, true, Some(proxy));
        let layer = &mut shown.0.comp_mut(shown.1.comp).unwrap().layers[0];
        layer.switches.frame_blend = FrameBlend::FrameMix;
        layer.start_time = Tick::from_seconds_f64(late);
        shown
    }

    /// `shown`, whose layer leaves at the fifth frame, with a second layer over it that shows the same item five
    /// frames further on in it, neither continuously rasterised nor blended, from the frame `enters` through the
    /// fifth, which is its own alone.
    fn beside(mut shown: (Project, RenderQueueItem), enters: i64) -> (Project, RenderQueueItem) {
        let layers = &mut shown.0.comp_mut(shown.1.comp).unwrap().layers;
        layers[0].out_point = TEN_A_SECOND.tick_of(4);
        let mut plain = layers[0].clone();
        plain.id = LayerId(plain.id.0 + 1);
        plain.switches.collapse = false;
        plain.switches.frame_blend = FrameBlend::Off;
        plain.start_time = TEN_A_SECOND.tick_of(-5);
        (plain.in_point, plain.out_point) = (TEN_A_SECOND.tick_of(enters), TEN_A_SECOND.tick_of(5));
        layers.insert(0, plain);
        shown
    }

    #[test]
    fn a_vector_that_was_not_drawn_counts_only_where_its_own_layer_has_no_picture() {
        let vector = || file("art.svg", FootageKind::Still, "SVG");
        let at = |rate, footage| Footage { frame_rate: FrameRate { num: rate, den: 1 }, ..footage };
        let shot = |rate| at(rate, file("shot.png", FootageKind::Sequence, "PNG"));
        // What a blend can read of its frames is white, as all of them are.
        for (what, gone, whole, shown) in [
            ("a missing frame another layer shows", 7..NEVER, false, beside(showing(vector(), 0, true, Some(shot(10))), 0)),
            ("the same beside a whole blend", 7..NEVER, false, beside(blended(shot(8), 0.0), 0)),
            ("a blend with the later of its two frames missing, then the earlier", 8..9, true, blended(shot(8), 0.0)),
            ("a mix of many frames with some missing", 9..NEVER, true, blended(shot(40), 0.05)),
        ] {
            let missing = Fails { gone, ..Fails::from(NEVER, None) };
            assert_eq!(renders_on_past(what, [&missing, &missing], true, &shown), whole, "{what}: whether every frame shows the footage");
        }
        for (what, from, words, shown) in [
            ("a blend with both its frames missing", 8, "Could not draw art.svg or decode its proxy shot.png", blended(shot(8), 0.0)),
            (
                "a blend of a damaged movie's frames",
                9,
                "Could not decode proxy.mov: it is damaged",
                blended(at(8, file("proxy.mov", FootageKind::Video, "ProRes")), 0.0),
            ),
            ("another layer's own picture of the vector", 7, "Could not decode art.svg: it is damaged", beside(showing(vector(), 0, true, None), 3)),
        ] {
            stops_with(words, from, what, &shown);
        }
    }

    /// Footage, and the engine of its layers' expressions, for a job on one thread. A layer's effect has its
    /// expression worked out once the layer has its picture, before EffectCraft keeps what it made of the layer. The
    /// thread then takes up every frame that waits for one, as it may wherever it waits for a loop over pixels.
    struct TakesUpFrames {
        footage: Fails,
        /// How often a vector is drawn before the layer with the expression has its picture. A draw that fails is
        /// made twice.
        draws: usize,
        drawn: AtomicUsize,
        read: AtomicUsize,
        /// The reads of the frames taken up.
        meanwhile: AtomicUsize,
    }

    impl FootageSource for TakesUpFrames {
        fn frame(&self, item: ItemId, footage: &Footage, t: Tick) -> Option<Arc<Image>> {
            self.read.fetch_add(1, Ordering::Relaxed);
            self.footage.frame(item, footage, t)
        }
        fn vector_frame(&self, _: ItemId, _: &Footage, _: f64) -> Option<Arc<Image>> {
            self.drawn.fetch_add(1, Ordering::Relaxed);
            None
        }
        fn problem(&self, footage: &Footage) -> Option<String> {
            self.footage.problem(footage)
        }
    }

    impl ExprHost for TakesUpFrames {
        fn eval(&self, _: &EvalCtx, _: &Layer, _: &Property, value: &Value) -> Result<Value, String> {
            if self.drawn.load(Ordering::Relaxed) == self.draws {
                let before = self.read.load(Ordering::Relaxed);
                while rayon::yield_now() == Some(rayon::Yield::Executed) {}
                self.meanwhile.fetch_add(self.read.load(Ordering::Relaxed) - before, Ordering::Relaxed);
            }
            Ok(value.clone())
        }
    }

    /// `project` once each of `commands` has run in it, about the layer it names of the composition it names.
    fn after(project: Project, commands: &[(&str, ItemId, LayerId, serde_json::Value)]) -> Project {
        let mut backend = effectcraft_automation::Backend::headless(effectcraft_engine::Session::default());
        backend.session().unwrap().project = Arc::new(project);
        for (command, comp, layer, about) in commands {
            let mut params = serde_json::json!({"comp": comp.0, "layer": layer.0});
            params.as_object_mut().unwrap().extend(about.as_object().unwrap().clone());
            backend.exec(command, params).unwrap();
        }
        Project::clone(&backend.session().unwrap().project)
    }

    /// `project`, whose layer `layer` of `comp` has an effect that changes nothing, as an expression says.
    fn with_an_expression(project: Project, comp: ItemId, layer: LayerId) -> Project {
        let expression = serde_json::json!({"path": "effects/#1/blurriness", "expression": "value"});
        after(project, &[("effect.apply", comp, layer, serde_json::json!({"effect": "ec.blur.gaussian"})), ("prop.setExpression", comp, layer, expression)])
    }

    /// Holds a strict job for `item` to the refusal `words`, or to a movie, both of EffectCraft's own encoders and of
    /// the hardware path's frames. Its footage gives no picture at the times of the frames `gone`, and its one thread
    /// takes up the job's other frames once `draws` draws of a vector have failed ([`TakesUpFrames`]).
    fn ends_with(words: Option<&str>, what: &str, gone: std::ops::Range<i64>, draws: usize, (project, item): &(Project, RenderQueueItem)) {
        let pool = rayon::ThreadPoolBuilder::new().num_threads(1).build().unwrap();
        let encoders: [(&str, fn(&ExportJob) -> Option<String>); 2] =
            [("EffectCraft's own encoders", effectcrafts_refusal), ("the hardware path", |job| frames_of(job).1)];
        for (whose, refusal) in encoders {
            let footage = Fails { gone: gone.clone(), ..Fails::from(NEVER, Some("it is damaged")) };
            let [drawn, read, meanwhile] = [(); 3].map(|()| AtomicUsize::default());
            let source = TakesUpFrames { footage, draws, drawn, read, meanwhile };
            let ended = with_footage(project, item, &source, true, |job| {
                let job = ExportJob { expr: Some(&source), label: job.label.clone(), ..*job };
                pool.install(|| refusal(&job))
            });
            assert_eq!(ended.as_deref(), words, "{what}: {whose}");
            assert!(source.meanwhile.load(Ordering::Relaxed) > 0, "{what}: {whose} read no other frame meanwhile");
        }
    }

    /// A project whose first frame alone shows the vector, by a blend of its proxy's frames at 0 and 0.125 s, and
    /// whose next four show the item in a layer of their own, as [`beside`] has it, from the proxy's 0.6 s on.
    fn before_another(proxy: Footage) -> (Project, RenderQueueItem) {
        let proxy = Footage { frame_rate: FrameRate { num: 8, den: 1 }, ..proxy };
        let mut shown = beside(blended(proxy, -0.1), 1);
        shown.0.comp_mut(shown.1.comp).unwrap().layers[1].out_point = TEN_A_SECOND.tick_of(1);
        shown
    }

    #[test]
    fn a_read_of_a_frame_the_thread_takes_up_is_not_taken_for_the_vectors_own() {
        let picture = || before_another(file("shot.png", FootageKind::Sequence, "PNG"));
        let movie = || before_another(file("shot.mov", FootageKind::Video, "ProRes"));
        // The first frame shows the vector twice: the blend is made for the layer below, and the one above is given
        // it without a read.
        let twice = |mut shown: (Project, RenderQueueItem)| {
            let layers = &mut shown.0.comp_mut(shown.1.comp).unwrap().layers;
            let mut below = layers[1].clone();
            below.id = LayerId(below.id.0 + 2);
            layers.push(below);
            shown
        };
        // The next frames' own layer is continuously rasterised too.
        let both_drawn = |mut shown: (Project, RenderQueueItem)| {
            shown.0.comp_mut(shown.1.comp).unwrap().layers[0].switches.collapse = true;
            shown
        };
        // And shows a vector of its own.
        let another_vector = |shown| {
            let (mut project, item) = both_drawn(shown);
            let logo = project.add_item("Logo", Default::default(), None, ItemKind::Footage(file("logo.svg", FootageKind::Still, "SVG")));
            let footage = file("mark.png", FootageKind::Sequence, "PNG");
            project.item_mut(logo).unwrap().proxy = Some(Box::new(Proxy { footage, enabled: true }));
            project.comp_mut(item.comp).unwrap().layers[0].source = LayerSource::Footage { item: logo };
            (project, item)
        };
        for (what, gone, draws, words, shown) in [
            ("a blend with one of its frames missing", 1..NEVER, 2, None, picture()),
            ("a blend made before", 5..NEVER, 4, None, twice(picture())),
            ("a blend made before, then a damaged movie", 5..NEVER, 4, Some("Could not decode shot.mov: it is damaged"), twice(movie())),
            ("another layer of the vector, with no picture", 1..NEVER, 2, Some("Could not draw art.svg or decode its proxy shot.png"), both_drawn(picture())),
            ("another vector, with no picture", 1..NEVER, 2, Some("Could not draw logo.svg or decode its proxy mark.png"), another_vector(picture())),
        ] {
            let (project, item) = shown;
            let layer = project.comp(item.comp).unwrap().layers[1].id;
            ends_with(words, what, gone, draws, &(with_an_expression(project, item.comp, layer), item));
        }
    }

    #[test]
    fn nor_is_it_where_the_vector_replaces_the_media_of_the_composition_shown() {
        for collapsed in [false, true] {
            let (mut project, item) = before_another(file("shot.png", FootageKind::Sequence, "PNG"));
            let mut blend = project.comp(item.comp).unwrap().layers[1].clone();
            let LayerSource::Footage { item: vector } = blend.source else { panic!("the layer shows the vector") };
            let own = project.add_item("Own", Default::default(), None, ItemKind::Footage(file("own.svg", FootageKind::Still, "SVG")));
            blend.source = LayerSource::Footage { item: own };
            let layer = blend.id;
            let mut inside = Comp::new(64, 64, TEN_A_SECOND, Tick::from_seconds_f64(1.0));
            inside.layers.push(blend);
            let inside = project.add_item("Inside", Default::default(), None, ItemKind::Comp(inside.into()));
            let shows = &mut project.comp_mut(item.comp).unwrap().layers[1];
            (shows.source, shows.start_time) = (LayerSource::Comp { item: inside }, Tick::ZERO);
            shows.switches.collapse = collapsed;
            let project = with_an_expression(project, inside, layer);
            let replaced = after(
                project,
                &[
                    ("essential.addMedia", inside, layer, serde_json::json!({"name": "Media"})),
                    ("essential.set", item.comp, layer, serde_json::json!({"control": "Media", "item": vector.0})),
                ],
            );
            ends_with(None, &format!("a replaced vector, collapsed: {collapsed}"), 1..NEVER, 2, &(replaced, item));
        }
    }

    /// Footage that gives every picture: red of a file so named, and blue of any other.
    struct Coloured;

    impl FootageSource for Coloured {
        fn frame(&self, _: ItemId, footage: &Footage, _: Tick) -> Option<Arc<Image>> {
            let red = if footage.path.starts_with("red") { 1.0 } else { 0.0 };
            Some(Arc::new(Image::filled(footage.width, footage.height, [red, 0.0, 1.0 - red, 1.0])))
        }
        fn vector_frame(&self, item: ItemId, footage: &Footage, _: f64) -> Option<Arc<Image>> {
            self.frame(item, footage, Tick::ZERO)
        }
    }

    #[test]
    fn a_strict_job_leaves_no_picture_of_its_own_for_a_job_after_it() {
        let still = |path, codec| ItemKind::Footage(file(path, FootageKind::Still, codec));
        let (mut project, item) = showing(file("red.svg", FootageKind::Still, "SVG"), 0, true, None);
        let [vector, red] = [("Vector", "blue.svg", "SVG"), ("Red", "red.png", "PNG")]
            .map(|(name, path, codec)| project.add_item(name, Default::default(), None, still(path, codec)));
        let samples = LayerId(project.alloc());
        let layers = &mut project.comp_mut(item.comp).unwrap().layers;
        let shown = layers[0].id;
        layers.insert(0, Layer { id: samples, name: "Samples".into(), source: LayerSource::Footage { item: red }, ..layers[0].clone() });
        let expression = "thisComp.layer(\"Shown\").sampleImage([32, 32], [1, 1])[0] * 100";
        let first = after(project, &[("prop.setExpression", item.comp, samples, serde_json::json!({"path": "transform/opacity", "expression": expression}))]);
        let mut imported = first.clone();
        let picture = imported.add_item("Picture", Default::default(), None, still("blue.png", "PNG"));
        let given = |project, source: ItemId| after(project, &[("layer.replaceSource", item.comp, shown, serde_json::json!({"item": source.0}))]);
        // One thread, as the samples are kept by the thread that took them.
        let frames = |jobs: &[(&Project, bool)]| {
            let pool = rayon::ThreadPoolBuilder::new().num_threads(1).build().unwrap();
            let last = jobs.iter().fold(None, |_, (project, strict)| {
                Some(with_footage(project, &item, &Coloured, *strict, |job| {
                    let job = ExportJob { expr: Some(&effectcraft_expr::Expressions), label: job.label.clone(), ..*job };
                    pool.install(|| frames_of(&job))
                }))
            });
            last.unwrap()
        };
        for (what, next) in [("another vector shown", given(first.clone(), vector)), ("a picture imported and shown", given(imported, picture))] {
            for strict in [true, false] {
                let alone = frames(&[(&next, strict)]);
                assert_ne!(alone, frames(&[(&first, strict)]), "{what}: it changes no frame");
                assert!(alone == frames(&[(&first, true), (&next, strict)]), "{what}, strict: {strict}: a frame shows the job before's picture");
            }
        }
    }

    /// A session whose commands fill the composition made last.
    struct Filled(effectcraft_automation::Backend);

    impl Filled {
        /// What `command` answers under `key`.
        fn run(&mut self, command: &str, params: serde_json::Value, key: &str) -> u64 {
            let answer = self.0.exec(command, params.clone()).unwrap_or_else(|error| panic!("{command} {params}: {error}"));
            answer.pointer(key).and_then(serde_json::Value::as_u64).unwrap_or_default()
        }
        fn comp(&mut self, name: &str) -> u64 {
            self.run("comp.new", serde_json::json!({"name": name, "width": 96, "height": 96, "duration": 1, "frameRate": 10}), "");
            self.run("project.summary", serde_json::json!({}), "/activeComp")
        }
        /// A layer over the others that shows `item` at `at`, `scale` per cent of its size, with `switches` on.
        fn layer(&mut self, item: u64, name: &str, at: [i32; 2], scale: i32, switches: &[&str]) -> u64 {
            let layer = self.run("layer.addItem", serde_json::json!({"item": item}), "/layer");
            self.run("layer.rename", serde_json::json!({"layer": layer, "name": name}), "");
            for (path, value) in [("transform/position", at), ("transform/scale", [scale; 2])] {
                self.run("prop.set", serde_json::json!({"layer": layer, "path": path, "value": value}), "");
            }
            for switch in switches {
                self.run("layer.setSwitch", serde_json::json!({"layers": [layer], "switch": switch, "value": true}), "");
            }
            layer
        }
    }

    #[test]
    fn a_strict_job_with_every_picture_renders_the_frames_of_one_that_is_not() {
        use serde_json::json;
        let dir = tempfile::tempdir().unwrap();
        let mut session = Filled(crate::session::tests::backend_running([]));
        let [red, green, blue] = [("red", "#c22"), ("green", "#2c4"), ("blue", "#24c")].map(|(name, colour)| {
            let path = dir.path().join(format!("{name}.svg"));
            let drawing =
                format!("<svg xmlns='http://www.w3.org/2000/svg' width='24' height='24'><path d='M2 22L22 15L12 3Z' fill='{colour}' stroke='#fff'/></svg>");
            std::fs::write(&path, drawing).unwrap();
            session.run("file.import", json!({"paths": [path]}), "/items/0")
        });
        let photo = dir.path().join("photo.png");
        image::RgbImage::from_pixel(24, 24, image::Rgb([200, 90, 20])).save(&photo).unwrap();
        session.run("file.setProxy", json!({"path": photo, "item": blue}), "");
        let inside = session.comp("Inside");
        let replaced = session.layer(red, "Replaced", [48, 48], 220, &["collapse"]);
        session.run("essential.addMedia", json!({"layer": replaced, "name": "Media"}), "");
        let between = session.comp("Between");
        let deep = session.layer(inside, "Deep", [30, 60], 60, &["collapse"]);
        session.run("essential.set", json!({"layer": deep, "control": "Media", "item": blue}), "");
        let comp = session.comp("Main");
        for (name, at, media, switches) in [("Collapsed", [20, 20], green, &["collapse"][..]), ("Not", [76, 20], blue, &[])] {
            let layer = session.layer(inside, name, at, 40, switches);
            session.run("essential.set", json!({"layer": layer, "control": "Media", "item": media}), "");
        }
        session.layer(inside, "Not replaced", [20, 76], 40, &[]);
        session.layer(between, "Two deep", [60, 40], 70, &[]);
        let child = session.layer(red, "Child", [48, 80], 90, &[]);
        let parent = session.layer(red, "Parent", [70, 70], 130, &["collapse"]);
        session.run("layer.setParent", json!({"layers": [child], "parent": parent}), "");
        let filled = session.layer(green, "Filled", [48, 48], 300, &["collapse"]);
        let matte = session.layer(blue, "Matte", [48, 48], 250, &["collapse"]);
        session.run("layer.setTrackMatte", json!({"layer": filled, "matte": matte, "kind": "luma"}), "");
        let adjusts = session.layer(green, "Adjusts", [40, 60], 150, &["collapse", "adjustment"]);
        session.run("effect.apply", json!({"layers": [adjusts], "effect": "ec.blur.gaussian"}), "");
        session.run("prop.set", json!({"layer": adjusts, "path": "effects/#1/blurriness", "value": 6}), "");
        let asks = session.layer(red, "Asks", [80, 50], 100, &["collapse"]);
        for (path, expression) in [
            ("transform/opacity", "20 + thisComp.layer(\"Parent\").sampleImage([12, 10], [2, 2])[0] * 60"),
            ("transform/rotation", "footage(\"blue.svg\").height + thisComp.layer(\"Matte\").source.name.length * 9 + source.width + time * 40"),
        ] {
            session.run("prop.setExpression", json!({"layer": asks, "path": path, "expression": expression}), "");
        }
        let session = session.0.session().unwrap();
        let mut item = RenderQueueItem::new(1, ItemId(comp));
        item.settings.proxy_use = ProxyUse::UseAll;
        let [own, apart] = [false, true].map(|strict| {
            with_footage(&session.project, &item, &*session.footage, strict, |job| {
                frames_of(&ExportJob { expr: session.expr.as_deref(), label: job.label.clone(), ..*job })
            })
        });
        assert_eq!((own.0.len(), &own.1), (10, &None));
        assert!(own == apart, "the strict job's frames are not the project's");
    }

    fn targa(width: u32, height: u32, rgba: &[u8]) -> Vec<u8> {
        let mut file = Cursor::new(Vec::new());
        image::codecs::tga::TgaEncoder::new(&mut file).disable_rle().write_image(rgba, width, height, image::ExtendedColorType::Rgba8).unwrap();
        file.into_inner()
    }

    /// A picture whose every pixel is its own colour.
    fn colourful(width: u32, height: u32) -> Vec<u8> {
        (0..width * height).flat_map(|n| [(n * 37 % 256) as u8, (n * 91 % 256) as u8, (n * 13 % 256) as u8, 255]).collect()
    }

    fn planes_of_rgba(rgba: &[u8], w: usize, h: usize) -> Yuv420 {
        let (mut y, mut u, mut v) = (Vec::new(), Vec::new(), Vec::new());
        effectcraft_raster::yuv::rgba_to_yuv420(rgba, w, h, &mut y, &mut u, &mut v);
        Yuv420 { y, u, v }
    }

    #[test]
    fn a_frame_of_the_coded_size_becomes_the_planes_effectcrafts_encoders_are_fed() {
        let rgba = colourful(4, 4);
        assert_eq!(planes_of(&targa(4, 4, &rgba), 4, 4).unwrap(), planes_of_rgba(&rgba, 4, 4));
    }

    #[test]
    fn a_frame_one_pixel_too_large_is_cut_to_the_coded_size_keeping_the_top_left() {
        let rgba = colourful(5, 3);
        let mut cut = Vec::new();
        for row in 0..2usize {
            cut.extend_from_slice(rgba.get(row * 5 * 4..row * 5 * 4 + 4 * 4).unwrap());
        }
        assert_eq!(planes_of(&targa(5, 3, &rgba), 4, 2).unwrap(), planes_of_rgba(&cut, 4, 2));
    }

    #[test]
    fn a_frame_smaller_than_the_coded_size_is_padded_with_clear_black() {
        let rgba = colourful(1, 1);
        let mut padded = vec![0u8; 2 * 2 * 4];
        padded.get_mut(..4).unwrap().copy_from_slice(&rgba);
        assert_eq!(planes_of(&targa(1, 1, &rgba), 2, 2).unwrap(), planes_of_rgba(&padded, 2, 2));
    }

    /// Footage that shows one picture throughout.
    struct Shows(Arc<Image>);

    impl FootageSource for Shows {
        fn frame(&self, _: ItemId, _: &Footage, _: Tick) -> Option<Arc<Image>> {
            Some(self.0.clone())
        }
    }

    #[test]
    fn a_targa_frame_effectcrafts_exporter_writes_becomes_the_planes_of_the_picture_in_it() {
        // No pixel has the colour or the opacity of one beside it, so a frame read upside down, mirrored or with its
        // channels swapped is another picture, and the three kinds of channels are three pictures.
        let pixels = colourful(64, 64);
        let data = pixels.as_chunks::<4>().0.iter().enumerate().map(|(at, &[red, green, blue, _])| {
            let alpha = (at * 7 % 256) as f32 / 255.0;
            [f32::from(red) / 255.0 * alpha, f32::from(green) / 255.0 * alpha, f32::from(blue) / 255.0 * alpha, alpha]
        });
        let shows = Shows(Arc::new(Image { width: 64, height: 64, data: data.collect() }));
        let (project, item) = showing(file("clip.mov", FootageKind::Video, "ProRes"), 0, false, None);
        let frame = |format, channels| {
            let taken = Arc::new(Mutex::new(HashMap::new()));
            let held = taken.clone();
            let mut item = Plan { channels, ..with_job(&project, &item, Plan::of).unwrap() }.frames_item(&item);
            item.output.format = format;
            with_footage(&project, &item, &shows, false, |job| {
                let sink = into_memory(Arc::new(move |path: &str, bytes| drop(held.lock().unwrap().insert(path.to_string(), bytes))));
                sink.export(&variant(job, &item, FRAMES), &mut |_, _| true).unwrap();
            });
            let first = taken.lock().unwrap().remove(&sequence_path(FRAMES, 0));
            first.expect("the first frame is written")
        };
        let mut seen = Vec::new();
        for channels in [Channels::Rgb, Channels::Rgba, Channels::Alpha] {
            let picture = image::load_from_memory_with_format(&frame(OutputFormat::PngSequence, channels), image::ImageFormat::Png).unwrap().to_rgba8();
            let expected = planes_of_rgba(picture.as_raw(), 64, 64);
            assert_eq!(planes_of(&frame(OutputFormat::TargaSequence, channels), 64, 64).unwrap(), expected, "{channels:?}");
            assert!(!seen.contains(&expected), "{channels:?} shows no picture of its own");
            seen.push(expected);
        }
    }

    #[test]
    fn a_frame_that_is_not_a_targa_file_is_refused_in_words() {
        let error = planes_of(b"not a picture", 2, 2).unwrap_err();
        assert!(error.starts_with("a rendered frame could not be read: "), "{error}");
    }

    /// A device's encoder that has lost its session, as its first picture finds. Letting go of it takes until the
    /// other end of its channel goes, where it has one.
    struct Gone(Option<Receiver<()>>);

    impl Drop for Gone {
        fn drop(&mut self) {
            if let Some(never) = &self.0 {
                let _ = never.recv();
            }
        }
    }

    impl Backend for Gone {
        fn record(&self) -> Option<Vec<u8>> {
            None
        }
        fn finish(&mut self) -> Result<Vec<Packet>, EncodeError> {
            Ok(Vec::new())
        }
        fn encode(&mut self, _: u64, _: &Yuv420) -> Result<Vec<Packet>, EncodeError> {
            Err(EncodeError::Failed("the session is gone".into()))
        }
    }

    /// The movie of `job`, which `progress` may cancel, made by an exporter whose device has lost its encoder.
    fn taken_over(job: &ExportJob, progress: &mut dyn FnMut(u64, u64) -> bool) -> Result<ExportResult, String> {
        taken_over_from(Gone(None), job, progress)
    }

    /// The movie of `job`, as [`taken_over`] makes it, from the lost encoder `gone`.
    fn taken_over_from(gone: Gone, job: &ExportJob, progress: &mut dyn FnMut(u64, u64) -> bool) -> Result<ExportResult, String> {
        let plan = Plan::of(job).unwrap();
        let encoder = Failover::<SoftwareEncoder>::over(plan.spec, move || Ok(gone)).unwrap();
        HardwareExporter::new(HardwareChoice::default()).movie(&plan, encoder, None, job, progress, Instant::now())
    }

    /// Movies the software encoder took over at their first picture, on render threads of the tests' own.
    mod taken_over {
        use std::path::Path;
        use std::sync::mpsc;
        use std::thread;

        use super::*;

        /// Footage whose every frame is a grey of its own.
        struct Greys;

        impl FootageSource for Greys {
            fn frame(&self, _: ItemId, footage: &Footage, t: Tick) -> Option<Arc<Image>> {
                let level = t.seconds() as f32;
                Some(Arc::new(Image::filled(footage.width, footage.height, [level, level, level, 1.0])))
            }
        }

        /// What `movie` makes of a job of ten frames of 64 by 64, each a grey of its own, on a pool of `threads` render
        /// threads. A movie that hangs fails its test, and holds no thread another test renders on.
        fn on<R: Send + 'static>(threads: usize, movie: impl FnOnce(&ExportJob) -> R + Send + 'static) -> R {
            let (answer, answered) = mpsc::channel();
            thread::spawn(move || {
                let pool = rayon::ThreadPoolBuilder::new().num_threads(threads).build().unwrap();
                answer.send(pool.install(|| {
                    let folder = tempfile::tempdir().unwrap();
                    let (project, item) = showing(file("clip.mov", FootageKind::Video, "ProRes"), 0, false, None);
                    let path = folder.path().join("movie.mp4");
                    with_footage(&project, &item, &Greys, false, |job| movie(&ExportJob { path: path.to_str().unwrap(), label: job.label.clone(), ..*job }))
                }))
            });
            answered.recv_timeout(HANGS_AFTER).unwrap_or_else(|why| panic!("a movie on {threads} render threads: {why}"))
        }

        #[test]
        fn a_frame_is_converted_while_another_thread_holds_the_movie() {
            let spec = plan_of(64, 64, |_| ()).unwrap().spec;
            let movie = Mutex::new(None::<Movie<Gone, _>>);
            let held = movie.lock().unwrap();
            let (answer, answered) = mpsc::channel();
            thread::scope(|scope| {
                scope.spawn(|| answer.send(push(&movie, &spec, 0, b"not a picture")).unwrap());
                let converted = answered.recv_timeout(HANGS_AFTER);
                drop(held);
                let refused = converted.expect("the conversion waited for the movie").unwrap_err();
                assert!(refused.starts_with("a rendered frame could not be read: "), "{refused}");
            });
        }

        /// The software encoder's own movie of the frames, handed to it in order by one thread, and how many it has.
        fn in_order() -> (u64, Vec<u8>) {
            on(1, |job| {
                let frames = frames_of(job).0;
                let plan = Plan::of(job).unwrap();
                let encoder = SoftwareEncoder::start(plan.spec, None).unwrap();
                let mut movie = Movie::new(encoder, create(job.path).unwrap(), plan.spec, plan.frames, None).unwrap();
                for (index, targa) in frames {
                    movie.push_frame(index as u64, planes_of(&targa, 64, 64).unwrap()).unwrap();
                }
                (movie.finish().unwrap().frames, std::fs::read(job.path).unwrap())
            })
        }

        #[test]
        fn it_ends_on_any_number_of_render_threads_with_every_frame_in_its_place() {
            let in_order = in_order();
            assert_eq!(in_order.0, 10);
            // A render thread that took up another of the movie's frames while it holds the movie would hang here:
            // the fewer threads there are, the sooner, since each has more frames of its own waiting.
            for threads in [1, 2, 4, rayon::current_num_threads()] {
                for repeat in 0..10 {
                    let made = on(threads, |job| (taken_over(job, &mut |_, _| true).unwrap().frames, std::fs::read(job.path).unwrap()));
                    assert!(made == in_order, "movie {repeat} on {threads} render threads is another movie, of {} frames", made.0);
                }
            }
        }

        #[test]
        fn it_ends_whole_or_cancelled_though_the_lost_encoder_is_never_let_go_of() {
            let (open, never) = mpsc::channel();
            let made = on(2, move |job| (taken_over_from(Gone(Some(never)), job, &mut |_, _| true).unwrap().frames, std::fs::read(job.path).unwrap()));
            assert!(made == in_order(), "the movie is another one, of {} frames", made.0);
            drop(open);
            let (open, never) = mpsc::channel();
            let ended = on(2, move |job| taken_over_from(Gone(Some(never)), job, &mut |done, _| done == 0));
            assert_eq!(ended.unwrap_err(), CANCELLED);
            drop(open);
        }

        #[test]
        fn cancelled_it_ends_with_the_frames_that_were_already_rendering() {
            // EffectCraft asks whether to go on after every so many frames as it has threads, and two at least.
            let (ended, asked, left) = on(2, |job| {
                let mut asked = Vec::new();
                let ended = taken_over(job, &mut |done, _| {
                    asked.push(done);
                    done == 0
                });
                (ended, asked, Path::new(job.path).exists())
            });
            assert_eq!((ended.unwrap_err().as_str(), asked.last(), left), (CANCELLED, Some(&2), false), "asked at {asked:?}");
        }
    }

    /// A WAV of 16-bit samples.
    fn wav(rate: u32, channels: u16, samples: &[i16]) -> Vec<u8> {
        let data: Vec<u8> = samples.iter().flat_map(|sample| sample.to_le_bytes()).collect();
        let mut out = Vec::new();
        out.extend_from_slice(b"RIFF");
        out.extend_from_slice(&(36 + data.len() as u32).to_le_bytes());
        out.extend_from_slice(b"WAVEfmt ");
        out.extend_from_slice(&16u32.to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&channels.to_le_bytes());
        out.extend_from_slice(&rate.to_le_bytes());
        out.extend_from_slice(&(rate * u32::from(channels) * 2).to_le_bytes());
        out.extend_from_slice(&(channels * 2).to_le_bytes());
        out.extend_from_slice(&16u16.to_le_bytes());
        out.extend_from_slice(b"data");
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(&data);
        out
    }

    #[test]
    fn the_samples_of_a_wav_are_read_back_exactly() {
        let samples: Vec<i16> = (0..4000).map(|n| (n * 7 % 20_000) as i16 - 10_000).collect();
        let spec = AacSpec { sample_rate: 48_000, channels: 2 };
        assert_eq!(samples_of(wav(48_000, 2, &samples), &spec).unwrap(), samples);
    }

    #[test]
    fn a_wav_in_another_rate_or_channels_than_the_movies_is_refused() {
        let spec = AacSpec { sample_rate: 48_000, channels: 2 };
        let words = "the rendered sound is not in the rate and channels the movie asks for";
        assert_eq!(samples_of(wav(44_100, 2, &[0; 8]), &spec).unwrap_err(), words);
        assert_eq!(samples_of(wav(48_000, 1, &[0; 8]), &spec).unwrap_err(), words);
    }

    #[test]
    fn a_wav_that_is_not_one_is_refused_in_words() {
        let error = samples_of(b"RIFF nonsense".to_vec(), &AacSpec { sample_rate: 48_000, channels: 2 }).unwrap_err();
        assert!(error.starts_with("the rendered sound could not be read: "), "{error}");
    }

    #[test]
    fn a_frame_the_memory_cannot_hold_is_refused_before_the_hardware_path_makes_anything() {
        // A 1080p frame in flight on the CPU needs 132710400 bytes; the device here has one megabyte.
        let (project, item) = project_with_comp(1920, 1080);
        let scratch = tempfile::tempdir().expect("a scratch folder");
        let folder = scratch.path().join("made by the export");
        let path = folder.join("movie.mp4");
        let choice = HardwareChoice::default();
        let exporter = HardwareExporter::over(PooledExporter::over(Arc::new(FileExporter::default()), || Ok(1 << 20)), choice.clone());
        let _chosen = choice.scope(true);
        let refused = with_job_at(&project, &item, None, path.to_str().expect("a scratch path is text"), |job| exporter.export(job, &mut |_, _| true))
            .expect_err("the frame cannot fit");
        assert_eq!(refused, "a frame of 1920x1080 needs 132710400 bytes to render on the CPU and write, and the device reports 1048576 bytes available");
        assert!(!folder.exists(), "the refused export made its movie's folder, so something of it was written first");
    }

    /// By the time its frames render an export on the hardware path has encoded its sound and opened its movie. An
    /// export weighed again then would be refused, or would wait where its caller can stop it, and that work be lost: what
    /// the caches let go of is the room of the export under way, and of the memory that was there as it was let in another
    /// app may have taken any part.
    #[test]
    fn an_export_let_in_runs_on_either_path_on_that_one_weighing() {
        // A frame of 64 by 64 needs 64 items.
        static CACHES: Accountant = Accountant::new(64 * ITEM);
        static READINGS: AtomicUsize = AtomicUsize::new(0);
        type Figure = fn() -> Result<u64, String>;
        let roomed: Figure = || phone(65, &CACHES);
        // One weighing reads the figure twice.
        let at_once: Figure = || Ok(if READINGS.fetch_add(1, Ordering::SeqCst) < 2 { 64 * ITEM as u64 } else { 0 });
        let (project, item) = project_with_comp(64, 64);
        let scratch = tempfile::tempdir().expect("a scratch folder");
        for (hardware, figure) in [(false, roomed), (true, roomed), (false, at_once), (true, at_once)] {
            READINGS.store(0, Ordering::SeqCst);
            let _cache = Cache::of(64, &CACHES);
            let choice = HardwareChoice::default();
            let exporter = HardwareExporter::over(PooledExporter::beside(&CACHES, Arc::new(FileExporter::default()), figure, WITHIN), choice.clone());
            let _chosen = choice.scope(hardware);
            let path = scratch.path().join(format!("{hardware}.mp4"));
            // Weighed again beside itself, it would wait for its own end.
            let done =
                with_job_at(&project, &item, None, path.to_str().expect("a scratch path is text"), |job| exporter.export(job, &mut ending(&mut |_, _| true)));
            assert_eq!(done.expect("the export runs").frames, 10, "hardware chosen: {hardware}");
        }
    }

    #[test]
    fn a_stop_reaches_an_export_that_waits_for_its_memory() {
        static CACHES: Accountant = Accountant::new(40 * ITEM);
        let _cache = Cache::of(36, &CACHES);
        let (project, item) = project_with_comp(16, 16);
        // The frame lacks two of its four items, whatever the caches let go of.
        let exporter = HardwareExporter::over(
            PooledExporter::beside(&CACHES, Arc::new(FileExporter::default()), || Ok(2 * ITEM as u64), WITHIN),
            HardwareChoice::default(),
        );
        let mut looks = 0;
        let stopped = with_job(&project, &item, |job| {
            exporter.export(job, &mut |_, _| {
                looks += 1;
                looks < 3
            })
        });
        assert_eq!((stopped.map(drop), looks), (Err(CANCELLED.to_string()), 3));
    }

    /// Where EffectCraft's own encoders say the time of their export of `job` went.
    fn effectcrafts_timing(job: &ExportJob) -> RenderTiming {
        effectcrafts_export(job).unwrap().timing.expect("EffectCraft times its exports")
    }

    #[test]
    fn a_movies_encoder_is_named_in_the_form_effectcraft_names_its_own_and_only_for_what_it_made() {
        let hevc = |rate_control| {
            move |item: &mut RenderQueueItem| {
                item.output.format = OutputFormat::Hevc;
                (item.output.codec.rate_control, item.output.codec.quality, item.output.bitrate_kbps) = (rate_control, 80, 4000);
            }
        };
        let cases: [(&dyn Fn(&mut RenderQueueItem), &str); 4] = [
            (&|_| (), "H.264, 10000 kbps"),
            (&|item| (item.output.codec.rate_control, item.output.codec.quality) = (RateControlMode::Quality, 80), "H.264, 10000 kbps"),
            (&hevc(RateControlMode::Bitrate), "HEVC (H.265), profile Main, 4000 kbps"),
            (&hevc(RateControlMode::Quality), "HEVC (H.265), profile Main, constant quality 80"),
        ];
        for (change, asked) in cases {
            let (project, mut item) = project_with_comp(64, 64);
            change(&mut item);
            with_job(&project, &item, |job| {
                let named = |taken_over_at| Plan::of(job).unwrap().encoder_line(&item.output, 10, taken_over_at);
                assert_eq!(named(Some(0)), effectcrafts_timing(job).encoder, "a movie the device encoded no frame of reads as EffectCraft's own");
                assert_eq!(named(None), format!("{asked}, the device's hardware encoder"));
                assert_eq!(
                    named(Some(1)),
                    format!("{asked}, the device's hardware encoder for 1 of 10 frames, then the built-in software encoder for 9 of 10")
                );
            });
        }
    }

    #[test]
    fn a_whole_movies_timing_is_its_frames_jobs_but_for_what_that_job_cannot_know() {
        let job = RenderTiming {
            wall_seconds: 2.0,
            render_seconds: 1.75,
            frames: 10,
            frames_per_second: 5.0,
            renderer: "GPU Acceleration".into(),
            gpu_fallback_frames: 3,
            encoder: "Targa Sequence, built-in software encoder (not a hardware encoder)".into(),
            ..RenderTiming::default()
        };
        let movie = movie_timing(job.clone(), 12, 2.5, Some(0.25), "the encoder".into());
        let expected = RenderTiming { wall_seconds: 2.5, audio_seconds: Some(0.25), frames: 12, frames_per_second: 4.8, encoder: "the encoder".into(), ..job };
        assert_eq!(movie, expected);
        for (frames, seconds) in [(12, 0.0), (0, 0.0), (0, 2.5)] {
            let rate = movie_timing(RenderTiming::default(), frames, seconds, None, String::new()).frames_per_second;
            assert_eq!(rate, 0.0, "{frames} frames in {seconds} s");
        }
    }

    #[test]
    fn a_finished_movie_answers_where_its_time_went_and_never_names_an_encoder_that_made_none_of_it() {
        let (project, item) = project_with_comp(64, 64);
        let scratch = tempfile::tempdir().unwrap();
        let path = scratch.path().join("movie.mp4");
        with_job_at(&project, &item, None, path.to_str().unwrap(), |job| {
            let done = taken_over(job, &mut |_, _| true).unwrap();
            let (timing, effectcrafts) = (done.timing.expect("the export is timed"), effectcrafts_timing(job));
            assert_eq!((timing.frames, timing.wall_seconds), (10, done.seconds), "the timing is the whole movie's");
            assert_eq!((timing.frames, timing.frames_per_second), (done.frames, done.frames as f64 / done.seconds));
            assert!(timing.render_seconds > 0.0 && timing.render_seconds <= timing.wall_seconds, "{timing:?}");
            assert_eq!((timing.audio_seconds, timing.gpu_fallback_frames), (None, 0));
            assert_eq!((timing.renderer, timing.encoder), (effectcrafts.renderer, effectcrafts.encoder), "both as EffectCraft's own export of the job says");
        });
    }

    #[test]
    fn the_choice_lasts_for_its_scope_and_is_off_after_it() {
        let choice = HardwareChoice::default();
        assert!(!choice.chosen());
        {
            let _scope = choice.scope(true);
            assert!(choice.chosen());
        }
        assert!(!choice.chosen());
        let _scope = choice.scope(false);
        assert!(!choice.chosen());
        // A copy is the same choice, as the session's exporter and the app share it.
        let copy = choice.clone();
        let _on = copy.scope(true);
        assert!(choice.chosen());
    }

    #[test]
    fn the_first_failure_is_the_one_kept() {
        let failure = Failure::default();
        assert!(!failure.is_set());
        failure.set("first".into());
        failure.set("second".into());
        assert!(failure.is_set());
        assert_eq!(failure.take(), Some("first".to_string()));
        assert!(!failure.is_set());
    }

    #[test]
    fn the_exporter_writes_the_formats_and_skips_as_effectcrafts_does() {
        let exporter = HardwareExporter::new(HardwareChoice::default());
        assert_eq!(exporter.formats(), FileExporter::default().formats());
        assert_eq!(exporter.supports_skip_existing(&RenderSettings::default()), FileExporter::default().supports_skip_existing(&RenderSettings::default()));
    }

    #[test]
    fn the_names_the_sub_jobs_are_handed_name_their_frames() {
        assert_eq!(sequence_path(FRAMES, 0), "craftbridge-frames-00000.tga");
        assert_eq!(sequence_path(FRAMES, 123), "craftbridge-frames-00123.tga");
        assert_eq!(sequence_path(FRAMES, 123_456), "craftbridge-frames-123456.tga");
    }
}
