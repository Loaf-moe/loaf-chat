//! The camera's pictures, encoded on a thread of their own and handed to
//! `LiveKit` as H.264.

use std::io;
use std::sync::mpsc::{Receiver, SyncSender, TrySendError, sync_channel};
use std::thread;

use livekit::webrtc::video_frame::{EncodedFrameType, EncodedVideoCodec, EncodedVideoFrame};
use livekit::webrtc::video_source::native::NativeVideoSource;
use livekit::webrtc::video_source::{EncodedRateControl, VideoResolution};
use loaf_codecs::{
    Bitrate, CapturedPicture, EncodedFrame, Encoder, EncoderConfig, EncoderError, FrameKind, FrameRate, Keyframe, Size,
};
use loaf_core::calls::CameraError;

use crate::platform::camera::{CAPTURE_HEIGHT, CAPTURE_WIDTH};

/// How many frames a second the camera's track is encoded for.
const FRAMES_A_SECOND: u32 = 30;

/// The bitrate the camera's track starts at, until the network asks for
/// another.
const STARTING_BITS_A_SECOND: u32 = 1_700_000;

/// The name of the thread that encodes the camera's pictures.
const THREAD_NAME: &str = "camera-encoder";

/// Where the camera's encoded frames go to be sent, and what the far side
/// asks of the encoder.
pub(super) trait EncodedSource: Send + 'static {
    /// Hands over one encoded frame.
    fn capture(&self, frame: &EncodedFrame);

    /// Whether a keyframe was asked for since this was last called.
    fn take_keyframe_request(&self) -> bool;

    /// The bitrate asked for since this was last called, when one was.
    fn take_bitrate(&self) -> Option<Bitrate>;
}

impl EncodedSource for NativeVideoSource {
    fn capture(&self, frame: &EncodedFrame) {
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
                width: CAPTURE_WIDTH,
                height: CAPTURE_HEIGHT,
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
/// alone: the camera's every picture is encoded.
fn bitrate_of(request: &EncodedRateControl) -> Option<Bitrate> {
    Bitrate::new(u32::try_from(request.target_bitrate_bps).unwrap_or(u32::MAX))
}

/// What encodes the camera's pictures.
pub(super) trait PictureEncoder {
    /// Encodes `picture`, as a keyframe when `keyframe` forces one; `None`
    /// when the encoder dropped the picture.
    fn encode(&mut self, picture: &CapturedPicture, keyframe: Keyframe) -> Result<Option<EncodedFrame>, EncoderError>;

    /// Aims the frames that follow at `bitrate`.
    fn set_bitrate(&mut self, bitrate: Bitrate);
}

impl PictureEncoder for Encoder {
    fn encode(&mut self, picture: &CapturedPicture, keyframe: Keyframe) -> Result<Option<EncodedFrame>, EncoderError> {
        Self::encode(self, picture, keyframe)
    }

    fn set_bitrate(&mut self, bitrate: Bitrate) {
        Self::set_bitrate(self, bitrate);
    }
}

/// Why the camera's pictures aren't encoded.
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

impl From<NotEncoded> for CameraError {
    fn from(error: NotEncoded) -> Self {
        Self::NotEncoded {
            message: error.to_string(),
        }
    }
}

/// The camera's encoder, on a thread of its own. Dropping it ends the
/// thread after the picture it is encoding.
pub(super) struct CameraEncoder {
    /// Takes the next picture to encode. It holds one picture while the
    /// thread encodes another.
    pictures: SyncSender<CapturedPicture>,
}

impl CameraEncoder {
    /// Opens the encoder for the camera's track and starts encoding into
    /// `source`. `report` gets why the encoder stopped, when it does.
    ///
    /// # Errors
    ///
    /// Why no encoder opened, or its thread didn't start.
    pub(super) fn start(
        source: impl EncodedSource,
        report: impl Fn(NotEncoded) + Send + 'static,
    ) -> Result<Self, NotEncoded> {
        Self::start_with(|| Encoder::open(camera_config()?), source, report)
    }

    /// [`Self::start`], with the encoder `open` opens on the thread that
    /// then runs it.
    fn start_with<Opened>(
        open: impl FnOnce() -> Result<Opened, EncoderError> + Send + 'static,
        source: impl EncodedSource,
        report: impl Fn(NotEncoded) + Send + 'static,
    ) -> Result<Self, NotEncoded>
    where
        Opened: PictureEncoder,
    {
        let (pictures, taken) = sync_channel(1);
        let (opened, opening) = sync_channel(1);
        thread::Builder::new()
            .name(THREAD_NAME.to_owned())
            .spawn(move || {
                let encoder = match open() {
                    Ok(encoder) => encoder,
                    Err(error) => return drop(opened.send(Err(error))),
                };
                // The start waits for this, so it is there to take it.
                drop(opened.send(Ok(())));
                if let Err(error) = encode_each(encoder, &taken, &source) {
                    report(error.into());
                }
            })
            .map_err(NotEncoded::Thread)?;
        match opening.recv() {
            Ok(Ok(())) => Ok(Self { pictures }),
            Ok(Err(error)) => Err(error.into()),
            // The thread ended before it said how the open went.
            Err(_) => Err(NotEncoded::Thread(io::Error::other(
                "it ended while the encoder opened",
            ))),
        }
    }

    /// Hands `picture` to the encoder. It is dropped when the encoder is
    /// still busy with an earlier one and another already waits, and when
    /// the encoder has stopped.
    pub(super) fn send(&self, picture: CapturedPicture) {
        match self.pictures.try_send(picture) {
            Ok(()) | Err(TrySendError::Full(_) | TrySendError::Disconnected(_)) => {}
        }
    }
}

/// Encodes each picture from `pictures` into `source` until the camera's
/// encoder is dropped. A keyframe is forced until one frame has been sent,
/// and whenever `source` asks for one.
///
/// # Errors
///
/// The encoder's, when it fails and none replaces it.
fn encode_each(
    mut encoder: impl PictureEncoder,
    pictures: &Receiver<CapturedPicture>,
    source: &impl EncodedSource,
) -> Result<(), EncoderError> {
    let mut has_sent = false;
    for picture in pictures {
        if let Some(bitrate) = source.take_bitrate() {
            encoder.set_bitrate(bitrate);
        }
        let asked = source.take_keyframe_request();
        let keyframe = if asked || !has_sent {
            Keyframe::Forced
        } else {
            Keyframe::AsNeeded
        };
        if let Some(frame) = encoder.encode(&picture, keyframe)? {
            source.capture(&frame);
            has_sent = true;
        }
    }
    Ok(())
}

/// How the camera's track is encoded: at the size it is captured.
fn camera_config() -> Result<EncoderConfig, EncoderError> {
    let config = Size::new(CAPTURE_WIDTH, CAPTURE_HEIGHT)
        .zip(FrameRate::new(FRAMES_A_SECOND))
        .zip(Bitrate::new(STARTING_BITS_A_SECOND))
        .map(|((size, frame_rate), bitrate)| EncoderConfig::new(size, frame_rate, bitrate));
    // The three are constants above zero.
    config.ok_or(EncoderError::NoEncoder { tried: Vec::new() })
}

#[cfg(test)]
mod unit_tests {
    use alloc::sync::Arc;
    use core::sync::atomic::{AtomicBool, Ordering};
    use core::time::Duration;
    use std::io;
    use std::sync::mpsc::{Receiver, Sender, channel};
    use std::sync::{Mutex, PoisonError};
    use std::time::Instant;

    use loaf_codecs::{
        BackendError, BackendFailure, BackendName, Bitrate, CapturedPicture, EncodedFrame, EncoderError, FrameKind,
        Keyframe, Nv12Picture, Plane, Size,
    };
    use loaf_core::calls::CameraError;

    use super::*;

    /// How long a test waits for the encoder's thread.
    const WAIT: Duration = Duration::from_secs(5);

    /// What a fake encoder was asked for.
    #[derive(Default)]
    struct Asked {
        /// The kind of frame each picture was to become.
        keyframes: Vec<Keyframe>,
        /// The bitrates it was aimed at.
        bitrates: Vec<Bitrate>,
    }

    /// How a fake encoder answers a picture.
    #[derive(Clone, Copy)]
    enum Answer {
        /// With a frame.
        Frame,
        /// With nothing: it dropped the picture.
        Dropped,
        /// With an error.
        Failure,
    }

    /// An encoder that records what it is asked.
    struct FakeEncoder {
        /// What it was asked for.
        asked: Arc<Mutex<Asked>>,
        /// How it answers each picture, the last one for all that follow.
        answers: Vec<Answer>,
        /// Sent to when a picture arrives; the encoder waits on `go`.
        gate: Option<(Sender<()>, Receiver<()>)>,
    }

    impl PictureEncoder for FakeEncoder {
        #[expect(clippy::unwrap_in_result, reason = "a test that is stuck at its gate fails here")]
        fn encode(&mut self, _: &CapturedPicture, keyframe: Keyframe) -> Result<Option<EncodedFrame>, EncoderError> {
            if let Some((arrived, go)) = &self.gate {
                arrived.send(()).unwrap();
                go.recv_timeout(WAIT).unwrap();
            }
            let mut asked = self.asked.lock().unwrap_or_else(PoisonError::into_inner);
            asked.keyframes.push(keyframe);
            let answer = if self.answers.len() > 1 {
                self.answers.remove(0)
            } else {
                self.answers[0]
            };
            match answer {
                Answer::Frame => Ok(Some(EncodedFrame {
                    data: vec![0, 0, 0, 1, 0x65],
                    kind: match keyframe {
                        Keyframe::Forced => FrameKind::Key,
                        Keyframe::AsNeeded => FrameKind::Delta,
                    },
                })),
                Answer::Dropped => Ok(None),
                Answer::Failure => Err(EncoderError::Failed(BackendFailure {
                    backend: BackendName::Software,
                    error: BackendError::Io(io::Error::other("the encoder stopped")),
                })),
            }
        }

        fn set_bitrate(&mut self, bitrate: Bitrate) {
            self.asked
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .bitrates
                .push(bitrate);
        }
    }

    /// A source that records the frames it is given.
    struct FakeSource {
        /// Each frame's kind, as it is captured.
        captured: Sender<FrameKind>,
        /// Whether a viewer asked for a keyframe.
        keyframe_wanted: Arc<AtomicBool>,
        /// The bitrate the network asked for.
        bitrate_wanted: Arc<Mutex<Option<Bitrate>>>,
    }

    impl EncodedSource for FakeSource {
        fn capture(&self, frame: &EncodedFrame) {
            self.captured.send(frame.kind).unwrap();
        }

        fn take_keyframe_request(&self) -> bool {
            self.keyframe_wanted.swap(false, Ordering::Relaxed)
        }

        fn take_bitrate(&self) -> Option<Bitrate> {
            self.bitrate_wanted
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .take()
        }
    }

    /// A camera encoder on fakes, with what its tests watch.
    struct Rig {
        /// The encoder under test.
        encoder: CameraEncoder,
        /// What the fake encoder was asked for.
        asked: Arc<Mutex<Asked>>,
        /// Each captured frame's kind.
        captured: Receiver<FrameKind>,
        /// Set to ask for a keyframe.
        keyframe_wanted: Arc<AtomicBool>,
        /// Set to ask for a bitrate.
        bitrate_wanted: Arc<Mutex<Option<Bitrate>>>,
        /// Why the encoder stopped.
        stopped: Receiver<NotEncoded>,
    }

    impl Rig {
        /// A rig whose encoder gives `answers`, held at `gate` when there
        /// is one.
        fn new(answers: Vec<Answer>, gate: Option<(Sender<()>, Receiver<()>)>) -> Self {
            let asked = Arc::new(Mutex::new(Asked::default()));
            let (captured_by, captured) = channel();
            let keyframe_wanted = Arc::new(AtomicBool::new(false));
            let bitrate_wanted = Arc::new(Mutex::new(None));
            let (report, stopped) = channel();
            let fake = FakeEncoder {
                asked: Arc::clone(&asked),
                answers,
                gate,
            };
            let source = FakeSource {
                captured: captured_by,
                keyframe_wanted: Arc::clone(&keyframe_wanted),
                bitrate_wanted: Arc::clone(&bitrate_wanted),
            };
            let encoder =
                CameraEncoder::start_with(move || Ok(fake), source, move |error| drop(report.send(error))).unwrap();
            Self {
                encoder,
                asked,
                captured,
                keyframe_wanted,
                bitrate_wanted,
                stopped,
            }
        }

        /// Sends a picture and waits for its frame to be captured.
        fn send_and_capture(&self) -> FrameKind {
            self.encoder.send(picture());
            self.captured.recv_timeout(WAIT).unwrap()
        }

        /// Waits until the fake encoder has been given `pictures` pictures.
        fn wait_until_asked(&self, pictures: usize) {
            let started = Instant::now();
            while self.keyframes().len() < pictures {
                assert!(started.elapsed() < WAIT, "the encoder never took the picture");
                thread::sleep(Duration::from_millis(1));
            }
        }

        /// What the fake encoder was asked for so far.
        fn keyframes(&self) -> Vec<Keyframe> {
            self.asked
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .keyframes
                .clone()
        }
    }

    /// A 4 by 2 picture of mid grey.
    fn picture() -> CapturedPicture {
        let size = Size::new(4, 2).unwrap();
        let luma = Plane::new(vec![128; 8].into(), 4);
        let chroma = Plane::new(vec![128; 4].into(), 4);
        CapturedPicture::Nv12(Nv12Picture::new(size, luma, chroma).unwrap())
    }

    #[test]
    fn the_first_frame_sent_is_a_keyframe() {
        let rig = Rig::new(vec![Answer::Frame], None);

        assert_eq!(rig.send_and_capture(), FrameKind::Key);
        assert_eq!(rig.send_and_capture(), FrameKind::Delta);
    }

    #[test]
    fn a_keyframe_request_makes_the_next_frame_a_keyframe() {
        let rig = Rig::new(vec![Answer::Frame], None);
        rig.send_and_capture();
        rig.send_and_capture();

        rig.keyframe_wanted.store(true, Ordering::Relaxed);
        rig.send_and_capture();
        rig.send_and_capture();

        assert_eq!(
            rig.keyframes(),
            [
                Keyframe::Forced,
                Keyframe::AsNeeded,
                Keyframe::Forced,
                Keyframe::AsNeeded
            ]
        );
    }

    #[test]
    fn a_keyframe_is_forced_until_a_frame_has_been_sent() {
        let rig = Rig::new(vec![Answer::Dropped, Answer::Frame], None);

        rig.encoder.send(picture());
        rig.wait_until_asked(1);

        assert_eq!(rig.send_and_capture(), FrameKind::Key);
        assert_eq!(rig.keyframes(), [Keyframe::Forced, Keyframe::Forced]);
    }

    #[test]
    fn a_bitrate_target_reaches_the_encoder() {
        let rig = Rig::new(vec![Answer::Frame], None);
        let target = Bitrate::new(500_000).unwrap();
        *rig.bitrate_wanted.lock().unwrap() = Some(target);

        rig.send_and_capture();

        assert_eq!(rig.asked.lock().unwrap().bitrates, [target]);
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
    fn a_picture_taken_while_the_encoder_is_busy_is_dropped() {
        let (arrived_at, arrived) = channel();
        let (go, go_from) = channel();
        let rig = Rig::new(vec![Answer::Frame], Some((arrived_at, go_from)));

        rig.encoder.send(picture());
        arrived.recv_timeout(WAIT).unwrap();
        // One waits its turn; the next finds no room.
        rig.encoder.send(picture());
        rig.encoder.send(picture());
        go.send(()).unwrap();
        arrived.recv_timeout(WAIT).unwrap();
        go.send(()).unwrap();

        rig.captured.recv_timeout(WAIT).unwrap();
        rig.captured.recv_timeout(WAIT).unwrap();
        assert!(arrived.recv_timeout(Duration::from_millis(200)).is_err());
    }

    #[test]
    fn an_encoder_that_can_never_encode_stops_the_camera_with_its_error() {
        let rig = Rig::new(vec![Answer::Failure], None);

        rig.encoder.send(picture());

        let stopped = CameraError::from(rig.stopped.recv_timeout(WAIT).unwrap());
        let CameraError::NotEncoded { message } = stopped else {
            panic!("expected the camera not to be encoded, got {stopped:?}");
        };
        assert!(message.contains("the encoder stopped"), "{message}");
    }

    #[test]
    fn an_encoder_that_does_not_open_is_not_started() {
        let (captured_by, _captured) = channel();
        let source = FakeSource {
            captured: captured_by,
            keyframe_wanted: Arc::default(),
            bitrate_wanted: Arc::default(),
        };

        let started = CameraEncoder::start_with(
            || Err::<FakeEncoder, _>(EncoderError::NoEncoder { tried: Vec::new() }),
            source,
            |_| {},
        );

        assert!(matches!(
            started,
            Err(NotEncoded::Encoder(EncoderError::NoEncoder { tried: _ }))
        ));
    }
}
