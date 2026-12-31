//! The machine's cameras and their capture through `AVFoundation`, by the
//! capture in the `rust-sdks` fork, which captures at 1280 by 720.

use core::sync::atomic::{AtomicBool, Ordering};
use livekit::webrtc::camera_capture::{self, CameraCapture, CameraInfo, CaptureError, CaptureEvent, CapturedFrame};

use loaf_codecs::{CapturedPicture, PixelBuffer, PixelBufferError};
use loaf_core::calls::{Camera, CameraChoice, CameraError, CameraId, CameraStep, Cameras, SessionPart};

use super::Captured;
use crate::platform::pixels;

/// The machine's cameras as they are now, each known by its name.
#[must_use]
pub fn list() -> Cameras {
    listed(&camera_capture::cameras())
}

/// `cameras` as the core lists them, each known by its name, with the
/// system's default as it is now.
fn listed(cameras: &[CameraInfo]) -> Cameras {
    Cameras::new(
        cameras
            .iter()
            .map(|camera| Camera::new(camera.name.as_str(), camera.name.as_str()))
            .collect(),
        camera_capture::default_camera().map(|camera| CameraId::from(camera.name)),
    )
}

/// One frame a camera took: its pixel buffer, and the colour the camera
/// says its samples have.
pub struct CameraFrame(PixelBuffer);

impl TryFrom<CapturedFrame> for CameraFrame {
    type Error = PixelBufferError;

    /// The frame, when its buffer is NV12 and names its matrix.
    fn try_from(frame: CapturedFrame) -> Result<Self, PixelBufferError> {
        PixelBuffer::try_from(frame.pixel_buffer()).map(Self)
    }
}

impl CameraFrame {
    /// The frame as an encoder takes it, its pixels shared with it.
    #[must_use]
    pub fn picture(&self) -> CapturedPicture {
        CapturedPicture::PixelBuffer(self.0.clone())
    }

    /// The frame as GPUI draws it, its pixels shared with it; `None` for a
    /// frame in a format GPUI doesn't draw.
    #[must_use]
    pub fn surface(&self) -> Option<gpui::SurfaceSource> {
        let matrix = pixels::yuv_matrix(self.0.colour().matrix);
        gpui::SurfaceSource::drawable(self.0.clone().into(), matrix, gpui::VideoRotation::None)
    }
}

/// The kind of picture a camera gives when its pixel buffers are refused
/// for `error`, as [`CameraError::WrongFormat`] names it.
#[expect(
    clippy::big_endian_bytes,
    reason = "a pixel format's four characters are its bytes, the first the highest"
)]
fn format_refused(error: &PixelBufferError) -> String {
    match error {
        PixelBufferError::NotNv12 { format } => String::from_utf8_lossy(&format.to_be_bytes()).into_owned(),
        PixelBufferError::NoMatrix => "unlabelled YUV".to_owned(),
        PixelBufferError::MatrixNotDrawn { name } => format!("{name} YUV"),
    }
}

/// A camera being captured. Dropping it stops the camera.
pub struct Capture {
    /// The capture; held so that the camera runs.
    _capture: CameraCapture,
}

impl Capture {
    /// Starts capturing the camera `choice` stands for: the chosen one
    /// when the machine has it, the system's default otherwise. `on_event`
    /// gets each frame and, once, why the camera stopped. This takes about
    /// a second: call it off the thread that draws.
    ///
    /// # Errors
    ///
    /// [`CameraError::NoCamera`] when the machine has no camera, and
    /// otherwise why the camera couldn't be opened.
    pub fn start(
        choice: &CameraChoice,
        on_event: impl Fn(Captured) + Send + Sync + 'static,
    ) -> Result<Self, CameraError> {
        let cameras = camera_capture::cameras();
        let camera = listed(&cameras)
            .chosen_index(choice)
            .and_then(|index| cameras.get(index))
            .ok_or(CameraError::NoCamera)?;
        let stopped = camera.name.clone();
        let is_refused = AtomicBool::new(false);
        let capture = CameraCapture::start(&camera.unique_id, move |event| {
            on_event(match event {
                CaptureEvent::Frame(frame) => match CameraFrame::try_from(frame) {
                    Ok(frame) => Captured::Frame(frame),
                    // Reported once: every frame after it is the same.
                    Err(_) if is_refused.swap(true, Ordering::Relaxed) => return,
                    Err(error) => Captured::Stopped(CameraError::WrongFormat {
                        camera: stopped.clone(),
                        format: format_refused(&error),
                    }),
                },
                CaptureEvent::Stopped(error) => Captured::Stopped(
                    Failure {
                        camera: &stopped,
                        step: CameraStep::Capture,
                        error,
                    }
                    .into(),
                ),
            });
        })
        .map_err(|error| Failure {
            camera: &camera.name,
            step: CameraStep::Open,
            error,
        })?;
        Ok(Self { _capture: capture })
    }
}

/// A camera that isn't captured.
struct Failure<'camera> {
    /// The camera's name.
    camera: &'camera str,
    /// What it was being asked to do.
    step: CameraStep,
    /// Why it isn't captured, as the capture has it.
    error: CaptureError,
}

impl From<Failure<'_>> for CameraError {
    /// Why the camera isn't captured, as the core names it. A camera that
    /// is gone when it is opened was disconnected since it was listed.
    fn from(failure: Failure<'_>) -> Self {
        let camera = failure.camera.to_owned();
        match failure.error {
            CaptureError::Refused => Self::AccessRefused,
            CaptureError::InUse => Self::InUse { camera },
            CaptureError::Disconnected | CaptureError::NotFound { unique_id: _ } => Self::Disconnected { camera },
            CaptureError::InputRefused => Self::SessionRefused {
                camera,
                part: SessionPart::Input,
            },
            CaptureError::OutputRefused => Self::SessionRefused {
                camera,
                part: SessionPart::Output,
            },
            CaptureError::StoppedWithoutError => Self::StoppedWithoutError { camera },
            CaptureError::Other { domain, code, message } => Self::Failed {
                camera,
                step: failure.step,
                code: format!("{domain} error {code}"),
                text: message,
            },
        }
    }
}

#[cfg(test)]
mod unit_tests {
    use super::*;

    /// Why the built-in camera isn't captured after `error` at `step`.
    fn failed(step: CameraStep, error: CaptureError) -> CameraError {
        Failure {
            camera: "FaceTime HD Camera",
            step,
            error,
        }
        .into()
    }

    #[test]
    fn a_camera_that_cant_be_captured_is_named() {
        let camera = "FaceTime HD Camera".to_owned();

        assert_eq!(
            failed(CameraStep::Open, CaptureError::InUse),
            CameraError::InUse { camera: camera.clone() }
        );
        assert_eq!(
            failed(CameraStep::Capture, CaptureError::Disconnected),
            CameraError::Disconnected { camera }
        );
    }

    #[test]
    fn a_camera_that_is_gone_when_it_is_opened_was_disconnected() {
        let gone = CaptureError::NotFound {
            unique_id: "0x1420000005ac8600".to_owned(),
        };

        assert_eq!(
            failed(CameraStep::Open, gone),
            CameraError::Disconnected {
                camera: "FaceTime HD Camera".to_owned(),
            }
        );
    }

    #[test]
    fn a_failure_with_no_variant_keeps_its_step_code_and_text() {
        let unknown = CaptureError::Other {
            domain: "AVFoundationErrorDomain".to_owned(),
            code: -11800,
            message: "The operation could not be completed".to_owned(),
        };

        assert_eq!(
            failed(CameraStep::Capture, unknown),
            CameraError::Failed {
                camera: "FaceTime HD Camera".to_owned(),
                step: CameraStep::Capture,
                code: "AVFoundationErrorDomain error -11800".to_owned(),
                text: "The operation could not be completed".to_owned(),
            }
        );
    }

    #[test]
    fn a_session_that_refuses_the_cameras_input_or_output_says_which() {
        let refused = |part| CameraError::SessionRefused {
            camera: "FaceTime HD Camera".to_owned(),
            part,
        };
        assert_eq!(
            failed(CameraStep::Open, CaptureError::InputRefused),
            refused(SessionPart::Input)
        );
        assert_eq!(
            failed(CameraStep::Open, CaptureError::OutputRefused),
            refused(SessionPart::Output)
        );
    }

    #[test]
    fn a_session_that_stops_with_no_error_stopped_without_one() {
        assert!(matches!(
            failed(CameraStep::Capture, CaptureError::StoppedWithoutError),
            CameraError::StoppedWithoutError { camera: _ }
        ));
    }

    #[test]
    fn a_camera_the_system_refuses_is_refused() {
        assert_eq!(
            failed(CameraStep::Open, CaptureError::Refused),
            CameraError::AccessRefused
        );
    }
}
