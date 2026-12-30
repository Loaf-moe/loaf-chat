//! H.264 through VA-API: encode from pictures in memory or RGB pictures on
//! the GPU, decode into pictures that stay on the GPU.

use alloc::boxed::Box;
use alloc::vec::Vec;
use core::num::NonZeroU32;
use std::path::{Path, PathBuf};

use kodecs_vaapi::Codec as VaApiCodec;
use kodecs_vaapi::decode::{self, DecodeErrorKind};
use kodecs_vaapi::encode::{self, H264Profile};
use kodecs_vaapi::{Display, vpp};

use crate::backend::{BackendName, DecodeFailure, DecoderBackend, EncoderBackend, EncoderOpener};
use crate::encoder::{EncodedFrame, EncoderConfig, FrameKind, Keyframe};
use crate::error::BackendError;
use crate::linux::gpu_picture::GpuNv12Picture;
use crate::linux::packed::packed_of;
use crate::picture::{Bitrate, CapturedPicture, DecodedPicture, Timestamp};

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

    /// Opens encoders as backends on the render node at `device` only.
    pub(crate) fn opener_on(device: PathBuf) -> EncoderOpener {
        EncoderOpener::new(BackendName::VaApi, move |config| {
            Ok(Box::new(Self::open_on(config, Some(device.clone()))?))
        })
    }
}

impl EncoderBackend for VaApiH264Encoder {
    fn encode(&mut self, picture: &CapturedPicture, keyframe: Keyframe) -> Result<Option<EncodedFrame>, BackendError> {
        let forced = keyframe == Keyframe::Forced;
        if let CapturedPicture::GpuRgb(on_the_gpu) = picture {
            self.encoder.submit_dmabuf(on_the_gpu.dma_buf(), forced)?;
        } else {
            let in_memory = picture.in_memory()?;
            let rows = packed_of(&in_memory, &mut self.packed);
            self.encoder.submit_nv12(rows, forced)?;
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

/// Why a GPU doesn't encode H.264 from a picture in its buffer.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("no VA-API H.264 encoder with video processing on {device}")]
pub struct NoGpuRgbEncoder {
    /// The GPU's render node, such as `/dev/dri/renderD128`.
    pub device: String,
}

/// Whether the GPU at the render node `device` encodes H.264 from an RGB
/// picture in its buffer: its VA-API driver has an H.264 encoder and a
/// video processor.
///
/// # Errors
///
/// [`NoGpuRgbEncoder`] naming `device` when it doesn't.
pub fn gpu_rgb_encoding(device: &Path) -> Result<(), NoGpuRgbEncoder> {
    let encodes = Display::open_drm_display(device)
        .is_ok_and(|display| encode::probe(&display, VaApiCodec::H264).is_ok() && vpp::probe(&display).is_ok());
    if encodes {
        Ok(())
    } else {
        Err(NoGpuRgbEncoder {
            device: device.display().to_string(),
        })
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
    use std::path::{Path, PathBuf};

    use super::*;
    use crate::encoder::Encoder;
    use crate::encoder::{EncodedFrame, FrameKind, Keyframe};
    use crate::error::EncoderError;
    use crate::picture::{DecodedPicture, Size, Timestamp};
    use crate::samples::{
        assert_close, assert_ramp, config, first_render_node, gradient, grey_ramp_on_the_gpu, software_stream,
    };
    use crate::software::h264::SoftwareDecoder;

    /// The picture the decoder gives for `frame`, which stays on the GPU.
    fn on_the_gpu(decoder: &mut VaApiH264Decoder, frame: &EncodedFrame) -> GpuNv12Picture {
        match decoder.decode(&frame.data, Timestamp::from_micros(0)).unwrap() {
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

    /// The software decoder's luma of `frame`, row by row.
    fn decoded_luma(frame: &EncodedFrame) -> (Size, Vec<Vec<u8>>) {
        let mut decoder = SoftwareDecoder::open();
        let Some(DecodedPicture::I420(picture)) = decoder.decode(&frame.data, Timestamp::from_micros(0)).unwrap()
        else {
            panic!("the frame gave no picture");
        };
        let stride = usize::try_from(picture.luma().stride()).unwrap();
        let width = usize::try_from(picture.size().width()).unwrap();
        let rows = picture
            .luma()
            .bytes()
            .chunks(stride)
            .take(usize::try_from(picture.size().height()).unwrap())
            .map(|row| row[..width].to_vec())
            .collect();
        (picture.size(), rows)
    }

    #[test]
    #[ignore = "needs a GPU"]
    fn vaapi_has_a_gpu_that_encodes_an_rgb_picture() {
        assert_eq!(gpu_rgb_encoding(&first_render_node()), Ok(()));
    }

    #[test]
    fn a_render_node_that_is_not_there_encodes_no_rgb_picture() {
        let missing = Path::new("/dev/dri/no-such-render-node");

        assert_eq!(
            gpu_rgb_encoding(missing),
            Err(NoGpuRgbEncoder {
                device: "/dev/dri/no-such-render-node".to_owned()
            })
        );
    }

    #[test]
    #[ignore = "needs a GPU"]
    fn an_encoder_opened_on_a_gpu_encodes_its_rgb_picture() {
        let size = Size::new(1280, 720).unwrap();
        let mut encoder = Encoder::open_on_gpu(config(size), &first_render_node()).unwrap();

        let frame = encoder
            .encode(&CapturedPicture::GpuRgb(grey_ramp_on_the_gpu(size)), Keyframe::Forced)
            .unwrap()
            .unwrap();

        assert_eq!(frame.kind, FrameKind::Key);
        assert_ramp(&decoded_luma(&frame).1);
    }

    #[test]
    fn an_encoder_on_a_gpu_that_is_not_there_doesnt_open() {
        let size = Size::new(1280, 720).unwrap();

        let opened = Encoder::open_on_gpu(config(size), Path::new("/dev/dri/no-such-render-node"));

        let Err(EncoderError::NoEncoder { tried }) = opened else {
            panic!("an encoder opened on a GPU that is not there");
        };
        let backends: Vec<_> = tried.iter().map(|failure| failure.backend).collect();
        assert_eq!(backends, [BackendName::VaApi]);
    }

    #[test]
    #[ignore = "needs a GPU"]
    fn vaapi_encodes_an_rgb_picture_on_the_gpu() {
        let size = Size::new(1280, 720).unwrap();
        let mut encoder = VaApiH264Encoder::open(&config(size)).unwrap();

        let frame = encoder
            .encode(&CapturedPicture::GpuRgb(grey_ramp_on_the_gpu(size)), Keyframe::AsNeeded)
            .unwrap()
            .unwrap();

        let (decoded, rows) = decoded_luma(&frame);
        assert_eq!(decoded, size);
        assert_ramp(&rows);
    }

    #[test]
    #[ignore = "needs a GPU"]
    fn an_rgb_picture_is_scaled_to_the_encoders_size() {
        let target = Size::new(1280, 720).unwrap();
        let mut encoder = VaApiH264Encoder::open(&config(target)).unwrap();
        let source = grey_ramp_on_the_gpu(Size::new(1920, 1080).unwrap());

        let frame = encoder
            .encode(&CapturedPicture::GpuRgb(source), Keyframe::AsNeeded)
            .unwrap()
            .unwrap();

        let (decoded, rows) = decoded_luma(&frame);
        assert_eq!(decoded, target);
        assert_ramp(&rows);
    }

    #[test]
    #[ignore = "needs a GPU"]
    fn a_forced_keyframe_of_an_rgb_picture_is_a_keyframe() {
        let size = Size::new(1280, 720).unwrap();
        let mut encoder = VaApiH264Encoder::open(&config(size)).unwrap();
        let source = CapturedPicture::GpuRgb(grey_ramp_on_the_gpu(size));
        encoder.encode(&source, Keyframe::AsNeeded).unwrap().unwrap();

        let forced = encoder.encode(&source, Keyframe::Forced).unwrap().unwrap();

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
