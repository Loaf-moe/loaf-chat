//! Screen capture through `ScreenCaptureKit` and the system's picker, by
//! the capture in the `rust-sdks` fork. The system's picker needs no
//! Screen Recording permission.

use core::sync::atomic::{AtomicBool, Ordering};

use livekit::webrtc::screen_capture::{self, CaptureFailure, CaptureLimits, CapturedFrame};
pub use livekit::webrtc::screen_capture::{SOUND_CHANNELS, SOUND_RATE};
use loaf_codecs::{CapturedPicture, HARDWARE_ENCODED_SIDE, PixelBuffer, PixelBufferError};
use loaf_core::calls::{ScreenSharing, ShareError, ShareQuality, ShareStep};

use super::{CaptureEnd, CaptureEvent};
use crate::platform::pixels;
use crate::ui::video::VideoFeed;

/// Whether this system's screen can be shared.
pub const SCREEN_SHARING: ScreenSharing = ScreenSharing::Available;

/// One frame of the shared content: its pixel buffer, and the colour the
/// capture says its samples have.
pub struct ScreenFrame(PixelBuffer);

impl TryFrom<CapturedFrame> for ScreenFrame {
    type Error = PixelBufferError;

    /// The frame, when its buffer is NV12 and names its matrix.
    fn try_from(frame: CapturedFrame) -> Result<Self, PixelBufferError> {
        PixelBuffer::try_from(frame.pixel_buffer()).map(Self)
    }
}

impl ScreenFrame {
    /// The frame as GPUI draws it on any feed, its pixels shared with it;
    /// `None` for a frame in a format GPUI doesn't draw.
    #[must_use]
    pub fn surface_on(&self, _feed: &VideoFeed) -> Option<gpui::SurfaceSource> {
        let matrix = pixels::yuv_matrix(self.0.colour().matrix);
        gpui::SurfaceSource::drawable(self.0.clone().into(), matrix, gpui::VideoRotation::None)
    }

    /// The frame's picture as an encoder takes it, its pixels shared with
    /// it.
    #[must_use]
    pub fn into_picture(self) -> CapturedPicture {
        CapturedPicture::PixelBuffer(self.0)
    }
}

/// A screen, window or application being picked or captured.
pub struct ScreenCapture(screen_capture::ScreenCapture);

impl ScreenCapture {
    /// Shows the system's picker and captures what the person picks at
    /// `quality`, with its sound and the cursor. `on_event` gets
    /// [`CaptureEvent::Sized`] once the first pick is captured, then frames
    /// and sound, and [`CaptureEvent::Ended`] once.
    pub fn pick(
        quality: ShareQuality,
        on_event: impl for<'sound> Fn(CaptureEvent<'sound>) + Send + Sync + 'static,
    ) -> Self {
        let is_over = AtomicBool::new(false);
        Self(screen_capture::ScreenCapture::pick(limits_of(quality), move |event| {
            if let Some(event) = taken(CaptureEvent::try_from(event), &is_over) {
                on_event(event);
            }
        }))
    }

    /// Shows the picker again; what is picked replaces the content and the
    /// capture goes on.
    pub fn pick_again(&self) {
        self.0.pick_again();
    }

    /// Captures at `quality` from here on.
    pub fn set_quality(&self, quality: ShareQuality) {
        self.0.set_limits(limits_of(quality));
    }

    /// Stops the capture.
    pub fn stop(self) {
        drop(self.0);
    }
}

/// What the app is told of one thing a capture reported: the event
/// itself, and for a frame no encoder takes, that the share has failed.
/// After that, which sets `is_over`, it is told nothing more.
fn taken<'sound>(
    event: Result<CaptureEvent<'sound>, PixelBufferError>,
    is_over: &AtomicBool,
) -> Option<CaptureEvent<'sound>> {
    if is_over.load(Ordering::Relaxed) {
        return None;
    }
    Some(event.unwrap_or_else(|refused| {
        is_over.store(true, Ordering::Relaxed);
        CaptureEvent::Ended(CaptureEnd::Failed(ShareError::NotEncoded {
            text: refused.to_string(),
        }))
    }))
}

/// The capture's limits that give `quality`, with no side longer than the
/// hardware encodes.
fn limits_of(quality: ShareQuality) -> CaptureLimits {
    CaptureLimits {
        max_height: quality.resolution.rows().map(u32::from),
        max_side: Some(HARDWARE_ENCODED_SIDE),
        frames_a_second: u32::from(quality.frame_rate.frames_a_second()),
    }
}

impl<'sound> TryFrom<screen_capture::CaptureEvent<'sound>> for CaptureEvent<'sound> {
    type Error = PixelBufferError;

    /// What the fork's capture reported, as the app takes it.
    ///
    /// # Errors
    ///
    /// Why a frame's pixel buffer isn't one an encoder takes.
    fn try_from(event: screen_capture::CaptureEvent<'sound>) -> Result<Self, PixelBufferError> {
        Ok(match event {
            screen_capture::CaptureEvent::Sized { width, height } => Self::Sized { width, height },
            screen_capture::CaptureEvent::Frame(frame) => Self::Frame(ScreenFrame::try_from(frame)?),
            screen_capture::CaptureEvent::Sound(samples) => Self::Sound(samples),
            screen_capture::CaptureEvent::Ended(end) => Self::Ended(end.into()),
        })
    }
}

impl From<screen_capture::CaptureEnd> for CaptureEnd {
    /// A picker closed with nothing picked and a capture stopped from the
    /// system's controls are both the person's doing; a failure is the
    /// system's, kept whole.
    fn from(end: screen_capture::CaptureEnd) -> Self {
        match end {
            screen_capture::CaptureEnd::NotPicked | screen_capture::CaptureEnd::ByPerson => Self::ByPerson,
            screen_capture::CaptureEnd::Failed(CaptureFailure {
                step,
                domain,
                code,
                message,
            }) => Self::Failed(ShareError::Failed {
                step: match step {
                    screen_capture::CaptureStep::Pick => ShareStep::Pick,
                    screen_capture::CaptureStep::Start => ShareStep::Start,
                    screen_capture::CaptureStep::Capture => ShareStep::Capture,
                },
                domain,
                code,
                text: message,
            }),
        }
    }
}

#[cfg(test)]
mod unit_tests {
    use super::*;

    #[test]
    fn a_failure_keeps_its_step_domain_code_and_text() {
        let failure = CaptureFailure {
            step: screen_capture::CaptureStep::Capture,
            domain: "com.apple.ScreenCaptureKit.SCStreamErrorDomain".to_owned(),
            code: -3805,
            message: "The stream was interrupted".to_owned(),
        };

        assert_eq!(
            CaptureEnd::from(screen_capture::CaptureEnd::Failed(failure)),
            CaptureEnd::Failed(ShareError::Failed {
                step: ShareStep::Capture,
                domain: "com.apple.ScreenCaptureKit.SCStreamErrorDomain".to_owned(),
                code: -3805,
                text: "The stream was interrupted".to_owned(),
            })
        );
    }

    #[test]
    fn a_frame_no_encoder_takes_fails_the_share_once_and_nothing_follows() {
        let is_over = AtomicBool::new(false);

        let first = taken(Err(PixelBufferError::NoMatrix), &is_over);
        let again = taken(Err(PixelBufferError::NoMatrix), &is_over);
        let later = taken(Ok(CaptureEvent::Ended(CaptureEnd::ByPerson)), &is_over);

        let Some(CaptureEvent::Ended(CaptureEnd::Failed(ShareError::NotEncoded { text }))) = first else {
            panic!("the share didn't fail");
        };
        assert_eq!(text, PixelBufferError::NoMatrix.to_string());
        assert!(again.is_none() && later.is_none());
    }

    #[test]
    fn what_a_capture_reports_is_passed_on_while_its_frames_are_taken() {
        let is_over = AtomicBool::new(false);

        let passed = taken(Ok(CaptureEvent::Ended(CaptureEnd::ByPerson)), &is_over);

        assert!(matches!(passed, Some(CaptureEvent::Ended(CaptureEnd::ByPerson))));
    }

    #[test]
    fn a_picker_closed_with_nothing_picked_was_ended_by_the_person() {
        assert_eq!(
            CaptureEnd::from(screen_capture::CaptureEnd::NotPicked),
            CaptureEnd::ByPerson
        );
        assert_eq!(
            CaptureEnd::from(screen_capture::CaptureEnd::ByPerson),
            CaptureEnd::ByPerson
        );
    }
}
