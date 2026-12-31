//! H.264 through VA-API: encode from pictures in memory or in a GPU buffer, decode into
//! pictures that stay on the GPU.

use alloc::boxed::Box;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::num::NonZeroU32;
use std::path::PathBuf;

use kodecs_vaapi::Codec as VaApiCodec;
use kodecs_vaapi::decode::{self, DecodeErrorKind};
use kodecs_vaapi::encode::{self, H264Profile};

use crate::backend::{DecodeFailure, DecoderBackend, EncoderBackend};
use crate::colour::StreamColour;
use crate::encoder::{EncodedFrame, EncoderConfig, FrameKind, Keyframe};
use crate::error::BackendError;
use crate::linux::gpu_picture::GpuNv12Picture;
use crate::linux::packed::packed_of;
use crate::picture::{Bitrate, CapturedPicture, DecodedPicture, Size, Timestamp};

/// How many frames may pass between keyframes nobody asked for: none in
/// any call, so a keyframe is sent only when a viewer needs one.
const FRAMES_BETWEEN_KEYFRAMES: NonZeroU32 = NonZeroU32::MAX;

/// An H.264 encoder on the GPU, through VA-API: Constrained Baseline, one
/// picture in and its frame out.
pub(crate) struct VaApiH264Encoder {
    /// The encoder.
    encoder: encode::Encoder,
    /// The picture being encoded with its rows packed together, as the
    /// encoder takes it; kept so each frame reuses the memory.
    packed: Vec<u8>,
}

impl VaApiH264Encoder {
    /// Opens an encoder for `config` on the first GPU that encodes H.264.
    pub(crate) fn open(config: &EncoderConfig) -> Result<Self, BackendError> {
        Self::open_on(config, None)
    }

    /// Opens an encoder for `config` on the render node at `device`, or on
    /// the first GPU that encodes H.264 when none is named.
    pub(crate) fn open_on(config: &EncoderConfig, device: Option<PathBuf>) -> Result<Self, BackendError> {
        let size = config.size();
        let mut settings = encode::Config::new(
            VaApiCodec::H264,
            size.width(),
            size.height(),
            config.frame_rate().frames_a_second(),
            config.bitrate().as_non_zero(),
            FRAMES_BETWEEN_KEYFRAMES,
        );
        settings.h264_profile = H264Profile::ConstrainedBaseline;
        settings.color = config.colour().try_into()?;
        settings.device = device;
        Ok(Self {
            encoder: encode::Encoder::new(settings)?,
            packed: Vec::new(),
        })
    }

    /// Hands the encoder `picture` from memory, copied there first when it
    /// is in a GPU buffer.
    fn submit_from_memory(&mut self, picture: &CapturedPicture, is_forced: bool) -> Result<(), BackendError> {
        let in_memory = picture.in_memory()?;
        let rows = packed_of(&in_memory, &mut self.packed);
        Ok(self.encoder.submit_nv12(rows, is_forced)?)
    }

    /// Opens an encoder as a backend.
    pub(crate) fn open_backend(config: &EncoderConfig) -> Result<Box<dyn EncoderBackend>, BackendError> {
        Ok(Box::new(Self::open(config)?))
    }
}

impl EncoderBackend for VaApiH264Encoder {
    fn encode(&mut self, picture: &CapturedPicture, keyframe: Keyframe) -> Result<Option<EncodedFrame>, BackendError> {
        let is_forced = keyframe == Keyframe::Forced;
        match picture {
            // The caller holds the picture until this returns, which is
            // after the GPU has read its buffer.
            CapturedPicture::GpuNv12(on_gpu) => {
                match self.encoder.submit_dmabuf(Arc::new(on_gpu.to_dma_buf()?), is_forced) {
                    Ok(()) => {}
                    // The driver doesn't take the buffer as it is; nothing
                    // was encoded, and the same picture goes from memory.
                    Err(kodecs_vaapi::Error::Refused(_)) => self.submit_from_memory(picture, is_forced)?,
                    Err(error) => return Err(error.into()),
                }
            }
            CapturedPicture::Nv12(_) => self.submit_from_memory(picture, is_forced)?,
        }
        let mut data = Vec::new();
        let Some(encoded) = self.encoder.receive(&mut data)? else {
            return Ok(None);
        };
        let kind = if encoded.keyframe {
            FrameKind::Key
        } else {
            FrameKind::Delta
        };
        Ok(Some(EncodedFrame { data, kind }))
    }

    fn set_bitrate(&mut self, bitrate: Bitrate) -> Result<(), BackendError> {
        self.encoder.set_bitrate(bitrate.as_non_zero());
        Ok(())
    }
}

/// An H.264 decoder on the GPU, through VA-API. Its pictures stay in the
/// buffers it decoded them into.
pub(crate) struct VaApiH264Decoder {
    /// The decoder.
    decoder: decode::Decoder,
}

impl VaApiH264Decoder {
    /// Opens a decoder on the first GPU that decodes H.264.
    pub(crate) fn open() -> Result<Self, BackendError> {
        Self::open_on(None)
    }

    /// Opens a decoder on the render node at `device`, or on the first GPU
    /// that decodes H.264 when none is named.
    pub(crate) fn open_on(device: Option<PathBuf>) -> Result<Self, BackendError> {
        let mut config = decode::Config::new();
        config.codec = VaApiCodec::H264;
        config.device = device;
        Ok(Self {
            decoder: decode::Decoder::new(config)?,
        })
    }

    /// Opens a decoder as a backend.
    pub(crate) fn open_backend() -> Result<Box<dyn DecoderBackend>, BackendError> {
        Ok(Box::new(Self::open()?))
    }
}

impl DecoderBackend for VaApiH264Decoder {
    fn decode(
        &mut self,
        access_unit: &[u8],
        at: Timestamp,
        colour: StreamColour,
    ) -> Result<Option<DecodedPicture>, DecodeFailure> {
        let shown_at = u64::try_from(at.micros()).unwrap_or(0);
        self.decoder.submit(access_unit, shown_at).map_err(failure_of)?;
        let mut latest = None;
        while let Some(frame) = self.decoder.receive_exported().map_err(failure_of)? {
            let size =
                Size::new(frame.width, frame.height).ok_or(DecodeFailure::Backend(BackendError::NotEightBit420))?;
            latest =
                Some(GpuNv12Picture::from_exported(frame, colour.of_pictures(size)).map_err(DecodeFailure::Backend)?);
        }
        Ok(latest.map(DecodedPicture::Gpu))
    }
}

/// What a failed frame says of the decoder: bytes it could not read leave
/// it working, and anything else is the decoder's own failure.
fn failure_of(error: decode::DecodeError) -> DecodeFailure {
    match error.kind {
        DecodeErrorKind::Malformed | DecodeErrorKind::MissingReference => {
            tracing::debug!(error = %format_args!("{error:#}"), "VA-API took no picture from the bytes");
            DecodeFailure::Malformed
        }
        DecodeErrorKind::Unsupported
        | DecodeErrorKind::Limit
        | DecodeErrorKind::QueueFull
        | DecodeErrorKind::Driver(_)
        | DecodeErrorKind::Surface
        | _ => DecodeFailure::Backend(error.into()),
    }
}

#[cfg(test)]
mod unit_tests {
    use std::path::PathBuf;

    use super::*;
    use crate::colour::StreamColour;
    use crate::encoder::{EncodedFrame, FrameKind, Keyframe};
    use crate::picture::{DecodedPicture, Size, Timestamp};
    use crate::samples::{assert_close, config, gradient, software_stream};
    use crate::software::h264::SoftwareDecoder;

    /// The picture the decoder gives for `frame`, which stays on the GPU.
    fn on_the_gpu(decoder: &mut VaApiH264Decoder, frame: &EncodedFrame) -> GpuNv12Picture {
        match decoder
            .decode(&frame.data, Timestamp::from_micros(0), StreamColour::UNSTATED)
            .unwrap()
        {
            Some(DecodedPicture::Gpu(picture)) => picture,
            other => panic!("expected a picture on the GPU, got {other:?}"),
        }
    }

    #[test]
    #[ignore = "needs a GPU"]
    fn vaapi_encodes_what_software_decodes() {
        let size = Size::new(1280, 720).unwrap();
        let mut encoder = VaApiH264Encoder::open(&config(size)).unwrap();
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
                    assert!(got.abs_diff(*wanted) <= 8, "frame {frame}: luma {got} for {wanted}");
                }
            }
        }
    }

    #[test]
    #[ignore = "needs a GPU"]
    fn a_forced_keyframe_is_a_keyframe() {
        let size = Size::new(1280, 720).unwrap();
        let mut encoder = VaApiH264Encoder::open(&config(size)).unwrap();
        encoder.encode(&gradient(size, 0), Keyframe::AsNeeded).unwrap().unwrap();

        let forced = encoder.encode(&gradient(size, 1), Keyframe::Forced).unwrap().unwrap();

        assert_eq!(forced.kind, FrameKind::Key);
    }

    #[test]
    #[ignore = "needs a GPU"]
    fn vaapi_decodes_what_software_encoded() {
        let size = Size::new(1280, 720).unwrap();
        let mut decoder = VaApiH264Decoder::open().unwrap();

        for (frame, encoded) in (0..).zip(software_stream(size, 3)) {
            let picture = on_the_gpu(&mut decoder, &encoded);

            assert_eq!(picture.size(), size);
            assert_close(
                &picture.download().unwrap(),
                &gradient(size, frame).in_memory().unwrap(),
            );
        }
    }

    #[test]
    #[ignore = "needs a GPU"]
    fn a_stream_that_changes_size_is_followed() {
        let mut decoder = VaApiH264Decoder::open().unwrap();

        for size in [Size::new(1280, 720).unwrap(), Size::new(640, 360).unwrap()] {
            let stream = software_stream(size, 2);
            for encoded in &stream {
                assert_eq!(on_the_gpu(&mut decoder, encoded).size(), size);
            }
        }
    }

    #[test]
    #[ignore = "needs a GPU"]
    fn a_gpu_picture_outlives_its_decoder() {
        let size = Size::new(1280, 720).unwrap();
        let mut decoder = VaApiH264Decoder::open().unwrap();
        let stream = software_stream(size, 1);
        let picture = on_the_gpu(&mut decoder, &stream[0]);

        drop(decoder);

        assert_close(&picture.download().unwrap(), &gradient(size, 0).in_memory().unwrap());
    }

    #[test]
    fn a_render_node_that_is_not_there_opens_nothing() {
        let size = Size::new(1280, 720).unwrap();
        let missing = PathBuf::from("/dev/dri/no-such-render-node");

        let encoder = VaApiH264Encoder::open_on(&config(size), Some(missing.clone()));
        let decoder = VaApiH264Decoder::open_on(Some(missing));

        assert!(encoder.is_err());
        assert!(decoder.is_err());
    }
}
