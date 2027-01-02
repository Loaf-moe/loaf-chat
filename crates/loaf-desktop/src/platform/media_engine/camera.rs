//! This device's camera on a connection.

use alloc::sync::Arc;
use core::sync::atomic::{AtomicBool, Ordering};
use core::task::{Context, Poll};

use futures_util::FutureExt as _;
use futures_util::future::BoxFuture;
use livekit::RoomError;
use livekit::options::{TrackPublishOptions, VideoCodec, VideoEncoderBackend};
use livekit::participant::LocalParticipant;
use livekit::track::{LocalTrack, LocalVideoTrack, TrackSource};
use livekit::webrtc::video_source::native::NativeVideoSource;
use livekit::webrtc::video_source::{RtcVideoSource, VideoResolution};
use loaf_core::calls::{CameraChoice, CameraError};
use loaf_core::ports::media_engine::CameraUnsent;
use sync_wrapper::SyncWrapper;
use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};
use tokio::task::spawn_blocking;

use super::picture_encoder::PictureEncoder;
use super::{Mutable, is_unanswered};
use crate::platform::camera::{CAPTURE_HEIGHT, CAPTURE_WIDTH, Capture, Captured};
use crate::platform::device_access::{Access, GuardedDevice};
use crate::ui::video::VideoFeed;

/// The name `LiveKit` knows the camera's track by.
const CAMERA_TRACK: &str = "camera";

/// The size the camera's track is made for: the size it is captured at.
const CAMERA_SIZE: VideoResolution = VideoResolution {
    width: CAPTURE_WIDTH,
    height: CAPTURE_HEIGHT,
};

/// The camera's track, and the source its frames go into.
#[derive(Clone)]
pub(super) struct CameraTrack {
    /// The track `LiveKit` publishes.
    track: LocalVideoTrack,
    /// Where the camera's frames go to be sent.
    source: NativeVideoSource,
}

impl CameraTrack {
    /// A track with no frames yet, whose source takes frames this app has
    /// encoded. Needs a Tokio runtime.
    fn new() -> Self {
        let source = NativeVideoSource::new_encoded(CAMERA_SIZE);
        let track = LocalVideoTrack::create_video_track(CAMERA_TRACK, RtcVideoSource::Native(source.clone()));
        Self { track, source }
    }
}

impl Mutable for CameraTrack {
    fn set_muted(&self, muted: bool) {
        if muted {
            self.track.mute();
        } else {
            self.track.unmute();
        }
    }
}

/// Whether a start of the camera is still wanted. The connection that
/// began the start and the start itself hold it.
#[derive(Debug)]
pub(super) struct StartWanted(AtomicBool);

impl StartWanted {
    /// Whether the start is still wanted.
    pub(super) fn get(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }
}

/// How a start of the camera went.
pub(super) enum CameraStart {
    /// The camera is captured and its track published.
    Started(StartedCamera),
    /// The camera was turned off before it was captured: nothing runs.
    TurnedOff,
}

/// A camera being started.
pub(super) type StartingCamera = BoxFuture<'static, Result<CameraStart, CameraUnsent>>;

/// This device's camera on a connection.
#[derive(Debug, Default)]
pub(super) enum Camera<Starting = SyncWrapper<StartingCamera>, Started = SyncWrapper<StartedCamera>> {
    /// It is off, and nothing of it runs.
    #[default]
    Off,
    /// Its capture is starting.
    Starting {
        /// Resolves with how the start went.
        starting: Starting,
        /// Whether the camera is still on. A start whose camera was
        /// turned off runs to its end, so that a track it publishes is
        /// kept, and what it captured is dropped.
        wanted: Arc<StartWanted>,
    },
    /// It is captured and sent.
    On(Started),
}

impl<Starting, Started> Camera<Starting, Started> {
    /// A camera whose capture `start` starts; `start` gets what tells it
    /// whether the start is still wanted.
    pub(super) fn starting(start: impl FnOnce(Arc<StartWanted>) -> Starting) -> Self {
        let wanted = Arc::new(StartWanted(AtomicBool::new(true)));
        Self::Starting {
            starting: start(Arc::clone(&wanted)),
            wanted,
        }
    }

    /// Turns the camera on: `start` starts a capture unless one is
    /// starting or runs. A start whose camera was turned off is wanted
    /// again.
    pub(super) fn turn_on(&mut self, start: impl FnOnce(Arc<StartWanted>) -> Starting) {
        match self {
            Self::Off => *self = Self::starting(start),
            Self::Starting { starting: _, wanted } => wanted.0.store(true, Ordering::Relaxed),
            Self::On(_) => {}
        }
    }

    /// Turns the camera off: a capture that runs is dropped, and one
    /// that is starting ends when it has started.
    pub(super) fn turn_off(&mut self) {
        match self {
            Self::Starting { starting: _, wanted } => wanted.0.store(false, Ordering::Relaxed),
            Self::Off | Self::On(_) => *self = Self::Off,
        }
    }

    /// Whether a start is running that is still wanted.
    pub(super) fn wants_start(&self) -> bool {
        matches!(self, Self::Starting { starting: _, wanted } if wanted.get())
    }
}

/// Starts capturing the camera `choice` stands for and sending it through
/// `participant`, as [`start_camera`] does.
pub(super) fn begin_camera(
    participant: LocalParticipant,
    choice: CameraChoice,
    published: Option<CameraTrack>,
    wanted: Arc<StartWanted>,
) -> SyncWrapper<StartingCamera> {
    SyncWrapper::new(start_camera(participant, choice, published, wanted).boxed())
}

/// A camera whose capture has started.
pub(super) struct StartedCamera {
    /// The capture; held so that the camera runs.
    _capture: Capture,
    /// Gets why the camera stopped giving frames, when it does.
    stopped: StopReports,
    /// The camera that was chosen when the capture started.
    choice: CameraChoice,
    /// The feed the camera's frames go into.
    feed: VideoFeed,
    /// The published track the camera's frames go into.
    track: CameraTrack,
}

impl StartedCamera {
    /// The camera that was chosen when the capture started.
    pub(super) const fn choice(&self) -> &CameraChoice {
        &self.choice
    }

    /// The feed the camera's frames go into.
    pub(super) const fn feed(&self) -> &VideoFeed {
        &self.feed
    }

    /// The published track the camera's frames go into.
    pub(super) const fn track(&self) -> &CameraTrack {
        &self.track
    }

    /// Resolves with why the camera stopped giving frames, once it has.
    pub(super) fn poll_stopped(&mut self, cx: &mut Context<'_>) -> Poll<CameraError> {
        self.stopped.poll_next(cx)
    }
}

/// Why a capture stopped giving frames, from what captures it.
struct StopReports(UnboundedReceiver<CameraError>);

impl StopReports {
    /// Resolves with why the capture stopped, once it has. A capture that
    /// ended without saying why is lost.
    fn poll_next(&mut self, cx: &mut Context<'_>) -> Poll<CameraError> {
        self.0
            .poll_recv(cx)
            .map(|stopped| stopped.unwrap_or(CameraError::CaptureLost))
    }
}

/// Captures the camera `choice` stands for and sends it through
/// `participant` on `published`, or on a track it publishes when there is
/// none yet; each frame goes to the track and to the started camera's
/// feed. macOS is asked for the camera first when it hasn't been, and this
/// waits for the person's answer. A camera that stops being `wanted`
/// before it is captured never runs.
///
/// # Errors
///
/// Why the camera isn't captured, or why the backend has no track of it.
async fn start_camera(
    participant: LocalParticipant,
    choice: CameraChoice,
    published: Option<CameraTrack>,
    wanted: Arc<StartWanted>,
) -> Result<CameraStart, CameraUnsent> {
    match GuardedDevice::Camera.access().await {
        Access::Allowed => {}
        Access::Refused => return Err(CameraError::AccessRefused.into()),
        Access::Unanswered => return Err(CameraError::AccessUnanswered.into()),
        Access::NotAsked { text } => return Err(CameraError::AccessNotAsked { text }.into()),
    }
    // Turned off while macOS was asking: the camera never runs.
    if !wanted.get() {
        return Ok(CameraStart::TurnedOff);
    }
    let is_published = published.is_some();
    let track = published.unwrap_or_else(CameraTrack::new);
    let (report_stopped, stopped) = unbounded_channel();
    let source = track.source.clone();
    let (captured_choice, feed) = (choice.clone(), VideoFeed::new());
    let (shown, last_drawable) = (feed.clone(), AtomicBool::new(true));
    let report_unencoded = report_stopped.clone();
    // Opening a camera takes about a second.
    let capture = spawn_blocking(move || {
        // The connection may be gone by the time the encoder stops.
        let encoder = PictureEncoder::start_for_camera(source, move |error| drop(report_unencoded.send(error.into())))?;
        Capture::start(&captured_choice, move |event| match event {
            Captured::Frame(frame) => {
                encoder.send(frame.picture());
                match frame.surface() {
                    Some(surface) => {
                        last_drawable.store(true, Ordering::Relaxed);
                        shown.show(surface);
                    }
                    // Said once for a run of them.
                    None => {
                        if last_drawable.swap(false, Ordering::Relaxed) {
                            tracing::warn!("the camera's frames can't be drawn");
                        }
                    }
                }
            }
            // The connection may be gone by now.
            Captured::Stopped(error) => drop(report_stopped.send(error)),
        })
    })
    .await
    .map_err(|error| {
        // The task that opens the camera panicked or was cancelled.
        tracing::error!(%error, "the camera's capture ended while it started");
        CameraError::CaptureLost
    })??;
    // Turned off while the camera opened: dropping the capture stops it,
    // and nothing is published.
    if !wanted.get() {
        return Ok(CameraStart::TurnedOff);
    }
    if !is_published {
        // The track's frames arrive encoded, as one H.264 stream.
        let options = TrackPublishOptions {
            source: TrackSource::Camera,
            video_codec: VideoCodec::H264,
            video_encoder: VideoEncoderBackend::PreEncoded,
            simulcast: false,
            ..TrackPublishOptions::default()
        };
        participant
            .publish_track(LocalTrack::Video(track.track.clone()), options)
            .await
            .map_err(|error| camera_unsent(&error))?;
    }
    Ok(CameraStart::Started(StartedCamera {
        _capture: capture,
        stopped: StopReports(stopped),
        choice,
        feed,
        track,
    }))
}

/// Why the backend has no track of the camera, from `LiveKit`'s `error`:
/// a backend that gave no answer is unreachable, and one that answered is
/// kept in `LiveKit`'s words.
fn camera_unsent(error: &RoomError) -> CameraUnsent {
    if is_unanswered(error) {
        CameraUnsent::Unreachable
    } else {
        CameraUnsent::NotTaken {
            message: error.to_string(),
        }
    }
}

#[cfg(test)]
mod unit_tests {
    use core::future::poll_fn;

    use livekit::RoomError;
    use livekit::rtc_engine::EngineError;
    use livekit_signaling::SignalError;
    use loaf_core::calls::CameraError;
    use loaf_core::ports::media_engine::CameraUnsent;
    use tokio::sync::mpsc::unbounded_channel;

    use super::{Camera, StopReports, camera_unsent};

    /// A camera whose start is a number and whose capture is a name.
    type FakeCamera = Camera<u8, &'static str>;

    #[test]
    fn a_camera_turned_on_starts_and_wants_its_start() {
        let mut camera = FakeCamera::Off;

        camera.turn_on(|_| 1);

        assert!(matches!(camera, Camera::Starting { starting: 1, wanted: _ }));
        assert!(camera.wants_start());
    }

    #[test]
    fn a_start_is_told_when_its_camera_is_turned_off() {
        let mut told = None;
        let mut camera = FakeCamera::starting(|wanted| {
            told = Some(wanted);
            1
        });

        camera.turn_off();

        // The start goes on to its end, unwanted.
        assert!(matches!(camera, Camera::Starting { starting: 1, wanted: _ }));
        assert!(!camera.wants_start());
        assert!(!told.unwrap().get());
    }

    #[test]
    fn a_camera_turned_on_again_while_it_starts_keeps_that_start() {
        let mut camera = FakeCamera::starting(|_| 1);
        camera.turn_off();

        camera.turn_on(|_| 2);

        assert!(matches!(camera, Camera::Starting { starting: 1, wanted: _ }));
        assert!(camera.wants_start());
    }

    #[test]
    fn a_camera_that_is_on_is_not_started_again() {
        let mut camera = FakeCamera::On("FaceTime HD Camera");

        camera.turn_on(|_| 2);

        assert!(matches!(camera, Camera::On("FaceTime HD Camera")));
    }

    #[test]
    fn a_camera_turned_off_drops_its_capture() {
        let mut camera = FakeCamera::On("FaceTime HD Camera");

        camera.turn_off();

        assert!(matches!(camera, Camera::Off));
        assert!(!camera.wants_start());
    }

    #[test]
    fn a_backend_that_gives_no_answer_to_the_cameras_track_is_unreachable() {
        let silent = RoomError::Engine(EngineError::Signal(SignalError::Closed));

        assert_eq!(camera_unsent(&silent), CameraUnsent::Unreachable);
    }

    #[test]
    fn a_backend_that_refuses_the_cameras_track_is_kept_in_its_own_words() {
        assert_eq!(
            camera_unsent(&RoomError::TrackAlreadyPublished),
            CameraUnsent::NotTaken {
                message: RoomError::TrackAlreadyPublished.to_string()
            }
        );
    }

    #[tokio::test]
    async fn a_capture_that_stops_says_why() {
        let (report, stopped) = unbounded_channel();
        let mut stopped = StopReports(stopped);
        let unplugged = CameraError::Disconnected {
            camera: "FaceTime HD Camera".to_owned(),
        };

        report.send(unplugged.clone()).unwrap();

        assert_eq!(poll_fn(|cx| stopped.poll_next(cx)).await, unplugged);
    }

    #[tokio::test]
    async fn a_capture_that_ended_without_a_reason_is_lost() {
        let (report, stopped) = unbounded_channel::<CameraError>();
        let mut stopped = StopReports(stopped);

        drop(report);

        assert_eq!(poll_fn(|cx| stopped.poll_next(cx)).await, CameraError::CaptureLost);
    }
}
