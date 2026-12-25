//! The machine's cameras and their capture through `AVFoundation`, by the
//! capture in the `rust-sdks` fork.

use livekit::webrtc::camera_capture::{self, CameraCapture, CameraInfo, CaptureError, CaptureEvent, CapturedFrame};
use livekit::webrtc::video_frame::{VideoFrame, VideoRotation};
use livekit::webrtc::video_source::native::NativeVideoSource;
use loaf_core::calls::{Camera, CameraChoice, CameraId, Cameras};
use loaf_core::ports::media_engine::MediaError;

use super::Captured;

/// The machine's cameras as they are now, each known by its name.
#[must_use]
pub fn list() -> Cameras {
    cameras_of(&camera_capture::cameras())
}

/// `cameras` as the core lists them, each known by its name, with the
/// system's default.
fn cameras_of(cameras: &[CameraInfo]) -> Cameras {
    Cameras {
        cameras: cameras
            .iter()
            .map(|camera| Camera {
                id: CameraId::from(camera.name.clone()),
                name: camera.name.clone(),
            })
            .collect(),
        default: camera_capture::default_camera().map(|camera| camera.name),
    }
}

/// One frame a camera took.
pub struct CameraFrame(CapturedFrame);

impl CameraFrame {
    /// Hands the frame to `source` to encode and send; the frame's pixels
    /// are shared with it.
    pub fn send_to(&self, source: &NativeVideoSource) {
        source.capture_frame(&VideoFrame {
            rotation: VideoRotation::VideoRotation0,
            timestamp_us: self.0.timestamp_us(),
            frame_metadata: None,
            buffer: self.0.native_buffer(),
        });
    }

    /// The frame as GPUI draws it, its pixels shared with it; `None` for a
    /// frame in a format GPUI doesn't draw.
    #[must_use]
    pub fn drawn(&self) -> Option<gpui::SurfaceSource> {
        gpui::SurfaceSource::drawable(self.0.pixel_buffer())
    }
}

/// A camera being captured. Dropping it stops the camera.
pub struct Capture(#[expect(dead_code, reason = "held so that the camera runs")] CameraCapture);

impl Capture {
    /// Starts capturing the camera `choice` stands for at 1280 by 720: the
    /// chosen one when the machine has it, the system's default otherwise.
    /// `on_event` gets each frame and, once, why the camera stopped. This
    /// takes about a second: call it off the thread that draws.
    ///
    /// # Errors
    ///
    /// [`MediaError::NoCamera`] when the machine has no camera;
    /// [`MediaError::CameraFailed`] when the camera can't be opened;
    /// [`MediaError::CameraRefused`] when the operating system refuses this
    /// app the camera.
    pub fn start(
        choice: &CameraChoice,
        on_event: impl Fn(Captured) + Send + Sync + 'static,
    ) -> Result<Self, MediaError> {
        let cameras = camera_capture::cameras();
        let camera = cameras_of(&cameras)
            .chosen(choice)
            .and_then(|chosen| cameras.iter().find(|camera| camera.name == chosen.name))
            .ok_or(MediaError::NoCamera)?;
        let name = camera.name.clone();
        let stopped_name = name.clone();
        CameraCapture::start(&camera.unique_id, move |event| {
            on_event(match event {
                CaptureEvent::Frame(frame) => Captured::Frame(CameraFrame(frame)),
                CaptureEvent::Stopped(error) => Captured::Stopped(camera_error(&stopped_name, &error)),
            });
        })
        .map(Self)
        .map_err(|error| camera_error(&name, &error))
    }
}

/// Why the camera `name` isn't captured, from the capture's `error`.
fn camera_error(name: &str, error: &CaptureError) -> MediaError {
    let message = match error {
        CaptureError::Refused => return MediaError::CameraRefused,
        CaptureError::InUse => format!("{name} is in use by another app."),
        CaptureError::Disconnected => format!("{name} was disconnected."),
        CaptureError::NotFound { unique_id: _ } => format!("{name} isn't connected."),
        CaptureError::Other { code, message } => {
            format!(
                "{name} failed: {} (AVFoundation error {code}).",
                message.trim_end_matches('.')
            )
        }
    };
    MediaError::CameraFailed { message }
}

#[cfg(test)]
mod unit_tests {
    use super::*;

    #[test]
    fn a_camera_that_cant_be_captured_is_named() {
        assert_eq!(
            camera_error("FaceTime HD Camera", &CaptureError::InUse),
            MediaError::CameraFailed {
                message: "FaceTime HD Camera is in use by another app.".to_owned(),
            }
        );
        assert_eq!(
            camera_error("FaceTime HD Camera", &CaptureError::Refused),
            MediaError::CameraRefused
        );
    }
}
