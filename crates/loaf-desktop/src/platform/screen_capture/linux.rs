//! Linux, whose screen isn't captured: a capture ends as it starts.

use livekit::webrtc::video_source::native::NativeVideoSource;
use loaf_core::calls::{ScreenSharing, ShareError, ShareQuality};

use super::{ShareEnd, Shared};

/// Whether this system's screen can be shared.
pub const SCREEN_SHARING: ScreenSharing = ScreenSharing::Unavailable;

/// A frame of a screen; there is none on Linux.
pub enum ScreenFrame {}

impl ScreenFrame {
    /// Hands the frame to `source` to encode and send.
    pub const fn send_to(&self, _source: &NativeVideoSource) {
        match *self {}
    }

    /// The frame's width, in pixels.
    #[must_use]
    pub const fn width(&self) -> u32 {
        match *self {}
    }

    /// The frame's height, in pixels.
    #[must_use]
    pub const fn height(&self) -> u32 {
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

impl ScreenCapture {
    /// Reports to `on_event` that this system's screen isn't captured.
    pub fn pick(_quality: ShareQuality, on_event: impl Fn(Shared) + Send + Sync + 'static) -> Self {
        on_event(Shared::Ended(ShareEnd::Failed(ShareError::Unavailable)));
        Self
    }

    /// Nothing: nothing is captured.
    pub const fn pick_again(&self) {}

    /// Nothing: nothing is captured.
    pub const fn set_quality(&self, _quality: ShareQuality) {}
}
