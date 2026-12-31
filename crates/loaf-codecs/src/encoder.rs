//! Encoding a camera's pictures into H.264.

use alloc::boxed::Box;
use alloc::vec::{IntoIter, Vec};

use crate::backend::{self, BackendName, EncoderBackend, EncoderOpener};
use crate::colour::Colour;
use crate::error::{BackendFailure, EncoderError};
use crate::picture::{Bitrate, CapturedPicture, FrameRate, Size};

/// Whether a frame must be one a stream can start from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Keyframe {
    /// The frame is a keyframe.
    Forced,
    /// The encoder decides.
    AsNeeded,
}

/// Whether a stream can start from a frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameKind {
    /// A keyframe: it is decoded by itself.
    Key,
    /// It is decoded from the frames before it.
    Delta,
}

/// One encoded frame.
#[derive(Debug, Clone)]
pub struct EncodedFrame {
    /// The access unit: NAL units after 4-byte start codes (Annex B). A
    /// keyframe starts with its parameter sets.
    pub data: Vec<u8>,
    /// Whether a stream can start from it.
    pub kind: FrameKind,
}

/// What an encoder is opened for.
#[derive(Debug, Clone, Copy)]
pub struct EncoderConfig {
    /// The size of every picture it is given.
    size: Size,
    /// How the samples of every picture it is given stand for colours,
    /// which its stream states.
    colour: Colour,
    /// How many pictures a second it is given.
    frame_rate: FrameRate,
    /// What its frames aim at.
    bitrate: Bitrate,
}

impl EncoderConfig {
    /// Pictures of `size` whose samples stand for colours as `colour`
    /// says, `frame_rate` of them a second, aimed at `bitrate`.
    #[must_use]
    pub const fn new(size: Size, colour: Colour, frame_rate: FrameRate, bitrate: Bitrate) -> Self {
        Self {
            size,
            colour,
            frame_rate,
            bitrate,
        }
    }

    /// The size of every picture.
    #[must_use]
    pub const fn size(&self) -> Size {
        self.size
    }

    /// How every picture's samples stand for colours.
    #[must_use]
    pub const fn colour(&self) -> Colour {
        self.colour
    }

    /// Pictures a second.
    #[must_use]
    pub const fn frame_rate(&self) -> FrameRate {
        self.frame_rate
    }

    /// What the frames aim at.
    #[must_use]
    pub const fn bitrate(&self) -> Bitrate {
        self.bitrate
    }
}

/// An H.264 encoder: Constrained Baseline, each frame decodable as it
/// arrives. It runs on the machine's hardware where that opens, and moves
/// to the next backend when the one it runs on fails.
pub struct Encoder {
    /// What it was opened for, with the bitrate last set.
    config: EncoderConfig,
    /// The backend it runs on.
    name: BackendName,
    /// The open encoder.
    current: Box<dyn EncoderBackend>,
    /// The backends not tried yet, best first.
    untried: IntoIter<EncoderOpener>,
}

impl Encoder {
    /// Opens an encoder for `config` on the best backend this machine
    /// has.
    ///
    /// # Errors
    /// [`EncoderError::NoEncoder`] when no backend opens one.
    pub fn open(config: EncoderConfig) -> Result<Self, EncoderError> {
        Self::open_among(config, backend::encoders())
    }

    /// Opens an encoder for `config` on the first of `openers` that opens
    /// one.
    pub(crate) fn open_among(config: EncoderConfig, openers: Vec<EncoderOpener>) -> Result<Self, EncoderError> {
        let mut untried = openers.into_iter();
        let mut tried = Vec::new();
        match open_next(&mut untried, &config, &mut tried) {
            Some((name, current)) => Ok(Self {
                config,
                name,
                current,
                untried,
            }),
            None => Err(EncoderError::NoEncoder { tried }),
        }
    }

    /// The backend it runs on.
    #[must_use]
    pub const fn backend(&self) -> BackendName {
        self.name
    }

    /// Encodes `picture` into one frame, a keyframe when `wanted` forces
    /// one; `None` when the encoder dropped the picture to hold its
    /// bitrate. When the backend fails, the next one is opened and gives
    /// the frame, as a keyframe.
    ///
    /// # Errors
    /// [`EncoderError::OtherColour`] for a picture whose colour is not
    /// the one the encoder was opened for, which its stream states, and
    /// [`EncoderError::Failed`] when the backend fails and no other opens.
    pub fn encode(
        &mut self,
        picture: &CapturedPicture,
        wanted: Keyframe,
    ) -> Result<Option<EncodedFrame>, EncoderError> {
        let given = picture.colour();
        if given != self.config.colour {
            return Err(EncoderError::OtherColour {
                opened: self.config.colour,
                given,
            });
        }
        let mut keyframe = wanted;
        loop {
            let error = match self.current.encode(picture, keyframe) {
                Ok(frame) => return Ok(frame),
                Err(error) => error,
            };
            let failure = BackendFailure {
                backend: self.name,
                error,
            };
            tracing::warn!(%failure, "the video encoder failed");
            let mut skipped = Vec::new();
            let Some((name, next)) = open_next(&mut self.untried, &self.config, &mut skipped) else {
                return Err(EncoderError::Failed(failure));
            };
            self.name = name;
            self.current = next;
            // What was sent before can't be decoded from the new encoder's frames.
            keyframe = Keyframe::Forced;
        }
    }

    /// Aims the frames that follow at `bitrate`.
    pub fn set_bitrate(&mut self, bitrate: Bitrate) {
        self.config.bitrate = bitrate;
        if let Err(error) = self.current.set_bitrate(bitrate) {
            // The next frame says whether the encoder still works.
            tracing::warn!(backend = %self.name, %error, "the video encoder did not take a new bitrate");
        }
    }
}

/// Opens an encoder on the first of `untried` that opens one for
/// `config`, adding each that doesn't to `tried`.
fn open_next(
    untried: &mut IntoIter<EncoderOpener>,
    config: &EncoderConfig,
    tried: &mut Vec<BackendFailure>,
) -> Option<(BackendName, Box<dyn EncoderBackend>)> {
    for opener in untried {
        match opener.open(config) {
            Ok(encoder) => {
                tracing::info!(backend = %opener.name(), "video is encoded");
                return Some((opener.name(), encoder));
            }
            Err(error) => {
                let failure = BackendFailure {
                    backend: opener.name(),
                    error,
                };
                tracing::warn!(%failure, "a video encoder did not open");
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
    use core::cell::RefCell;
    use std::io;

    use super::*;
    use crate::backend::{EncoderBackend, EncoderOpener};
    use crate::colour::{Matrix, Range};
    use crate::error::BackendError;
    use crate::picture::unit_tests::{BT709, grey_nv12};
    use crate::picture::{Nv12Picture, Plane};

    /// What a fake encoder was asked, by every fake of one test.
    #[derive(Default)]
    struct Asked {
        keyframes: Vec<(BackendName, Keyframe)>,
        bitrates: Vec<(BackendName, Bitrate)>,
        opened_at: Vec<(BackendName, Bitrate)>,
    }

    struct FakeEncoder {
        name: BackendName,
        fails: bool,
        asked: Rc<RefCell<Asked>>,
    }

    impl EncoderBackend for FakeEncoder {
        fn encode(&mut self, _: &CapturedPicture, keyframe: Keyframe) -> Result<Option<EncodedFrame>, BackendError> {
            self.asked.borrow_mut().keyframes.push((self.name, keyframe));
            if self.fails {
                return Err(BackendError::Io(io::Error::other("the encoder stopped")));
            }
            Ok(Some(EncodedFrame {
                data: self.name.to_string().into_bytes(),
                kind: FrameKind::Delta,
            }))
        }

        fn set_bitrate(&mut self, bitrate: Bitrate) -> Result<(), BackendError> {
            self.asked.borrow_mut().bitrates.push((self.name, bitrate));
            Ok(())
        }
    }

    fn unopenable(name: BackendName) -> EncoderOpener {
        EncoderOpener::new(name, |_| Err(BackendError::Io(io::Error::other("no such device"))))
    }

    fn opening(name: BackendName, fails: bool, asked: &Rc<RefCell<Asked>>) -> EncoderOpener {
        let asked = Rc::clone(asked);
        EncoderOpener::new(name, move |config| {
            asked.borrow_mut().opened_at.push((name, config.bitrate()));
            Ok(Box::new(FakeEncoder {
                name,
                fails,
                asked: Rc::clone(&asked),
            }))
        })
    }

    fn config() -> EncoderConfig {
        EncoderConfig::new(
            Size::new(1280, 720).unwrap(),
            BT709,
            FrameRate::new(30).unwrap(),
            Bitrate::new(1_700_000).unwrap(),
        )
    }

    #[test]
    fn the_first_backend_that_opens_is_used() {
        let asked = Rc::default();
        let encoder = Encoder::open_among(
            config(),
            vec![
                unopenable(BackendName::VaApi),
                opening(BackendName::Nvidia, false, &asked),
                opening(BackendName::Software, false, &asked),
            ],
        )
        .unwrap();

        assert_eq!(encoder.backend(), BackendName::Nvidia);
    }

    #[test]
    fn no_backend_opening_names_each_failure() {
        let error = Encoder::open_among(
            config(),
            vec![unopenable(BackendName::VaApi), unopenable(BackendName::Software)],
        )
        .err()
        .unwrap();

        let EncoderError::NoEncoder { tried } = error else {
            panic!("expected NoEncoder, got {error:?}");
        };
        let names: Vec<_> = tried.iter().map(|failure| failure.backend).collect();
        assert_eq!(names, [BackendName::VaApi, BackendName::Software]);
    }

    #[test]
    fn an_encoder_that_fails_on_a_frame_is_replaced_and_sends_a_keyframe() {
        let asked = Rc::default();
        let mut encoder = Encoder::open_among(
            config(),
            vec![
                opening(BackendName::VaApi, true, &asked),
                opening(BackendName::Software, false, &asked),
            ],
        )
        .unwrap();

        let frame = encoder.encode(&grey_nv12(), Keyframe::AsNeeded).unwrap().unwrap();

        assert_eq!(frame.data, b"software");
        assert_eq!(encoder.backend(), BackendName::Software);
        assert_eq!(
            asked.borrow().keyframes,
            [
                (BackendName::VaApi, Keyframe::AsNeeded),
                (BackendName::Software, Keyframe::Forced)
            ]
        );
    }

    #[test]
    fn the_last_encoder_failing_is_reported() {
        let asked = Rc::default();
        let mut encoder = Encoder::open_among(config(), vec![opening(BackendName::Software, true, &asked)]).unwrap();

        let error = encoder.encode(&grey_nv12(), Keyframe::AsNeeded).err().unwrap();

        assert!(
            matches!(&error, EncoderError::Failed(failure) if failure.backend == BackendName::Software),
            "{error:?}"
        );
    }

    #[test]
    fn a_bitrate_set_before_a_replacement_reaches_the_new_backend() {
        let asked = Rc::default();
        let mut encoder = Encoder::open_among(
            config(),
            vec![
                opening(BackendName::VaApi, true, &asked),
                opening(BackendName::Software, false, &asked),
            ],
        )
        .unwrap();
        let lower = Bitrate::new(400_000).unwrap();

        encoder.set_bitrate(lower);
        encoder.encode(&grey_nv12(), Keyframe::AsNeeded).unwrap().unwrap();

        let asked = asked.borrow();
        assert_eq!(asked.bitrates, [(BackendName::VaApi, lower)]);
        assert_eq!(asked.opened_at.last(), Some(&(BackendName::Software, lower)));
    }

    #[test]
    fn a_picture_of_another_colour_than_the_stream_states_is_refused() {
        let asked = Rc::new(RefCell::new(Asked::default()));
        let mut encoder = Encoder::open_among(config(), vec![opening(BackendName::Software, false, &asked)]).unwrap();
        let full = Colour::new(Matrix::Bt709, Range::Full);
        let size = Size::new(4, 2).unwrap();
        let plane = || Plane::new(vec![128; 8].into(), 4);
        let picture = CapturedPicture::Nv12(Nv12Picture::new(size, full, plane(), plane()).unwrap());

        let error = encoder.encode(&picture, Keyframe::AsNeeded).unwrap_err();

        assert!(
            matches!(error, EncoderError::OtherColour { opened, given } if opened == BT709 && given == full),
            "{error}"
        );
    }
}
