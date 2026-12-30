//! Pictures encoded to H.264 and handed to `LiveKit`: what the camera's
//! encoder thread and the screen share's capture both run.

use std::io;

use livekit::webrtc::video_frame::{EncodedFrameType, EncodedVideoCodec, EncodedVideoFrame};
use livekit::webrtc::video_source::native::NativeVideoSource;
use livekit::webrtc::video_source::{EncodedRateControl, VideoResolution};
use loaf_codecs::{Bitrate, CapturedPicture, EncodedFrame, Encoder, EncoderError, FrameKind, Keyframe, Size};

/// Where encoded frames go to be sent, and what the far side asks of the
/// encoder.
pub(crate) trait EncodedSource: Send + 'static {
    /// Hands over one encoded frame of a picture of `size`.
    fn capture(&self, frame: &EncodedFrame, size: Size);

    /// Whether a keyframe was asked for since this was last called.
    fn take_keyframe_request(&self) -> bool;

    /// The bitrate asked for since this was last called, when one was.
    fn take_bitrate(&self) -> Option<Bitrate>;
}

impl EncodedSource for NativeVideoSource {
    fn capture(&self, frame: &EncodedFrame, size: Size) {
        // A source with no track yet takes no frame, and none is owed it.
        self.capture_encoded_frame(&EncodedVideoFrame {
            codec: EncodedVideoCodec::H264,
            payload: &frame.data,
            // The source stamps the frame with the time it arrives.
            timestamp_us: 0,
            frame_type: match frame.kind {
                FrameKind::Key => EncodedFrameType::Key,
                FrameKind::Delta => EncodedFrameType::Delta,
            },
            resolution: VideoResolution {
                width: size.width(),
                height: size.height(),
            },
            frame_metadata: None,
        });
    }

    fn take_keyframe_request(&self) -> bool {
        Self::take_keyframe_request(self)
    }

    fn take_bitrate(&self) -> Option<Bitrate> {
        self.take_rate_control_request().as_ref().and_then(bitrate_of)
    }
}

/// The bitrate `request` asks for. The frame rate it asks for is left
/// alone: every picture handed over is encoded.
fn bitrate_of(request: &EncodedRateControl) -> Option<Bitrate> {
    Bitrate::new(u32::try_from(request.target_bitrate_bps).unwrap_or(u32::MAX))
}

/// What encodes pictures.
pub(crate) trait PictureEncoder {
    /// Encodes `picture`, as a keyframe when `keyframe` forces one; `None`
    /// when the encoder dropped the picture.
    fn encode(&mut self, picture: &CapturedPicture, keyframe: Keyframe) -> Result<Option<EncodedFrame>, EncoderError>;

    /// Aims the frames that follow at `bitrate`.
    fn set_bitrate(&mut self, bitrate: Bitrate);

    /// The size of the frames it makes.
    fn size(&self) -> Size;
}

impl PictureEncoder for Encoder {
    fn encode(&mut self, picture: &CapturedPicture, keyframe: Keyframe) -> Result<Option<EncodedFrame>, EncoderError> {
        Self::encode(self, picture, keyframe)
    }

    fn set_bitrate(&mut self, bitrate: Bitrate) {
        Self::set_bitrate(self, bitrate);
    }

    fn size(&self) -> Size {
        Self::size(self)
    }
}

/// Why pictures aren't encoded.
#[derive(Debug, thiserror::Error)]
pub(super) enum NotEncoded {
    /// No encoder opened, or the one that ran failed with none to replace
    /// it.
    #[error(transparent)]
    Encoder(#[from] EncoderError),
    /// The system didn't start the encoder's thread.
    #[error("the encoder's thread couldn't be started: {0}")]
    Thread(io::Error),
}

/// An encoder that is open, and what it has done.
struct Open<Opened> {
    /// The size of the pictures it was opened for.
    size: Size,
    /// The encoder.
    encoder: Opened,
    /// Whether a frame of its has been sent.
    has_sent: bool,
}

/// Pictures encoded into a source. An encoder is opened with `open` for
/// the size of the first picture, and again for a picture of another size.
/// A keyframe is forced until an encoder has sent one frame, and whenever
/// the source asks for one. The bitrate the source last asked for is kept
/// across encoders.
pub(crate) struct Encoding<Opened, OpenFn> {
    /// Opens an encoder for pictures of a size.
    open: OpenFn,
    /// The encoder open now.
    current: Option<Open<Opened>>,
    /// The bitrate the source last asked for.
    bitrate: Option<Bitrate>,
}

impl<Opened, OpenFn> Encoding<Opened, OpenFn>
where
    Opened: PictureEncoder,
    OpenFn: FnMut(Size) -> Result<Opened, EncoderError>,
{
    /// Encoding with encoders `open` opens.
    pub(crate) const fn new(open: OpenFn) -> Self {
        Self {
            open,
            current: None,
            bitrate: None,
        }
    }

    /// Encodes `picture` into `source`, as a frame of the encoder's size.
    ///
    /// # Errors
    ///
    /// Why no encoder opened, or the encoder's own, when it fails and none
    /// replaces it.
    pub(crate) fn encode(
        &mut self,
        picture: &CapturedPicture,
        source: &impl EncodedSource,
    ) -> Result<(), EncoderError> {
        // A picture with an empty side holds nothing to encode.
        let Some(size) = picture.size() else {
            return Ok(());
        };
        let wanted = source.take_bitrate();
        self.bitrate = wanted.or(self.bitrate);
        match (self.current.as_mut().filter(|open| open.size == size), wanted) {
            (None, _) => {
                let mut encoder = (self.open)(size)?;
                if let Some(kept) = self.bitrate {
                    encoder.set_bitrate(kept);
                }
                self.current = Some(Open {
                    size,
                    encoder,
                    has_sent: false,
                });
            }
            (Some(open), Some(asked)) => open.encoder.set_bitrate(asked),
            (Some(_), None) => {}
        }
        let Some(ready) = self.current.as_mut() else {
            return Ok(());
        };
        let asked = source.take_keyframe_request();
        let keyframe = if asked || !ready.has_sent {
            Keyframe::Forced
        } else {
            Keyframe::AsNeeded
        };
        if let Some(frame) = ready.encoder.encode(picture, keyframe)? {
            source.capture(&frame, ready.encoder.size());
            ready.has_sent = true;
        }
        Ok(())
    }
}

#[cfg(test)]
mod unit_tests {
    use core::cell::RefCell;

    use loaf_codecs::{Nv12Picture, Plane};

    use super::*;

    /// An encoder that makes frames of `size` from any picture.
    struct Scaling {
        /// The size of its frames.
        size: Size,
    }

    impl PictureEncoder for Scaling {
        fn encode(&mut self, _: &CapturedPicture, keyframe: Keyframe) -> Result<Option<EncodedFrame>, EncoderError> {
            Ok(Some(EncodedFrame {
                data: vec![0, 0, 0, 1, 0x65],
                kind: match keyframe {
                    Keyframe::Forced => FrameKind::Key,
                    Keyframe::AsNeeded => FrameKind::Delta,
                },
            }))
        }

        fn set_bitrate(&mut self, _: Bitrate) {}

        fn size(&self) -> Size {
            self.size
        }
    }

    /// A source that keeps the size each frame is said to be.
    #[derive(Default)]
    struct Sizes(RefCell<Vec<Size>>);

    impl EncodedSource for Sizes {
        fn capture(&self, _: &EncodedFrame, size: Size) {
            self.0.borrow_mut().push(size);
        }

        fn take_keyframe_request(&self) -> bool {
            false
        }

        fn take_bitrate(&self) -> Option<Bitrate> {
            None
        }
    }

    #[test]
    fn a_frame_rate_target_is_not_applied() {
        let slow = EncodedRateControl {
            target_bitrate_bps: 800_000,
            framerate_fps: 5.0,
        };
        let silent = EncodedRateControl {
            target_bitrate_bps: 0,
            framerate_fps: 30.0,
        };

        assert_eq!(bitrate_of(&slow), Bitrate::new(800_000));
        assert_eq!(bitrate_of(&silent), None);
    }

    #[test]
    fn a_frame_is_said_to_be_the_size_the_encoder_made_it() {
        let made = Size::new(1280, 720).unwrap();
        let mut encoding = Encoding::new(|_| Ok(Scaling { size: made }));
        let luma = Plane::new(vec![128; 1920 * 1080].into(), 1920);
        let chroma = Plane::new(vec![128; 1920 * 540].into(), 1920);
        let picture = CapturedPicture::Nv12(Nv12Picture::new(Size::new(1920, 1080).unwrap(), luma, chroma).unwrap());
        let source = Sizes::default();

        encoding.encode(&picture, &source).unwrap();

        assert_eq!(source.0.into_inner(), [made]);
    }
}
