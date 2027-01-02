//! H.264 from VideoToolbox's encoder.

use alloc::boxed::Box;
use alloc::vec::Vec;

use apple_cf::cf::{CFDictionary, CFNumber, CFString};
use apple_cf::cm::CMTime;
use videotoolbox::Codec as VideoToolboxCodec;
use videotoolbox::compression::{CompressionSession, FrameProperties, ProfileLevel};

use crate::avcc;
use crate::backend::EncoderBackend;
use crate::encoder::{EncodedFrame, EncoderConfig, FrameKind, Keyframe};
use crate::error::BackendError;
use crate::macos::bridge;
use crate::picture::{Bitrate, CapturedPicture};

/// How many frames may pass between keyframes nobody asked for: none in
/// any call, so a keyframe is sent only when a viewer needs one.
const FRAMES_BETWEEN_KEYFRAMES: i32 = i32::MAX;

/// The longest side, in pixels, `VideoToolbox` encodes as H.264 in
/// hardware: on an M2 Max under macOS 27 it takes 4096 by 2560 and 2304
/// by 4096 and makes no encoder for 4098 by 1000. A capture is kept
/// within it, so that its pictures are encoded in hardware.
pub const HARDWARE_ENCODED_SIDE: u32 = 4096;

/// An H.264 encoder in VideoToolbox.
pub(crate) struct VideoToolboxEncoder {
    /// VideoToolbox's session.
    session: CompressionSession,
    /// How many pictures have been given to the session.
    pictures: i64,
    /// The frame rate, which counts the pictures' times.
    frames_a_second: i32,
    /// How many bytes hold each unit's length in the session's samples.
    length_bytes: usize,
    /// The stream's parameter sets, which each keyframe is sent with.
    parameter_sets: Vec<Vec<u8>>,
}

impl VideoToolboxEncoder {
    /// Opens a session for Constrained Baseline in real time, with frames
    /// in the order they are shown.
    pub(crate) fn open(config: &EncoderConfig) -> Result<Self, BackendError> {
        let size = config.size();
        let frames_a_second = i32::try_from(config.frame_rate().frames_a_second()).unwrap_or(i32::MAX);
        let session = CompressionSession::builder(
            i32::try_from(size.width()).unwrap_or(i32::MAX),
            i32::try_from(size.height()).unwrap_or(i32::MAX),
            VideoToolboxCodec::H264,
        )
        .with_real_time(true)
        .with_allow_frame_reordering(false)
        .with_average_bit_rate(bits_a_second(config.bitrate()))
        .with_expected_frame_rate(f64::from(frames_a_second))
        .with_max_keyframe_interval(FRAMES_BETWEEN_KEYFRAMES)
        .with_profile_level(ProfileLevel::H264ConstrainedBaselineAutoLevel)
        .build()?;
        // The stream states the matrix of the pictures it is opened for.
        // Their range it takes from each buffer's pixel format.
        let matrix = CFDictionary::from_pairs(&[(
            &CFString::new("YCbCrMatrix"),
            &CFString::new(bridge::name_of(config.colour().matrix)),
        )]);
        session.set_properties(&matrix)?;
        Ok(Self {
            session,
            pictures: 0,
            frames_a_second,
            length_bytes: 4,
            parameter_sets: Vec::new(),
        })
    }

    /// Opens an encoder as a backend.
    pub(crate) fn open_backend(config: &EncoderConfig) -> Result<Box<dyn EncoderBackend>, BackendError> {
        Ok(Box::new(Self::open(config)?))
    }
}

impl EncoderBackend for VideoToolboxEncoder {
    fn encode(&mut self, picture: &CapturedPicture, keyframe: Keyframe) -> Result<Option<EncodedFrame>, BackendError> {
        let CapturedPicture::PixelBuffer(buffer) = picture else {
            return Err(BackendError::NotOnASurface);
        };
        let surface = buffer.surface().ok_or(BackendError::NotOnASurface)?;
        let at = CMTime::new(self.pictures, self.frames_a_second);
        self.pictures = self.pictures.saturating_add(1);
        let properties = FrameProperties::new().with_force_key_frame(keyframe == Keyframe::Forced);
        let output = self.session.encode_with_properties(&surface, at, properties)?;
        let Some(sample) = output.cm_sample_buffer() else {
            return Ok(None);
        };
        let kind = if sample.is_sync_sample() {
            FrameKind::Key
        } else {
            FrameKind::Delta
        };
        if kind == FrameKind::Key
            && let Some(format) = sample.format_description()
        {
            let sets = format.video_parameter_sets().map_err(|status| BackendError::Os {
                call: "CMVideoFormatDescriptionGetH264ParameterSetAtIndex",
                status,
            })?;
            self.length_bytes = usize::try_from(sets.nal_unit_header_length).unwrap_or(self.length_bytes);
            self.parameter_sets = sets.parameter_sets;
        }
        let data = avcc::to_annex_b(&output.data, self.length_bytes, &self.parameter_sets, kind)?;
        Ok(Some(EncodedFrame { data, kind }))
    }

    fn set_bitrate(&mut self, bitrate: Bitrate) -> Result<(), BackendError> {
        let rate = CFDictionary::from_pairs(&[(
            &CFString::new("AverageBitRate"),
            &CFNumber::from_i64(i64::from(bitrate.bits_a_second())),
        )]);
        Ok(self.session.set_properties(&rate)?)
    }
}

/// `bitrate` as VideoToolbox counts it.
fn bits_a_second(bitrate: Bitrate) -> i32 {
    i32::try_from(bitrate.bits_a_second()).unwrap_or(i32::MAX)
}

#[cfg(test)]
mod unit_tests {
    use alloc::vec::Vec;

    use super::*;
    use crate::annex_b::{self, UnitKind};
    use crate::backend::DecoderBackend as _;
    use crate::colour::StreamColour;
    use crate::colour::{Colour, Matrix, Range};
    use crate::encoder::{EncoderConfig, FrameKind, Keyframe};
    use crate::macos::bridge::PixelBuffer;
    use crate::picture::Codec;
    use crate::picture::unit_tests::BT709;
    use crate::picture::unit_tests::grey_nv12;
    use crate::picture::{Bitrate, CapturedPicture, DecodedPicture, FrameRate, Size, Timestamp};
    use crate::samples;
    use crate::software::h264::SoftwareDecoder;
    use crate::stream_colour;

    #[test]
    fn the_stream_states_its_pictures_colour() {
        for matrix in [Matrix::Bt601, Matrix::Bt709, Matrix::Bt2020, Matrix::Smpte240m] {
            let picture = CapturedPicture::PixelBuffer(PixelBuffer::patterned_as(size(), matrix, 1));
            let config = EncoderConfig::new(
                size(),
                picture.colour(),
                FrameRate::new(30).unwrap(),
                Bitrate::new(500_000).unwrap(),
            );
            let mut encoder = VideoToolboxEncoder::open(&config).unwrap();

            let keyframe = encoder.encode(&picture, Keyframe::Forced).unwrap().unwrap();

            assert_eq!(
                stream_colour::stated_by(Codec::H264, &keyframe.data),
                Ok(Some(Colour::new(matrix, Range::Full).into())),
                "{matrix}"
            );
        }
    }

    /// The size the tests encode at.
    fn size() -> Size {
        Size::new(640, 360).unwrap()
    }

    /// An encoder of 640 by 360 at 30 frames a second.
    fn encoder(bits: u32) -> VideoToolboxEncoder {
        let config = EncoderConfig::new(size(), BT709, FrameRate::new(30).unwrap(), Bitrate::new(bits).unwrap());
        VideoToolboxEncoder::open(&config).unwrap()
    }

    /// A camera's picture with a pattern that moves with `seed`.
    fn picture(seed: u8) -> CapturedPicture {
        CapturedPicture::PixelBuffer(PixelBuffer::patterned(size(), seed))
    }

    /// The kinds of the units in `stream`.
    fn kinds(stream: &[u8]) -> Vec<Option<UnitKind>> {
        annex_b::units(stream).map(UnitKind::of).collect()
    }

    /// An encoder of `width` by `height`, when `VideoToolbox` makes one.
    fn encoder_of(width: u32, height: u32) -> Result<VideoToolboxEncoder, BackendError> {
        let size = Size::new(width, height).unwrap();
        let rate = FrameRate::new(30).unwrap();
        VideoToolboxEncoder::open(&EncoderConfig::new(size, BT709, rate, Bitrate::new(8_000_000).unwrap()))
    }

    #[test]
    fn a_picture_as_long_as_the_hardware_takes_is_encoded() {
        for (width, height) in [(HARDWARE_ENCODED_SIDE, 2304), (2304, HARDWARE_ENCODED_SIDE)] {
            let mut encoder = encoder_of(width, height).unwrap();
            let picture = PixelBuffer::patterned(Size::new(width, height).unwrap(), 1);

            let frame = encoder.encode(&CapturedPicture::PixelBuffer(picture), Keyframe::Forced);

            assert!(frame.unwrap().is_some(), "{width} by {height}");
        }
    }

    #[test]
    fn a_picture_longer_than_the_hardware_takes_gets_no_encoder() {
        assert!(encoder_of(HARDWARE_ENCODED_SIDE + 2, 1000).is_err());
    }

    #[test]
    fn videotoolbox_encodes_what_software_decodes() {
        let mut encoder = encoder(1_700_000);
        let mut decoder = SoftwareDecoder::open();
        let source = PixelBuffer::patterned(size(), 1);
        let expected = samples::mean_of(source.copied_to_memory().unwrap().luma(), size());

        let frame = encoder
            .encode(&CapturedPicture::PixelBuffer(source), Keyframe::AsNeeded)
            .unwrap()
            .unwrap();
        let shown = decoder
            .decode(&frame.data, Timestamp::from_micros(0), StreamColour::UNSTATED)
            .unwrap();

        let Some(DecodedPicture::I420(shown)) = shown else {
            panic!("expected an I420 picture, got {shown:?}");
        };
        assert_eq!(shown.size(), size());
        let mean = samples::mean_of(shown.luma(), size());
        assert!((mean - expected).abs() < 3.0_f64, "mean luma {mean}, source {expected}");
    }

    #[test]
    fn a_keyframe_carries_its_parameter_sets() {
        let mut encoder = encoder(1_700_000);

        let first = encoder.encode(&picture(0), Keyframe::AsNeeded).unwrap().unwrap();
        let second = encoder.encode(&picture(1), Keyframe::AsNeeded).unwrap().unwrap();
        let forced = encoder.encode(&picture(2), Keyframe::Forced).unwrap().unwrap();

        assert_eq!(first.kind, FrameKind::Key);
        assert_eq!(
            kinds(&first.data)[..2],
            [Some(UnitKind::SequenceParameters), Some(UnitKind::PictureParameters)]
        );
        assert!(kinds(&first.data).contains(&Some(UnitKind::KeySlice)));
        assert_eq!(second.kind, FrameKind::Delta);
        assert!(!kinds(&second.data).contains(&Some(UnitKind::SequenceParameters)));
        assert_eq!(forced.kind, FrameKind::Key);
        assert_eq!(kinds(&forced.data)[0], Some(UnitKind::SequenceParameters));
    }

    #[test]
    fn the_stream_is_constrained_baseline() {
        let mut encoder = encoder(1_700_000);

        let first = encoder.encode(&picture(0), Keyframe::AsNeeded).unwrap().unwrap();

        let sequence = annex_b::units(&first.data).next().unwrap();
        let [_, profile, constraints, ..] = sequence else {
            panic!("the sequence parameter set is cut short");
        };
        // Profile 66 with the second constraint flag set.
        assert_eq!(*profile, 66);
        assert_eq!(constraints & 0x40, 0x40);
    }

    #[test]
    fn a_bitrate_change_takes_effect() {
        // The moving pattern is hard to encode: it takes 2 Mbit/s at the
        // encoder's coarsest, so both rates here are above that.
        let mut encoder = encoder(8_000_000);
        let bytes_of_thirty = |encoder: &mut VideoToolboxEncoder, from: u8| -> usize {
            (from..from.saturating_add(30))
                .filter_map(|seed| encoder.encode(&picture(seed), Keyframe::AsNeeded).unwrap())
                .map(|frame| frame.data.len())
                .sum()
        };

        // The first second carries the keyframe; the second is steady.
        bytes_of_thirty(&mut encoder, 0);
        let before = bytes_of_thirty(&mut encoder, 30);
        encoder.set_bitrate(Bitrate::new(3_000_000).unwrap()).unwrap();
        // The encoder takes a second to settle on the new rate.
        bytes_of_thirty(&mut encoder, 60);
        let after = bytes_of_thirty(&mut encoder, 90);

        assert!(
            after.saturating_mul(10) < before.saturating_mul(6),
            "{after} bytes after, {before} before"
        );
    }

    #[test]
    fn a_picture_in_memory_is_refused() {
        let mut encoder = encoder(1_700_000);

        encoder.encode(&grey_nv12(), Keyframe::AsNeeded).unwrap_err();
    }
}
