//! An NVIDIA card's own codecs: NVENC for H.264 encode, and its decoder
//! for H.264, VP8, VP9 and AV1. Pictures cross between memory and the card
//! once each way.

use alloc::boxed::Box;
use alloc::sync::Arc;
use alloc::vec::Vec;

use cudarc::driver::CudaContext;
use kodecs_nvenc::cuda::{self, Buffer};
use kodecs_nvenc::decode;
use kodecs_nvenc::encode::{self, Color, Force, Framerate, Profile, Rate};

use crate::backend::{DecodeFailure, DecoderBackend, EncoderBackend};
use crate::colour::{Colour, Matrix, Range, StreamColour};
use crate::encoder::{EncodedFrame, EncoderConfig, FrameKind, Keyframe};
use crate::error::BackendError;
use crate::linux::packed::packed_of;
use crate::picture::{Bitrate, CapturedPicture, Codec, DecodedPicture, Nv12Picture, Size, Timestamp};

/// The card codecs are opened on: the first one.
const FIRST_CARD: usize = 0;

/// How many frames' worth of the bitrate the encoder may spend at once: a
/// tenth of a second's, which holds a keyframe to what a call's delay
/// allows.
const BUFFER_AS_A_FRACTION_OF_A_SECOND: u32 = 10;

/// An H.264 encoder on an NVIDIA card, through NVENC: Baseline, one
/// picture in and its frame out.
pub(crate) struct NvidiaEncoder {
    /// The card.
    card: Arc<CudaContext>,
    /// The encoder.
    encoder: encode::Encoder,
    /// The size of every picture.
    size: cuda::Size,
    /// The card's memory the next picture is copied into: the encoder hands
    /// it back with each frame. None until the first picture, and after a
    /// frame that failed with the memory in the encoder's hands.
    on_the_card: Option<Buffer>,
    /// The picture being encoded with its rows packed together, as the card
    /// takes it; kept so each frame reuses the memory.
    packed: Vec<u8>,
}

impl NvidiaEncoder {
    /// Opens an encoder for `config` on the first NVIDIA card.
    pub(crate) fn open(config: &EncoderConfig) -> Result<Self, BackendError> {
        let card = cuda::open(FIRST_CARD)?;
        let size = cuda::Size::new(config.size().width(), config.size().height());
        let bitrate = config.bitrate().bits_a_second();
        let settings = encode::Config::new(
            encode::Codec::H264(Profile::Baseline),
            size,
            Framerate::new(config.frame_rate().frames_a_second(), 1),
            Rate::Constant {
                bitrate,
                buffer: bitrate.div_ceil(BUFFER_AS_A_FRACTION_OF_A_SECOND),
            },
            stream_colour_of(config.colour())?,
        );
        Ok(Self {
            encoder: encode::Encoder::open(&card, &settings)?,
            card,
            size,
            on_the_card: None,
            packed: Vec::new(),
        })
    }

    /// Opens an encoder as a backend.
    pub(crate) fn open_backend(config: &EncoderConfig) -> Result<Box<dyn EncoderBackend>, BackendError> {
        Ok(Box::new(Self::open(config)?))
    }
}

impl EncoderBackend for NvidiaEncoder {
    fn encode(&mut self, picture: &CapturedPicture, keyframe: Keyframe) -> Result<Option<EncodedFrame>, BackendError> {
        let in_memory = picture.in_memory()?;
        let rows = packed_of(&in_memory, &mut self.packed);
        let mut input = match self.on_the_card.take() {
            Some(buffer) => buffer,
            None => Buffer::new(&self.card, self.size)?,
        };
        input.upload(rows)?;
        let force = match keyframe {
            Keyframe::Forced => Force::Idr,
            Keyframe::AsNeeded => Force::None,
        };
        self.encoder.submit(Arc::new(input), force)?;
        let mut data = Vec::new();
        let Some(encoded) = self.encoder.receive(&mut data)? else {
            return Ok(None);
        };
        self.on_the_card = Arc::into_inner(encoded.input);
        let kind = if encoded.keyframe {
            FrameKind::Key
        } else {
            FrameKind::Delta
        };
        Ok(Some(EncodedFrame { data, kind }))
    }

    fn set_bitrate(&mut self, bitrate: Bitrate) -> Result<(), BackendError> {
        Ok(self.encoder.set_bitrate(bitrate.bits_a_second())?)
    }
}

/// A decoder on an NVIDIA card. Each picture is copied off the card into
/// memory.
pub(crate) struct NvidiaDecoder {
    /// The decoder.
    decoder: decode::Decoder,
}

impl NvidiaDecoder {
    /// Opens a decoder of `codec` on the first NVIDIA card.
    pub(crate) fn open(codec: Codec) -> Result<Self, BackendError> {
        let card = cuda::open(FIRST_CARD)?;
        let stream = match codec {
            Codec::H264 => decode::Codec::H264,
            Codec::Vp8 => decode::Codec::Vp8,
            Codec::Vp9 => decode::Codec::Vp9,
            Codec::Av1 => decode::Codec::Av1,
        };
        Ok(Self {
            decoder: decode::Decoder::open(&card, &decode::Config::new(stream))?,
        })
    }

    /// Opens a decoder as a backend.
    pub(crate) fn open_backend(codec: Codec) -> Result<Box<dyn DecoderBackend>, BackendError> {
        Ok(Box::new(Self::open(codec)?))
    }
}

/// `colour` as NVENC states it in its stream, with the primaries and the
/// transfer curve of the matrix's own standard: NVENC states all three or
/// none.
fn stream_colour_of(colour: Colour) -> Result<Color, BackendError> {
    let limited = match colour.matrix {
        Matrix::Bt601 => Color::BT601,
        Matrix::Bt709 => Color::BT709,
        Matrix::Bt2020 => Color {
            matrix: encode::Matrix::Bt2020,
            primaries: encode::Primaries::Bt2020,
            ..Color::BT709
        },
        Matrix::Smpte240m => return Err(BackendError::MatrixNotWritten { matrix: colour.matrix }),
    };
    Ok(Color {
        full_range: colour.range == Range::Full,
        ..limited
    })
}

impl DecoderBackend for NvidiaDecoder {
    fn decode(
        &mut self,
        access_unit: &[u8],
        at: Timestamp,
        colour: StreamColour,
    ) -> Result<Option<DecodedPicture>, DecodeFailure> {
        let shown_at = u64::try_from(at.micros()).unwrap_or(0);
        self.decoder
            .decode(access_unit, shown_at)
            .map_err(|error| DecodeFailure::Backend(error.into()))?;
        let mut latest = None;
        while let Some(picture) = self.decoder.receive() {
            latest = Some(picture);
        }
        let Some(picture) = latest else {
            return Ok(None);
        };
        let size = Size::new(picture.buffer.width(), picture.buffer.height())
            .ok_or(DecodeFailure::Backend(BackendError::NotEightBit420))?;
        let mut bytes = Vec::new();
        picture
            .buffer
            .download(&mut bytes)
            .map_err(|error| DecodeFailure::Backend(error.into()))?;
        Nv12Picture::from_packed(bytes, size, colour.of_pictures(size))
            .ok_or(BackendError::NotEightBit420)
            .map(|in_memory| Some(DecodedPicture::Nv12(in_memory)))
            .map_err(DecodeFailure::Backend)
    }
}

#[cfg(test)]
mod unit_tests {
    use super::*;
    use crate::colour::StreamColour;
    use crate::picture::{I420Picture, Nv12Picture};
    use crate::samples::{self, assert_close, config, gradient, software_stream};
    use crate::software::av1::Av1Decoder;
    use crate::software::h264::SoftwareDecoder;
    use crate::software::vpx::VpxDecoder;

    /// The pictures `decoder` gives in memory for `frames`.
    fn nv12_pictures<'frames>(
        decoder: &mut NvidiaDecoder,
        frames: impl IntoIterator<Item = &'frames [u8]>,
    ) -> Vec<Nv12Picture> {
        frames
            .into_iter()
            .filter_map(|frame| {
                match decoder
                    .decode(frame, Timestamp::from_micros(0), StreamColour::UNSTATED)
                    .unwrap()
                {
                    Some(DecodedPicture::Nv12(picture)) => Some(picture),
                    _ => None,
                }
            })
            .collect()
    }

    /// The pictures the processor decodes from the frames of `sample`.
    fn software_pictures(mut decoder: Box<dyn DecoderBackend>, sample: &[u8]) -> Vec<I420Picture> {
        samples::frames(sample)
            .into_iter()
            .filter_map(|frame| {
                match decoder
                    .decode(frame, Timestamp::from_micros(0), StreamColour::UNSTATED)
                    .unwrap()
                {
                    Some(DecodedPicture::I420(picture)) => Some(picture),
                    _ => None,
                }
            })
            .collect()
    }

    #[test]
    #[ignore = "needs an NVIDIA card"]
    fn nvenc_encodes_what_software_decodes() {
        let size = Size::new(1280, 720).unwrap();
        let mut encoder = NvidiaEncoder::open(&config(size)).unwrap();
        let mut decoder = SoftwareDecoder::open();

        for frame in 0..5 {
            let source = gradient(size, frame);
            let output = encoder.encode(&source, Keyframe::AsNeeded).unwrap().unwrap();
            assert_eq!(output.kind == FrameKind::Key, frame == 0, "frame {frame}");
            let Some(DecodedPicture::I420(picture)) = decoder
                .decode(&output.data, Timestamp::from_micros(0), StreamColour::UNSTATED)
                .unwrap()
            else {
                panic!("frame {frame} gave no picture");
            };
            let wanted = samples::mean_of(source.in_memory().unwrap().luma(), size);
            let got = samples::mean_luma(&picture);
            assert!(
                (got - wanted).abs() < 2.0_f64,
                "frame {frame}: mean luma {got} for {wanted}"
            );
        }
    }

    #[test]
    #[ignore = "needs an NVIDIA card"]
    fn a_forced_keyframe_is_a_keyframe() {
        let size = Size::new(1280, 720).unwrap();
        let mut encoder = NvidiaEncoder::open(&config(size)).unwrap();
        encoder.encode(&gradient(size, 0), Keyframe::AsNeeded).unwrap();

        let forced = encoder.encode(&gradient(size, 1), Keyframe::Forced).unwrap().unwrap();

        assert_eq!(forced.kind, FrameKind::Key);
    }

    #[test]
    #[ignore = "needs an NVIDIA card"]
    fn nvidia_decodes_what_software_encoded() {
        let size = Size::new(1280, 720).unwrap();
        let stream = software_stream(size, 5);
        let mut decoder = NvidiaDecoder::open(Codec::H264).unwrap();

        let pictures = nv12_pictures(&mut decoder, stream.iter().map(|frame| frame.data.as_slice()));

        assert_eq!(pictures.len(), 5);
        for (frame, picture) in (0..).zip(&pictures) {
            assert_close(picture, &gradient(size, frame).in_memory().unwrap());
        }
    }

    #[test]
    #[ignore = "needs an NVIDIA card"]
    fn nvidia_decodes_vp8_vp9_and_av1() {
        let streams = [
            (Codec::Vp8, samples::VP8, VpxDecoder::open_backend(Codec::Vp8).unwrap()),
            (Codec::Vp9, samples::VP9, VpxDecoder::open_backend(Codec::Vp9).unwrap()),
            (Codec::Av1, samples::AV1, Av1Decoder::open_backend().unwrap()),
        ];
        for (codec, sample, software) in streams {
            let wanted = software_pictures(software, sample);
            let mut decoder = NvidiaDecoder::open(codec).unwrap();

            let pictures = nv12_pictures(&mut decoder, samples::frames(sample));

            assert_eq!(pictures.len(), samples::FRAMES, "{codec}");
            for (picture, software_picture) in pictures.iter().zip(&wanted) {
                let got = samples::mean_of(picture.luma(), picture.size());
                let in_software = samples::mean_luma(software_picture);
                assert!(
                    (got - in_software).abs() < 0.01_f64,
                    "{codec}: mean luma {got} for {in_software}"
                );
            }
        }
    }

    #[test]
    #[ignore = "needs a machine with no NVIDIA driver"]
    fn without_the_driver_nothing_opens() {
        let size = Size::new(1280, 720).unwrap();

        let encoder = NvidiaEncoder::open(&config(size)).err();
        let decoder = NvidiaDecoder::open(Codec::H264).err();

        assert!(
            matches!(encoder, Some(BackendError::Cuda(cuda::Error::Load(_)))),
            "{encoder:?}"
        );
        assert!(
            matches!(decoder, Some(BackendError::Cuda(cuda::Error::Load(_)))),
            "{decoder:?}"
        );
    }
}
