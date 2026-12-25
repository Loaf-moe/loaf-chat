//! Screen capture through `ScreenCaptureKit` and the system's picker, by
//! the capture in the `rust-sdks` fork. The system's picker needs no
//! Screen Recording permission.

use livekit::webrtc::screen_capture::{self, CaptureLimits, CapturedFrame, CapturedSound, ShareEvent, ShareFailure};
use livekit::webrtc::video_frame::{VideoFrame, VideoRotation};
use livekit::webrtc::video_source::native::NativeVideoSource;
use loaf_core::calls::{ScreenSharing, ShareError, ShareQuality, ShareStep};

use super::{ShareEnd, ShareSound, Shared};

/// Whether this system's screen can be shared.
pub const SCREEN_SHARING: ScreenSharing = ScreenSharing::Available;

/// One frame of the shared content.
pub struct ScreenFrame(CapturedFrame);

impl ScreenFrame {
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

    /// The frame's width, in pixels.
    #[must_use]
    pub fn width(&self) -> u32 {
        self.0.width()
    }

    /// The frame's height, in pixels.
    #[must_use]
    pub fn height(&self) -> u32 {
        self.0.height()
    }

    /// The frame as GPUI draws it, its pixels shared with it; `None` for a
    /// frame in a format GPUI doesn't draw.
    #[must_use]
    pub fn surface(&self) -> Option<gpui::SurfaceSource> {
        gpui::SurfaceSource::drawable(self.0.pixel_buffer())
    }
}

/// A screen, window or application being picked or captured. Dropping it
/// stops the capture.
pub struct ScreenCapture(screen_capture::ScreenCapture);

impl ScreenCapture {
    /// Shows the system's picker and captures what the person picks at
    /// `quality`, with its sound and the cursor. `on_event` gets
    /// [`Shared::Started`] once the first pick is captured, then frames
    /// and sound, and [`Shared::Ended`] once.
    pub fn pick(quality: ShareQuality, on_event: impl Fn(Shared) + Send + Sync + 'static) -> Self {
        Self(screen_capture::ScreenCapture::pick(limits_of(quality), move |event| {
            on_event(Shared::from(event));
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
}

/// The capture's limits that give `quality`.
fn limits_of(quality: ShareQuality) -> CaptureLimits {
    CaptureLimits {
        max_height: quality.resolution.rows().map(u32::from),
        frames_a_second: u32::from(quality.frame_rate.frames_a_second()),
    }
}

impl From<ShareEvent> for Shared {
    /// What the fork's capture reported, as the app takes it.
    fn from(event: ShareEvent) -> Self {
        match event {
            ShareEvent::Started => Self::Started,
            ShareEvent::Frame(frame) => Self::Frame(ScreenFrame(frame)),
            ShareEvent::Sound(sound) => Self::Sound(sound.into()),
            ShareEvent::Ended(end) => Self::Ended(end.into()),
        }
    }
}

impl From<CapturedSound> for ShareSound {
    fn from(sound: CapturedSound) -> Self {
        Self {
            samples: sound.samples,
            sample_rate: sound.sample_rate,
            channels: sound.channels,
        }
    }
}

impl From<screen_capture::ShareEnd> for ShareEnd {
    /// A picker closed with nothing picked and a capture stopped from the
    /// system's controls are both the person's doing; a failure is the
    /// system's, kept whole.
    fn from(end: screen_capture::ShareEnd) -> Self {
        match end {
            screen_capture::ShareEnd::NotPicked | screen_capture::ShareEnd::ByPerson => Self::ByPerson,
            screen_capture::ShareEnd::Failed(ShareFailure {
                step,
                domain,
                code,
                message,
            }) => Self::Failed(ShareError::Failed {
                step: match step {
                    screen_capture::ShareStep::Pick => ShareStep::Pick,
                    screen_capture::ShareStep::Start => ShareStep::Start,
                    screen_capture::ShareStep::Capture => ShareStep::Capture,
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
    use loaf_core::calls::{ShareFrameRate, ShareResolution};

    use super::*;

    #[test]
    fn a_failure_keeps_its_step_domain_code_and_text() {
        let failure = ShareFailure {
            step: screen_capture::ShareStep::Capture,
            domain: "com.apple.ScreenCaptureKit.SCStreamErrorDomain".to_owned(),
            code: -3805,
            message: "The stream was interrupted".to_owned(),
        };

        assert_eq!(
            ShareEnd::from(screen_capture::ShareEnd::Failed(failure)),
            ShareEnd::Failed(ShareError::Failed {
                step: ShareStep::Capture,
                domain: "com.apple.ScreenCaptureKit.SCStreamErrorDomain".to_owned(),
                code: -3805,
                text: "The stream was interrupted".to_owned(),
            })
        );
    }

    #[test]
    fn a_picker_closed_with_nothing_picked_was_ended_by_the_person() {
        assert_eq!(ShareEnd::from(screen_capture::ShareEnd::NotPicked), ShareEnd::ByPerson);
        assert_eq!(ShareEnd::from(screen_capture::ShareEnd::ByPerson), ShareEnd::ByPerson);
    }

    #[test]
    fn source_resolution_captures_the_content_at_its_own_size() {
        let source = ShareQuality {
            resolution: ShareResolution::Source,
            frame_rate: ShareFrameRate::Fps60,
        };
        let limited = ShareQuality {
            resolution: ShareResolution::P1440,
            frame_rate: ShareFrameRate::Fps15,
        };

        assert_eq!(
            limits_of(source),
            CaptureLimits {
                max_height: None,
                frames_a_second: 60,
            }
        );
        assert_eq!(
            limits_of(limited),
            CaptureLimits {
                max_height: Some(1440),
                frames_a_second: 15,
            }
        );
    }
}
