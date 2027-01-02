//! H.264, VP9 and AV1 through VideoToolbox's decoders.

use alloc::boxed::Box;
use alloc::sync::Arc;
use alloc::vec::Vec;
use std::sync::{Mutex, MutexGuard, PoisonError};

use apple_cf::cf::{CFDictionary, CFNumber, CFString};
use apple_cf::cm::CMFormatDescription;
use apple_cf::cv::CVPixelBuffer as AppleCfPixelBuffer;
use videotoolbox::{DecodedFrame, DecompressionSession};

use crate::annex_b::{self, UnitKind};
use crate::avcc;
use crate::backend::{DecodeFailure, DecoderBackend};
use crate::colour::StreamColour;
use crate::error::BackendError;
use crate::macos::bridge::{self, FULL_RANGE_NV12, FourCc, PixelBuffer, VP9};
use crate::macos::{av1, vp9};
use crate::picture::{Codec, DecodedPicture, Size, Timestamp};

/// The statuses VideoToolbox gives for bytes it can't decode: bad data,
/// a missing reference frame, and QuickTime's older bad data.
const BAD_DATA: [i32; 3] = [-12909, -17694, -8969];

/// The kind of H.264 unit that only marks where an access unit starts.
const ACCESS_UNIT_DELIMITER: u8 = 9;

/// What a VideoToolbox session is opened for. A stream that changes it
/// gets a new session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Configuration {
    /// H.264 with these parameter sets.
    H264 {
        /// The sequence parameter set.
        sequence: Vec<u8>,
        /// The picture parameter set.
        picture: Vec<u8>,
    },
    /// A codec configured by a sample-description atom.
    Atom {
        /// The codec.
        codec: FourCc,
        /// The pictures' size.
        size: Size,
        /// The atom's name.
        name: &'static str,
        /// The atom's contents.
        payload: Vec<u8>,
    },
}

impl Configuration {
    /// The description CoreMedia gives of the stream.
    fn format_description(&self) -> Result<CMFormatDescription, BackendError> {
        match self {
            Self::H264 { sequence, picture } => bridge::format_description_for_h264(sequence, picture),
            Self::Atom {
                codec,
                size,
                name,
                payload,
            } => bridge::format_description_with_atom(*codec, *size, name, payload),
        }
    }
}

/// The stream a decoder reads, with what it keeps between frames.
enum Stream {
    /// H.264, whose parameter sets may arrive in separate access units.
    H264 {
        /// The last sequence parameter set seen.
        sequence: Option<Vec<u8>>,
        /// The last picture parameter set seen.
        picture: Option<Vec<u8>>,
    },
    /// VP9.
    Vp9,
    /// AV1.
    Av1,
}

impl Stream {
    /// The configuration `access_unit` states, when it states one, and the
    /// access unit as VideoToolbox takes it.
    fn parts_of(&mut self, access_unit: &[u8]) -> Result<(Option<Configuration>, Vec<u8>), DecodeFailure> {
        match self {
            Self::H264 { sequence, picture } => {
                let mut shown = Vec::new();
                for unit in annex_b::units(access_unit) {
                    match UnitKind::of(unit) {
                        Some(UnitKind::SequenceParameters) => *sequence = Some(unit.to_vec()),
                        Some(UnitKind::PictureParameters) => *picture = Some(unit.to_vec()),
                        _ if unit.first().map(|header| header & 0x1F) == Some(ACCESS_UNIT_DELIMITER) => {}
                        _ => shown.push(unit),
                    }
                }
                let configuration = sequence
                    .clone()
                    .zip(picture.clone())
                    .map(|(sequence, picture)| Configuration::H264 { sequence, picture });
                Ok((configuration, avcc::from_units(shown)))
            }
            Self::Vp9 => Ok((vp9::keyframe_configuration(access_unit)?, access_unit.to_vec())),
            Self::Av1 => av1::parts_of(access_unit),
        }
    }
}

/// What VideoToolbox gave for a frame: its pixel buffer, or its status.
type Output = Result<AppleCfPixelBuffer, i32>;

/// One VideoToolbox session, and where its pictures arrive.
struct Session {
    /// What the session was opened for.
    configuration: Configuration,
    /// The stream's description, which every sample carries.
    format: CMFormatDescription,
    /// VideoToolbox's decoder.
    decompression: DecompressionSession,
    /// The picture of the frame last given, until it is taken.
    output: Arc<Mutex<Option<Output>>>,
}

impl Session {
    /// Opens a session that decodes into full-range NV12 on a surface,
    /// which the renderer draws as it is.
    fn open(configuration: Configuration) -> Result<Self, BackendError> {
        let format = configuration.format_description()?;
        let on_a_surface = CFDictionary::from_pairs(&[]);
        let pictures = CFDictionary::from_pairs(&[
            (
                &CFString::new("PixelFormatType"),
                &CFNumber::from_i64(i64::from(FULL_RANGE_NV12)),
            ),
            (&CFString::new("IOSurfaceProperties"), &on_a_surface),
        ]);
        let output = Arc::new(Mutex::new(None));
        let arriving = Arc::clone(&output);
        let decompression =
            DecompressionSession::new_with_image_buffer_attributes(&format, Some(&pictures), move |frame| {
                *locked(&arriving) = Some(output_of(&frame));
            })?;
        Ok(Self {
            configuration,
            format,
            decompression,
            output,
        })
    }

    /// Decodes `sample`, shown at `at`, of a stream that says `colour` of
    /// its pictures. VideoToolbox gives the picture before its decode call
    /// returns: with the stream's matrix, and in the range of the pixel
    /// format the session was opened for.
    fn decode(
        &self,
        sample: &[u8],
        at: Timestamp,
        colour: StreamColour,
    ) -> Result<Option<DecodedPicture>, DecodeFailure> {
        let buffer = bridge::sample_buffer(sample, &self.format, at).map_err(DecodeFailure::Backend)?;
        let taken = self.decompression.decode(&buffer);
        match (taken, locked(&self.output).take()) {
            (_, Some(Ok(buffer))) => picture_in(&buffer, colour)
                .map(|picture| Some(DecodedPicture::PixelBuffer(picture)))
                .ok_or(DecodeFailure::Backend(BackendError::NotNv12 {
                    format: buffer.pixel_format(),
                })),
            (Err(error), _) => Err(failure_of(error.status(), error.into())),
            (Ok(()), Some(Err(status))) => Err(failure_of(
                Some(status),
                BackendError::Os {
                    call: "VTDecompressionSessionDecodeFrame",
                    status,
                },
            )),
            (Ok(()), None) => Ok(None),
        }
    }
}

/// The picture or the status in what VideoToolbox called back with.
fn output_of(frame: &DecodedFrame) -> Output {
    match &frame.image_buffer {
        Some(buffer) if frame.status == 0 => Ok(buffer.clone()),
        _ => Err(frame.status),
    }
}

/// The picture VideoToolbox decoded into `buffer` from a stream that says
/// `colour` of its pictures; `None` for a buffer with an empty side or of
/// another pixel format than was asked for.
fn picture_in(buffer: &AppleCfPixelBuffer, colour: StreamColour) -> Option<PixelBuffer> {
    let size = Size::new(
        u32::try_from(buffer.width()).ok()?,
        u32::try_from(buffer.height()).ok()?,
    )?;
    PixelBuffer::sharing(buffer, colour.of_pictures(size).matrix)
}

/// What is behind `mutex`, whether or not a thread stopped while holding
/// it: the slot holds a whole value or none either way.
fn locked<Held>(mutex: &Mutex<Held>) -> MutexGuard<'_, Held> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Whether VideoToolbox's `status` blames the stream's bytes, which a
/// keyframe mends, or the decoder, which `error` then describes.
fn failure_of(status: Option<i32>, error: BackendError) -> DecodeFailure {
    if status.is_some_and(|status| BAD_DATA.contains(&status)) {
        DecodeFailure::Malformed
    } else {
        DecodeFailure::Backend(error)
    }
}

/// An H.264, VP9 or AV1 decoder in VideoToolbox.
pub(crate) struct VideoToolboxDecoder {
    /// The stream being read.
    stream: Stream,
    /// The session for the stream's configuration, once a keyframe has
    /// stated one.
    session: Option<Session>,
}

impl VideoToolboxDecoder {
    /// Opens a decoder of `codec`: H.264, VP9, or AV1 where this machine
    /// decodes it in hardware. VideoToolbox has no other AV1 decoder, and
    /// none of VP8.
    pub(crate) fn open(codec: Codec) -> Result<Self, BackendError> {
        let stream = match codec {
            Codec::H264 => Stream::H264 {
                sequence: None,
                picture: None,
            },
            Codec::Vp9 => {
                bridge::register_supplemental_decoder(VP9);
                Stream::Vp9
            }
            Codec::Av1 if bridge::decodes_in_hardware(Codec::Av1) => Stream::Av1,
            Codec::Av1 | Codec::Vp8 => return Err(BackendError::NotOffered { codec }),
        };
        Ok(Self { stream, session: None })
    }

    /// Opens a decoder of `codec` as a backend.
    pub(crate) fn open_backend(codec: Codec) -> Result<Box<dyn DecoderBackend>, BackendError> {
        Ok(Box::new(Self::open(codec)?))
    }
}

impl DecoderBackend for VideoToolboxDecoder {
    fn decode(
        &mut self,
        access_unit: &[u8],
        at: Timestamp,
        colour: StreamColour,
    ) -> Result<Option<DecodedPicture>, DecodeFailure> {
        let (configuration, sample) = self.stream.parts_of(access_unit)?;
        if let Some(configuration) = configuration
            && self
                .session
                .as_ref()
                .is_none_or(|session| session.configuration != configuration)
        {
            self.session = Some(Session::open(configuration).map_err(DecodeFailure::Backend)?);
        }
        // Without a session no keyframe has arrived, and nothing can be
        // decoded until one does.
        let session = self.session.as_ref().ok_or(DecodeFailure::Malformed)?;
        if sample.is_empty() {
            return Ok(None);
        }
        session.decode(&sample, at, colour)
    }
}

#[cfg(test)]
mod unit_tests {
    use alloc::sync::Arc;
    use alloc::vec;
    use alloc::vec::Vec;
    use core::iter;

    use super::*;
    use crate::backend::{DecodeFailure, EncoderBackend as _};
    use crate::colour::StreamColour;
    use crate::colour::{Colour, Matrix, Range};
    use crate::encoder::{EncoderConfig, Keyframe};
    use crate::macos::bridge::{self, PixelBuffer};
    use crate::picture::unit_tests::BT709;
    use crate::picture::{
        Bitrate, CapturedPicture, Codec, DecodedPicture, FrameRate, Nv12Picture, Plane, Size, Timestamp,
    };
    use crate::samples;
    use crate::software::h264::SoftwareEncoder;

    /// The pixel buffer `decoded` holds.
    fn pixel_buffer(decoded: Option<DecodedPicture>) -> PixelBuffer {
        let Some(DecodedPicture::PixelBuffer(buffer)) = decoded else {
            panic!("expected a pixel buffer, got {decoded:?}");
        };
        buffer
    }

    /// Two frames of flat grey at `size`, from the software encoder.
    fn software_frames(size: Size) -> Vec<Vec<u8>> {
        let config = EncoderConfig::new(size, BT709, FrameRate::new(30).unwrap(), Bitrate::new(500_000).unwrap());
        let mut encoder = SoftwareEncoder::open(&config).unwrap();
        let samples = usize::try_from(size.width().saturating_mul(size.height())).unwrap();
        let luma = Plane::new(Arc::from(vec![128_u8; samples]), size.width());
        let chroma = Plane::new(Arc::from(vec![128_u8; samples.div_ceil(2)]), size.width());
        let picture = CapturedPicture::Nv12(Nv12Picture::new(size, BT709, luma, chroma).unwrap());
        iter::repeat_with(|| encoder.encode(&picture, Keyframe::AsNeeded).unwrap().unwrap().data)
            .take(2)
            .collect()
    }

    #[test]
    fn videotoolbox_decodes_what_software_encoded() {
        let size = Size::new(320, 240).unwrap();
        let mut decoder = VideoToolboxDecoder::open(Codec::H264).unwrap();

        let pictures: Vec<_> = software_frames(size)
            .iter()
            .map(|frame| {
                pixel_buffer(
                    decoder
                        .decode(frame, Timestamp::from_micros(0), StreamColour::UNSTATED)
                        .unwrap(),
                )
            })
            .collect();

        assert_eq!(pictures.len(), 2);
        assert_eq!(pictures[0].size(), Some(size));
        // Mid grey in the encoder's video range is 130 in the full range drawn.
        let mean = samples::mean_of(pictures[0].copied_to_memory().unwrap().luma(), size);
        assert!((mean - 130.0_f64).abs() < 3.0_f64, "mean luma {mean}");
    }

    #[test]
    fn decoded_pictures_are_full_range_nv12_the_renderer_draws() {
        let mut decoder = VideoToolboxDecoder::open(Codec::H264).unwrap();
        let frames = software_frames(Size::new(320, 240).unwrap());

        let picture = pixel_buffer(
            decoder
                .decode(&frames[0], Timestamp::from_micros(0), StreamColour::UNSTATED)
                .unwrap(),
        );

        assert!(picture.is_full_range_nv12_on_a_surface());
    }

    #[test]
    fn a_decoded_picture_keeps_its_streams_matrix_whatever_the_stream_names() {
        // The same samples sent as BT.601 and as BT.709: VideoToolbox
        // changes neither, so the picture's matrix is the stream's.
        let size = Size::new(320, 240).unwrap();
        let chroma_of = |matrix| {
            let colour = Colour::new(matrix, Range::Limited);
            let config = EncoderConfig::new(
                size,
                colour,
                FrameRate::new(30).unwrap(),
                Bitrate::new(2_000_000).unwrap(),
            );
            let source = PixelBuffer::patterned_as(size, matrix, 5).copied_to_memory().unwrap();
            let limited = Nv12Picture::new(size, colour, source.luma().clone(), source.chroma().clone()).unwrap();
            let frame = SoftwareEncoder::open(&config)
                .unwrap()
                .encode(&CapturedPicture::Nv12(limited), Keyframe::Forced)
                .unwrap()
                .unwrap();
            let mut decoder = VideoToolboxDecoder::open(Codec::H264).unwrap();
            let shown = pixel_buffer(
                decoder
                    .decode(&frame.data, Timestamp::from_micros(0), colour.into())
                    .unwrap(),
            );
            assert_eq!(shown.colour(), Colour::new(matrix, Range::Full));
            shown.copied_to_memory().unwrap().chroma().bytes().to_vec()
        };

        assert_eq!(chroma_of(Matrix::Bt601), chroma_of(Matrix::Bt709));
    }

    #[test]
    fn a_delta_frame_before_any_keyframe_is_malformed() {
        let mut decoder = VideoToolboxDecoder::open(Codec::H264).unwrap();
        let frames = software_frames(Size::new(320, 240).unwrap());

        let outcome = decoder.decode(&frames[1], Timestamp::from_micros(0), StreamColour::UNSTATED);

        assert!(matches!(outcome, Err(DecodeFailure::Malformed)), "{outcome:?}");
    }

    #[test]
    fn garbage_is_malformed() {
        for codec in [Codec::H264, Codec::Vp9] {
            let mut decoder = VideoToolboxDecoder::open(codec).unwrap();

            let outcome = decoder.decode(&[0xA5; 64], Timestamp::from_micros(0), StreamColour::UNSTATED);

            assert!(matches!(outcome, Err(DecodeFailure::Malformed)), "{codec}: {outcome:?}");
        }
    }

    #[test]
    fn vp9_decodes_to_a_pixel_buffer() {
        let size = Size::new(128, 72).unwrap();
        let mut decoder = VideoToolboxDecoder::open(Codec::Vp9).unwrap();

        let pictures: Vec<_> = samples::frames(samples::VP9)
            .into_iter()
            .map(|frame| {
                pixel_buffer(
                    decoder
                        .decode(frame, Timestamp::from_micros(0), StreamColour::UNSTATED)
                        .unwrap(),
                )
            })
            .collect();

        assert_eq!(pictures.len(), samples::FRAMES);
        assert_eq!(pictures[0].size(), Some(size));
        // ffmpeg's own decode of the first frame, in full range.
        let mean = samples::mean_of(pictures[0].copied_to_memory().unwrap().luma(), size);
        assert!((mean - 94.66_f64).abs() < 1.5_f64, "mean luma {mean}");
    }

    #[test]
    fn av1_is_hardware_or_refused() {
        let opened = VideoToolboxDecoder::open(Codec::Av1);

        assert_eq!(opened.is_ok(), bridge::decodes_in_hardware(Codec::Av1));
        if let Ok(mut decoder) = opened {
            let pictures = samples::frames(samples::AV1)
                .into_iter()
                .filter_map(|unit| {
                    decoder
                        .decode(unit, Timestamp::from_micros(0), StreamColour::UNSTATED)
                        .unwrap()
                })
                .count();
            assert_eq!(pictures, samples::FRAMES);
        }
    }

    #[test]
    fn vp8_is_not_offered() {
        assert!(VideoToolboxDecoder::open(Codec::Vp8).is_err());
    }
}
