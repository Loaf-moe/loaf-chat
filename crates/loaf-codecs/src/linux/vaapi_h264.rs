//! H.264 through VA-API: encode from pictures in memory, decode into
//! pictures that stay on the GPU.

use alloc::boxed::Box;
use alloc::vec::Vec;
use core::num::NonZeroU32;
use std::path::PathBuf;

use kodecs_vaapi::Codec as VaApiCodec;
use kodecs_vaapi::decode::{self, DecodeErrorKind};
use kodecs_vaapi::encode::{self, H264Profile};

use crate::backend::{DecodeFailure, DecoderBackend, EncoderBackend};
use crate::encoder::{EncodedFrame, EncoderConfig, FrameKind, Keyframe};
use crate::error::BackendError;
use crate::linux::gpu_picture::GpuNv12Picture;
use crate::picture::{Bitrate, CapturedPicture, DecodedPicture, Nv12Picture, Plane, Timestamp};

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
        settings.device = device;
        Ok(Self {
            encoder: encode::Encoder::new(settings)?,
            packed: Vec::new(),
        })
    }

    /// Opens an encoder as a backend.
    pub(crate) fn open_backend(config: &EncoderConfig) -> Result<Box<dyn EncoderBackend>, BackendError> {
        Ok(Box::new(Self::open(config)?))
    }
}

impl EncoderBackend for VaApiH264Encoder {
    fn encode(&mut self, picture: &CapturedPicture, keyframe: Keyframe) -> Result<Option<EncodedFrame>, BackendError> {
        pack(&*picture.in_memory()?, &mut self.packed);
        self.encoder.submit_nv12(&self.packed, keyframe == Keyframe::Forced)?;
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

/// Writes `picture` into `packed` as the encoder takes it: every luma row
/// and then every chroma row, each exactly as wide as the picture.
fn pack(picture: &Nv12Picture, packed: &mut Vec<u8>) {
    let size = picture.size();
    packed.clear();
    pack_rows(picture.luma(), size.width(), size.height(), packed);
    pack_rows(
        picture.chroma(),
        size.width().next_multiple_of(2),
        size.height().div_ceil(2),
        packed,
    );
}

/// Appends the first `row_bytes` bytes of each of `plane`'s first `rows` rows.
fn pack_rows(plane: &Plane, row_bytes: u32, rows: u32, packed: &mut Vec<u8>) {
    let width = usize::try_from(row_bytes).unwrap_or(usize::MAX);
    let stride = usize::try_from(plane.stride()).unwrap_or(usize::MAX).max(1);
    for row in plane
        .bytes()
        .chunks(stride)
        .take(usize::try_from(rows).unwrap_or(usize::MAX))
    {
        packed.extend_from_slice(row.get(..width).unwrap_or(row));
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
    fn decode(&mut self, access_unit: &[u8], at: Timestamp) -> Result<Option<DecodedPicture>, DecodeFailure> {
        let shown_at = u64::try_from(at.micros()).unwrap_or(0);
        self.decoder.submit(access_unit, shown_at).map_err(failure_of)?;
        let mut latest = None;
        while let Some(frame) = self.decoder.receive_exported().map_err(failure_of)? {
            latest = Some(GpuNv12Picture::from_exported(frame).map_err(DecodeFailure::Backend)?);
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
    use alloc::vec::Vec;
    use std::path::PathBuf;

    use super::*;
    use crate::encoder::{EncodedFrame, EncoderConfig, FrameKind, Keyframe};
    use crate::picture::{Bitrate, DecodedPicture, FrameRate, Nv12Picture, Size, Timestamp};
    use crate::samples::gradient;
    use crate::software::h264::{SoftwareDecoder, SoftwareEncoder};

    fn config(size: Size) -> EncoderConfig {
        EncoderConfig::new(size, FrameRate::new(30).unwrap(), Bitrate::new(4_000_000).unwrap())
    }

    /// The first `frames` pictures of the moving gradient, encoded on the processor.
    fn software_stream(size: Size, frames: u32) -> Vec<EncodedFrame> {
        let mut encoder = SoftwareEncoder::open(&config(size)).unwrap();
        (0..frames)
            .map(|frame| {
                encoder
                    .encode(&gradient(size, frame), Keyframe::AsNeeded)
                    .unwrap()
                    .unwrap()
            })
            .collect()
    }

    /// The picture the decoder gives for `frame`, which stays on the GPU.
    fn on_the_gpu(decoder: &mut VaApiH264Decoder, frame: &EncodedFrame) -> GpuNv12Picture {
        match decoder.decode(&frame.data, Timestamp::from_micros(0)).unwrap() {
            Some(DecodedPicture::Gpu(picture)) => picture,
            other => panic!("expected a picture on the GPU, got {other:?}"),
        }
    }

    /// Whether each luma sample of `got` is within 8 of `wanted`'s.
    fn assert_close(got: &Nv12Picture, wanted: &Nv12Picture) {
        assert_eq!(got.size(), wanted.size());
        let width = usize::try_from(got.size().width()).unwrap();
        let rows = |picture: &Nv12Picture| -> Vec<Vec<u8>> {
            picture
                .luma()
                .bytes()
                .chunks(usize::try_from(picture.luma().stride()).unwrap())
                .map(|row| row[..width].to_vec())
                .collect()
        };
        for (row, sent) in rows(got).iter().zip(rows(wanted)) {
            for (sample, source) in row.iter().zip(sent) {
                assert!(sample.abs_diff(source) <= 8, "luma {sample} for {source}");
            }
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
            let Some(DecodedPicture::I420(picture)) = decoder.decode(&output.data, Timestamp::from_micros(0)).unwrap()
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
