//! Screen capture through `ScreenCaptureKit` and the system's picker, by
//! the capture in the `rust-sdks` fork. The system's picker needs no
//! Screen Recording permission.

use livekit::webrtc::screen_capture::{self, CaptureFailure, CaptureLimits, CapturedFrame};
pub use livekit::webrtc::screen_capture::{SOUND_CHANNELS, SOUND_RATE};
use livekit::webrtc::video_frame::{VideoFrame, VideoRotation};
use livekit::webrtc::video_source::native::NativeVideoSource;
use loaf_codecs::PixelBuffer;
use loaf_core::calls::{ScreenSharing, ShareError, ShareQuality, ShareStep};

use super::{CaptureEnd, CaptureEvent};
use crate::platform::pixels;

/// Whether this system's screen can be shared.
pub const SCREEN_SHARING: ScreenSharing = ScreenSharing::Available;

/// One frame of the shared content.
pub struct ScreenFrame(CapturedFrame);

impl ScreenFrame {
    /// Hands the frame to `source` to encode and send; the frame's pixels
    /// are shared with it. A source may leave a frame out to keep to its
    /// rate, which calls for nothing here.
    pub fn send_to(&self, source: &NativeVideoSource) {
        let _was_taken = source.capture_frame(&VideoFrame {
            rotation: VideoRotation::VideoRotation0,
            timestamp_us: self.0.timestamp_us(),
            frame_metadata: None,
            buffer: self.0.native_buffer(),
        });
    }

    /// The frame as GPUI draws it, in the colour the capture says its
    /// samples have, its pixels shared with it; `None` for a frame in a
    /// format GPUI doesn't draw, or one that names no matrix that is drawn.
    #[must_use]
    pub fn surface(&self) -> Option<gpui::SurfaceSource> {
        let picture = PixelBuffer::try_from(self.0.pixel_buffer()).ok()?;
        let matrix = pixels::yuv_matrix(picture.colour().matrix);
        gpui::SurfaceSource::drawable(picture.into(), matrix, gpui::VideoRotation::None)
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
        Self(screen_capture::ScreenCapture::pick(limits_of(quality), move |event| {
            on_event(CaptureEvent::from(event));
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

/// The capture's limits that give `quality`.
fn limits_of(quality: ShareQuality) -> CaptureLimits {
    CaptureLimits {
        max_height: quality.resolution.rows().map(u32::from),
        frames_a_second: u32::from(quality.frame_rate.frames_a_second()),
    }
}

impl<'sound> From<screen_capture::CaptureEvent<'sound>> for CaptureEvent<'sound> {
    /// What the fork's capture reported, as the app takes it.
    fn from(event: screen_capture::CaptureEvent<'sound>) -> Self {
        match event {
            screen_capture::CaptureEvent::Sized { width, height } => Self::Sized { width, height },
            screen_capture::CaptureEvent::Frame(frame) => Self::Frame(ScreenFrame(frame)),
            screen_capture::CaptureEvent::Sound(samples) => Self::Sound(samples),
            screen_capture::CaptureEvent::Ended(end) => Self::Ended(end.into()),
        }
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
