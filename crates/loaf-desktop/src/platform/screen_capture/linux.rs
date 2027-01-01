//! Linux without Xorg, whose screen isn't captured: a capture ends as it
//! starts.

use livekit::webrtc::video_source::native::NativeVideoSource;
use loaf_core::calls::{ScreenSharing, ShareError, ShareQuality, Unshareable};

use super::picks::SharePicker;
use super::{CaptureEnd, CaptureEvent, ShareOutput};

/// Whether this system's screen can be shared: not without Xorg.
#[must_use]
pub const fn screen_sharing() -> ScreenSharing {
    ScreenSharing::Unavailable(Unshareable::NoX11Session)
}

/// The sample rate a capture's sound would be reported at.
pub const SOUND_RATE: u32 = 48_000;
/// The channels a capture's sound would be reported in.
pub const SOUND_CHANNELS: u32 = 2;

/// A frame of a screen; there is none on Linux.
pub enum ScreenFrame {}

impl ScreenFrame {
    /// Hands the frame to `source` to encode and send.
    pub const fn send_to(&self, _source: &NativeVideoSource) {
        match *self {}
    }

    /// The frame as GPUI draws it.
    #[must_use]
    pub const fn surface(&self) -> Option<gpui::SurfaceSource> {
        match *self {}
    }
}

/// A capture that ended as it started.
pub struct ScreenCapture;

#[expect(
    clippy::unused_self,
    reason = "a capture has these on every system, and Linux has none to act on"
)]
impl ScreenCapture {
    /// Reports to `on_event` that this system's screen isn't captured.
    pub fn pick(
        _quality: ShareQuality,
        _output: ShareOutput,
        _picker: SharePicker,
        on_event: impl for<'sound> Fn(CaptureEvent<'sound>) + Send + Sync + 'static,
    ) -> Self {
        on_event(CaptureEvent::Ended(CaptureEnd::Failed(ShareError::Unavailable)));
        Self
    }

    /// Nothing: nothing is captured.
    pub const fn pick_again(&self) {}

    /// Nothing: nothing is captured.
    pub const fn set_quality(&self, _quality: ShareQuality) {}

    /// Nothing: nothing is captured.
    pub const fn set_paused(&self, _paused: bool) {}

    /// Nothing: nothing is captured.
    pub const fn stop(self) {}
}
