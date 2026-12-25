//! This device's camera on a connection.

use alloc::sync::Arc;
use core::mem;
use core::task::{Context, Poll};
use std::sync::Mutex;

use futures_util::FutureExt as _;
use futures_util::future::BoxFuture;
use livekit::RoomError;
use livekit::options::TrackPublishOptions;
use livekit::participant::LocalParticipant;
use livekit::track::{LocalTrack, LocalVideoTrack, TrackSource};
use livekit::webrtc::video_source::native::NativeVideoSource;
use livekit::webrtc::video_source::{RtcVideoSource, VideoResolution};
use loaf_core::calls::{CameraChoice, CameraError};
use loaf_core::ports::media_engine::{CameraUnsent, MediaError};
use sync_wrapper::SyncWrapper;
use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};
use tokio::task::spawn_blocking;

use super::{Mutable, lock, media_error};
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
    /// A track with no frames yet. Needs a Tokio runtime.
    fn new() -> Self {
        let source = NativeVideoSource::new(CAMERA_SIZE, false);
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

/// Whether the camera is on, and its track once it was published: the two
/// change together, so the track is never sent while the camera is off.
pub(super) struct CameraSwitch<Track = CameraTrack> {
    /// Whether it is on, and the published track.
    state: Mutex<SwitchState<Track>>,
}

/// What a [`CameraSwitch`] holds.
struct SwitchState<Track> {
    /// Whether the camera is on.
    is_on: bool,
    /// The track that was published; `None` before the first.
    track: Option<Track>,
}

impl<Track> Default for CameraSwitch<Track> {
    fn default() -> Self {
        Self {
            state: Mutex::new(SwitchState {
                is_on: false,
                track: None,
            }),
        }
    }
}

impl<Track: Mutable + Clone> CameraSwitch<Track> {
    /// Turns the camera on; its track is sent once its capture has started.
    pub(super) fn turn_on(&self) {
        lock(&self.state).is_on = true;
    }

    /// Turns the camera off: its track stops being sent now.
    pub(super) fn turn_off(&self) {
        let mut state = lock(&self.state);
        state.is_on = false;
        if let Some(track) = &state.track {
            track.set_muted(true);
        }
    }

    /// Whether the camera is on.
    pub(super) fn is_on(&self) -> bool {
        lock(&self.state).is_on
    }

    /// The track that was published; `None` before the first.
    pub(super) fn published(&self) -> Option<Track> {
        lock(&self.state).track.clone()
    }

    /// Keeps `track`, whose capture has started, as the camera's: it is
    /// sent while the camera is on and not sent while it is off.
    pub(super) fn keep_track(&self, track: Track) {
        let mut state = lock(&self.state);
        track.set_muted(!state.is_on);
        state.track = Some(track);
    }

    /// Forgets the track, which the backend no longer has: the camera's
    /// next start publishes one anew.
    pub(super) fn forget_track(&self) {
        lock(&self.state).track = None;
    }
}

/// A camera being started: `None` when it was turned off meanwhile.
pub(super) type StartingCamera = BoxFuture<'static, Result<Option<StartedCamera>, CameraUnsent>>;

/// This device's camera on a connection.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) enum Camera<Starting = SyncWrapper<StartingCamera>, Started = SyncWrapper<StartedCamera>> {
    /// It is off, and nothing of it runs.
    #[default]
    Off,
    /// Its capture is starting.
    Starting(Starting),
    /// It was turned off while it started. The start runs to its end, so
    /// that a track it publishes is kept, and what it captured is dropped.
    Ending(Starting),
    /// It is captured and sent.
    On(Started),
}

impl<Starting, Started> Camera<Starting, Started> {
    /// Turns the camera on: `start` starts a capture unless one is
    /// starting or runs. A start that was ending is wanted again.
    pub(super) fn turn_on(&mut self, start: impl FnOnce() -> Starting) {
        *self = match mem::take(self) {
            Self::Off => Self::Starting(start()),
            Self::Starting(starting) | Self::Ending(starting) => Self::Starting(starting),
            on @ Self::On(_) => on,
        };
    }

    /// Turns the camera off: a capture that runs is dropped, and one
    /// that is starting ends when it has started.
    pub(super) fn turn_off(&mut self) {
        *self = match mem::take(self) {
            Self::Starting(starting) | Self::Ending(starting) => Self::Ending(starting),
            Self::Off | Self::On(_) => Self::Off,
        };
    }
}

/// Starts capturing the camera `choice` stands for and sending it through
/// `participant`, as [`start_camera`] does.
pub(super) fn begin_camera(
    participant: LocalParticipant,
    choice: CameraChoice,
    switch: Arc<CameraSwitch>,
) -> SyncWrapper<StartingCamera> {
    SyncWrapper::new(start_camera(participant, choice, switch).boxed())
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
/// `participant`, publishing its track the first time; each frame goes to
/// the track and to the started camera's feed. macOS is asked for the
/// camera first when it hasn't been, and this waits for the person's
/// answer. `None` when the camera was turned off meanwhile: nothing is
/// captured then.
///
/// # Errors
///
/// Why the camera isn't captured, or why the backend has no track of it.
async fn start_camera(
    participant: LocalParticipant,
    choice: CameraChoice,
    switch: Arc<CameraSwitch>,
) -> Result<Option<StartedCamera>, CameraUnsent> {
    match GuardedDevice::Camera.access().await {
        Access::Allowed => {}
        Access::Refused => return Err(CameraError::AccessRefused.into()),
        Access::NotAsked { text } => return Err(CameraError::AccessNotAsked { text }.into()),
    }
    // Turned off while macOS was asking: the camera never runs.
    if !switch.is_on() {
        return Ok(None);
    }
    let published = switch.published();
    let camera = published.clone().unwrap_or_else(CameraTrack::new);
    let (report_stopped, stopped) = unbounded_channel();
    let source = camera.source.clone();
    let (captured_choice, feed) = (choice.clone(), VideoFeed::new());
    let shown = feed.clone();
    // Opening a camera takes about a second.
    let capture = spawn_blocking(move || {
        Capture::start(&captured_choice, move |event| match event {
            Captured::Frame(frame) => {
                frame.send_to(&source);
                if let Some(surface) = frame.surface() {
                    shown.show(surface);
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
    if !switch.is_on() {
        return Ok(None);
    }
    if published.is_none() {
        let options = TrackPublishOptions {
            source: TrackSource::Camera,
            ..TrackPublishOptions::default()
        };
        participant
            .publish_track(LocalTrack::Video(camera.track.clone()), options)
            .await
            .map_err(|error| camera_unsent(&error))?;
    }
    switch.keep_track(camera);
    Ok(switch.is_on().then_some(StartedCamera {
        _capture: capture,
        stopped: StopReports(stopped),
        choice,
        feed,
    }))
}

/// Why the backend has no track of the camera, from `LiveKit`'s `error`:
/// a backend that gave no answer is unreachable, and one that answered is
/// kept in `LiveKit`'s words.
fn camera_unsent(error: &RoomError) -> CameraUnsent {
    match media_error(error) {
        MediaError::Unreachable => CameraUnsent::Unreachable,
        MediaError::Other { message }
        | MediaError::NoAudioOutput { message }
        | MediaError::NoAudioInput { message } => CameraUnsent::NotTaken { message },
        refused @ MediaError::MicrophoneRefused => CameraUnsent::NotTaken {
            message: refused.to_string(),
        },
    }
}

#[cfg(test)]
mod unit_tests {
    use alloc::sync::Arc;
    use std::sync::Mutex;

    use core::future::poll_fn;

    use loaf_core::calls::CameraError;
    use tokio::sync::mpsc::unbounded_channel;

    use super::super::{Mutable, lock};
    use super::{Camera, CameraSwitch, StopReports};

    /// A track that keeps whether it was muted last.
    #[derive(Clone, Default)]
    struct FakeTrack(Arc<Mutex<Option<bool>>>);

    impl Mutable for FakeTrack {
        fn set_muted(&self, muted: bool) {
            *lock(&self.0) = Some(muted);
        }
    }

    impl FakeTrack {
        /// Whether it was muted last; `None` when it never was told.
        fn muted(&self) -> Option<bool> {
            *lock(&self.0)
        }
    }

    #[test]
    fn a_camera_turned_off_before_its_capture_started_is_not_sent() {
        let camera = CameraSwitch::default();
        let track = FakeTrack::default();
        camera.turn_on();
        camera.turn_off();

        camera.keep_track(track.clone());

        assert_eq!(track.muted(), Some(true));
    }

    #[test]
    fn a_camera_that_is_on_when_its_capture_started_is_sent() {
        let camera = CameraSwitch::default();
        let track = FakeTrack::default();
        camera.turn_on();

        camera.keep_track(track.clone());

        assert_eq!(track.muted(), Some(false));
    }

    #[test]
    fn turning_the_camera_off_stops_sending_its_track() {
        let camera = CameraSwitch::default();
        let track = FakeTrack::default();
        camera.turn_on();
        camera.keep_track(track.clone());

        camera.turn_off();

        assert_eq!(track.muted(), Some(true));
        assert!(!camera.is_on());
    }

    #[test]
    fn a_camera_turned_on_again_keeps_the_track_it_published() {
        let camera = CameraSwitch::default();
        let track = FakeTrack::default();
        camera.turn_on();
        camera.keep_track(track);
        camera.turn_off();

        camera.turn_on();

        // Still muted: it is sent again once its capture has started.
        assert_eq!(camera.published().and_then(|track| track.muted()), Some(true));
    }

    /// A camera whose start is a number and whose capture is a name.
    type FakeCamera = Camera<u8, &'static str>;

    #[test]
    fn a_camera_turned_on_starts() {
        let mut camera = FakeCamera::Off;

        camera.turn_on(|| 1);

        assert_eq!(camera, Camera::Starting(1));
    }

    #[test]
    fn a_camera_turned_off_while_it_starts_lets_the_start_end() {
        let mut camera = FakeCamera::Starting(1);

        camera.turn_off();

        assert_eq!(camera, Camera::Ending(1));
    }

    #[test]
    fn a_camera_turned_on_again_while_its_start_ends_keeps_that_start() {
        let mut camera = FakeCamera::Ending(1);

        camera.turn_on(|| 2);

        assert_eq!(camera, Camera::Starting(1));
    }

    #[test]
    fn a_camera_that_is_on_is_not_started_again() {
        let mut camera = FakeCamera::On("FaceTime HD Camera");

        camera.turn_on(|| 2);

        assert_eq!(camera, Camera::On("FaceTime HD Camera"));
    }

    #[test]
    fn a_camera_turned_off_drops_its_capture() {
        let mut camera = FakeCamera::On("FaceTime HD Camera");

        camera.turn_off();

        assert_eq!(camera, Camera::Off);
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
