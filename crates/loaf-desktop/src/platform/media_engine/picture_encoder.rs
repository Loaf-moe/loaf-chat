//! A track's pictures (the camera's, or on Linux the screen share's),
//! encoded on a thread of their own and handed to `LiveKit` as H.264.

use alloc::sync::Arc;
use core::mem;
use std::io;
use std::sync::{Condvar, Mutex, PoisonError};
use std::thread;

use livekit::webrtc::video_frame::{EncodedFrameType, EncodedVideoCodec, EncodedVideoFrame};
use livekit::webrtc::video_source::native::NativeVideoSource;
use livekit::webrtc::video_source::{EncodedRateControl, VideoResolution};
use loaf_codecs::{
    Bitrate, CapturedPicture, Colour, EncodedFrame, Encoder, EncoderConfig, EncoderError, FrameKind, FrameRate,
    Keyframe, Size,
};
use loaf_core::calls::{CameraError, ShareError};

/// How many frames a second the camera's track is encoded for.
const FRAMES_A_SECOND: u32 = 30;

/// The bitrate the camera's track starts at, until the network asks for
/// another.
const STARTING_BITS_A_SECOND: u32 = 1_700_000;

/// The name of the thread that encodes the camera's pictures.
const CAMERA_THREAD: &str = "camera-encoder";

/// Where a track's encoded frames go to be sent, and what the far side
/// asks of the encoder.
pub(super) trait EncodedSource: Send + 'static {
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

/// What encodes pictures, once it is open.
pub(super) trait OpenEncoder {
    /// Encodes `picture`, as a keyframe when `keyframe` forces one; `None`
    /// when the encoder dropped the picture.
    fn encode(&mut self, picture: &CapturedPicture, keyframe: Keyframe) -> Result<Option<EncodedFrame>, EncoderError>;

    /// Aims the frames that follow at `bitrate`.
    fn set_bitrate(&mut self, bitrate: Bitrate);
}

impl OpenEncoder for Encoder {
    fn encode(&mut self, picture: &CapturedPicture, keyframe: Keyframe) -> Result<Option<EncodedFrame>, EncoderError> {
        Self::encode(self, picture, keyframe)
    }

    fn set_bitrate(&mut self, bitrate: Bitrate) {
        Self::set_bitrate(self, bitrate);
    }
}

/// Why a track's pictures aren't encoded.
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

impl From<NotEncoded> for ShareError {
    fn from(error: NotEncoded) -> Self {
        Self::NotEncoded {
            text: error.to_string(),
        }
    }
}

/// How a track is encoded for pictures of a size.
type ConfigFor = Box<dyn Fn(Size, Colour) -> Result<EncoderConfig, EncoderError> + Send>;

/// What waits for the encoder's thread.
#[derive(Default)]
struct Waiting {
    /// The newest picture not yet encoded. A picture that arrives while one
    /// waits takes its place.
    picture: Option<CapturedPicture>,
    /// Whether the newest picture is to be encoded as a keyframe, again
    /// when no other waits.
    is_keyframe_wanted: bool,
    /// How to encode from here on, when that changed.
    config: Option<ConfigFor>,
    /// Whether the [`PictureEncoder`] was dropped.
    is_over: bool,
}

impl Waiting {
    /// Whether there is nothing for the thread to do.
    const fn is_empty(&self) -> bool {
        self.picture.is_none() && !self.is_keyframe_wanted && self.config.is_none() && !self.is_over
    }
}

/// What a [`PictureEncoder`] and its thread share.
#[derive(Default)]
struct Shared {
    /// What waits for the thread.
    waiting: Mutex<Waiting>,
    /// Woken when something waits.
    arrived: Condvar,
}

impl Shared {
    /// Changes what waits, and wakes the thread.
    fn change(&self, change: impl FnOnce(&mut Waiting)) {
        change(&mut self.waiting.lock().unwrap_or_else(PoisonError::into_inner));
        self.arrived.notify_one();
    }

    /// Waits for something to do and takes it; `None` once the
    /// [`PictureEncoder`] was dropped.
    fn take(&self) -> Option<Waiting> {
        let waiting = self.waiting.lock().unwrap_or_else(PoisonError::into_inner);
        let mut waiting = self
            .arrived
            .wait_while(waiting, |waiting| waiting.is_empty())
            .unwrap_or_else(PoisonError::into_inner);
        (!waiting.is_over).then(|| mem::take(&mut *waiting))
    }
}

/// A track's encoder, on a thread of its own. Dropping it ends the thread
/// after the picture it is encoding.
pub(super) struct PictureEncoder {
    /// What waits for the thread.
    shared: Arc<Shared>,
}

impl PictureEncoder {
    /// Starts encoding the camera's pictures into `source`, with an
    /// encoder opened for the size of the pictures the camera gives.
    /// `report` gets why the encoder stopped, when it does: none opened,
    /// or the one that ran failed.
    ///
    /// # Errors
    ///
    /// [`NotEncoded::Thread`] when the encoder's thread didn't start.
    pub(super) fn start_for_camera(
        source: impl EncodedSource,
        report: impl Fn(NotEncoded) + Send + 'static,
    ) -> Result<Self, NotEncoded> {
        Self::start(CAMERA_THREAD, camera_config, source, report)
    }

    /// Starts encoding pictures into `source` on a thread called `thread`,
    /// with an encoder opened as `config` says for the size of each run of
    /// pictures. `report` gets why the encoder stopped, when it does.
    ///
    /// # Errors
    ///
    /// [`NotEncoded::Thread`] when the encoder's thread didn't start.
    pub(super) fn start(
        thread: &str,
        config: impl Fn(Size, Colour) -> Result<EncoderConfig, EncoderError> + Send + 'static,
        source: impl EncodedSource,
        report: impl Fn(NotEncoded) + Send + 'static,
    ) -> Result<Self, NotEncoded> {
        Self::start_with(thread, Box::new(config), Encoder::open, source, report)
    }

    /// [`Self::start`], with the encoders `open` opens on the thread that
    /// then runs them.
    fn start_with<Opened>(
        thread: &str,
        config: ConfigFor,
        open: impl FnMut(EncoderConfig) -> Result<Opened, EncoderError> + Send + 'static,
        source: impl EncodedSource,
        report: impl Fn(NotEncoded) + Send + 'static,
    ) -> Result<Self, NotEncoded>
    where
        Opened: OpenEncoder,
    {
        let shared = Arc::new(Shared::default());
        let taken = Arc::clone(&shared);
        thread::Builder::new()
            .name(thread.to_owned())
            .spawn(move || {
                if let Err(error) = encode_each(config, open, &taken, &source) {
                    report(error.into());
                }
            })
            .map_err(NotEncoded::Thread)?;
        Ok(Self { shared })
    }

    /// Hands `picture` to the encoder. It takes the place of one that
    /// still waits while the encoder is busy: the newest is the one
    /// encoded.
    pub(super) fn send(&self, picture: CapturedPicture) {
        self.shared.change(|waiting| waiting.picture = Some(picture));
    }

    /// Has the newest picture encoded as a keyframe, again when no other
    /// waits, for a track whose pictures stop coming while nothing in them
    /// changes. Nothing is encoded when no picture was yet.
    #[cfg_attr(
        not(any(target_os = "linux", test)),
        expect(dead_code, reason = "only the Linux screen share stops getting pictures")
    )]
    pub(super) fn encode_newest_as_keyframe(&self) {
        self.shared.change(|waiting| waiting.is_keyframe_wanted = true);
    }

    /// Encodes as `config` says from here on, with an encoder opened for
    /// it on the same thread once the picture being encoded is done. It
    /// starts with the newest picture, as a keyframe.
    #[cfg_attr(
        not(any(target_os = "linux", test)),
        expect(dead_code, reason = "only the Linux screen share changes how it is encoded")
    )]
    pub(super) fn encode_as(
        &self,
        config: impl Fn(Size, Colour) -> Result<EncoderConfig, EncoderError> + Send + 'static,
    ) {
        self.shared.change(|waiting| waiting.config = Some(Box::new(config)));
    }
}

impl Drop for PictureEncoder {
    fn drop(&mut self) {
        self.shared.change(|waiting| waiting.is_over = true);
    }
}

/// An encoder that is open, and what it has done.
struct Open<Opened> {
    /// The size of the pictures it was opened for.
    size: Size,
    /// The colour of the pictures it was opened for, which its stream
    /// states.
    colour: Colour,
    /// The encoder.
    encoder: Opened,
    /// Whether a frame of its has been sent.
    has_sent: bool,
}

/// Encodes what waits in `shared` into `source` until the
/// [`PictureEncoder`] is dropped. An encoder is opened with `open`, as
/// `config` says, for the size and colour of the first picture, and again
/// for a picture of another size or colour and when how to encode changes. A keyframe is
/// forced until an encoder has sent one frame and whenever one is asked
/// for; with no new picture, the newest is encoded again. The bitrate
/// `source` last asked for is kept across encoders.
///
/// # Errors
///
/// Why no encoder opened, or the encoder's own, when it fails and none
/// replaces it.
fn encode_each<Opened>(
    mut config: ConfigFor,
    mut open: impl FnMut(EncoderConfig) -> Result<Opened, EncoderError>,
    shared: &Shared,
    source: &impl EncodedSource,
) -> Result<(), EncoderError>
where
    Opened: OpenEncoder,
{
    let mut current: Option<Open<Opened>> = None;
    let mut bitrate = None;
    let mut newest: Option<CapturedPicture> = None;
    while let Some(taken) = shared.take() {
        if let Some(changed) = taken.config {
            config = changed;
            current = None;
        }
        let Some(picture) = taken.picture.or_else(|| newest.take()) else {
            continue;
        };
        // A picture with an empty side holds nothing to encode.
        let Some(size) = picture.size() else {
            continue;
        };
        let wanted = source.take_bitrate();
        bitrate = wanted.or(bitrate);
        // A stream states one size and one colour: pictures of another
        // get an encoder of their own.
        let colour = picture.colour();
        let opened_for_these = current
            .as_mut()
            .filter(|open| open.size == size && open.colour == colour);
        match (opened_for_these, wanted) {
            (None, _) => {
                let mut encoder = open(config(size, colour)?)?;
                if let Some(kept) = bitrate {
                    encoder.set_bitrate(kept);
                }
                current = Some(Open {
                    size,
                    colour,
                    encoder,
                    has_sent: false,
                });
            }
            (Some(open), Some(asked)) => open.encoder.set_bitrate(asked),
            (Some(_), None) => {}
        }
        let Some(ready) = current.as_mut() else {
            continue;
        };
        let asked = source.take_keyframe_request();
        let keyframe = if asked || taken.is_keyframe_wanted || !ready.has_sent {
            Keyframe::Forced
        } else {
            Keyframe::AsNeeded
        };
        if let Some(frame) = ready.encoder.encode(&picture, keyframe)? {
            source.capture(&frame, size);
            ready.has_sent = true;
        }
        newest = Some(picture);
    }
    Ok(())
}

/// How the camera's track is encoded for pictures of `size` and `colour`.
fn camera_config(size: Size, colour: Colour) -> Result<EncoderConfig, EncoderError> {
    let config = FrameRate::new(FRAMES_A_SECOND)
        .zip(Bitrate::new(STARTING_BITS_A_SECOND))
        .map(|(frame_rate, bitrate)| EncoderConfig::new(size, colour, frame_rate, bitrate));
    // The two are constants above zero.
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
        Keyframe, Matrix, Nv12Picture, Plane, Range, Size,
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

    impl OpenEncoder for FakeEncoder {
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
        /// Each frame's kind and the size it is said to be, as it is
        /// captured.
        captured: Sender<(FrameKind, Size)>,
        /// Whether a viewer asked for a keyframe.
        keyframe_wanted: Arc<AtomicBool>,
        /// The bitrate the network asked for.
        bitrate_wanted: Arc<Mutex<Option<Bitrate>>>,
    }

    impl EncodedSource for FakeSource {
        fn capture(&self, frame: &EncodedFrame, size: Size) {
            self.captured.send((frame.kind, size)).unwrap();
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

    /// A picture encoder on fakes, with what its tests watch.
    struct Rig {
        /// The encoder under test.
        encoder: PictureEncoder,
        /// What the fake encoder was asked for.
        asked: Arc<Mutex<Asked>>,
        /// Each captured frame's kind and size.
        captured: Receiver<(FrameKind, Size)>,
        /// The size and frame rate each encoder was opened for.
        opened: Receiver<(Size, u32)>,
        /// The colour each encoder was opened for.
        opened_colours: Receiver<Colour>,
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
        fn new(answers: Vec<Answer>, mut gate: Option<(Sender<()>, Receiver<()>)>) -> Self {
            let asked = Arc::new(Mutex::new(Asked::default()));
            let (captured_by, captured) = channel();
            let keyframe_wanted = Arc::new(AtomicBool::new(false));
            let bitrate_wanted = Arc::new(Mutex::new(None));
            let (report, stopped) = channel();
            let (opened_for, opened) = channel();
            let (opened_for_colour, opened_colours) = channel();
            let asked_of_each = Arc::clone(&asked);
            // The gate goes to the first encoder opened.
            let open = move |config: EncoderConfig| {
                opened_for
                    .send((config.size(), config.frame_rate().frames_a_second()))
                    .unwrap();
                opened_for_colour.send(config.colour()).unwrap();
                Ok(FakeEncoder {
                    asked: Arc::clone(&asked_of_each),
                    answers: answers.clone(),
                    gate: gate.take(),
                })
            };
            let source = FakeSource {
                captured: captured_by,
                keyframe_wanted: Arc::clone(&keyframe_wanted),
                bitrate_wanted: Arc::clone(&bitrate_wanted),
            };
            let encoder =
                PictureEncoder::start_with("test-encoder", Box::new(config_at(30)), open, source, move |error| {
                    drop(report.send(error));
                })
                .unwrap();
            Self {
                encoder,
                asked,
                captured,
                opened,
                opened_colours,
                keyframe_wanted,
                bitrate_wanted,
                stopped,
            }
        }

        /// Sends a picture and waits for its frame to be captured.
        fn send_and_capture(&self) -> FrameKind {
            self.send_and_capture_sized(4, 2).0
        }

        /// Sends a picture `width` by `height` and waits for its frame to
        /// be captured.
        fn send_and_capture_sized(&self, width: u32, height: u32) -> (FrameKind, Size) {
            self.encoder.send(picture_sized(width, height));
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

    /// A config for pictures of a size at `frames` a second.
    fn config_at(frames: u32) -> impl Fn(Size, Colour) -> Result<EncoderConfig, EncoderError> + Send + 'static {
        move |size, colour| {
            Ok(EncoderConfig::new(
                size,
                colour,
                FrameRate::new(frames).unwrap(),
                Bitrate::new(1_000_000).unwrap(),
            ))
        }
    }

    /// A 4 by 2 picture of mid grey.
    fn picture() -> CapturedPicture {
        picture_sized(4, 2)
    }

    /// A picture of mid grey, `width` by `height`, both even, said to be
    /// BT.709 in limited range.
    fn picture_sized(width: u32, height: u32) -> CapturedPicture {
        picture_of(width, height, Colour::new(Matrix::Bt709, Range::Limited))
    }

    /// A picture of mid grey, `width` by `height`, both even, said to be
    /// `colour`.
    fn picture_of(width: u32, height: u32, colour: Colour) -> CapturedPicture {
        let size = Size::new(width, height).unwrap();
        let samples = usize::try_from(width.strict_mul(height)).unwrap();
        let luma = Plane::new(vec![128; samples].into(), width);
        let chroma = Plane::new(vec![128; samples.div_ceil(2)].into(), width);
        CapturedPicture::Nv12(Nv12Picture::new(size, colour, luma, chroma).unwrap())
    }

    #[test]
    fn the_encoder_is_opened_for_the_size_of_the_cameras_pictures() {
        let rig = Rig::new(vec![Answer::Frame], None);
        let vga = Size::new(640, 480).unwrap();

        let (_, said) = rig.send_and_capture_sized(640, 480);
        rig.send_and_capture_sized(640, 480);

        assert_eq!(said, vga, "the frame is sent as the size it was encoded at");
        assert_eq!(rig.opened.try_iter().collect::<Vec<_>>(), [(vga, 30)]);
    }

    #[test]
    fn pictures_of_a_new_size_get_a_new_encoder_that_starts_with_a_keyframe() {
        let rig = Rig::new(vec![Answer::Frame], None);
        rig.send_and_capture_sized(640, 480);
        rig.send_and_capture_sized(640, 480);

        let (kind, said) = rig.send_and_capture_sized(320, 240);

        assert_eq!((kind, said), (FrameKind::Key, Size::new(320, 240).unwrap()));
        assert_eq!(rig.opened.try_iter().count(), 2);
    }

    #[test]
    fn pictures_of_another_colour_get_a_new_encoder_opened_for_it_that_starts_with_a_keyframe() {
        let rig = Rig::new(vec![Answer::Frame], None);
        let full = Colour::new(Matrix::Bt601, Range::Full);
        rig.send_and_capture();
        rig.send_and_capture();

        rig.encoder.send(picture_of(4, 2, full));
        let (kind, _) = rig.captured.recv_timeout(WAIT).unwrap();

        assert_eq!(kind, FrameKind::Key);
        let opened: Vec<_> = rig.opened_colours.try_iter().collect();
        assert_eq!(opened, [Colour::new(Matrix::Bt709, Range::Limited), full]);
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
    fn a_keyframe_asked_for_with_no_new_picture_encodes_the_newest_again() {
        let rig = Rig::new(vec![Answer::Frame], None);
        assert_eq!(rig.send_and_capture(), FrameKind::Key);
        assert_eq!(
            rig.send_and_capture_sized(8, 4),
            (FrameKind::Key, Size::new(8, 4).unwrap())
        );
        assert_eq!(rig.send_and_capture_sized(8, 4).0, FrameKind::Delta);

        rig.encoder.encode_newest_as_keyframe();

        assert_eq!(
            rig.captured.recv_timeout(WAIT).unwrap(),
            (FrameKind::Key, Size::new(8, 4).unwrap())
        );
        // The picture is still the newest for a second request.
        rig.encoder.encode_newest_as_keyframe();
        assert_eq!(rig.captured.recv_timeout(WAIT).unwrap().0, FrameKind::Key);
        assert_eq!(rig.opened.try_iter().count(), 2);
    }

    #[test]
    fn a_keyframe_asked_for_before_any_picture_encodes_nothing() {
        let rig = Rig::new(vec![Answer::Frame], None);

        rig.encoder.encode_newest_as_keyframe();

        // The request encoded nothing: the first frame is the first picture's.
        assert_eq!(rig.send_and_capture(), FrameKind::Key);
        assert_eq!(rig.keyframes(), [Keyframe::Forced]);
    }

    #[test]
    fn another_frame_rate_gets_an_encoder_that_starts_with_the_newest_picture_as_a_keyframe() {
        let rig = Rig::new(vec![Answer::Frame], None);
        let size = Size::new(8, 4).unwrap();
        rig.send_and_capture_sized(8, 4);
        rig.send_and_capture_sized(8, 4);
        *rig.bitrate_wanted.lock().unwrap() = Bitrate::new(500_000);
        rig.send_and_capture_sized(8, 4);

        rig.encoder.encode_as(config_at(60));

        // No new picture came: the screen may be still.
        assert_eq!(rig.captured.recv_timeout(WAIT).unwrap(), (FrameKind::Key, size));
        assert_eq!(rig.opened.try_iter().collect::<Vec<_>>(), [(size, 30), (size, 60)]);
        // The network's bitrate goes on to the new encoder.
        assert_eq!(rig.asked.lock().unwrap().bitrates, [Bitrate::new(500_000).unwrap(); 2]);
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
    fn the_newest_picture_taken_while_the_encoder_is_busy_is_the_one_encoded() {
        let (arrived_at, arrived) = channel();
        let (go, go_from) = channel();
        let rig = Rig::new(vec![Answer::Frame], Some((arrived_at, go_from)));

        rig.encoder.send(picture());
        arrived.recv_timeout(WAIT).unwrap();
        // Two more while the first is encoded: the later one is the screen
        // as it now is.
        rig.encoder.send(picture_sized(8, 4));
        rig.encoder.send(picture_sized(16, 8));
        go.send(()).unwrap();

        assert_eq!(rig.captured.recv_timeout(WAIT).unwrap().1, Size::new(4, 2).unwrap());
        assert_eq!(rig.captured.recv_timeout(WAIT).unwrap().1, Size::new(16, 8).unwrap());
        rig.captured.recv_timeout(Duration::from_millis(200)).unwrap_err();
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
    fn an_encoder_that_does_not_open_stops_the_camera_with_its_error() {
        let (captured_by, _captured) = channel();
        let source = FakeSource {
            captured: captured_by,
            keyframe_wanted: Arc::default(),
            bitrate_wanted: Arc::default(),
        };
        let (report, stopped) = channel();
        let encoder = PictureEncoder::start_with(
            CAMERA_THREAD,
            Box::new(config_at(30)),
            |_| Err::<FakeEncoder, _>(EncoderError::NoEncoder { tried: Vec::new() }),
            source,
            move |error| drop(report.send(error)),
        )
        .unwrap();

        encoder.send(picture());

        assert!(matches!(
            stopped.recv_timeout(WAIT),
            Ok(NotEncoded::Encoder(EncoderError::NoEncoder { tried: _ }))
        ));
    }
}
