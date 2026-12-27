//! Decoding received video into pictures that can be drawn.

use alloc::boxed::Box;
use alloc::vec::{IntoIter, Vec};

use crate::backend::{self, BackendName, DecodeFailure, DecoderBackend, DecoderOpener};
use crate::encoder::FrameKind;
use crate::error::{BackendFailure, DecoderError};
use crate::picture::{Codec, DecodedPicture, Timestamp};

/// What came of decoding one frame.
#[derive(Debug)]
pub enum Decoded {
    /// A picture to draw.
    Picture(DecodedPicture),
    /// Nothing yet: the decoder holds the frame.
    Pending,
    /// Nothing can be decoded until a keyframe arrives; the sender is to
    /// be asked for one.
    NeedsKeyframe,
}

/// A decoder of one codec's stream. It runs on the machine's hardware
/// where that opens, and moves to the next backend when the one it runs on
/// fails.
pub struct Decoder {
    /// The codec it decodes.
    codec: Codec,
    /// The backend it runs on.
    name: BackendName,
    /// The open decoder.
    current: Box<dyn DecoderBackend>,
    /// The backends not tried yet, best first.
    untried: IntoIter<DecoderOpener>,
    /// Whether the frames so far lead back to a keyframe the open decoder
    /// was given.
    chain: Chain,
}

/// Whether a decoder can decode a frame that builds on the ones before.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Chain {
    /// It was given a keyframe and every frame since.
    Whole,
    /// It needs a keyframe first.
    Broken,
}

impl Decoder {
    /// Opens a decoder of `codec` on the best backend this machine has.
    ///
    /// # Errors
    /// [`DecoderError::NoDecoder`] when no backend opens one.
    pub fn open(codec: Codec) -> Result<Self, DecoderError> {
        Self::open_among(codec, backend::decoders(codec))
    }

    /// Opens a decoder of `codec` on the first of `openers` that opens
    /// one.
    pub(crate) fn open_among(codec: Codec, openers: Vec<DecoderOpener>) -> Result<Self, DecoderError> {
        let mut untried = openers.into_iter();
        let mut tried = Vec::new();
        match open_next(&mut untried, codec, &mut tried) {
            Some((name, current)) => Ok(Self {
                codec,
                name,
                current,
                untried,
                chain: Chain::Broken,
            }),
            None => Err(DecoderError::NoDecoder { codec, tried }),
        }
    }

    /// The backend it runs on.
    #[must_use]
    pub const fn backend(&self) -> BackendName {
        self.name
    }

    /// Decodes one frame of the stream, a keyframe or not as `kind` says,
    /// shown at `at`. When the backend fails, the next one is opened and
    /// a keyframe is needed.
    ///
    /// # Errors
    /// [`DecoderError::Malformed`] for bytes that are no frame of the
    /// codec, and [`DecoderError::Failed`] when the backend fails and no
    /// other opens.
    pub fn decode(&mut self, frame: &[u8], kind: FrameKind, at: Timestamp) -> Result<Decoded, DecoderError> {
        if self.chain == Chain::Broken && kind == FrameKind::Delta {
            return Ok(Decoded::NeedsKeyframe);
        }
        match self.current.decode(frame, at) {
            Ok(picture) => {
                self.chain = Chain::Whole;
                Ok(picture.map_or(Decoded::Pending, Decoded::Picture))
            }
            Err(DecodeFailure::Malformed) => {
                self.chain = Chain::Broken;
                Err(DecoderError::Malformed { codec: self.codec })
            }
            Err(DecodeFailure::Backend(error)) => {
                self.chain = Chain::Broken;
                let failure = BackendFailure {
                    backend: self.name,
                    error,
                };
                tracing::warn!(codec = %self.codec, %failure, "the video decoder failed");
                let mut skipped = Vec::new();
                let Some((name, next)) = open_next(&mut self.untried, self.codec, &mut skipped) else {
                    return Err(DecoderError::Failed(failure));
                };
                self.name = name;
                self.current = next;
                Ok(Decoded::NeedsKeyframe)
            }
        }
    }
}

/// Opens a decoder of `codec` on the first of `untried` that opens one,
/// adding each that doesn't to `tried`.
fn open_next(
    untried: &mut IntoIter<DecoderOpener>,
    codec: Codec,
    tried: &mut Vec<BackendFailure>,
) -> Option<(BackendName, Box<dyn DecoderBackend>)> {
    for opener in untried {
        match opener.open(codec) {
            Ok(decoder) => {
                tracing::info!(%codec, backend = %opener.name(), "video is decoded");
                return Some((opener.name(), decoder));
            }
            Err(error) => {
                let failure = BackendFailure {
                    backend: opener.name(),
                    error,
                };
                tracing::warn!(%codec, %failure, "a video decoder did not open");
                tried.push(failure);
            }
        }
    }
    None
}

#[cfg(test)]
mod unit_tests {
    use alloc::rc::Rc;
    use alloc::vec;
    use core::cell::Cell;
    use std::io;

    use super::*;
    use crate::backend::{DecodeFailure, DecoderBackend, DecoderOpener};
    use crate::error::BackendError;
    use crate::picture::unit_tests::grey_i420;

    /// How a fake decoder answers every frame.
    #[derive(Clone, Copy)]
    enum Answer {
        Picture,
        Stops,
        Malformed,
    }

    struct FakeDecoder {
        answer: Answer,
        count: Rc<Cell<u32>>,
    }

    impl DecoderBackend for FakeDecoder {
        fn decode(&mut self, _: &[u8], _: Timestamp) -> Result<Option<DecodedPicture>, DecodeFailure> {
            self.count.set(self.count.get().saturating_add(1));
            match self.answer {
                Answer::Picture => Ok(Some(DecodedPicture::I420(grey_i420()))),
                Answer::Stops => Err(DecodeFailure::Backend(BackendError::Io(io::Error::other(
                    "the decoder stopped",
                )))),
                Answer::Malformed => Err(DecodeFailure::Malformed),
            }
        }
    }

    fn unopenable(name: BackendName) -> DecoderOpener {
        DecoderOpener::new(name, |_| Err(BackendError::Io(io::Error::other("no such device"))))
    }

    fn opening(name: BackendName, answer: Answer, count: &Rc<Cell<u32>>) -> DecoderOpener {
        let count = Rc::clone(count);
        DecoderOpener::new(name, move |_| {
            Ok(Box::new(FakeDecoder {
                answer,
                count: Rc::clone(&count),
            }))
        })
    }

    const AT: Timestamp = Timestamp::from_micros(0);

    #[test]
    fn the_first_backend_that_opens_is_used() {
        let count = Rc::default();
        let decoder = Decoder::open_among(
            Codec::H264,
            vec![
                unopenable(BackendName::VaApi),
                opening(BackendName::Nvidia, Answer::Picture, &count),
                opening(BackendName::Software, Answer::Picture, &count),
            ],
        )
        .unwrap();

        assert_eq!(decoder.backend(), BackendName::Nvidia);
    }

    #[test]
    fn no_backend_opening_names_the_codec_and_each_failure() {
        let error = Decoder::open_among(
            Codec::Av1,
            vec![unopenable(BackendName::Nvidia), unopenable(BackendName::Software)],
        )
        .err()
        .unwrap();

        let DecoderError::NoDecoder { codec, tried } = error else {
            panic!("expected NoDecoder, got {error:?}");
        };
        assert_eq!(codec, Codec::Av1);
        let names: Vec<_> = tried.iter().map(|failure| failure.backend).collect();
        assert_eq!(names, [BackendName::Nvidia, BackendName::Software]);
    }

    #[test]
    fn a_new_decoder_asks_for_a_keyframe_until_it_has_one() {
        let count = Rc::default();
        let mut decoder = Decoder::open_among(
            Codec::H264,
            vec![opening(BackendName::Software, Answer::Picture, &count)],
        )
        .unwrap();

        let before = decoder.decode(&[1], FrameKind::Delta, AT).unwrap();
        let key = decoder.decode(&[1], FrameKind::Key, AT).unwrap();
        let after = decoder.decode(&[1], FrameKind::Delta, AT).unwrap();

        assert!(matches!(before, Decoded::NeedsKeyframe));
        assert!(matches!(key, Decoded::Picture(_)));
        assert!(matches!(after, Decoded::Picture(_)));
        assert_eq!(count.get(), 2, "the frame before the keyframe is not decoded");
    }

    #[test]
    fn a_decoder_that_fails_is_replaced_and_asks_for_a_keyframe() {
        let count = Rc::default();
        let mut decoder = Decoder::open_among(
            Codec::H264,
            vec![
                opening(BackendName::VaApi, Answer::Stops, &count),
                opening(BackendName::Software, Answer::Picture, &count),
            ],
        )
        .unwrap();

        let failed = decoder.decode(&[1], FrameKind::Key, AT).unwrap();
        let delta = decoder.decode(&[1], FrameKind::Delta, AT).unwrap();
        let key = decoder.decode(&[1], FrameKind::Key, AT).unwrap();

        assert!(matches!(failed, Decoded::NeedsKeyframe));
        assert_eq!(decoder.backend(), BackendName::Software);
        assert!(matches!(delta, Decoded::NeedsKeyframe));
        assert!(matches!(key, Decoded::Picture(_)));
    }

    #[test]
    fn the_last_decoder_failing_is_reported() {
        let count = Rc::default();
        let mut decoder =
            Decoder::open_among(Codec::Vp9, vec![opening(BackendName::Software, Answer::Stops, &count)]).unwrap();

        let error = decoder.decode(&[1], FrameKind::Key, AT).err().unwrap();

        assert!(
            matches!(&error, DecoderError::Failed(failure) if failure.backend == BackendName::Software),
            "{error:?}"
        );
    }

    #[test]
    fn garbage_is_malformed_and_the_backend_is_kept() {
        let count = Rc::default();
        let mut decoder = Decoder::open_among(
            Codec::Vp8,
            vec![
                opening(BackendName::VaApi, Answer::Malformed, &count),
                opening(BackendName::Software, Answer::Picture, &count),
            ],
        )
        .unwrap();

        let error = decoder.decode(&[0xFF], FrameKind::Key, AT).err().unwrap();
        let next = decoder.decode(&[1], FrameKind::Delta, AT).unwrap();

        assert!(
            matches!(error, DecoderError::Malformed { codec: Codec::Vp8 }),
            "{error:?}"
        );
        assert_eq!(decoder.backend(), BackendName::VaApi);
        assert!(matches!(next, Decoded::NeedsKeyframe), "the chain of frames is broken");
    }
}
