//! The platform's AAC encoder: an AudioToolbox `AudioConverter` from 16-bit interleaved samples to AAC-LC, at
//! the constant bit rate [`AacSpec`] names.
//!
//! The sound comes in pieces. The converter pulls each through a callback until its samples run out, keeps what does
//! not fill a unit for the next, and at the sound's end hands over what it still holds. Every status AudioToolbox
//! returns is checked and becomes the encoder's error, and nothing here panics, in the input callback least of all,
//! because AudioToolbox calls it from inside the conversion.
//!
//! The rules for this module's `unsafe` (AGENTS.md §4): every block carries a `// SAFETY:` comment, and no
//! pointer leaves the module.

use std::ffi::c_void;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::ptr::NonNull;

use objc2_audio_toolbox::{
    AudioConverterDispose, AudioConverterFillComplexBuffer, AudioConverterGetProperty, AudioConverterNew, AudioConverterPrimeInfo, AudioConverterRef,
    AudioConverterSetProperty, kAudioCodecBitRateControlMode_Constant, kAudioCodecPropertyBitRateControlMode, kAudioConverterEncodeBitRate,
    kAudioConverterPrimeInfo,
};
use objc2_core_audio_types::{
    AudioBuffer, AudioBufferList, AudioStreamBasicDescription, AudioStreamPacketDescription, kAudioFormatFlagIsPacked, kAudioFormatFlagIsSignedInteger,
    kAudioFormatLinearPCM, kAudioFormatMPEG4AAC,
};

use super::check;
use crate::aac::AacSpec;
use crate::encode::EncodeError;
use crate::movie::{AAC_FRAME, AudioTrack};

/// The AAC-LC audio object type, which an output description names in its format flags.
const OBJECT_AAC_LC: u32 = 2;

/// The most bytes one AAC access unit of up to two channels can take.
const MAX_UNIT: usize = 16 * 1024;

/// The most frames the input callback hands over at a time.
const INPUT_FRAMES: usize = 4096;

/// What the input callback answers where a piece has run out and the sound goes on: AudioToolbox stops there, keeps
/// what it was given, and answers the same (`AudioConverterComplexInputDataProc`). The number is this module's own,
/// like none of the framework's, whose codes are four letters or small and negative.
const PIECE_ENDS: i32 = 0x0BAD_50DA;

/// The framework's converter, disposed of when dropped.
struct Framework(AudioConverterRef);

impl Drop for Framework {
    fn drop(&mut self) {
        // SAFETY: the converter was made by `AudioConverterNew` and is disposed of once, here.
        unsafe { AudioConverterDispose(self.0) };
    }
}

/// The encoder of one sound, and what it has made of the pieces so far.
pub(crate) struct Converter {
    /// `None` once a conversion has failed: the framework may still point at the samples of the piece it failed in, and
    /// must not be asked again.
    framework: Option<Framework>,
    spec: AacSpec,
    channels: usize,
    units: Vec<Vec<u8>>,
    frames: usize,
}

/// The samples left to give the converter.
struct Input<'a> {
    samples: &'a [i16],
    channels: usize,
    /// What the callback answers once there are none left: 0 ends the sound.
    then: i32,
    /// Set when the callback hit something it cannot answer with a status.
    failed: bool,
}

/// The input callback: hands the converter up to the packets it asked for from the samples that are left, and
/// none once they have run out, with [`Input::then`].
unsafe extern "C-unwind" fn supply(
    _converter: AudioConverterRef,
    packets: NonNull<u32>,
    data: NonNull<AudioBufferList>,
    _descriptions: *mut *mut AudioStreamPacketDescription,
    state: *mut c_void,
) -> i32 {
    // SAFETY: `state` is the `Input` the conversion was started with, which outlives the call and is used by
    // this callback alone while the call runs.
    let Some(input) = (unsafe { state.cast::<Input<'_>>().as_mut() }) else { return -1 };
    let given = catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: AudioToolbox passes a valid count of the packets it wants.
        let wanted = usize::try_from(unsafe { *packets.as_ptr() }).unwrap_or(0).min(INPUT_FRAMES);
        let frames = (input.samples.len() / input.channels.max(1)).min(wanted);
        let (now, rest) = input.samples.split_at(frames * input.channels);
        input.samples = rest;
        (now.as_ptr(), frames, std::mem::size_of_val(now), if frames == 0 { input.then } else { 0 })
    }));
    let Ok((pointer, frames, bytes, status)) = given else {
        input.failed = true;
        return -1;
    };
    // SAFETY: AudioToolbox passes valid pointers for the count and the buffer list, which holds one buffer;
    // the buffer is pointed at samples that stay alive and unchanged until the next call, since a piece's
    // conversion ends only with the call that has none left to give, or fails and takes the converter with it,
    // and the converter only reads them.
    unsafe {
        *packets.as_ptr() = u32::try_from(frames).unwrap_or(0);
        let list = data.as_ptr();
        (*list).mNumberBuffers = 1;
        (*list).mBuffers = [AudioBuffer {
            mNumberChannels: u32::try_from(input.channels).unwrap_or(1),
            mDataByteSize: u32::try_from(bytes).unwrap_or(0),
            mData: pointer.cast_mut().cast::<c_void>(),
        }];
    }
    status
}

fn pcm_description(spec: &AacSpec) -> AudioStreamBasicDescription {
    let frame_bytes = 2 * spec.channels;
    AudioStreamBasicDescription {
        mSampleRate: f64::from(spec.sample_rate),
        mFormatID: kAudioFormatLinearPCM,
        mFormatFlags: kAudioFormatFlagIsSignedInteger | kAudioFormatFlagIsPacked,
        mBytesPerPacket: frame_bytes,
        mFramesPerPacket: 1,
        mBytesPerFrame: frame_bytes,
        mChannelsPerFrame: spec.channels,
        mBitsPerChannel: 16,
        mReserved: 0,
    }
}

fn aac_description(spec: &AacSpec) -> AudioStreamBasicDescription {
    AudioStreamBasicDescription {
        mSampleRate: f64::from(spec.sample_rate),
        mFormatID: kAudioFormatMPEG4AAC,
        mFormatFlags: OBJECT_AAC_LC,
        mBytesPerPacket: 0,
        mFramesPerPacket: AAC_FRAME,
        mBytesPerFrame: 0,
        mChannelsPerFrame: spec.channels,
        mBitsPerChannel: 0,
        mReserved: 0,
    }
}

impl Converter {
    pub(crate) fn start(spec: AacSpec) -> Result<Self, EncodeError> {
        let (source, destination) = (pcm_description(&spec), aac_description(&spec));
        let mut converter: AudioConverterRef = std::ptr::null_mut();
        // SAFETY: both descriptions are valid for the call, which copies them, and the new converter is written to
        // `converter`.
        check(unsafe { AudioConverterNew(NonNull::from(&source), NonNull::from(&destination), NonNull::from(&mut converter)) }, "creating the AAC converter")
            .map_err(EncodeError::Unavailable)?;
        let framework = Framework(converter);
        // The encoder's own mode is a long-term average, which spends far less than the rate on simple sound;
        // EffectCraft's AAC encoder keeps a constant rate, so this one is asked to as well.
        let mode = kAudioCodecBitRateControlMode_Constant;
        // SAFETY: the converter is valid and the property is a 32-bit mode, passed with its size.
        let status = unsafe { AudioConverterSetProperty(framework.0, kAudioCodecPropertyBitRateControlMode, 4, NonNull::from(&mode).cast()) };
        check(status, "setting a constant AAC bit rate").map_err(EncodeError::Failed)?;
        let rate = spec.bit_rate();
        // SAFETY: the converter is valid and the property is a 32-bit bit rate, passed with its size.
        check(unsafe { AudioConverterSetProperty(framework.0, kAudioConverterEncodeBitRate, 4, NonNull::from(&rate).cast()) }, "setting the AAC bit rate")
            .map_err(EncodeError::Failed)?;
        Ok(Self { framework: Some(framework), spec, channels: usize::try_from(spec.channels).unwrap_or(1).max(1), units: Vec::new(), frames: 0 })
    }

    /// Encodes the next `samples` of the sound, interleaved 16-bit.
    pub(crate) fn push(&mut self, samples: &[i16]) -> Result<(), EncodeError> {
        self.frames += samples.len() / self.channels;
        self.convert(samples, PIECE_ENDS)
    }

    /// Takes the framework's converter, which is given back once it has done what it is taken for.
    fn framework(&mut self) -> Result<Framework, EncodeError> {
        self.framework.take().ok_or_else(|| EncodeError::Failed("the AAC converter failed on an earlier piece of the sound".into()))
    }

    /// Converts `samples`, until the callback has answered `then`.
    fn convert(&mut self, samples: &[i16], then: i32) -> Result<(), EncodeError> {
        let framework = self.framework()?;
        self.convert_by(&framework, samples, then)?;
        self.framework = Some(framework);
        Ok(())
    }

    /// [`Self::convert`] by `framework`.
    fn convert_by(&mut self, framework: &Framework, samples: &[i16], then: i32) -> Result<(), EncodeError> {
        let mut input = Input { samples, channels: self.channels, then, failed: false };
        // A unit is a small part of the room the converter must be given for one, so each is kept in memory of its own size.
        let mut room = vec![0u8; MAX_UNIT];
        loop {
            let mut packets = 1u32;
            let mut list = AudioBufferList {
                mNumberBuffers: 1,
                mBuffers: [AudioBuffer { mNumberChannels: self.spec.channels, mDataByteSize: MAX_UNIT as u32, mData: room.as_mut_ptr().cast::<c_void>() }],
            };
            let mut description = AudioStreamPacketDescription { mStartOffset: 0, mVariableFramesInPacket: 0, mDataByteSize: 0 };
            // SAFETY: the converter is valid; the callback and its state (`input`, which outlives the call) are the
            // ones above; the packet count, the buffer list (one buffer over `room`, which holds `MAX_UNIT` bytes)
            // and the description are valid for the call, which writes at most `MAX_UNIT` bytes.
            let status = unsafe {
                AudioConverterFillComplexBuffer(
                    framework.0,
                    Some(supply),
                    std::ptr::from_mut(&mut input).cast::<c_void>(),
                    NonNull::from(&mut packets),
                    NonNull::from(&mut list),
                    &mut description,
                )
            };
            if input.failed {
                return Err(EncodeError::Failed("the sound's input could not be read".into()));
            }
            let ended = status == PIECE_ENDS;
            if !ended {
                check(status, "converting the sound to AAC").map_err(EncodeError::Failed)?;
            }
            if packets > 0 {
                let size = usize::try_from(list.mBuffers.first().map_or(0, |buffer| buffer.mDataByteSize)).unwrap_or(0);
                self.units.push(room.get(..size).unwrap_or_default().to_vec());
            }
            // The callback ends the sound by handing over no frames, which the converter answers with success and no
            // packet; a failure that produced no packet would otherwise end the sound short without a word.
            if ended || packets == 0 {
                return Ok(());
            }
        }
    }

    pub(crate) fn finish(mut self) -> Result<AudioTrack, EncodeError> {
        self.convert(&[], 0)?;
        let framework = self.framework()?;
        let mut prime = AudioConverterPrimeInfo { leadingFrames: 0, trailingFrames: 0 };
        let mut size = std::mem::size_of::<AudioConverterPrimeInfo>() as u32;
        // SAFETY: the converter is valid and the property is the prime info structure, passed with its size.
        let status = unsafe { AudioConverterGetProperty(framework.0, kAudioConverterPrimeInfo, NonNull::from(&mut size), NonNull::from(&mut prime).cast()) };
        check(status, "reading the AAC priming").map_err(EncodeError::Failed)?;
        self.spec.track(i64::from(prime.leadingFrames), self.units, self.frames)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::encodetests;

    #[test]
    fn a_converter_that_failed_is_not_asked_again() {
        /// `kAudio_ParamError`, which says nothing of a piece that has run out.
        const REFUSED: i32 = -50;
        let mut converter = Converter::start(AacSpec { sample_rate: 48_000, channels: 2 }).unwrap();
        let sound = encodetests::tone(1);
        converter.push(&sound).unwrap();
        assert_eq!(converter.convert(&sound, REFUSED).unwrap_err().to_string(), "converting the sound to AAC failed (-50)");
        let again = "the AAC converter failed on an earlier piece of the sound";
        assert_eq!(converter.push(&sound).unwrap_err().to_string(), again);
        assert_eq!(converter.finish().unwrap_err().to_string(), again);
    }
}
