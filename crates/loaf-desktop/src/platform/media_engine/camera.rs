//! This device's camera on a connection.

use alloc::sync::Arc;
use core::task::{Context, Poll};
use std::sync::Mutex;

use livekit::options::TrackPublishOptions;
use livekit::participant::LocalParticipant;
use livekit::track::{LocalTrack, LocalVideoTrack, TrackSource};
use livekit::webrtc::video_source::native::NativeVideoSource;
use livekit::webrtc::video_source::{RtcVideoSource, VideoResolution};
use loaf_core::calls::CameraChoice;
use loaf_core::ports::media_engine::MediaError;
use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};
use tokio::task::spawn_blocking;

use super::{Mutable, lock};
use crate::platform::camera::{Capture, Captured};
use crate::platform::camera_access::{CameraAccess, camera_access, request_camera_access};
use crate::ui::video::VideoFeed;

/// The name `LiveKit` knows the camera's track by.
const CAMERA_TRACK: &str = "camera";

/// The size the camera's track is made for; the capture asks the camera
/// for the same.
const CAMERA_SIZE: VideoResolution = VideoResolution {
    width: 1280,
    height: 720,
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
    state: Mutex<(bool, Option<Track>)>,
}

impl<Track> Default for CameraSwitch<Track> {
    fn default() -> Self {
        Self {
            state: Mutex::new((false, None)),
        }
    }
}

impl<Track: Mutable + Clone> CameraSwitch<Track> {
    /// Turns the camera on; its track is sent once its capture has started.
    pub(super) fn turn_on(&self) {
        lock(&self.state).0 = true;
    }

    /// Turns the camera off: its track stops being sent now.
    pub(super) fn turn_off(&self) {
        let mut state = lock(&self.state);
        state.0 = false;
        if let Some(track) = &state.1 {
            track.set_muted(true);
        }
    }

    /// Whether the camera is on.
    pub(super) fn is_on(&self) -> bool {
        lock(&self.state).0
    }

    /// The track that was published; `None` before the first.
    pub(super) fn published(&self) -> Option<Track> {
        lock(&self.state).1.clone()
    }

    /// Makes `track`, whose capture has started, the camera's: sent when
    /// the camera is still on, which is what this returns, and not sent
    /// when it was turned off meanwhile.
    pub(super) fn send(&self, track: Track) -> bool {
        let mut state = lock(&self.state);
        track.set_muted(!state.0);
        state.1 = Some(track);
        state.0
    }

    /// Forgets the track, which the backend no longer has: the camera's
    /// next start publishes one anew.
    pub(super) fn forget_track(&self) {
        lock(&self.state).1 = None;
    }
}

/// A camera whose capture has started.
pub(super) struct StartedCamera {
    /// The capture; dropping it stops the camera.
    #[expect(dead_code, reason = "held so that the camera runs")]
    capture: Capture,
    /// Gets why the camera stopped giving frames, when it does.
    stopped: UnboundedReceiver<MediaError>,
    /// The camera that was chosen when the capture started.
    choice: CameraChoice,
}

impl StartedCamera {
    /// The camera that was chosen when the capture started.
    pub(super) const fn choice(&self) -> &CameraChoice {
        &self.choice
    }

    /// Why the camera stopped giving frames, once it has.
    pub(super) fn poll_stopped(&mut self, cx: &mut Context<'_>) -> Poll<Option<MediaError>> {
        self.stopped.poll_recv(cx)
    }
}

/// Captures the camera `choice` stands for and sends it through
/// `participant`, publishing its track the first time; each frame goes to
/// the track and to `feed`. macOS is asked for the camera first when it
/// hasn't been, and this waits for the person's answer. `None` when the
/// camera was turned off meanwhile: nothing is captured then.
///
/// # Errors
///
/// [`MediaError::CameraRefused`] when the operating system refuses the
/// camera; [`MediaError::NoCamera`] when the machine has no camera;
/// [`MediaError::CameraFailed`] when it can't be opened; [`MediaError::Other`] when the backend refuses the
/// track.
pub(super) async fn start_camera(
    participant: LocalParticipant,
    choice: CameraChoice,
    switch: Arc<CameraSwitch>,
    feed: VideoFeed,
) -> Result<Option<StartedCamera>, MediaError> {
    let access = match camera_access() {
        CameraAccess::NotAsked => request_camera_access().await,
        known @ (CameraAccess::Allowed | CameraAccess::Refused) => known,
    };
    if access != CameraAccess::Allowed {
        return Err(MediaError::CameraRefused);
    }
    // Turned off while macOS was asking: the camera never runs.
    if !switch.is_on() {
        return Ok(None);
    }
    let published = switch.published();
    let camera = published.clone().unwrap_or_else(CameraTrack::new);
    let (report_stopped, stopped) = unbounded_channel();
    let source = camera.source.clone();
    let captured_choice = choice.clone();
    // Opening a camera takes about a second.
    let capture = spawn_blocking(move || {
        Capture::start(&captured_choice, move |event| match event {
            Captured::Frame(frame) => {
                frame.send_to(&source);
                if let Some(drawn) = frame.drawn() {
                    feed.show(drawn);
                }
            }
            // The connection may be gone by now.
            Captured::Stopped(error) => drop(report_stopped.send(error)),
        })
    })
    .await
    .map_err(|error| MediaError::Other {
        message: error.to_string(),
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
            .map_err(|error| MediaError::Other {
                message: error.to_string(),
            })?;
    }
    Ok(switch.send(camera).then_some(StartedCamera {
        capture,
        stopped,
        choice,
    }))
}

#[cfg(test)]
mod unit_tests {
    use alloc::sync::Arc;
    use std::sync::Mutex;

    use super::super::{Mutable, lock};
    use super::CameraSwitch;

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

        assert!(!camera.send(track.clone()));

        assert_eq!(track.muted(), Some(true));
    }

    #[test]
    fn a_camera_that_is_on_when_its_capture_started_is_sent() {
        let camera = CameraSwitch::default();
        let track = FakeTrack::default();
        camera.turn_on();

        assert!(camera.send(track.clone()));

        assert_eq!(track.muted(), Some(false));
    }

    #[test]
    fn turning_the_camera_off_stops_sending_its_track() {
        let camera = CameraSwitch::default();
        let track = FakeTrack::default();
        camera.turn_on();
        camera.send(track.clone());

        camera.turn_off();

        assert_eq!(track.muted(), Some(true));
        assert!(!camera.is_on());
    }

    #[test]
    fn a_camera_turned_on_again_keeps_the_track_it_published() {
        let camera = CameraSwitch::default();
        let track = FakeTrack::default();
        camera.turn_on();
        camera.send(track);
        camera.turn_off();

        camera.turn_on();

        // Still muted: it is sent again once its capture has started.
        assert_eq!(camera.published().and_then(|track| track.muted()), Some(true));
    }

    #[test]
    fn a_track_the_backend_dropped_is_published_anew() {
        let camera = CameraSwitch::default();
        camera.turn_on();
        camera.send(FakeTrack::default());

        camera.forget_track();

        assert!(camera.published().is_none());
    }
}
