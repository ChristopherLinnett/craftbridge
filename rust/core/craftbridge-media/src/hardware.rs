//! The platform's hardware encoders behind one name each, so a caller writes no `cfg`: a build whose platform
//! has none answers [`EncodeError::Unavailable`], which a caller meets by encoding another way.

use crate::aac::AacSpec;
use crate::encode::{EncodeError, VideoSpec, Yuv420};
use crate::failover::Failover;
use crate::movie::{AudioTrack, Backend, Packet};
use crate::software::SoftwareEncoder;

#[cfg(target_vendor = "apple")]
type Inner = crate::platform::videotoolbox_encoder::Encoder;
/// The device's own MediaCodec encoders, chosen by the device's hardware answer.
#[cfg(target_os = "android")]
type Inner = crate::platform::mediacodec_encoder::Encoder;
/// No platform here has an encoder, so no value of this type exists.
#[cfg(not(any(target_vendor = "apple", target_os = "android")))]
type Inner = std::convert::Infallible;

#[cfg(target_vendor = "apple")]
type AacInner = crate::platform::audioconverter::Converter;
#[cfg(target_os = "android")]
type AacInner = crate::platform::mediacodec_aac::Converter;
/// Nor has it one for sound.
#[cfg(not(any(target_vendor = "apple", target_os = "android")))]
type AacInner = std::convert::Infallible;

/// The device's hardware video encoder for one movie.
pub struct HardwareEncoder(Inner);

impl HardwareEncoder {
    /// Starts an encoder for `spec`, or says why there is none: [`EncodeError::Unavailable`] when the device
    /// has no hardware encoder for the codec, [`EncodeError::Invalid`] when the request cannot be encoded.
    pub fn start(spec: VideoSpec) -> Result<Self, EncodeError> {
        #[cfg(target_vendor = "apple")]
        {
            crate::platform::videotoolbox_encoder::Encoder::start(spec).map(Self)
        }
        #[cfg(target_os = "android")]
        {
            crate::platform::mediacodec_encoder::Encoder::start(spec).map(Self)
        }
        #[cfg(not(any(target_vendor = "apple", target_os = "android")))]
        {
            spec.check()?;
            Err(EncodeError::Unavailable("this build has no hardware video encoder".into()))
        }
    }

    /// An encoder the platform module started over a codec its own proof named, under the caller's name:
    /// the device tests walk the whole path over a codec the device has, which is not what production
    /// chooses on a device that has hardware ones (plan §18).
    #[cfg(all(test, target_os = "android"))]
    pub(crate) fn started_over(encoder: Inner) -> Self {
        Self(encoder)
    }
}

/// The encoder an export uses: the hardware's, and the software encoder behind it when the hardware's session
/// is lost (see [`crate::failover`]).
pub type Resilient = Failover<SoftwareEncoder>;

impl Resilient {
    /// Starts the hardware encoder for `spec`, as [`HardwareEncoder::start`] does, with the software encoder
    /// behind it.
    pub fn start(spec: VideoSpec) -> Result<Self, EncodeError> {
        Self::over(spec, move || HardwareEncoder::start(spec))
    }
}

impl Backend for HardwareEncoder {
    fn encode(&mut self, index: u64, frame: &Yuv420) -> Result<Vec<Packet>, EncodeError> {
        #[cfg(any(target_vendor = "apple", target_os = "android"))]
        {
            self.0.encode(index, frame)
        }
        #[cfg(not(any(target_vendor = "apple", target_os = "android")))]
        {
            let _ = (index, frame);
            match self.0 {}
        }
    }

    fn finish(&mut self) -> Result<Vec<Packet>, EncodeError> {
        #[cfg(any(target_vendor = "apple", target_os = "android"))]
        {
            self.0.finish()
        }
        #[cfg(not(any(target_vendor = "apple", target_os = "android")))]
        {
            match self.0 {}
        }
    }

    fn record(&self) -> Option<Vec<u8>> {
        #[cfg(any(target_vendor = "apple", target_os = "android"))]
        {
            self.0.record()
        }
        #[cfg(not(any(target_vendor = "apple", target_os = "android")))]
        {
            match self.0 {}
        }
    }
}

/// The platform's AAC-LC encoder for the sound of one movie, which is handed over a piece at a time: an hour of samples
/// is several hundred megabytes, more than a phone may have.
pub struct AacEncoder {
    inner: AacInner,
    channels: usize,
}

impl AacEncoder {
    /// Starts an encoder for `spec`: [`EncodeError::Unavailable`] where the platform has none.
    pub fn start(spec: AacSpec) -> Result<Self, EncodeError> {
        spec.check()?;
        #[cfg(any(target_vendor = "apple", target_os = "android"))]
        {
            let channels = usize::try_from(spec.channels).unwrap_or(1).max(1);
            AacInner::start(spec).map(|inner| Self { inner, channels })
        }
        #[cfg(not(any(target_vendor = "apple", target_os = "android")))]
        {
            Err(EncodeError::Unavailable("this build has no AAC encoder".into()))
        }
    }

    /// Encodes the next `samples` of the sound, 16-bit interleaved, whole frames of them. The track is the same however
    /// the sound is divided.
    pub fn push(&mut self, samples: &[i16]) -> Result<(), EncodeError> {
        if !samples.len().is_multiple_of(self.channels) {
            return Err(EncodeError::Invalid("the sound ends between the channels of one frame".into()));
        }
        #[cfg(any(target_vendor = "apple", target_os = "android"))]
        {
            self.inner.push(samples)
        }
        #[cfg(not(any(target_vendor = "apple", target_os = "android")))]
        {
            match self.inner {}
        }
    }

    /// Ends the sound: the track of all of it.
    pub fn finish(self) -> Result<AudioTrack, EncodeError> {
        #[cfg(any(target_vendor = "apple", target_os = "android"))]
        {
            self.inner.finish()
        }
        #[cfg(not(any(target_vendor = "apple", target_os = "android")))]
        {
            match self.inner {}
        }
    }
}

/// These run the framework on a Mac, which has the same VideoToolbox and AudioToolbox a phone has: the
/// encoder, the AAC converter and the movie they make. The checks are the device encoders' own
/// ([`crate::encodetests`]), shared with the Android device suite; here the platform only names its encoder
/// and what its converter spends.
#[cfg(test)]
#[cfg(target_vendor = "apple")]
mod tests {
    use super::*;
    use crate::encode::{ColourCodes, RateControl, VideoCodec};
    use std::sync::Arc;

    use crate::encodetests as device;
    use crate::failover::Tally;
    use crate::movie::Movie;
    use filmcraft_isobmff::ColorInfo;

    /// A Mac has a hardware encoder for each codec; the iOS Simulator has what its host lends it, so a
    /// codec it declines is left out of its run.
    fn hardware(spec: VideoSpec) -> Result<HardwareEncoder, EncodeError> {
        match HardwareEncoder::start(spec) {
            started @ Ok(_) => started,
            Err(error) if cfg!(target_os = "ios") => {
                assert!(matches!(error, EncodeError::Unavailable(_)), "{error}");
                Err(error)
            }
            Err(error) => panic!("this Mac has a hardware encoder: {error}"),
        }
    }

    #[test]
    fn an_h264_movie_the_hardware_made_decodes_to_the_pictures_that_went_in() {
        device::check_movie(device::spec(VideoCodec::H264), hardware);
    }

    #[test]
    fn an_hevc_movie_the_hardware_made_decodes_to_the_pictures_that_went_in() {
        device::check_movie(device::spec(VideoCodec::Hevc), hardware);
    }

    #[test]
    fn a_movie_at_a_fractional_rate_is_timed_in_the_rates_own_ticks() {
        // 30000/1001: a tick is no longer a frame, so the time each picture is fed with and the time the encoder
        // stamps it with are the rate's denominator apart, which the movie holds to.
        for codec in [VideoCodec::H264, VideoCodec::Hevc] {
            device::check_movie(VideoSpec { rate_num: 30000, rate_den: 1001, ..device::spec(codec) }, hardware);
        }
    }

    #[test]
    fn a_constant_quality_hevc_movie_is_made_and_a_wide_gamut_one_carries_its_tags() {
        let mut spec = device::spec(VideoCodec::Hevc);
        spec.rate_control = RateControl::Quality { percent: 70 };
        spec.colour = ColourCodes { primaries: 12, transfer: 13, matrix: 1 };
        let Some(bytes) = device::movie_of(spec, hardware, 3, None) else { return };
        let file = filmcraft_isobmff::open(bytes).unwrap();
        let entry = file.tracks.first().and_then(|track| track.entries.first()).unwrap();
        assert_eq!(
            entry.video.as_ref().and_then(|video| video.color.clone()),
            Some(ColorInfo::Nclx { primaries: 12, transfer: 13, matrix: 1, full_range: false })
        );
    }

    #[test]
    fn an_h264_movie_whose_hardware_session_is_lost_goes_on_in_software_with_every_picture_within_d12() {
        device::check_session_lost_midway(hardware);
    }

    #[test]
    fn an_hevc_movie_whose_hardware_session_is_lost_ends_in_the_error_naming_it() {
        let tally = Arc::new(Tally::default());
        let spec = device::spec(VideoCodec::Hevc);
        let encoder = match device::lost_midway(spec, hardware, &tally) {
            Err(EncodeError::Unavailable(_)) if cfg!(target_os = "ios") => return,
            started => started.unwrap(),
        };
        let mut movie = Movie::new(encoder, std::io::Cursor::new(Vec::new()), spec, device::FRAMES, None).unwrap();
        let ended = (0..device::FRAMES).try_for_each(|index| movie.push_frame(index, device::picture_of(spec.width, spec.height, index)));
        let words = ended.unwrap_err().to_string();
        assert!(words.starts_with("the hardware video encoder's session was lost at frame "), "{words}");
        assert!(
            words.ends_with(
                "(encoding the picture failed (-12903)) and the movie cannot go on in the software encoder: there is no software encoder for HEVC here"
            ),
            "{words}"
        );
        assert_eq!(tally.read().fallbacks, 0);
    }

    #[test]
    fn a_picture_of_the_wrong_size_is_refused_by_the_encoder() {
        device::wrong_size_is_refused(hardware);
    }

    #[test]
    fn the_platform_encodes_sound_as_aac_lc_with_its_priming() {
        let track = device::encoded(AacSpec { sample_rate: 48_000, channels: 2 }, &device::tone(1)).unwrap();
        // A constant 160 kbit/s a channel, as EffectCraft's encoder spends: the platform's own mode would
        // spend about half that on a tone, and a constant-rate converter lands within a percent of what it asked.
        device::check_aac(&track, 0.01);
    }

    #[test]
    fn a_sound_in_pieces_makes_the_track_of_the_whole() {
        device::check_aac_in_pieces();
    }

    #[test]
    fn a_movie_with_sound_has_both_tracks_and_the_sound_decodes_for_as_long_as_the_picture() {
        device::check_movie_with_sound(hardware);
    }
}
