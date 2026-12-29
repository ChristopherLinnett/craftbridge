//! The Android AAC encoder for a movie's sound: the device's own MediaCodec AAC encoder, which is what the
//! platform's audio is encoded with — audio codecs answer the platform's hardware question with software
//! almost everywhere, and EffectCraft spends its sound through a software AAC encoder too, so this one takes
//! the platform's default for the type, as the Apple build takes AudioToolbox's, and keeps EffectCraft's
//! spending: AAC-LC at 160 kbit/s a channel ([`crate::aac`]), with the encoder's own priming cut by the
//! movie's edit.

use std::cell::{Cell, RefCell};

use ndk::media::media_codec::{DequeuedOutputBufferInfoResult, MediaCodec, MediaCodecDirection};
use ndk::media::media_format::MediaFormat;

use crate::aac::{self, AacSpec};
use crate::encode::EncodeError;
use crate::mediacodec_input;
use crate::movie::{AAC_FRAME, AudioTrack};
use crate::platform::mediacodec::{self, BIT_RATE, CODEC_CONFIG, END_OF_STREAM, Failure, MIME, POLL, STALL, step};

/// The AAC encoder the platform has, by its registered type name.
const AAC_MIME: &str = "audio/mp4a-latm";
/// `KEY_SAMPLE_RATE` and `KEY_CHANNEL_COUNT`: the sound as asked.
const SAMPLE_RATE: &str = "sample-rate";
const CHANNEL_COUNT: &str = "channel-count";
/// `KEY_AAC_PROFILE`, in the number the platform gives `AacProfileLC`: the profile the export standardizes on.
const AAC_PROFILE: &str = "aac-profile";
const AAC_LC: i32 = 2;

/// The encoder of one sound, which goes through the codec in chunks of one access unit, however it comes; and the
/// units that have come out, one per chunk, as the movie writes them.
pub(crate) struct Converter {
    codec: MediaCodec,
    spec: AacSpec,
    channels: usize,
    /// The samples that do not fill a chunk yet.
    waiting: Vec<i16>,
    /// The chunks the codec has been given.
    given: u64,
    /// The frames of sound so far.
    frames: usize,
    /// The samples the codec primes before the sound ([`aac::android_priming`]).
    priming: u32,
    /// The encoded units the codec has given, in order.
    units: RefCell<Vec<Vec<u8>>>,
    /// Whether the codec has said the sound is over.
    ended: Cell<bool>,
}

// SAFETY: the `ndk` bindings hold raw pointers, which are not `Send`. The codec is not tied to the thread
// that made it: Android sets thread rules only for codec callbacks, which this encoder never registers, and
// hands every call to the codec's own looper thread. Every call comes from one thread at a time.
unsafe impl Send for Converter {}

impl Converter {
    /// The device's encoder for `spec`, or why there is none.
    pub(crate) fn start(spec: AacSpec) -> Result<Self, EncodeError> {
        let codec = MediaCodec::from_encoder_type(AAC_MIME)
            .ok_or_else(|| EncodeError::Unavailable(format!("this device has no AAC encoder: nothing answers {AAC_MIME}")))?;
        let name = step(codec.name(), "naming the AAC encoder").map_err(EncodeError::Unavailable)?;
        let priming = aac::android_priming(&name)
            .ok_or_else(|| EncodeError::Unavailable(format!("the AAC encoder {name} primes an amount this export cannot line its sound up by")))?;
        let mut format = MediaFormat::new();
        format.set_str(MIME, AAC_MIME);
        let sample_rate = i32::try_from(spec.sample_rate).map_err(|_| EncodeError::Invalid("the sound's rate is past what a codec can be told".into()))?;
        let channels = i32::try_from(spec.channels).map_err(|_| EncodeError::Invalid("the sound has too many channels for a codec".into()))?;
        format.set_i32(SAMPLE_RATE, sample_rate);
        format.set_i32(CHANNEL_COUNT, channels);
        // What a second of the sound costs is EffectCraft's spend rather than the codec's own.
        format.set_i32(BIT_RATE, i32::try_from(spec.bit_rate()).unwrap_or(i32::MAX));
        format.set_i32(AAC_PROFILE, AAC_LC);
        // An encoder that cannot be set up as asked is no encoder for this movie: the caller spends the sound
        // another way, which is what every decline here means.
        step(codec.configure(&format, None, MediaCodecDirection::Encoder), "configuring the AAC encoder")
            .and_then(|()| step(codec.start(), "starting the AAC encoder"))
            .map_err(|why| EncodeError::Unavailable(format!("an encoder that cannot be set up as asked is no encoder for this movie: {why}")))?;
        let channels = usize::try_from(spec.channels).unwrap_or(1).max(1);
        Ok(Self { codec, spec, channels, waiting: Vec::new(), given: 0, frames: 0, priming, units: RefCell::new(Vec::new()), ended: Cell::new(false) })
    }

    /// The samples of one access unit.
    fn chunk(&self) -> usize {
        AAC_FRAME as usize * self.channels
    }

    /// Encodes the next `samples` of the sound, 16-bit interleaved.
    pub(crate) fn push(&mut self, samples: &[i16]) -> Result<(), EncodeError> {
        self.frames += samples.len() / self.channels;
        self.waiting.extend_from_slice(samples);
        let whole = self.waiting.len() - self.waiting.len() % self.chunk();
        let rest = self.waiting.split_off(whole);
        for part in std::mem::replace(&mut self.waiting, rest).chunks(self.chunk()) {
            self.give(part)?;
        }
        Ok(())
    }

    /// When the next chunk is heard, in microseconds.
    fn time(&self) -> u64 {
        self.given.saturating_mul(u64::from(AAC_FRAME)).saturating_mul(1_000_000) / u64::from(self.spec.sample_rate).max(1)
    }

    /// Hands the codec one chunk: `part`, and silence up to a whole one.
    fn give(&mut self, part: &[i16]) -> Result<(), EncodeError> {
        let mut bytes = Vec::with_capacity(self.chunk() * 2);
        for sample in part {
            bytes.extend_from_slice(&sample.to_le_bytes());
        }
        bytes.resize(self.chunk() * 2, 0);
        mediacodec::queue_one(&self.codec, self.time(), 0, |input| mediacodec::fill(input, &bytes).map(|()| bytes.len()), || self.drain())
            .map_err(EncodeError::Failed)?;
        self.given += 1;
        Ok(())
    }

    /// The end of the sound, then the units: the movie's track of them, with the priming.
    pub(crate) fn finish(mut self) -> Result<AudioTrack, EncodeError> {
        // The last chunk is padded out to a whole frame — the codec answers in whole frames only — and as many
        // frames of silence as the codec primes are added after the whole sound: the codec answers a frame it
        // was given and nothing more, so without them the priming edit would cut off the sound's end exactly
        // as many samples as it skips at its start.
        let last = std::mem::take(&mut self.waiting);
        if !last.is_empty() {
            self.give(&last)?;
        }
        for _ in 0..self.priming.div_ceil(AAC_FRAME) {
            self.give(&[])?;
        }
        let end_time = self.time();
        mediacodec_input::until_the_end::<()>(
            STALL,
            "encoder",
            || {
                mediacodec::queue_one(&self.codec, end_time, END_OF_STREAM, |_| Ok(0), || self.drain())?;
                self.drain()?;
                Ok(vec![])
            },
            || {
                self.drain()?;
                Ok((vec![], self.ended.get()))
            },
        )
        .map_err(EncodeError::Failed)?;
        let units = self.units.replace(Vec::new());
        self.spec.track(i64::from(self.priming), units, self.frames)
    }

    /// What the codec has out right now: its configuration buffer, which must be the description the movie gives the
    /// sound ([`AacSpec::config`]); every other buffer is one unit.
    fn drain(&self) -> Result<(), Failure> {
        loop {
            match step(self.codec.dequeue_output_buffer(POLL), "waiting for the AAC encoder")? {
                DequeuedOutputBufferInfoResult::TryAgainLater => return Ok(()),
                DequeuedOutputBufferInfoResult::OutputFormatChanged | DequeuedOutputBufferInfoResult::OutputBuffersChanged => {}
                DequeuedOutputBufferInfoResult::Buffer(output) => {
                    let flags = output.info().flags();
                    let bytes = mediacodec::output_bytes(&output);
                    step(self.codec.release_output_buffer(output, false), "returning the AAC encoder's buffer")?;
                    let bytes = bytes?;
                    if flags & CODEC_CONFIG != 0 {
                        // An encoder asked for a rate it does not have may keep one of its own, and says so here alone.
                        if !self.spec.config().is_some_and(|asked| bytes.starts_with(&asked)) {
                            return Err(format!("the AAC encoder makes another sound than the one it was asked for, by its description {bytes:02x?}"));
                        }
                    } else if !bytes.is_empty() {
                        self.units.borrow_mut().push(bytes);
                    }
                    if flags & END_OF_STREAM != 0 {
                        self.ended.set(true);
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::encodetests;
    use crate::platform::mediacodec::tests::device_codecs;

    #[test]
    fn the_device_encodes_sound_as_aac_lc_with_its_priming() {
        // Read before any codec is made, as every device test does: reading it starts the binder thread pool
        // the codec service calls back on, without which the encoder's calls never return.
        device_codecs();
        let sound = encodetests::encoded(AacSpec { sample_rate: 48_000, channels: 2 }, &encodetests::tone(1)).unwrap();
        // A MediaCodec asked in bits a second lands nearer its target than a constant-rate converter, so the
        // run gives it ten percent of slack.
        encodetests::check_aac(&sound, 0.1);
        // The platform's own encoder, every device's default for the type; the movie check lines its sound up.
        assert_eq!(sound.priming, 2048, "the platform's encoder primes two frames");
    }

    /// Android's own encoder has no rate above 48 kHz, and takes a sound of one without a word, to make it at another. The
    /// bytes a unit takes tell the rate it was made at.
    #[test]
    fn a_sound_is_made_at_the_rate_it_was_asked_for_or_refused() {
        device_codecs();
        for sample_rate in [32_000, 44_100, 48_000, 64_000, 88_200, 96_000] {
            let spec = AacSpec { sample_rate, channels: 2 };
            match encodetests::encoded(spec, &encodetests::tone(1)) {
                Ok(track) => {
                    let (held, units) = (track.units.iter().map(Vec::len).sum::<usize>() as f64, track.units.len() as f64);
                    let asked = f64::from(spec.bit_rate()) * f64::from(AAC_FRAME) / f64::from(sample_rate) / 8.0;
                    assert!((held / units / asked - 1.0).abs() < 0.15, "{sample_rate}: {} bytes a unit, not {asked}", held / units);
                }
                Err(why) => {
                    assert!(sample_rate > 48_000, "{sample_rate}: {why}");
                    assert!(why.to_string().starts_with("the AAC encoder makes another sound than the one it was asked for"), "{sample_rate}: {why}");
                }
            }
        }
    }

    #[test]
    fn a_sound_in_pieces_makes_the_track_of_the_whole() {
        device_codecs();
        encodetests::check_aac_in_pieces();
    }

    #[test]
    fn sound_that_ends_between_the_channels_of_one_frame_is_refused_by_its_words() {
        // Half a sample is no frame, and no encoder can be handed it: the refusal names why, in its own words.
        let why = match encodetests::encoded(AacSpec { sample_rate: 48_000, channels: 2 }, &[0, 0, 0]) {
            Err(EncodeError::Invalid(why)) => why,
            Ok(_) => panic!("half a frame must be refused, not encoded"),
            Err(_) => panic!("half a frame must be refused as invalid, not as another error"),
        };
        assert_eq!(why, "the sound ends between the channels of one frame");
    }
}
