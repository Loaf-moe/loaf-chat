//! AV1 on the processor, through dav1d.

use alloc::boxed::Box;
use alloc::vec::Vec;

use dav1d::{PixelLayout, PlanarImageComponent, Settings};

use crate::backend::{DecodeFailure, DecoderBackend};
use crate::colour::StreamColour;
use crate::error::BackendError;
use crate::picture::{DecodedPicture, I420Picture, Plane, Size, Timestamp};
use crate::software::frame_threads;

/// An AV1 decoder on the processor.
pub(crate) struct Av1Decoder {
    /// dav1d's decoder.
    decoder: dav1d::Decoder,
}

impl Av1Decoder {
    /// Opens a decoder that gives each picture as soon as it is decoded.
    pub(crate) fn open() -> Result<Self, BackendError> {
        let mut settings = Settings::new();
        settings.set_n_threads(frame_threads());
        // No frame is held back to decode several at once.
        settings.set_max_frame_delay(1);
        // Of a frame's spatial layers only the highest is given: the one
        // that is drawn.
        settings.set_all_layers(false);
        Ok(Self {
            decoder: dav1d::Decoder::with_settings(&settings)?,
        })
    }

    /// Opens a decoder as a backend.
    pub(crate) fn open_backend() -> Result<Box<dyn DecoderBackend>, BackendError> {
        Ok(Box::new(Self::open()?))
    }

    /// Why nothing came of a frame, from dav1d's `error`. The frames it
    /// still holds are dropped: they led up to the one that failed.
    fn failure_of(&mut self, error: dav1d::Error) -> DecodeFailure {
        self.decoder.flush();
        // Memory, or a kind of AV1 dav1d doesn't decode: not the stream's
        // damage, and not mended by a keyframe.
        if matches!(
            error,
            dav1d::Error::NotEnoughMemory | dav1d::Error::UnsupportedBitstream
        ) {
            DecodeFailure::Backend(error.into())
        } else {
            DecodeFailure::Malformed
        }
    }
}

impl DecoderBackend for Av1Decoder {
    fn decode(
        &mut self,
        access_unit: &[u8],
        at: Timestamp,
        colour: StreamColour,
    ) -> Result<Option<DecodedPicture>, DecodeFailure> {
        // dav1d keeps the bytes until it has decoded them.
        let frame: Vec<u8> = access_unit.to_vec();
        // dav1d takes a frame in parts when it holds more pictures than
        // it has room for: `Again` says a part is still to be taken.
        let mut is_all_taken = match self.decoder.send_data(frame, None, Some(at.micros()), None) {
            Ok(()) => true,
            Err(dav1d::Error::Again) => false,
            Err(error) => return Err(self.failure_of(error)),
        };
        // The last picture of the frame is the one shown.
        let mut latest = None;
        loop {
            match self.decoder.get_picture() {
                Ok(picture) => latest = Some(picture),
                Err(dav1d::Error::Again) if is_all_taken => break,
                Err(dav1d::Error::Again) => match self.decoder.send_pending_data() {
                    Ok(()) => is_all_taken = true,
                    // No picture came out and no more went in.
                    Err(error) => return Err(self.failure_of(error)),
                },
                Err(error) => return Err(self.failure_of(error)),
            }
        }
        let Some(picture) = latest else {
            return Ok(None);
        };
        if picture.pixel_layout() != PixelLayout::I420 || picture.bit_depth() != 8 {
            return Err(DecodeFailure::Backend(BackendError::NotEightBit420));
        }
        // Each plane is read in dav1d's own picture, which it keeps.
        let plane = |component| Plane::lent_by(picture.plane(component), picture.stride(component));
        Size::new(picture.width(), picture.height())
            .and_then(|size| {
                I420Picture::new(
                    size,
                    colour.of_pictures(size),
                    plane(PlanarImageComponent::Y),
                    plane(PlanarImageComponent::U),
                    plane(PlanarImageComponent::V),
                )
            })
            .map(|picture| Some(DecodedPicture::I420(picture)))
            .ok_or(DecodeFailure::Malformed)
    }
}

#[cfg(test)]
mod unit_tests {
    use super::*;
    use crate::backend::DecodeFailure;
    use crate::picture::{DecodedPicture, Size, Timestamp};
    use crate::samples;

    #[test]
    fn a_av1_stream_decodes_to_its_frames() {
        let mut decoder = Av1Decoder::open().unwrap();

        let pictures: Vec<_> = samples::frames(samples::AV1)
            .into_iter()
            .filter_map(|frame| {
                decoder
                    .decode(frame, Timestamp::from_micros(0), StreamColour::UNSTATED)
                    .unwrap()
            })
            .collect();

        assert_eq!(pictures.len(), samples::FRAMES);
        let Some(DecodedPicture::I420(first)) = pictures.first() else {
            panic!("expected I420 pictures, got {:?}", pictures.first());
        };
        assert_eq!(first.size(), Size::new(128, 72).unwrap());
        let mean = samples::mean_luma(first);
        assert!((mean - 97.27_f64).abs() < 0.5_f64, "mean luma {mean}");
    }

    #[test]
    fn a_frame_that_holds_two_pictures_gives_the_last() {
        // As a sender with layers puts several pictures in one frame.
        let frames = samples::frames(samples::AV1);
        let mut alone = Av1Decoder::open().unwrap();
        let wanted: Vec<_> = frames[..2]
            .iter()
            .filter_map(|frame| {
                alone
                    .decode(frame, Timestamp::from_micros(0), StreamColour::UNSTATED)
                    .unwrap()
            })
            .collect();
        let Some(DecodedPicture::I420(second)) = wanted.get(1) else {
            panic!("expected two I420 pictures, got {wanted:?}");
        };
        let mut decoder = Av1Decoder::open().unwrap();

        let both = decoder.decode(&frames[..2].concat(), Timestamp::from_micros(0), StreamColour::UNSTATED);

        let Ok(Some(DecodedPicture::I420(picture))) = both else {
            panic!("expected an I420 picture, got {both:?}");
        };
        assert!(
            picture.luma().bytes() == second.luma().bytes(),
            "the picture isn't the second one"
        );
        // The decoder is left ready for the frames that follow.
        assert!(
            decoder
                .decode(frames[2], Timestamp::from_micros(0), StreamColour::UNSTATED)
                .unwrap()
                .is_some()
        );
    }

    #[test]
    fn av1_garbage_is_malformed() {
        let mut decoder = Av1Decoder::open().unwrap();

        let outcome = decoder.decode(&[0xA5; 64], Timestamp::from_micros(0), StreamColour::UNSTATED);

        assert!(matches!(outcome, Err(DecodeFailure::Malformed)), "{outcome:?}");
    }
}
