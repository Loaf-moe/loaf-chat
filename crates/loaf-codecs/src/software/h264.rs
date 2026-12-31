//! H.264 on the processor, both ways, through `kodecs-h264`.

use alloc::boxed::Box;
use alloc::vec::Vec;
use core::num::NonZeroUsize;
use std::thread;

use kodecs_h264::{PlaneRef, decode, encode};

use crate::annex_b::{self, UnitKind};
use crate::backend::{DecodeFailure, DecoderBackend, EncoderBackend};
use crate::colour::{Colour, Range, StreamColour};
use crate::encoder::{EncodedFrame, EncoderConfig, FrameKind, Keyframe};
use crate::error::BackendError;
use crate::picture::{Bitrate, CapturedPicture, DecodedPicture, I420Picture, Nv12Picture, Plane, Size, Timestamp};

/// The most threads one frame is encoded on.
const MOST_THREADS: NonZeroUsize = NonZeroUsize::new(4).unwrap();

/// An H.264 encoder on the processor: Constrained Baseline, the one
/// profile `kodecs-h264` writes.
pub(crate) struct SoftwareEncoder {
    /// The encoder.
    encoder: kodecs_h264::Encoder,
    /// The chroma of the picture being encoded, taken apart into its two
    /// planes; kept so each frame reuses the memory.
    blue: Vec<u8>,
    /// See `blue`.
    red: Vec<u8>,
}

impl SoftwareEncoder {
    /// Opens an encoder for `config`.
    pub(crate) fn open(config: &EncoderConfig) -> Result<Self, BackendError> {
        let size = config.size();
        let mut settings = encode::Config::new(size.width(), size.height(), (config.frame_rate().frames_a_second(), 1));
        settings.rate = rate_of(config.bitrate());
        settings.video_signal = Some(signal_of(config.colour())?);
        settings.threads =
            thread::available_parallelism().map_or(NonZeroUsize::MIN, |threads| threads.min(MOST_THREADS));
        Ok(Self {
            encoder: kodecs_h264::Encoder::new(settings)?,
            blue: Vec::new(),
            red: Vec::new(),
        })
    }

    /// Opens an encoder for `config` as a backend.
    pub(crate) fn open_backend(config: &EncoderConfig) -> Result<Box<dyn EncoderBackend>, BackendError> {
        Ok(Box::new(Self::open(config)?))
    }
}

/// `colour` as the stream states it: its range and its matrix. The
/// primaries and the transfer curve are written as unspecified, since a
/// picture here says nothing of them.
fn signal_of(colour: Colour) -> Result<encode::Signal, BackendError> {
    /// The number that says a part of the description is unspecified.
    const UNSPECIFIED: u8 = 2;
    let description = kodecs_h264::Colour {
        primaries: UNSPECIFIED,
        transfer: UNSPECIFIED,
        matrix: colour.matrix.code(),
    };
    let mut signal = encode::Signal::FULL_RANGE;
    signal.full_range = colour.range == Range::Full;
    signal.colour = Some(description.try_into()?);
    Ok(signal)
}

/// `bitrate` as `kodecs-h264` is told it: held on average and within a
/// second's buffer, so a frame never bursts past what the call allows.
const fn rate_of(bitrate: Bitrate) -> encode::Rate {
    encode::Rate::Constant {
        bitrate: bitrate.as_non_zero(),
    }
}

impl EncoderBackend for SoftwareEncoder {
    fn encode(&mut self, picture: &CapturedPicture, keyframe: Keyframe) -> Result<Option<EncodedFrame>, BackendError> {
        let picture = picture.in_memory()?;
        let size = picture.size();
        split_chroma(&picture, &mut self.blue, &mut self.red);
        let (chroma_width, chroma_height) = (half(size.width()), half(size.height()));
        let chroma = |data| PlaneRef {
            data,
            stride: chroma_width,
            width: chroma_width,
            height: chroma_height,
        };
        let luma = PlaneRef {
            data: picture.luma().bytes(),
            stride: wide(picture.luma().stride()),
            width: wide(size.width()),
            height: wide(size.height()),
        };
        let mut data = Vec::new();
        self.encoder.encode(
            [luma, chroma(&self.blue), chroma(&self.red)],
            keyframe == Keyframe::Forced,
            &mut data,
        )?;
        let is_key = annex_b::units(&data).any(|unit| UnitKind::of(unit) == Some(UnitKind::KeySlice));
        Ok(Some(EncodedFrame {
            data,
            kind: if is_key { FrameKind::Key } else { FrameKind::Delta },
        }))
    }

    fn set_bitrate(&mut self, bitrate: Bitrate) -> Result<(), BackendError> {
        Ok(self.encoder.set_rate(rate_of(bitrate))?)
    }
}

/// Takes the chroma pairs of `picture` apart into `blue` and `red`, one
/// row after another with no bytes between rows.
fn split_chroma(picture: &Nv12Picture, blue: &mut Vec<u8>, red: &mut Vec<u8>) {
    let size = picture.size();
    let pairs = half(size.width());
    blue.clear();
    red.clear();
    let rows = picture
        .chroma()
        .bytes()
        .chunks(wide(picture.chroma().stride()).max(1))
        .take(half(size.height()));
    for row in rows {
        for &[blue_sample, red_sample] in row.as_chunks::<2>().0.iter().take(pairs) {
            blue.push(blue_sample);
            red.push(red_sample);
        }
    }
}

/// Half of `pixels`, rounded up: the chroma samples for that many pixels.
fn half(pixels: u32) -> usize {
    wide(pixels.div_ceil(2))
}

/// `value` as a count of bytes in memory.
fn wide(value: u32) -> usize {
    usize::try_from(value).unwrap_or(usize::MAX)
}

/// An H.264 decoder on the processor, through High profile.
pub(crate) struct SoftwareDecoder {
    /// The decoder.
    decoder: kodecs_h264::Decoder,
}

impl SoftwareDecoder {
    /// Opens a decoder that gives each picture as it is decoded: a call's
    /// video is sent in the order it is shown.
    pub(crate) fn open() -> Self {
        let mut config = decode::Config::default();
        config.reorder = Some(0);
        Self {
            decoder: kodecs_h264::Decoder::with_config(config),
        }
    }

    /// Opens a decoder as a backend.
    pub(crate) fn open_backend() -> Box<dyn DecoderBackend> {
        Box::new(Self::open())
    }
}

impl DecoderBackend for SoftwareDecoder {
    fn decode(
        &mut self,
        access_unit: &[u8],
        at: Timestamp,
        colour: StreamColour,
    ) -> Result<Option<DecodedPicture>, DecodeFailure> {
        let tag = u64::try_from(at.micros()).unwrap_or(0);
        let mut units = 0_usize;
        let mut latest = None;
        for unit in annex_b::units(access_unit) {
            units = units.saturating_add(1);
            self.decoder.unit(tag).finish_with(unit).map_err(failure_of)?;
            while let Some(picture) = self.decoder.next_picture() {
                latest = Some(copy_of(picture, colour).ok_or(DecodeFailure::Malformed)?);
            }
        }
        if units == 0 {
            return Err(DecodeFailure::Malformed);
        }
        Ok(latest.map(DecodedPicture::I420))
    }
}

/// How `error` is told apart: the stream's fault, or something this
/// decoder can't do.
fn failure_of(error: kodecs_h264::Error) -> DecodeFailure {
    use kodecs_h264::Error;

    // The stream uses what this decoder doesn't decode, or more than it is
    // allowed to hold.
    if matches!(
        error,
        Error::Unsupported | Error::Level | Error::MaxLevel | Error::Budget
    ) {
        DecodeFailure::Backend(error.into())
    } else {
        DecodeFailure::Malformed
    }
}

/// A copy of `picture`, which the decoder lends until its next unit, of a
/// stream that says `colour` of its pictures. The decoder's rows are wider
/// than the picture; the copy's are not.
fn copy_of(picture: &kodecs_h264::Picture, colour: StreamColour) -> Option<I420Picture> {
    let size = Size::new(
        u32::try_from(picture.width()).ok()?,
        u32::try_from(picture.height()).ok()?,
    )?;
    let (samples, rows) = size.halved();
    let plane = |index, row_bytes, count| {
        let plane = picture.plane(index);
        Plane::of_rows_in(plane.data, plane.stride, row_bytes, count)
    };
    I420Picture::new(
        size,
        colour.of_pictures(size),
        plane(0, size.width(), size.height())?,
        plane(1, samples, rows)?,
        plane(2, samples, rows)?,
    )
}

#[cfg(test)]
mod unit_tests {
    use alloc::vec::Vec;

    use super::*;
    use crate::annex_b::{self, UnitKind};
    use crate::backend::DecodeFailure;
    use crate::encoder::{EncoderConfig, FrameKind, Keyframe};
    #[cfg(target_os = "macos")]
    use crate::picture::CapturedPicture;
    use crate::picture::unit_tests::BT709;
    use crate::picture::{Bitrate, DecodedPicture, FrameRate, Size, Timestamp};
    use crate::samples::gradient;

    fn config(size: Size, bitrate: u32) -> EncoderConfig {
        EncoderConfig::new(size, BT709, FrameRate::new(30).unwrap(), Bitrate::new(bitrate).unwrap())
    }

    fn kinds(frame: &[u8]) -> Vec<UnitKind> {
        annex_b::units(frame).filter_map(UnitKind::of).collect()
    }

    fn decoded(decoder: &mut SoftwareDecoder, frame: &[u8]) -> I420Picture {
        match decoder
            .decode(frame, Timestamp::from_micros(0), StreamColour::UNSTATED)
            .unwrap()
        {
            Some(DecodedPicture::I420(picture)) => picture,
            other => panic!("expected an I420 picture, got {other:?}"),
        }
    }

    #[test]
    fn a_picture_survives_encode_then_decode() {
        let size = Size::new(1280, 720).unwrap();
        let mut encoder = SoftwareEncoder::open(&config(size, 4_000_000)).unwrap();
        let mut decoder = SoftwareDecoder::open();
        let source = gradient(size, 0);

        let frame = encoder.encode(&source, Keyframe::AsNeeded).unwrap().unwrap();
        let picture = decoded(&mut decoder, &frame.data);

        let source = source.in_memory().unwrap();
        assert_eq!(picture.size(), size);
        let stride = usize::try_from(picture.luma().stride()).unwrap();
        let width = usize::try_from(size.width()).unwrap();
        for (row, sent) in picture
            .luma()
            .bytes()
            .chunks(stride)
            .zip(source.luma().bytes().chunks(width))
        {
            for (got, wanted) in row.iter().zip(sent) {
                assert!(got.abs_diff(*wanted) <= 8, "luma {got} for {wanted}");
            }
        }
    }

    #[test]
    fn a_decoded_picture_is_one_a_picture_type_holds() {
        // The decoder's own planes are wider than the picture and end
        // where the last row's samples do.
        let size = Size::new(320, 240).unwrap();
        let mut encoder = SoftwareEncoder::open(&config(size, 500_000)).unwrap();
        let mut decoder = SoftwareDecoder::open();
        let frame = encoder.encode(&gradient(size, 0), Keyframe::AsNeeded).unwrap().unwrap();

        let picture = decoded(&mut decoder, &frame.data);

        let rebuilt = I420Picture::new(
            size,
            picture.colour(),
            picture.luma().clone(),
            picture.blue().clone(),
            picture.red().clone(),
        );
        assert!(rebuilt.is_some());
        assert_eq!(picture.luma().bytes().len(), 320 * 240);
        assert_eq!(picture.blue().bytes().len(), 160 * 120);
    }

    #[test]
    fn the_first_frame_is_a_keyframe_with_its_parameter_sets() {
        let size = Size::new(320, 240).unwrap();
        let mut encoder = SoftwareEncoder::open(&config(size, 500_000)).unwrap();

        let first = encoder.encode(&gradient(size, 0), Keyframe::AsNeeded).unwrap().unwrap();
        let second = encoder.encode(&gradient(size, 1), Keyframe::AsNeeded).unwrap().unwrap();

        assert_eq!(first.kind, FrameKind::Key);
        assert_eq!(
            kinds(&first.data),
            [
                UnitKind::SequenceParameters,
                UnitKind::PictureParameters,
                UnitKind::KeySlice
            ]
        );
        assert_eq!(second.kind, FrameKind::Delta);
        assert_eq!(kinds(&second.data), [UnitKind::Other]);
    }

    #[test]
    fn a_forced_keyframe_is_a_keyframe() {
        let size = Size::new(320, 240).unwrap();
        let mut encoder = SoftwareEncoder::open(&config(size, 500_000)).unwrap();
        encoder.encode(&gradient(size, 0), Keyframe::AsNeeded).unwrap().unwrap();

        let forced = encoder.encode(&gradient(size, 1), Keyframe::Forced).unwrap().unwrap();

        assert_eq!(forced.kind, FrameKind::Key);
        assert!(kinds(&forced.data).contains(&UnitKind::KeySlice));
    }

    #[test]
    fn a_lower_bitrate_makes_smaller_frames() {
        let size = Size::new(320, 240).unwrap();
        let mut encoder = SoftwareEncoder::open(&config(size, 2_000_000)).unwrap();
        let bytes_of_thirty = |encoder: &mut SoftwareEncoder, from: u32| -> usize {
            (from..from.saturating_add(30))
                .map(|frame| {
                    encoder
                        .encode(&gradient(size, frame), Keyframe::AsNeeded)
                        .unwrap()
                        .unwrap()
                        .data
                        .len()
                })
                .sum()
        };

        let at_first = bytes_of_thirty(&mut encoder, 0);
        encoder.set_bitrate(Bitrate::new(100_000).unwrap()).unwrap();
        let lowered = bytes_of_thirty(&mut encoder, 30);

        assert!(lowered.saturating_mul(2) < at_first, "{lowered} bytes after {at_first}");
    }

    #[test]
    fn a_size_the_encoder_cannot_take_is_refused() {
        let odd = Size::new(321, 240).unwrap();

        assert!(SoftwareEncoder::open(&config(odd, 500_000)).is_err());
    }

    #[test]
    fn a_truncated_unit_is_malformed() {
        let size = Size::new(320, 240).unwrap();
        let mut encoder = SoftwareEncoder::open(&config(size, 500_000)).unwrap();
        let frame = encoder.encode(&gradient(size, 0), Keyframe::AsNeeded).unwrap().unwrap();
        let mut decoder = SoftwareDecoder::open();

        let cut = &frame.data[..frame.data.len().div_ceil(2)];
        let outcome = decoder.decode(cut, Timestamp::from_micros(0), StreamColour::UNSTATED);

        assert!(matches!(outcome, Err(DecodeFailure::Malformed)), "{outcome:?}");
    }

    #[test]
    fn bytes_with_no_unit_are_malformed() {
        let mut decoder = SoftwareDecoder::open();

        let outcome = decoder.decode(&[1, 2, 3, 4, 5], Timestamp::from_micros(0), StreamColour::UNSTATED);

        assert!(matches!(outcome, Err(DecodeFailure::Malformed)), "{outcome:?}");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_pixel_buffer_is_encoded_from_its_memory() {
        use crate::macos::bridge::PixelBuffer;
        use crate::samples;

        let size = Size::new(320, 240).unwrap();
        let mut encoder = SoftwareEncoder::open(&config(size, 2_000_000)).unwrap();
        let mut decoder = SoftwareDecoder::open();
        let source = PixelBuffer::patterned(size, 1);
        let expected = samples::mean_of(source.copied_to_memory().unwrap().luma(), size);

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
        let mean = samples::mean_of(shown.luma(), size);
        assert!((mean - expected).abs() < 3.0_f64, "mean luma {mean}, source {expected}");
    }
}
