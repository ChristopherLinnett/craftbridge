//! A hardware decoder that hands over to the software decoder when it fails mid-stream or while the end of
//! the stream is drained.
//!
//! The software decoders are the reference (plan D-14): a stream a hardware decoder cannot finish is
//! finished in software, from a sample decoding can restart at, so the pictures the caller sees never
//! skip and never repeat. FilmCraft's own wrapper, `filmcraft_platform::HybridDecoder`, does this for
//! FilmCraft's hardware decoders. It is not used because its crate always depends on `filmcraft-export`,
//! which brings its H.264 and FLAC encoders and FilmCraft's compositor, text, caption and audio crates,
//! none of which a decoder needs, into the phone build: 25 more crates in the core's own graph, and nine
//! even in a plugin library whose app already uses the rest, for about 60 KB of wrapper once linked. This
//! one follows its behaviour in code of its own.

use std::collections::{BTreeMap, BTreeSet};

use filmcraft_codecs::hw::{FrameStreamInfo, NalStreamInfo, StreamInfo, note_hw_fallback, note_hw_frames, note_hw_session};
use filmcraft_codecs::{CodecError, DecodedFrame, Result, VideoDecoder, software_video_decoder};
use filmcraft_isobmff::SampleEntry;

/// How much a replay may hold and produce. It runs inside one decode call, so its length is how long
/// that call takes: at most 600 samples, twenty seconds at 30 pictures a second, and 256 MiB, the two
/// bounds FilmCraft's hybrid decoder keeps. A replay holds the samples since the newest restart sample it
/// can start at (see `Replay::advance`): a GOP, and past it about as many samples as the decoder holds
/// pictures. Past a bound it gives up its oldest GOP first (see `Replay::keep`).
/// The pictures bound is for a corrupt access unit, which can make one sample decode to many pictures,
/// and so turn a bounded replay into an unbounded queue; FilmCraft's hybrid decoder bounds that too.
const BOUNDS: Bounds = Bounds { samples: 600, bytes: 256 << 20, pictures: 4096 };

#[derive(Clone, Copy)]
struct Bounds {
    samples: usize,
    bytes: usize,
    pictures: usize,
}

/// What a sample means for the replay.
#[derive(Clone, Copy)]
enum Restart {
    /// Decoding cannot start at it.
    No,
    /// Decoding can start at it with no earlier state: an H.264 IDR, an HEVC IDR or BLA, a VP9 or AV1
    /// key frame.
    Clean,
    /// An HEVC CRA. Its leading (RASL) pictures follow it in decode order and refer to the GOP before it,
    /// which a decoder that starts at the CRA has not seen, so it leaves them out.
    KeepsPrevious,
}

impl Restart {
    fn of(stream: &StreamInfo, sample: &[u8]) -> Self {
        if !stream.is_irap(sample) {
            Self::No
        } else if stream.keeps_previous_restart(sample) {
            Self::KeepsPrevious
        } else {
            Self::Clean
        }
    }
}

/// A sample kept for a replay.
struct Kept {
    pts: i64,
    sample: Vec<u8>,
    restart: Restart,
    /// The caller already has this sample's picture.
    delivered: bool,
}

/// The samples, in decode order, a software decoder needs to reach the hardware decoder's state.
struct Replay {
    /// From the replay's start (see `advance`); `None` once a bound was passed with no restart sample left to
    /// start at, until the next one.
    kept: Option<Vec<Kept>>,
    bytes: usize,
    bounds: Bounds,
}

impl Replay {
    /// Nothing kept yet: the first sample fed is where a replay starts, as decoding does.
    fn new(bounds: Bounds) -> Self {
        Self { kept: Some(Vec::new()), bytes: 0, bounds }
    }

    fn clear(&mut self) {
        *self = Self::new(self.bounds);
    }

    fn keep(&mut self, stream: &StreamInfo, sample: &[u8], pts: i64) {
        let restart = Restart::of(stream, sample);
        let restarts = !matches!(restart, Restart::No);
        // A restart sample after a bound was passed has lost everything before it, and is still the best start
        // left.
        if restarts && self.kept.is_none() {
            self.clear();
        }
        let Some(kept) = self.kept.as_mut() else { return };
        // Past a bound the replay gives up its oldest GOP first, its start moving to the next restart sample it
        // holds, or to this one. That is never later than FilmCraft's hybrid decoder's replay starts while that
        // replay fits the bounds, so a picture this one can no longer make is one that one could not make
        // either. With no restart sample left to start at, or none but the start, there is no replay.
        let mut bytes = self.bytes.saturating_add(sample.len());
        while kept.len() >= self.bounds.samples || bytes > self.bounds.bytes {
            let next = kept.iter().skip(1).position(|later| !matches!(later.restart, Restart::No)).map(|at| at.saturating_add(1));
            let Some(start) = next.or(restarts.then_some(kept.len())).filter(|start| *start > 0) else {
                self.kept = None;
                return;
            };
            bytes = bytes.saturating_sub(drop_before(kept, start));
        }
        self.bytes = bytes;
        kept.push(Kept { pts, sample: sample.to_vec(), restart, delivered: false });
        self.advance();
    }

    /// Notes that the caller has the pictures with these presentation times, each its sample's.
    fn delivered(&mut self, pictures: impl IntoIterator<Item = i64>) {
        let Some(kept) = self.kept.as_mut() else { return };
        for pts in pictures {
            if let Some(sample) = kept.iter_mut().rev().find(|sample| sample.pts == pts) {
                sample.delivered = true;
            }
        }
        self.advance();
    }

    /// Moves the replay's start to the newest restart sample a replay can start at without losing a picture
    /// the caller has still to get.
    ///
    /// Decoders hand pictures back in presentation order, and a sample before a restart sample in decoding
    /// order presents before it. So once the caller has a restart sample's own picture it has every picture
    /// presenting before it, the leading pictures that follow it in decoding order included. A clean restart
    /// sample can start the replay sooner, once the caller has the picture of every sample before it, since
    /// its leading pictures decode from it; a CRA cannot, since its leading pictures are still to come and a
    /// replay from it leaves them out. Until then the replay keeps an earlier start, however many pictures
    /// the decoder holds, so a decoder that dies holding them loses none. The samples presenting before the
    /// replay's start, its leading pictures, hold nothing back by themselves: the start's own picture, which
    /// comes out after them, is waited for, and a run started at a CRA or BLA never gives its RASL pictures,
    /// which would otherwise hold the start back for good.
    fn advance(&mut self) {
        let Some(kept) = self.kept.as_mut() else { return };
        let floor = kept.first().map_or(i64::MIN, |first| first.pts);
        let (mut start, mut waiting) = (0, false);
        for (at, sample) in kept.iter().enumerate() {
            let starts = match sample.restart {
                Restart::No => false,
                Restart::Clean => sample.delivered || !waiting,
                Restart::KeepsPrevious => sample.delivered,
            };
            if starts {
                start = at;
            }
            waiting |= !sample.delivered && sample.pts >= floor;
        }
        self.bytes = self.bytes.saturating_sub(drop_before(kept, start));
    }

    fn take(&mut self) -> Option<Vec<Kept>> {
        let kept = self.kept.take();
        self.clear();
        kept
    }
}

/// Drops the samples before `start` from `kept`, and answers how many bytes they held.
fn drop_before(kept: &mut Vec<Kept>, start: usize) -> usize {
    let start = start.min(kept.len());
    kept.drain(..start).fold(0, |bytes: usize, gone| bytes.saturating_add(gone.sample.len()))
}

enum Engine<D> {
    Hardware(D),
    Software(Box<dyn VideoDecoder>),
}

/// Makes the software decoder the hardware one hands over to.
type SoftwareMaker = Box<dyn Fn() -> Result<Box<dyn VideoDecoder>> + Send>;

/// A hardware decoder that can say its end of the stream failed. FilmCraft's [`VideoDecoder::flush`]
/// answers pictures and no error, so a decoder that fails while it drains would end the stream early with
/// nothing to show for it; [`Fallback`] asks this instead.
pub trait Draining: VideoDecoder {
    /// The pictures the decoder still holds at the end of the stream, or why it could not say. There is no
    /// default: one answering [`VideoDecoder::flush`]'s pictures would hide the very failure this asks about,
    /// so every decoder wrapped in [`Fallback`] answers for its own end, a decoder whose end cannot fail
    /// included.
    fn drain(&mut self) -> Result<Vec<DecodedFrame>>;
}

/// Wraps the hardware decoder `D`. When `D` fails, or a sample carries parameters other than the ones
/// `D` was set up with, or `D` fails while the stream's end is flushed, it switches to the software decoder
/// and replays the samples back to the restart sample before the oldest picture the caller does not have
/// yet, so the caller sees one continuous stream: the pictures it already has are left out, and the ones
/// `D` still held come out in presentation order.
///
/// `D` reports [`CodecError::Cancelled`] only for a sample it has not taken: FilmCraft's decode loop
/// feeds a sample again after any error.
pub struct Fallback<D> {
    engine: Engine<D>,
    stream: StreamInfo,
    software: SoftwareMaker,
    replay: Replay,
    /// After the switch: presentation times the caller has that the software decoder decodes again.
    delivered: BTreeSet<i64>,
    /// After the switch: pictures the caller does not have yet, until the software decoder's output
    /// passes them: the ones the hardware decoder still held, and those of a replay whose last sample
    /// failed.
    held: BTreeMap<i64, DecodedFrame>,
    draft: bool,
}

impl<D: Draining> Fallback<D> {
    /// Wraps `hardware`, a decoder for the stream `entry` describes; `stream` is what FilmCraft's
    /// hardware-decoder support reads from `entry`, and the decoder switched to is FilmCraft's software
    /// decoder for `entry`.
    pub fn new(hardware: D, entry: &SampleEntry, stream: StreamInfo) -> Self {
        let entry = entry.clone();
        Self::with_software(hardware, stream, move || software_video_decoder(&entry), BOUNDS)
    }

    fn with_software(hardware: D, stream: StreamInfo, software: impl Fn() -> Result<Box<dyn VideoDecoder>> + Send + 'static, bounds: Bounds) -> Self {
        note_hw_session();
        Self {
            engine: Engine::Hardware(hardware),
            stream,
            software: Box::new(software),
            replay: Replay::new(bounds),
            delivered: BTreeSet::new(),
            held: BTreeMap::new(),
            draft: false,
        }
    }

    fn active(&self) -> &dyn VideoDecoder {
        match &self.engine {
            Engine::Hardware(hardware) => hardware,
            Engine::Software(software) => software.as_ref(),
        }
    }

    fn active_mut(&mut self) -> &mut dyn VideoDecoder {
        match &mut self.engine {
            Engine::Hardware(hardware) => hardware,
            Engine::Software(software) => software.as_mut(),
        }
    }

    /// Notes the hardware decoder's pictures as the caller's, so a replay leaves them out.
    fn delivered(&mut self, pictures: Vec<DecodedFrame>) -> Vec<DecodedFrame> {
        note_hw_frames(pictures.len());
        self.replay.delivered(pictures.iter().map(|picture| picture.pts));
        pictures
    }

    /// The software decoder to hand over to, in the caller's draft mode, with the switch counted.
    fn software_decoder(&self) -> Result<Box<dyn VideoDecoder>> {
        let mut software = (self.software)()?;
        software.set_draft(self.draft);
        note_hw_fallback();
        Ok(software)
    }

    /// Makes `software` the engine: the caller's pictures and those the failed hardware decoder still held
    /// are noted, and the replay is returned. When a bound left no replay, the software decoder starts at the
    /// next restart sample, or at the caller's next seek, and the pictures the hardware decoder still held are
    /// returned instead.
    fn hand_over(&mut self, software: Box<dyn VideoDecoder>) -> std::result::Result<Vec<Kept>, Vec<DecodedFrame>> {
        let still_held = self.active_mut().flush();
        let replay = self.replay.take();
        self.engine = Engine::Software(software);
        let Some(replay) = replay else { return Err(still_held) };
        self.delivered = replay.iter().filter(|kept| kept.delivered).map(|kept| kept.pts).collect();
        self.held = still_held.into_iter().map(|picture| (picture.pts, picture)).collect();
        Ok(replay)
    }

    /// Feeds the software decoder the replay, and returns its pictures and the error of the last sample if
    /// the software decoder rejected it. A replay's pictures are merged only once the whole replay has run,
    /// as FilmCraft's hybrid does: until then they are the replay's own output, so any error can drop them
    /// without touching what the caller has or what the failed hardware decoder held.
    fn replayed(&mut self, replay: &[Kept]) -> Result<(Vec<DecodedFrame>, Option<CodecError>)> {
        let last = replay.len().saturating_sub(1);
        let mut frames = Vec::new();
        let mut rejected = None;
        let mut produced = 0usize;
        for (index, kept) in replay.iter().enumerate() {
            match self.active_mut().decode(&kept.sample, kept.pts) {
                Ok(out) => {
                    produced = produced.saturating_add(out.len());
                    if produced > self.replay.bounds.pictures {
                        // The replay's own pictures go with the error, as a corrupt stream's do. What the
                        // caller has, and what the failed hardware decoder held, stay: the software decoder
                        // can still return pictures the caller has, and they must not come again.
                        return Err(CodecError::Decode("the software decoder produced too many pictures replaying the stream".into()));
                    }
                    frames.extend(out);
                }
                Err(error) if index == last => rejected = Some(error),
                // The caller had this sample's answer long ago, and software decoding from the restart
                // would have gone on past it too.
                Err(_) => {}
            }
        }
        Ok((frames, rejected))
    }

    /// Switches to the software decoder after `failure` on `sample`, replays the kept samples and that
    /// one, and returns the pictures the caller does not have yet.
    fn switch(&mut self, failure: CodecError, sample: &[u8], pts: i64) -> Result<Vec<DecodedFrame>> {
        // Without a software decoder the hardware one stays, and the sample is not kept: the caller
        // feeds it again.
        let Ok(software) = self.software_decoder() else { return Err(failure) };
        self.replay.keep(&self.stream, sample, pts);
        let Ok(replay) = self.hand_over(software) else { return Err(failure) };
        let (frames, rejected) = self.replayed(&replay)?;
        match rejected {
            None => Ok(self.merge(frames)),
            Some(error) => {
                // The failed sample's own error is this call's; the replay's pictures, except those the
                // caller already has, wait in the held map and come out in order with the next calls, among
                // the ones the failed hardware decoder held and never among the pictures the caller has.
                for picture in frames {
                    if !self.delivered.contains(&picture.pts) {
                        self.held.insert(picture.pts, picture);
                    }
                }
                Err(error)
            }
        }
    }

    /// The hardware decoder failed while draining the end of the stream: the software decoder replays the
    /// kept samples, ends the stream itself, and the pictures the caller does not have yet come out, every
    /// one: the replay starts at a restart sample before the oldest of them, so every picture a healthy
    /// decoder would still have given is made again. That reach is what the replay bounds limit: past them
    /// the replay keeps its last GOP, so a picture the failed decoder held from before it, and lost, is not
    /// made again, as FilmCraft's hybrid decoder's replay would not make it. When the replay cannot run (no
    /// software decoder, one GOP past a bound by itself, a replay that fails), the pictures the hardware
    /// decoder still held are all there is: FilmCraft's trait has no error for the end of a stream, so the
    /// caller's decode loop finds those pictures missing, and makes them again only at its next seek.
    fn switch_at_the_end(&mut self) -> Vec<DecodedFrame> {
        let Ok(software) = self.software_decoder() else { return self.active_mut().flush() };
        let replay = match self.hand_over(software) {
            Ok(replay) => replay,
            Err(still_held) => return still_held,
        };
        match self.replayed(&replay) {
            Ok((frames, _)) => {
                let mut out = self.merge(frames);
                out.extend(self.flush());
                out
            }
            Err(_) => std::mem::take(&mut self.held).into_values().collect(),
        }
    }

    /// The software decoder's pictures after the switch, with the ones the caller has left out and each
    /// held one put before the first picture that follows it in presentation order (a software picture
    /// replaces a held one with its presentation time).
    fn merge(&mut self, pictures: Vec<DecodedFrame>) -> Vec<DecodedFrame> {
        let mut out = Vec::with_capacity(pictures.len());
        for picture in pictures {
            if self.delivered.remove(&picture.pts) {
                continue;
            }
            while let Some(held) = self.held.first_entry() {
                if *held.key() >= picture.pts {
                    break;
                }
                out.push(held.remove());
            }
            self.held.remove(&picture.pts);
            out.push(picture);
        }
        out
    }
}

/// What FilmCraft's hardware-decoder support reads from the stream `entry` describes; `None` for a
/// stream no hardware decoder takes.
pub(crate) fn stream_info(entry: &SampleEntry) -> Option<Result<StreamInfo>> {
    match NalStreamInfo::from_entry(entry) {
        Some(nal) => Some(nal.map(StreamInfo::from)),
        None => FrameStreamInfo::from_entry(entry).map(|frame| frame.map(StreamInfo::from)),
    }
}

// FilmCraft asks this decoder and never the one inside, so a method FilmCraft adds must be answered here for
// both engines. The lint names one left to the trait, whose answer would hide the engine's.
#[deny(clippy::missing_trait_methods)]
impl<D: Draining> VideoDecoder for Fallback<D> {
    fn decode(&mut self, sample: &[u8], pts: i64) -> Result<Vec<DecodedFrame>> {
        let outcome = match &mut self.engine {
            Engine::Software(software) => {
                let pictures = software.decode(sample, pts)?;
                return Ok(self.merge(pictures));
            }
            // The hardware session was set up from the sample entry's parameters and cannot decode past
            // in-band ones that differ.
            Engine::Hardware(_) if self.stream.parameters_changed(sample) => {
                Err(CodecError::Decode("in-band parameters differ from the sample entry's".into()))
            }
            Engine::Hardware(hardware) => hardware.decode(sample, pts),
        };
        match outcome {
            Ok(pictures) => {
                self.replay.keep(&self.stream, sample, pts);
                Ok(self.delivered(pictures))
            }
            // The caller no longer wants the picture: nothing failed, and the sample is not kept, since
            // the caller feeds it again when it does.
            Err(CodecError::Cancelled) => Err(CodecError::Cancelled),
            Err(failure) => self.switch(failure, sample, pts),
        }
    }

    fn flush(&mut self) -> Vec<DecodedFrame> {
        if let Engine::Hardware(hardware) = &mut self.engine {
            return match hardware.drain() {
                Ok(pictures) => self.delivered(pictures),
                Err(_) => self.switch_at_the_end(),
            };
        }
        let pictures = self.active_mut().flush();
        let mut out = self.merge(pictures);
        out.extend(std::mem::take(&mut self.held).into_values());
        out
    }

    fn reset(&mut self) {
        self.replay.clear();
        self.delivered.clear();
        self.held.clear();
        self.active_mut().reset();
    }

    fn name(&self) -> &str {
        self.active().name()
    }

    fn intra_only(&self) -> bool {
        self.active().intra_only()
    }

    // Answered from the stream, as the software decoder answers them, so seeking and catching up treat
    // the stream alike in hardware and in software.
    fn is_random_access(&self, sample: &[u8]) -> Option<bool> {
        self.stream.is_random_access(sample)
    }

    fn is_disposable(&self, sample: &[u8]) -> bool {
        self.stream.is_disposable(sample)
    }

    fn set_draft(&mut self, on: bool) {
        self.draft = on;
        self.active_mut().set_draft(on);
    }

    fn thread_limited(&self) -> bool {
        self.active().thread_limited()
    }

    fn awaits_keyframe(&self) -> bool {
        self.active().awaits_keyframe()
    }

    // FilmCraft answers this for a decoder, by how its factory is registered. This crate registers its factory
    // as one of exact pictures ([`crate::register`]), so neither engine has a tolerance.
    fn tolerance(&self) -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;
    use std::sync::{Arc, Mutex};

    use filmcraft_codecs::hw::{NalCodec, hw_stats};
    use filmcraft_isobmff::{CodecConfig, FourCc};

    use super::*;
    use crate::fixtures::{
        avc_entry, counters, every_picture, pps, prores_entry, reordered_entry, reordered_samples, sps, through_a_failed_drain, tiny_entry, tiny_samples,
        two_runs,
    };
    use crate::layout::Codec;
    use crate::order::{HardwareDecoder, RawDecoder};
    use filmcraft_codecs::hw::FrameCodec;

    // The last byte of a test sample tells the fakes what to do with it.
    const PLAIN: u8 = 0;
    /// The hardware fake fails.
    const FAIL: u8 = 0xEE;
    /// The software fake rejects it.
    const REJECT: u8 = 0xDD;
    /// Both fakes fail.
    const BOTH: u8 = 0xBB;
    /// The hardware fake reports it cancelled the first time it is fed.
    const CANCEL: u8 = 0xCC;

    // H.264 NAL headers: an IDR slice, a slice other pictures refer to, and one none refers to.
    const IDR: &[u8] = &[0x65];
    const P: &[u8] = &[0x41];
    const B: &[u8] = &[0x01];
    // HEVC NAL headers (type, then TemporalId + 1): IDR_W_RADL, CRA, TRAIL_R, and TRAIL_N, a picture none
    // refers to.
    const HEVC_IDR: &[u8] = &[19 << 1, 1];
    const CRA: &[u8] = &[21 << 1, 1];
    const TRAIL: &[u8] = &[1 << 1, 1];
    const TRAIL_N: &[u8] = &[0, 1];
    const RASL: &[u8] = &[8 << 1, 1];

    /// A length-prefixed access unit of the NAL units `nals`.
    fn access_unit(nals: &[&[u8]]) -> Vec<u8> {
        nals.iter().flat_map(|nal| u32::try_from(nal.len()).unwrap().to_be_bytes().into_iter().chain(nal.iter().copied())).collect()
    }

    /// A one-NAL sample with this header and last byte, at presentation time `pts`.
    fn at(pts: i64, header: &[u8], tag: u8) -> (i64, Vec<u8>) {
        (pts, access_unit(&[&[header, &[tag]].concat()]))
    }

    /// A one-picture Motion-JPEG stream: FilmCraft's own decoder turns it into a real `DecodedFrame`,
    /// the one thing the fakes below cannot build themselves.
    fn tiny_jpeg() -> Vec<u8> {
        let huffman = |class: u8| [&[0xFF, 0xC4, 0x00, 0x14, class, 1][..], &[0; 15], &[0]].concat();
        [
            &[0xFF, 0xD8, 0xFF, 0xDB, 0x00, 0x43, 0x00][..],
            &[1; 64],
            &[0xFF, 0xC0, 0x00, 0x0B, 0x08, 0x00, 0x08, 0x00, 0x08, 0x01, 0x01, 0x11, 0x00],
            &huffman(0x00),
            &huffman(0x10),
            &[0xFF, 0xDA, 0x00, 0x08, 0x01, 0x01, 0x00, 0x00, 0x3F, 0x00, 0x3F, 0xFF, 0xD9],
        ]
        .concat()
    }

    fn picture(pts: i64) -> DecodedFrame {
        let entry = SampleEntry::video(FourCc(*b"jpeg"), CodecConfig::Jpeg { fourcc: FourCc(*b"jpeg") }, 8, 8);
        let mut decoder = software_video_decoder(&entry).unwrap();
        let mut frame = decoder.decode(&tiny_jpeg(), pts).unwrap().remove(0);
        frame.pts = pts;
        frame
    }

    fn avc() -> StreamInfo {
        NalStreamInfo::from_entry(&avc_entry()).unwrap().unwrap().into()
    }

    /// FilmCraft's HEVC rules over the same record: only the samples' NAL unit types matter here.
    fn hevc() -> StreamInfo {
        let mut info = NalStreamInfo::from_entry(&avc_entry()).unwrap().unwrap();
        info.codec = NalCodec::Hevc;
        info.into()
    }

    fn av1() -> StreamInfo {
        FrameStreamInfo::for_tests(FrameCodec::Av1, 0, 10, (1, 1), (640, 360)).into()
    }

    // The first byte of an AV1 frame header: a shown key frame, and a shown inter frame.
    const KEY: u8 = 0x10;
    const INTER: u8 = 0x30;

    /// An AV1 sample of one frame OBU, with its size: the frame header's first byte, then `tag`.
    fn av1_frame(header: u8, tag: u8) -> Vec<u8> {
        vec![(6 << 3) | 2, 2, header, tag]
    }

    type Fed = Arc<Mutex<Vec<i64>>>;

    /// Returns one picture per sample, `latency` samples late (a flush returns the rest), and fails on a
    /// sample whose last byte is in `fails_on`.
    struct Fake {
        name: &'static str,
        fails_on: &'static [u8],
        latency: usize,
        cancels: bool,
        /// Loses the pictures it held when it fails, or when its drain fails, as a hardware decoder whose
        /// session is lost does.
        forgets: bool,
        /// Fails when asked to drain, keeping the pictures it holds unless it `forgets`, as a hardware
        /// decoder whose reorder buffer outlives its codec does.
        drain_fails: bool,
        /// What it says of itself.
        intra_only: bool,
        thread_limited: bool,
        pending: VecDeque<i64>,
        fed: Fed,
        drafted: Arc<Mutex<Vec<bool>>>,
    }

    impl VideoDecoder for Fake {
        fn decode(&mut self, sample: &[u8], pts: i64) -> Result<Vec<DecodedFrame>> {
            self.fed.lock().unwrap().push(pts);
            let tag = sample.last().copied().unwrap_or(PLAIN);
            if self.fails_on.contains(&tag) {
                if self.forgets {
                    self.pending.clear();
                }
                return Err(CodecError::Decode("injected".into()));
            }
            if tag == CANCEL && self.cancels {
                self.cancels = false;
                return Err(CodecError::Cancelled);
            }
            self.pending.push_back(pts);
            let ready = self.pending.len().saturating_sub(self.latency);
            Ok(self.pending.drain(..ready).map(picture).collect())
        }
        fn flush(&mut self) -> Vec<DecodedFrame> {
            self.pending.drain(..).map(picture).collect()
        }
        fn reset(&mut self) {
            self.pending.clear();
        }
        fn set_draft(&mut self, on: bool) {
            self.drafted.lock().unwrap().push(on);
        }
        fn name(&self) -> &str {
            self.name
        }
        fn intra_only(&self) -> bool {
            self.intra_only
        }
        fn thread_limited(&self) -> bool {
            self.thread_limited
        }
    }

    impl Draining for Fake {
        fn drain(&mut self) -> Result<Vec<DecodedFrame>> {
            if self.drain_fails {
                if self.forgets {
                    self.pending.clear();
                }
                return Err(CodecError::Decode("injected drain failure".into()));
            }
            Ok(self.flush())
        }
    }

    fn fake(name: &'static str, fails_on: &'static [u8], latency: usize) -> Fake {
        Fake {
            name,
            fails_on,
            latency,
            cancels: name == "hardware",
            forgets: false,
            drain_fails: false,
            intra_only: false,
            thread_limited: false,
            pending: VecDeque::new(),
            fed: Fed::default(),
            drafted: Arc::default(),
        }
    }

    /// A rig: the fakes' latencies, the stream, the attempt from which the software decoder can be made,
    /// and the replay's bounds.
    struct Setup {
        hardware: usize,
        software: usize,
        stream: StreamInfo,
        available_from: u32,
        bounds: Bounds,
        /// The hardware fake loses the pictures it held when it fails, or fails to drain.
        forgets: bool,
        /// The hardware fake fails when drained.
        drain_fails: bool,
    }

    impl Default for Setup {
        fn default() -> Self {
            Self { hardware: 0, software: 0, stream: avc(), available_from: 1, bounds: BOUNDS, forgets: false, drain_fails: false }
        }
    }

    impl Setup {
        fn rig(self) -> Rig {
            let hardware = Fake { forgets: self.forgets, drain_fails: self.drain_fails, ..fake("hardware", &[FAIL, BOTH], self.hardware) };
            let software = fake("software", &[REJECT, BOTH], self.software);
            let (hardware_fed, software_fed) = (Arc::clone(&hardware.fed), Arc::clone(&software.fed));
            let (hardware_draft, software_draft) = (Arc::clone(&hardware.drafted), Arc::clone(&software.drafted));
            let software = Mutex::new(Some(software));
            let made = Arc::new(Mutex::new(0));
            let attempts = Arc::clone(&made);
            let available_from = self.available_from;
            let make = move || {
                let mut attempts = attempts.lock().unwrap();
                *attempts += 1;
                if *attempts < available_from {
                    return Err(CodecError::Unsupported("no software decoder yet".into()));
                }
                let software = software.lock().unwrap().take().expect("the software decoder is made once");
                Ok(Box::new(software) as Box<dyn VideoDecoder>)
            };
            Rig {
                _counters: counters(),
                decoder: Fallback::with_software(hardware, self.stream, make, self.bounds),
                hardware: hardware_fed,
                software: software_fed,
                hardware_draft,
                software_draft,
                made,
            }
        }
    }

    /// Makes `software` the one time a switch asks for a software decoder.
    fn once(software: impl VideoDecoder + 'static) -> impl Fn() -> Result<Box<dyn VideoDecoder>> + Send + 'static {
        let software = Mutex::new(Some(Box::new(software) as Box<dyn VideoDecoder>));
        move || Ok(software.lock().unwrap().take().expect("the software decoder is made once"))
    }

    /// What a call returned: its pictures' presentation times, or that it failed or was cancelled.
    type Outcome = std::result::Result<Vec<i64>, &'static str>;

    struct Rig {
        /// Held for the rig's life: FilmCraft's switch counter is process-wide, so a test reads it only while no
        /// other rig switches.
        _counters: std::sync::MutexGuard<'static, ()>,
        decoder: Fallback<Fake>,
        hardware: Fed,
        software: Fed,
        hardware_draft: Arc<Mutex<Vec<bool>>>,
        software_draft: Arc<Mutex<Vec<bool>>>,
        made: Arc<Mutex<u32>>,
    }

    impl Rig {
        fn feed(&mut self, samples: &[(i64, Vec<u8>)]) -> Vec<Outcome> {
            samples
                .iter()
                .map(|(pts, sample)| match self.decoder.decode(sample, *pts) {
                    Ok(pictures) => Ok(pictures.iter().map(|p| p.pts).collect()),
                    Err(CodecError::Cancelled) => Err("cancelled"),
                    Err(_) => Err("failed"),
                })
                .collect()
        }
        fn flush(&mut self) -> Vec<i64> {
            self.decoder.flush().iter().map(|p| p.pts).collect()
        }
        fn fed_to_hardware(&self) -> Vec<i64> {
            self.hardware.lock().unwrap().clone()
        }
        fn fed_to_software(&self) -> Vec<i64> {
            self.software.lock().unwrap().clone()
        }
        fn hardware_drafts(&self) -> Vec<bool> {
            self.hardware_draft.lock().unwrap().clone()
        }
        fn software_drafts(&self) -> Vec<bool> {
            self.software_draft.lock().unwrap().clone()
        }
        fn made(&self) -> u32 {
            *self.made.lock().unwrap()
        }
        /// Every picture the calls return for `samples` and the flush after them.
        fn through_the_end(&mut self, samples: &[(i64, Vec<u8>)]) -> Vec<i64> {
            let mut seen = pictures(&self.feed(samples));
            seen.extend(self.flush());
            seen
        }
        /// Feeds two GOPs whose fifth sample fails the hardware decoder, and returns the calls with
        /// every picture the caller ended up with. A hardware decoder two samples late still holds 2 and 3
        /// when it fails.
        fn fail_in_the_second_gop(&mut self) -> (Vec<Outcome>, Vec<i64>) {
            let outcomes = self.feed(&[at(0, IDR, PLAIN), at(1, P, PLAIN), at(2, IDR, PLAIN), at(3, P, PLAIN), at(4, P, FAIL), at(5, P, PLAIN)]);
            let mut seen = pictures(&outcomes);
            seen.extend(self.flush());
            (outcomes, seen)
        }
    }

    /// Every picture the calls returned, in order.
    fn pictures(outcomes: &[Outcome]) -> Vec<i64> {
        outcomes.iter().flat_map(|outcome| outcome.clone().unwrap_or_default()).collect()
    }

    #[test]
    fn an_error_switches_to_software_and_replays_from_the_last_random_access_sample() {
        let mut rig = Setup::default().rig();
        let out = rig.feed(&[at(0, IDR, PLAIN), at(1, P, PLAIN), at(2, P, PLAIN), at(3, IDR, PLAIN), at(4, P, PLAIN), at(5, P, FAIL), at(6, P, PLAIN)]);
        // The samples since the IDR at 3, the failing one included, and none from before it.
        assert_eq!(rig.fed_to_software(), vec![3, 4, 5, 6]);
        // Pictures 3 and 4 came from hardware already, so the switch returns only the failed sample's.
        assert_eq!(out, (0..7).map(|pts| Ok(vec![pts])).collect::<Vec<_>>());
        assert_eq!(rig.decoder.name(), "software");
        assert_eq!(rig.made(), 1);
        assert_eq!(rig.fed_to_hardware(), vec![0, 1, 2, 3, 4, 5]);
    }

    #[test]
    fn without_an_error_hardware_decodes_every_sample_and_software_is_never_made() {
        let mut rig = Setup::default().rig();
        let out = rig.feed(&[at(0, P, PLAIN), at(1, P, PLAIN), at(2, IDR, PLAIN), at(3, P, PLAIN)]);
        assert_eq!(pictures(&out), vec![0, 1, 2, 3]);
        assert_eq!(rig.fed_to_hardware().len(), 4);
        assert_eq!(rig.made(), 0);
        assert!(rig.fed_to_software().is_empty());
        assert_eq!(rig.decoder.name(), "hardware");
    }

    /// An HEVC run whose only random access points are the CRAs at 2 and 4, failing at 6.
    fn cra_run() -> Vec<(i64, Vec<u8>)> {
        vec![at(0, HEVC_IDR, PLAIN), at(1, TRAIL, PLAIN), at(2, CRA, PLAIN), at(3, TRAIL, PLAIN), at(4, CRA, PLAIN), at(5, TRAIL, PLAIN), at(6, TRAIL, FAIL)]
    }

    #[test]
    fn after_an_hevc_cra_the_replay_starts_at_the_restart_before_it() {
        let mut rig = Setup { stream: hevc(), hardware: 2, ..Setup::default() }.rig();
        let out = rig.feed(&cra_run());
        // The hardware decoder is two pictures late: when it fails at 6 the caller has the CRA at 2's picture
        // but not the CRA at 4's, whose leading pictures a replay from it would leave out, so the replay starts
        // at the CRA at 2. Each CRA takes the start once its own picture is out, so a stream of CRAs never
        // keeps the whole movie.
        assert_eq!(rig.fed_to_software(), vec![2, 3, 4, 5, 6]);
        assert_eq!(pictures(&out), vec![0, 1, 2, 3, 4, 5, 6]);
    }

    #[test]
    fn a_cra_starts_the_replay_itself_once_the_caller_has_its_picture() {
        let mut rig = Setup { stream: hevc(), ..Setup::default() }.rig();
        let out = rig.feed(&cra_run());
        // Nothing is late here: the caller has the CRA at 4's picture, and so every one before it, so the
        // replay starts at the newest CRA, keeping one GOP, not two.
        assert_eq!(rig.fed_to_software(), vec![4, 5, 6]);
        assert_eq!(pictures(&out), vec![0, 1, 2, 3, 4, 5, 6]);
    }

    #[test]
    fn pictures_the_software_decoder_returns_late_are_left_out_when_the_caller_has_them() {
        let mut rig = Setup { software: 2, ..Setup::default() }.rig();
        let out = rig.feed(&[at(0, IDR, PLAIN), at(1, P, PLAIN), at(2, P, PLAIN), at(3, P, FAIL), at(4, P, PLAIN), at(5, P, PLAIN)]);
        let mut seen = pictures(&out);
        seen.extend(rig.flush());
        // Every picture once, in order, though the software decoder returns 2 again after the switch.
        assert_eq!(seen, vec![0, 1, 2, 3, 4, 5]);
    }

    #[test]
    fn pictures_the_hardware_decoder_still_held_come_out_in_presentation_order() {
        let mut rig = Setup { hardware: 2, ..Setup::default() }.rig();
        let out = rig.feed(&[at(0, IDR, PLAIN), at(1, P, PLAIN), at(2, IDR, PLAIN), at(3, P, FAIL)]);
        // Picture 1 belongs to a sample that decodes before the IDR at 2 and the caller is waiting for it,
        // so the replay starts at the IDR at 0 and makes it again; the picture the caller has is not repeated.
        assert_eq!(rig.fed_to_software(), vec![0, 1, 2, 3]);
        assert_eq!(out, vec![Ok(vec![]), Ok(vec![]), Ok(vec![0]), Ok(vec![1, 2, 3])]);
    }

    #[test]
    fn the_replay_goes_on_past_a_sample_the_software_decoder_rejects() {
        let mut rig = Setup::default().rig();
        let out = rig.feed(&[at(0, IDR, PLAIN), at(1, P, REJECT), at(2, P, PLAIN), at(3, P, FAIL), at(4, P, PLAIN)]);
        assert_eq!(rig.fed_to_software(), vec![0, 1, 2, 3, 4]);
        assert_eq!(out, (0..5).map(|pts| Ok(vec![pts])).collect::<Vec<_>>());
    }

    #[test]
    fn when_the_software_decoder_rejects_the_failed_sample_too_its_error_comes_back_and_the_pictures_follow() {
        // Picture 1 follows whether the failed hardware decoder still held it or lost it with its session,
        // when the replay's is the only one left.
        for forgets in [false, true] {
            let mut rig = Setup { hardware: 1, forgets, ..Setup::default() }.rig();
            let out = rig.feed(&[at(0, IDR, PLAIN), at(1, P, PLAIN), at(2, P, BOTH), at(3, P, PLAIN)]);
            assert_eq!(out, vec![Ok(vec![]), Ok(vec![0]), Err("failed"), Ok(vec![1, 3])], "forgets {forgets}");
        }
    }

    #[test]
    fn a_failure_on_a_restart_sample_replays_that_sample_alone() {
        let mut rig = Setup::default().rig();
        let out = rig.feed(&[at(0, IDR, PLAIN), at(1, P, PLAIN), at(2, IDR, FAIL), at(3, P, PLAIN)]);
        assert_eq!(rig.fed_to_software(), vec![2, 3]);
        assert_eq!(pictures(&out), vec![0, 1, 2, 3]);
    }

    #[test]
    fn a_failure_on_the_first_sample_replays_it_whatever_it_is() {
        let mut rig = Setup::default().rig();
        assert_eq!(rig.feed(&[at(0, P, FAIL), at(1, P, PLAIN)]), vec![Ok(vec![0]), Ok(vec![1])]);
        assert_eq!(rig.fed_to_software(), vec![0, 1]);
    }

    #[test]
    fn after_the_switch_a_software_error_passes_through_and_nothing_switches_again() {
        let mut rig = Setup::default().rig();
        let out = rig.feed(&[at(0, IDR, PLAIN), at(1, P, FAIL), at(2, P, REJECT), at(3, P, FAIL)]);
        // FAIL is the hardware fake's failure, which the software decoder decodes.
        assert_eq!(out, vec![Ok(vec![0]), Ok(vec![1]), Err("failed"), Ok(vec![3])]);
        assert_eq!(rig.made(), 1);
        assert_eq!(rig.fed_to_hardware(), vec![0, 1]);
    }

    #[test]
    fn a_cancelled_decode_is_not_a_failure_and_its_sample_is_kept_once() {
        let mut rig = Setup::default().rig();
        let out = rig.feed(&[at(0, IDR, PLAIN), at(1, P, CANCEL)]);
        assert_eq!(out, vec![Ok(vec![0]), Err("cancelled")]);
        assert_eq!((rig.made(), rig.decoder.name()), (0, "hardware"));
        // FilmCraft feeds a cancelled sample again when the picture is wanted again.
        let out = rig.feed(&[at(1, P, CANCEL), at(2, P, FAIL)]);
        assert_eq!(out, vec![Ok(vec![1]), Ok(vec![2])]);
        assert_eq!(rig.fed_to_software(), vec![0, 1, 2]);
    }

    #[test]
    fn without_a_software_decoder_the_error_comes_back_the_hardware_decoder_stays_and_the_sample_is_not_kept() {
        let mut rig = Setup { available_from: 2, ..Setup::default() }.rig();
        assert_eq!(rig.feed(&[at(0, IDR, PLAIN), at(1, P, FAIL)]), vec![Ok(vec![0]), Err("failed")]);
        assert_eq!(rig.decoder.name(), "hardware");
        // Fed again, the sample hands over, and the replay has it once.
        assert_eq!(rig.feed(&[at(1, P, FAIL)]), vec![Ok(vec![1])]);
        assert_eq!(rig.fed_to_software(), vec![0, 1]);
        assert_eq!(rig.made(), 2);
    }

    #[test]
    fn past_either_replay_bound_the_switch_has_nothing_to_replay_and_reports_the_error() {
        let length = at(0, IDR, PLAIN).1.len();
        for bounds in [Bounds { samples: 2, bytes: usize::MAX, ..BOUNDS }, Bounds { bytes: 2 * length, ..BOUNDS }] {
            let mut rig = Setup { bounds, ..Setup::default() }.rig();
            let out = rig.feed(&[at(0, IDR, PLAIN), at(1, P, PLAIN), at(2, P, PLAIN), at(3, P, FAIL), at(4, IDR, PLAIN)]);
            // The software decoder takes over at the next restart sample.
            assert_eq!(out, vec![Ok(vec![0]), Ok(vec![1]), Ok(vec![2]), Err("failed"), Ok(vec![4])]);
            assert_eq!(rig.fed_to_software(), vec![4]);
            assert_eq!(rig.decoder.name(), "software");
        }
    }

    #[test]
    fn a_replay_that_produces_too_many_pictures_is_an_error_and_the_stream_goes_on_in_software() {
        let mut rig = Setup { bounds: Bounds { pictures: 2, ..BOUNDS }, ..Setup::default() }.rig();
        let out = rig.feed(&[at(0, IDR, PLAIN), at(1, P, PLAIN), at(2, P, PLAIN), at(3, P, FAIL), at(4, P, PLAIN)]);
        assert_eq!(out, vec![Ok(vec![0]), Ok(vec![1]), Ok(vec![2]), Err("failed"), Ok(vec![4])]);
        assert_eq!(rig.decoder.name(), "software");
    }

    #[test]
    fn the_replay_bounds_are_the_amounts_filmcrafts_hybrid_decoder_keeps() {
        // The other bound tests set amounts of their own; these are the ones AD8 records as FilmCraft's
        // hybrid decoder's.
        assert_eq!((BOUNDS.samples, BOUNDS.bytes, BOUNDS.pictures), (600, 256 << 20, 4096));
    }

    #[test]
    fn each_replay_bound_holds_exactly_its_amount_as_filmcrafts_hybrid_decoder_does() {
        let length = at(0, IDR, PLAIN).1.len();
        // With the failed sample the replay is four samples of `length` bytes, decoding to four pictures.
        let stream = [at(0, IDR, PLAIN), at(1, P, PLAIN), at(2, P, PLAIN), at(3, P, FAIL)];
        for (fits, short) in [
            (Bounds { samples: 4, ..BOUNDS }, Bounds { samples: 3, ..BOUNDS }),
            (Bounds { bytes: 4 * length, ..BOUNDS }, Bounds { bytes: 4 * length - 1, ..BOUNDS }),
            (Bounds { pictures: 4, ..BOUNDS }, Bounds { pictures: 3, ..BOUNDS }),
        ] {
            assert_eq!(Setup { bounds: fits, ..Setup::default() }.rig().feed(&stream).last(), Some(&Ok(vec![3])));
            assert_eq!(Setup { bounds: short, ..Setup::default() }.rig().feed(&stream).last(), Some(&Err("failed")));
        }
    }

    #[test]
    fn after_a_replay_that_produces_too_many_pictures_none_repeats_and_the_held_ones_still_come() {
        let mut rig = Setup { software: 2, bounds: Bounds { pictures: 1, ..BOUNDS }, ..Setup::default() }.rig();
        let out = rig.feed(&[at(0, IDR, PLAIN), at(1, P, PLAIN), at(2, P, PLAIN), at(3, P, PLAIN), at(4, P, FAIL), at(5, P, PLAIN), at(6, P, PLAIN)]);
        assert_eq!(out.get(4), Some(&Err("failed")));
        let mut seen = pictures(&out);
        seen.extend(rig.flush());
        // The software decoder returns 2 and 3 after the error; the caller had them from hardware. Picture 4
        // goes with the error.
        assert_eq!(seen, vec![0, 1, 2, 3, 5, 6]);
        drop(rig);
        // The hardware decoder still held 2 and 3 when it failed: they come after the error, whether the
        // cap trips before the software decoder returned a picture or after it returned one during the
        // replay. FilmCraft's hybrid merges after the whole replay, so an error drops only the replay's
        // own output: a replay merged as it runs would lose the software picture for 2 at the cap of 1,
        // and the hardware one has already been taken out of the held map to make room for it.
        for cap in [0, 1] {
            let mut rig = Setup { hardware: 2, bounds: Bounds { pictures: cap, ..BOUNDS }, ..Setup::default() }.rig();
            let (out, seen) = rig.fail_in_the_second_gop();
            assert_eq!(out.get(4), Some(&Err("failed")), "cap {cap}");
            assert_eq!(seen, vec![0, 1, 2, 3, 5], "cap {cap}");
        }
    }

    #[test]
    fn an_in_band_parameter_change_hands_over_before_the_hardware_decoder_is_fed_it() {
        let mut rig = Setup::default().rig();
        let repeated = (1, access_unit(&[&sps(), &pps(), &[0x65, PLAIN]]));
        let changed = (2, access_unit(&[&[0x67, 0x42, 0x00, 0x0A], &[0x65, PLAIN]]));
        assert_eq!(rig.feed(&[at(0, IDR, PLAIN), repeated, changed]), vec![Ok(vec![0]), Ok(vec![1]), Ok(vec![2])]);
        // The entry's own parameter sets in band change nothing; another SPS does.
        assert_eq!(rig.fed_to_hardware(), vec![0, 1]);
        assert_eq!(rig.fed_to_software(), vec![2]);
    }

    #[test]
    fn the_switch_hands_the_software_decoder_the_draft_mode_the_caller_had_set() {
        // Draft mode decodes faster, cheaper pictures: dropping the caller's choice at the handover
        // would quietly change what it sees mid-stream. FilmCraft's hybrid carries it across in its
        // fall-back, and so does this switch.
        // Both ways, and the caller's latest choice: FilmCraft's decode loop sets it before every run.
        for draft in [true, false] {
            let mut rig = Setup::default().rig();
            rig.decoder.set_draft(!draft);
            rig.decoder.set_draft(draft);
            rig.feed(&[at(0, IDR, PLAIN), at(1, P, FAIL)]);
            // A decoder never told is out of draft mode, as FilmCraft's are until they are.
            assert_eq!(rig.software_drafts().last().copied().unwrap_or(false), draft, "draft {draft}");
            // The hardware decoder had every choice made before the switch, and the software one has every
            // choice made after it.
            assert_eq!(rig.hardware_drafts(), vec![!draft, draft], "draft {draft}");
            rig.decoder.set_draft(!draft);
            assert_eq!(rig.software_drafts().last().copied(), Some(!draft), "draft {draft}, set after the switch");
            assert_eq!(rig.hardware_drafts().len(), 2, "draft {draft}: the hardware decoder is told nothing after the switch");
        }
    }

    #[test]
    fn random_access_and_disposable_samples_are_answered_as_the_software_decoder_answers_them() {
        let rig = Setup::default().rig();
        let software = software_video_decoder(&avc_entry()).unwrap();
        // The fake answers neither, as a platform decoder that leaves them to the wrapper.
        for (_, sample) in [at(0, B, PLAIN), at(0, P, PLAIN), at(0, IDR, PLAIN)] {
            assert_eq!(rig.decoder.is_disposable(&sample), software.is_disposable(&sample));
            assert_eq!(rig.decoder.is_random_access(&sample), software.is_random_access(&sample));
        }
        assert!(rig.decoder.is_disposable(&at(0, B, PLAIN).1));
    }

    /// Every stream a hardware decoder here takes, with samples on which its record answers differently, so
    /// a wrapper that answered one codec with a fixed value would answer one of them wrongly. VP9 is not
    /// among them: no hardware decoder here takes it (`layout::tests`).
    fn served_streams() -> Vec<(&'static str, StreamInfo, Vec<Vec<u8>>)> {
        let hevc_of_depth = |bits: u32| {
            let mut info = NalStreamInfo::from_entry(&avc_entry()).unwrap().unwrap();
            info.codec = NalCodec::Hevc;
            (info.bit_depth_luma, info.bit_depth_chroma) = (bits, bits);
            // One temporal sub-layer, so a picture none refers to is disposable.
            info.highest_tid = Some(0);
            StreamInfo::from(info)
        };
        let hevc_samples = || vec![at(0, HEVC_IDR, PLAIN).1, at(0, TRAIL, PLAIN).1, at(0, TRAIL_N, PLAIN).1];
        vec![
            ("H.264", avc(), vec![at(0, IDR, PLAIN).1, at(0, P, PLAIN).1, at(0, B, PLAIN).1]),
            ("HEVC 8-bit", hevc_of_depth(8), hevc_samples()),
            ("HEVC 10-bit", hevc_of_depth(10), hevc_samples()),
            ("AV1", av1(), vec![av1_frame(KEY, PLAIN), av1_frame(INTER, PLAIN)]),
        ]
    }

    #[test]
    fn each_stream_a_hardware_decoder_takes_is_answered_from_its_own_record_before_and_after_a_switch() {
        for (codec, stream, samples) in served_streams() {
            let record: Vec<_> = samples.iter().map(|sample| (stream.is_random_access(sample), stream.is_disposable(sample))).collect();
            assert!(record.iter().any(|answers| Some(answers) != record.first()), "{codec}: the samples must not all get the same answers");
            let mut rig = Setup { stream: stream.clone(), ..Setup::default() }.rig();
            // The fakes answer neither, so an answer taken from the active decoder shows as the wrong one
            // in each of the two phases.
            for phase in ["hardware", "software"] {
                let answered: Vec<_> = samples.iter().map(|sample| (rig.decoder.is_random_access(sample), rig.decoder.is_disposable(sample))).collect();
                assert_eq!(answered, record, "{codec}, answered by the {phase} decoder");
                assert_eq!(rig.decoder.name(), phase, "{codec}");
                // Every sample's last byte is the fakes' instruction.
                let mut failing = samples.first().cloned().unwrap_or_default();
                if let Some(tag) = failing.last_mut() {
                    *tag = FAIL;
                }
                assert!(rig.decoder.decode(&failing, 0).is_ok(), "{codec}: the failed sample is replayed in software");
            }
        }
    }

    #[test]
    fn an_av1_stream_replays_from_its_last_key_frame() {
        let mut rig = Setup { stream: av1(), ..Setup::default() }.rig();
        let samples = [KEY, INTER, KEY, INTER].iter().zip(0..).map(|(&header, pts)| (pts, av1_frame(header, PLAIN)));
        let mut out = rig.feed(&samples.collect::<Vec<_>>());
        out.extend(rig.feed(&[(4, av1_frame(INTER, FAIL))]));
        assert_eq!(rig.fed_to_software(), vec![2, 3, 4], "the samples since the last key frame, the failed one included");
        assert_eq!(out, (0..5).map(|pts| Ok(vec![pts])).collect::<Vec<_>>());
    }

    #[test]
    fn what_a_decoder_says_of_itself_is_the_one_decoding() {
        let hardware = Fake { thread_limited: true, ..fake("hardware", &[FAIL], 0) };
        let software = Fake { intra_only: true, ..fake("software", &[], 0) };
        let _counters = counters();
        let mut decoder = Fallback::with_software(hardware, avc(), once(software), BOUNDS);
        assert_eq!((decoder.name(), decoder.intra_only(), decoder.thread_limited()), ("hardware", false, true));
        assert!(decoder.decode(&at(0, IDR, FAIL).1, 0).is_ok(), "the failed sample is replayed in software");
        assert_eq!((decoder.name(), decoder.intra_only(), decoder.thread_limited()), ("software", true, false));
    }

    #[test]
    fn until_a_switch_flush_and_reset_are_the_hardware_decoders() {
        let mut rig = Setup { hardware: 2, ..Setup::default() }.rig();
        assert_eq!(pictures(&rig.feed(&[at(0, IDR, PLAIN), at(1, P, PLAIN), at(2, P, PLAIN)])), vec![0]);
        assert_eq!(rig.flush(), vec![1, 2], "the pictures the hardware decoder held");
        rig.feed(&[at(3, IDR, PLAIN), at(4, P, PLAIN)]);
        rig.decoder.reset();
        assert_eq!(rig.flush(), Vec::<i64>::new(), "a reset empties the hardware decoder");
        assert_eq!(rig.made(), 0, "nothing here needed the software decoder");
    }

    /// Two GOPs of three samples each, their restart samples at 0 and 3, so a replay at the end starts at 3.
    fn the_stream() -> Vec<(i64, Vec<u8>)> {
        (0..6).map(|pts| at(pts, if pts % 3 == 0 { IDR } else { P }, PLAIN)).collect()
    }

    /// Every picture a software decoder alone gives `the_stream`, flush included.
    fn software_alone() -> Vec<i64> {
        let mut software = fake("software", &[], 0);
        let mut seen: Vec<i64> = the_stream().iter().flat_map(|(pts, sample)| software.decode(sample, *pts).unwrap()).map(|p| p.pts).collect();
        seen.extend(software.flush().iter().map(|p| p.pts));
        seen
    }

    #[test]
    fn a_hardware_decoder_that_fails_while_draining_gives_the_streams_whole_tail_from_the_software_decoder() {
        for latency in [0, 2, 3] {
            let mut rig = Setup { hardware: latency, drain_fails: true, ..Setup::default() }.rig();
            let fallbacks = hw_stats().fallbacks;
            let mut seen = pictures(&rig.feed(&the_stream()));
            assert_eq!((rig.made(), rig.decoder.name()), (0, "hardware"), "nothing failed before the end");
            seen.extend(rig.flush());
            // Each picture once, as the software decoder alone gives them, whatever the hardware decoder had
            // already handed over before it failed.
            assert_eq!(seen, software_alone(), "latency {latency}");
            assert_eq!(hw_stats().fallbacks, fallbacks + 1, "the switch is counted, latency {latency}");
            assert_eq!((rig.made(), rig.decoder.name()), (1, "software"));
            // Even three pictures late, the decoder had handed over every picture before the IDR at 3 when the
            // drain failed, the last of them with the last sample, so the pictures it still held all decode
            // from there.
            assert_eq!(rig.fed_to_software(), vec![3, 4, 5], "the replay starts at the last restart sample, latency {latency}");
            assert_eq!(rig.fed_to_hardware(), vec![0, 1, 2, 3, 4, 5], "the failed decoder is never fed again");
            assert_eq!(rig.flush(), Vec::<i64>::new(), "the end of the stream is one end");
        }
    }

    /// A raw decoder that decodes with FilmCraft's software decoder, so its pictures are the real ones, and
    /// fails every drain, losing whatever its decoder still held.
    struct DrainFails(Box<dyn VideoDecoder>);

    impl RawDecoder<DecodedFrame> for DrainFails {
        fn feed(&mut self, sample: &[u8], pts: i64) -> std::result::Result<Vec<(i64, DecodedFrame)>, String> {
            let pictures = self.0.decode(sample, pts).map_err(|error| error.to_string())?;
            Ok(pictures.into_iter().map(|picture| (picture.pts, picture)).collect())
        }

        fn restart(&mut self) {
            self.0.reset();
        }

        fn drain(&mut self) -> std::result::Result<Vec<(i64, DecodedFrame)>, String> {
            Err("the drain failed".into())
        }
    }

    /// The eight-picture stream the emulator decodes, as the fakes' samples: restart samples at 0 and 4, plain
    /// pictures between, and the hardware fake failing at the sample at `fails_at`, if any.
    fn eight(fails_at: Option<i64>) -> Vec<(i64, Vec<u8>)> {
        (0..8).map(|pts| at(pts, if pts % 4 == 0 { IDR } else { P }, if Some(pts) == fails_at { FAIL } else { PLAIN })).collect()
    }

    #[test]
    fn a_codec_that_dies_holding_pictures_gives_every_one_back_and_past_the_replay_bounds_the_last_gop_whole() {
        // The shape the emulator's decoder showed: pictures held inside the codec, lost with it when it dies,
        // mid-stream or while it drains the stream's end. However many it held, the replay reaches back to a
        // restart sample before the oldest of them, and the caller gets the whole stream, every picture once.
        // Under bounds too narrow for that reach (here restart samples further apart than half the bound, the
        // bound a GOP and a sample, then a GOP exactly), the replay gives up its oldest GOP first and keeps the
        // last whole, as FilmCraft's hybrid decoder's replay would: the caller loses only the pictures the codec
        // held from before the last restart sample.
        for fails_at in [Some(6), None] {
            for samples_bound in [BOUNDS.samples, 5, 4] {
                for held_back in 0..=8 {
                    let bounds = Bounds { samples: samples_bound, ..BOUNDS };
                    let mut rig = Setup { hardware: held_back, forgets: true, drain_fails: fails_at.is_none(), bounds, ..Setup::default() }.rig();
                    let seen = rig.through_the_end(&eight(fails_at));
                    // The pictures the codec had handed over before it died.
                    let had = fails_at.unwrap_or(8) - held_back as i64;
                    let expected: Vec<i64> = (0..8).filter(|pts| samples_bound == BOUNDS.samples || *pts >= 4 || *pts < had).collect();
                    assert_eq!(seen, expected, "failing at {fails_at:?}, bounds {samples_bound} samples, {held_back} held");
                }
            }
        }
    }

    #[test]
    fn a_restart_sample_after_a_bound_was_passed_starts_a_replay_again() {
        // The first GOP passes the three-sample bound and has no replay; the IDR at 4 starts one afresh, and the
        // failure at 6 replays it, making again the picture the codec held and lost.
        let mut rig = Setup { hardware: 1, forgets: true, bounds: Bounds { samples: 3, ..BOUNDS }, ..Setup::default() }.rig();
        assert_eq!(rig.through_the_end(&eight(Some(6))), (0..8).collect::<Vec<_>>());
        assert_eq!(rig.fed_to_software(), vec![4, 5, 6, 7]);
    }

    /// A raw decoder that answers every sample with its own picture at once, holding nothing back, so its drain
    /// has nothing to give, and fails the samples tagged to fail, as a codec that dies does.
    struct EverySample;

    impl RawDecoder<DecodedFrame> for EverySample {
        fn feed(&mut self, sample: &[u8], pts: i64) -> std::result::Result<Vec<(i64, DecodedFrame)>, String> {
            if sample.last().is_some_and(|tag| *tag == FAIL) {
                return Err("injected failure".into());
            }
            Ok(vec![(pts, picture(pts))])
        }

        fn restart(&mut self) {}
    }

    #[test]
    fn a_run_started_at_a_cra_leaves_its_undeliverable_pictures_out_of_the_replay() {
        let _counters = counters();
        // The stream a seek to a CRA makes: the leading (RASL) picture after it belongs to a GOP the run
        // has not seen, so the run never gives it and no caller waits for it. The hardware decoder fails on
        // the IDR at 20, before giving its picture, and the replay starts at that IDR, not back at the CRA
        // waiting for a picture nothing can make.
        let stream = hevc();
        let samples = [at(10, CRA, PLAIN), at(9, RASL, PLAIN), at(11, TRAIL, PLAIN), at(20, HEVC_IDR, FAIL), at(21, TRAIL, PLAIN)];
        let software = fake("software", &[], 0);
        let software_fed = Arc::clone(&software.fed);
        let mut decoder = Fallback::with_software(HardwareDecoder::new(EverySample, stream.clone(), 0, "Raw", Codec::Hevc), stream, once(software), BOUNDS);
        let seen: Vec<i64> = every_picture(&mut decoder, &samples).iter().map(|picture| picture.pts).collect();
        assert_eq!(seen, vec![10, 11, 20, 21], "the picture the run leaves out never comes");
        assert_eq!(software_fed.lock().unwrap().clone(), vec![20, 21], "the replay starts at the IDR");
    }

    /// A raw decoder that hands each picture back as soon as presentation order lets it, as a codec that outputs
    /// in presentation order does: each feed answers the pictures listed for it, and a feed listed with none, or
    /// past the list, fails, losing whatever the codec still held, so its drain has nothing to give.
    struct Scripted(VecDeque<Option<Vec<i64>>>);

    impl RawDecoder<DecodedFrame> for Scripted {
        fn feed(&mut self, _sample: &[u8], _pts: i64) -> std::result::Result<Vec<(i64, DecodedFrame)>, String> {
            let out = self.0.pop_front().flatten().ok_or_else(|| "injected failure".to_string())?;
            Ok(out.into_iter().map(|pts| (pts, picture(pts))).collect())
        }

        fn restart(&mut self) {}
    }

    #[test]
    fn a_cra_in_mid_run_starts_no_replay_before_the_caller_has_its_leading_pictures() {
        let _counters = counters();
        // In decoding order: an IDR, two pictures, a CRA at 5, its leading (RASL) pictures 3 and 4, then a picture
        // after it. The codec hands 0, 1 and 2 back before the CRA is fed, holds the CRA until its leading pictures
        // are decoded, gives 3, and dies on 4, losing 4 and the CRA. A replay from the CRA would leave its leading
        // pictures out, as every decoder starting at a CRA does, and the caller is still waiting for 4: the replay
        // starts at the IDR, as FilmCraft's hybrid decoder's does after a CRA.
        let stream = hevc();
        let samples =
            [at(0, HEVC_IDR, PLAIN), at(1, TRAIL, PLAIN), at(2, TRAIL, PLAIN), at(5, CRA, PLAIN), at(3, RASL, PLAIN), at(4, RASL, PLAIN), at(6, TRAIL, PLAIN)];
        let codec = Scripted([Some(vec![0]), Some(vec![1]), Some(vec![2]), Some(vec![]), Some(vec![3]), None].into());
        // A decoder with the software decoder's rules for leading pictures and presentation order.
        let software = HardwareDecoder::new(EverySample, stream.clone(), 2, "software", Codec::Hevc);
        let mut decoder = Fallback::with_software(HardwareDecoder::new(codec, stream.clone(), 0, "Raw", Codec::Hevc), stream, once(software), BOUNDS);
        let seen: Vec<i64> = every_picture(&mut decoder, &samples).iter().map(|picture| picture.pts).collect();
        assert_eq!(seen, (0..7).collect::<Vec<_>>());
    }

    #[test]
    fn a_picture_the_hardware_decoder_never_gave_holds_no_later_restart_sample_back() {
        let _counters = counters();
        // The codec never gives picture 1, as a decoder may drop a picture it cannot decode, and gives the IDR at
        // 3's picture after it: the caller will not get 1 now, so the IDR at 3 takes the start, and the failure at
        // 5 replays from there instead of handing 1 over after pictures that present later.
        let stream = avc();
        let samples = [at(0, IDR, PLAIN), at(1, P, PLAIN), at(2, P, PLAIN), at(3, IDR, PLAIN), at(4, P, PLAIN), at(5, P, PLAIN)];
        let codec = Scripted([Some(vec![0]), Some(vec![]), Some(vec![2]), Some(vec![3]), Some(vec![4]), None].into());
        let software = fake("software", &[], 0);
        let software_fed = Arc::clone(&software.fed);
        let mut decoder = Fallback::with_software(HardwareDecoder::new(codec, stream.clone(), 0, "Raw", Codec::H264), stream, once(software), BOUNDS);
        let seen: Vec<i64> = every_picture(&mut decoder, &samples).iter().map(|picture| picture.pts).collect();
        assert_eq!(seen, vec![0, 2, 3, 4, 5]);
        assert_eq!(software_fed.lock().unwrap().clone(), vec![3, 4, 5]);
    }

    #[test]
    fn a_raw_decoder_that_fails_while_draining_gives_the_streams_whole_tail_through_fallback_equal_to_the_software_decoders() {
        let _counters = counters();
        // The second stream has B pictures, so its software decoder holds the last pictures until the end.
        // The third is the emulator's eight-picture shape: the software decoder holds every picture of it,
        // so the replay from the first GOP is what the caller gets, picture for picture.
        for (entry, samples) in [(tiny_entry(), tiny_samples()), (reordered_entry(), reordered_samples()), (tiny_entry(), two_runs())] {
            let stream = stream_info(&entry).unwrap().unwrap();
            let raw = DrainFails(software_video_decoder(&entry).unwrap());
            through_a_failed_drain(&entry, &samples, HardwareDecoder::new(raw, stream, 0, "Raw", Codec::H264));
        }
    }

    #[test]
    fn a_hardware_decoder_that_drains_cleanly_is_never_switched_from() {
        let mut rig = Setup { hardware: 2, ..Setup::default() }.rig();
        let fallbacks = hw_stats().fallbacks;
        assert_eq!(rig.through_the_end(&the_stream()), software_alone());
        assert_eq!((hw_stats().fallbacks, rig.made(), rig.decoder.name()), (fallbacks, 0, "hardware"));
    }

    #[test]
    fn when_the_end_cannot_be_replayed_the_pictures_the_failed_decoder_held_are_all_there_is() {
        // No software decoder: the hardware decoder stays, with what it held. A replay past a bound, and one
        // that produces too many pictures, hand what was held over.
        for (setup, engine) in [
            (Setup { available_from: 2, ..Setup::default() }, "hardware"),
            (Setup { bounds: Bounds { samples: 2, ..BOUNDS }, ..Setup::default() }, "software"),
            (Setup { bounds: Bounds { pictures: 1, ..BOUNDS }, ..Setup::default() }, "software"),
        ] {
            let mut rig = Setup { hardware: 2, drain_fails: true, ..setup }.rig();
            assert_eq!((rig.through_the_end(&the_stream()), rig.decoder.name()), (vec![0, 1, 2, 3, 4, 5], engine));
        }
    }

    #[test]
    fn a_reset_forgets_the_replay_and_the_pictures_the_caller_had() {
        // Before the switch: the replay starts afresh at the first sample after the reset.
        let mut rig = Setup::default().rig();
        rig.feed(&[at(0, IDR, PLAIN), at(1, P, PLAIN)]);
        rig.decoder.reset();
        assert_eq!(rig.feed(&[at(2, P, FAIL)]), vec![Ok(vec![2])]);
        assert_eq!(rig.fed_to_software(), vec![2]);
        drop(rig);
        // After it: a seek back wants every picture again, the ones the hardware decoder returned included.
        let mut rig = Setup { software: 2, ..Setup::default() }.rig();
        rig.feed(&[at(0, IDR, PLAIN), at(1, P, PLAIN), at(2, P, FAIL)]);
        rig.decoder.reset();
        let mut seen = pictures(&rig.feed(&[at(0, IDR, PLAIN), at(1, P, PLAIN), at(2, P, PLAIN)]));
        seen.extend(rig.flush());
        assert_eq!(seen, vec![0, 1, 2]);
    }

    #[test]
    fn a_stream_no_hardware_decoder_takes_has_no_stream_info() {
        assert!(stream_info(&avc_entry()).is_some_and(|info| info.is_ok()));
        assert!(stream_info(&prores_entry()).is_none());
    }
}
