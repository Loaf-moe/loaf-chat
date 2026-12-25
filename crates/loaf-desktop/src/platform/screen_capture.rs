//! Capturing a screen, window or application the person picks, with its
//! sound.

/// Capture through `ScreenCaptureKit` and the system's picker.
#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
pub use macos::{SCREEN_SHARING, ScreenCapture, ScreenFrame};

/// No capture: Linux's screen isn't shared.
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
pub use linux::{SCREEN_SHARING, ScreenCapture, ScreenFrame};

use loaf_core::calls::ShareError;

/// What a capture reports, on threads of the capture's.
pub enum CaptureEvent {
    /// The content is captured at this size, in pixels, from here on:
    /// reported once the first pick is captured, and again when a new pick
    /// or another quality is taken.
    Sized {
        /// The width.
        width: u32,
        /// The height.
        height: u32,
    },
    /// The content changed and the system took a frame of it.
    Frame(ScreenFrame),
    /// A stretch of the content's sound.
    Sound(ShareSound),
    /// The capture is over. Reported once; nothing follows it.
    Ended(ShareEnd),
}

/// A stretch of a share's sound: interleaved 16-bit samples.
pub struct ShareSound {
    /// The samples, channel after channel within each frame.
    pub samples: Vec<i16>,
    /// The frames in a second.
    pub sample_rate: u32,
    /// The channels in a frame.
    pub channels: u32,
}

/// Why a capture is over.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ShareEnd {
    /// The person ended it: picked nothing, or stopped it from the
    /// system's own controls.
    ByPerson,
    /// It failed.
    Failed(ShareError),
}
