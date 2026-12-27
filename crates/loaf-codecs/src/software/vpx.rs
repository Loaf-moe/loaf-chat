//! VP8 and VP9 on the processor, through libvpx.

use alloc::boxed::Box;
use alloc::sync::Arc;
use alloc::vec::Vec;

use vpx_rs::dec::{CodecId, DecodedImageData, DecoderConfig};
use vpx_rs::image::UVImagePlanes;

use crate::backend::{DecodeFailure, DecoderBackend};
use crate::error::BackendError;
use crate::picture::{Codec, DecodedPicture, I420Picture, Plane, Size, Timestamp};
use crate::software::frame_threads;

/// A VP8 or VP9 decoder on the processor.
pub(crate) struct VpxDecoder {
    /// libvpx's decoder.
    decoder: vpx_rs::Decoder,
}

impl VpxDecoder {
    /// Opens a decoder of `codec`, which is VP8 or VP9.
    pub(crate) fn open(codec: Codec) -> Result<Self, BackendError> {
        let id = match codec {
            Codec::Vp8 => CodecId::VP8,
            Codec::Vp9 => CodecId::VP9,
            Codec::H264 | Codec::Av1 => return Err(BackendError::NotOffered { codec }),
        };
        // The size is a hint; the decoder follows the stream's own.
        let mut config = DecoderConfig::new(id, 0, 0);
        config.threads = frame_threads();
        Ok(Self {
            decoder: vpx_rs::Decoder::new(config)?,
        })
    }

    /// Opens a decoder of `codec` as a backend.
    pub(crate) fn open_backend(codec: Codec) -> Result<Box<dyn DecoderBackend>, BackendError> {
        Ok(Box::new(Self::open(codec)?))
    }
}

impl DecoderBackend for VpxDecoder {
    fn decode(&mut self, access_unit: &[u8], _at: Timestamp) -> Result<Option<DecodedPicture>, DecodeFailure> {
        let images = self.decoder.decode(access_unit).map_err(|error| {
            // libvpx reports damaged bytes and bytes of another codec the
            // same way; the decoder takes the next keyframe either way.
            tracing::debug!(%error, "libvpx took no frame from the bytes");
            DecodeFailure::Malformed
        })?;
        let Some(image) = images.last() else {
            return Ok(None);
        };
        let DecodedImageData::Data8b(data) = image.data() else {
            return Err(DecodeFailure::Backend(BackendError::NotEightBit420));
        };
        let planes = data.planes();
        let (luma, luma_stride) = (planes.y, planes.y_stride());
        let UVImagePlanes::Separate(chroma) = planes.uv else {
            return Err(DecodeFailure::Backend(BackendError::NotEightBit420));
        };
        let picture = Size::new(image.width(), image.height()).and_then(|size| {
            I420Picture::new(
                size,
                copy_of(luma, luma_stride)?,
                copy_of(chroma.u, chroma.u_stride())?,
                copy_of(chroma.v, chroma.v_stride())?,
            )
        });
        // A picture of a shape I420 can't hold is 4:2:2 or 4:4:4.
        picture
            .map(|picture| Some(DecodedPicture::I420(picture)))
            .ok_or(DecodeFailure::Backend(BackendError::NotEightBit420))
    }
}

/// A copy of the rows in `bytes`, which libvpx lends until the next frame.
fn copy_of(bytes: &[u8], stride: usize) -> Option<Plane> {
    let copy: Vec<u8> = bytes.to_vec();
    Some(Plane::new(Arc::from(copy), u32::try_from(stride).ok()?))
}

#[cfg(test)]
mod unit_tests {
    use super::*;
    use crate::backend::DecodeFailure;
    use crate::picture::{DecodedPicture, Size, Timestamp};
    use crate::samples;

    #[test]
    fn a_vp8_stream_decodes_to_its_frames() {
        let mut decoder = VpxDecoder::open(Codec::Vp8).unwrap();

        let pictures: Vec<_> = samples::frames(samples::VP8)
            .into_iter()
            .filter_map(|frame| decoder.decode(frame, Timestamp::from_micros(0)).unwrap())
            .collect();

        assert_eq!(pictures.len(), samples::FRAMES);
        let Some(DecodedPicture::I420(first)) = pictures.first() else {
            panic!("expected I420 pictures, got {:?}", pictures.first());
        };
        assert_eq!(first.size(), Size::new(128, 72).unwrap());
        let mean = samples::mean_luma(first);
        assert!((mean - 97.30_f64).abs() < 0.5_f64, "mean luma {mean}");
    }

    #[test]
    fn vp8_garbage_is_malformed() {
        let mut decoder = VpxDecoder::open(Codec::Vp8).unwrap();

        let outcome = decoder.decode(&[0xA5; 64], Timestamp::from_micros(0));

        assert!(matches!(outcome, Err(DecodeFailure::Malformed)), "{outcome:?}");
    }

    #[test]
    fn a_vp9_stream_decodes_to_its_frames() {
        let mut decoder = VpxDecoder::open(Codec::Vp9).unwrap();

        let pictures: Vec<_> = samples::frames(samples::VP9)
            .into_iter()
            .filter_map(|frame| decoder.decode(frame, Timestamp::from_micros(0)).unwrap())
            .collect();

        assert_eq!(pictures.len(), samples::FRAMES);
        let Some(DecodedPicture::I420(first)) = pictures.first() else {
            panic!("expected I420 pictures, got {:?}", pictures.first());
        };
        assert_eq!(first.size(), Size::new(128, 72).unwrap());
        let mean = samples::mean_luma(first);
        assert!((mean - 97.30_f64).abs() < 0.5_f64, "mean luma {mean}");
    }

    #[test]
    fn vp9_garbage_is_malformed() {
        let mut decoder = VpxDecoder::open(Codec::Vp9).unwrap();

        let outcome = decoder.decode(&[0xA5; 64], Timestamp::from_micros(0));

        assert!(matches!(outcome, Err(DecodeFailure::Malformed)), "{outcome:?}");
    }

    #[test]
    fn a_codec_libvpx_has_no_decoder_for_is_refused() {
        assert!(VpxDecoder::open(Codec::Av1).is_err());
    }
}
