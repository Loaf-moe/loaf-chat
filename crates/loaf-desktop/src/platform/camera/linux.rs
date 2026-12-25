//! Linux captures no camera yet: the machine is reported with none.

use core::convert::Infallible;

use livekit::webrtc::video_source::native::NativeVideoSource;
use loaf_core::calls::{CameraChoice, Cameras};
use loaf_core::ports::media_engine::MediaError;

use super::Captured;

/// The machine's cameras: none.
#[must_use]
pub fn list() -> Cameras {
    Cameras::default()
}

/// One frame a camera took; there is never one.
pub struct CameraFrame(Infallible);

impl CameraFrame {
    /// Hands the frame to `source` to encode and send.
    pub const fn send_to(&self, _source: &NativeVideoSource) {
        match self.0 {}
    }

    /// The frame as GPUI draws it.
    #[must_use]
    pub const fn drawn(&self) -> Option<gpui::SurfaceSource> {
        match self.0 {}
    }
}

/// A camera being captured; there is never one.
pub struct Capture(Infallible);

impl Capture {
    /// Starts capturing the camera `choice` stands for.
    ///
    /// # Errors
    ///
    /// [`MediaError::NoCamera`], always.
    pub fn start(
        _choice: &CameraChoice,
        _on_event: impl Fn(Captured) + Send + Sync + 'static,
    ) -> Result<Self, MediaError> {
        Err(MediaError::NoCamera)
    }
}
