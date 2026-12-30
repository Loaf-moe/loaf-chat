//! Capturing a screen, window or application the person picks, with its
//! sound.

/// Capture through `ScreenCaptureKit` and the system's picker.
#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
pub use macos::{SCREEN_SHARING, SOUND_CHANNELS, SOUND_RATE, ScreenCapture, ScreenFrame};

/// No capture: Linux's screen isn't shared.
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
pub use linux::{SCREEN_SHARING, SOUND_CHANNELS, SOUND_RATE, ScreenCapture, ScreenFrame};

use loaf_core::calls::ShareError;

/// What a capture reports, on threads of the capture's.
#[cfg_attr(
    target_os = "linux",
    expect(dead_code, reason = "Linux captures nothing, so its capture only ever ends")
)]
pub enum CaptureEvent<'sound> {
    /// The content is captured at this size, in pixels, from here on:
    /// reported once the first pick is captured, and again once a new pick
    /// or another quality has been taken.
    Sized {
        /// The width.
        width: u32,
        /// The height.
        height: u32,
    },
    /// The content changed and the system took a frame of it.
    Frame(ScreenFrame),
    /// 10 ms of the content's sound: interleaved 16-bit samples at
    /// [`SOUND_RATE`] in [`SOUND_CHANNELS`] channels.
    Sound(&'sound [i16]),
    /// The capture is over. Reported once.
    Ended(CaptureEnd),
}

/// Why a capture is over.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    target_os = "linux",
    expect(dead_code, reason = "Linux captures nothing, so its capture only ever fails")
)]
pub enum CaptureEnd {
    /// The person ended it: picked nothing, or stopped it from the
    /// system's own controls.
    ByPerson,
    /// It failed.
    Failed(ShareError),
}
