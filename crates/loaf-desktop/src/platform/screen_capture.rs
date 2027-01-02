//! Capturing a screen, window or application the person picks, with its
//! sound.

/// Capture through `ScreenCaptureKit` and the system's picker.
#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
pub use macos::{SCREEN_SHARING, SOUND_CHANNELS, SOUND_RATE, ScreenCapture, ScreenFrame};

/// Capture through the `ScreenCast` portal and `PipeWire`.
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
pub use linux::{SCREEN_SHARING, SOUND_CHANNELS, SOUND_RATE, ScreenCapture, ScreenFrame};

use loaf_core::calls::ShareError;

/// What a capture reports, on threads of the capture's.
pub enum CaptureEvent<'sound> {
    /// The content is captured at this size, in pixels, from here on:
    /// reported once the first pick is captured, and again once a new pick
    /// or another quality has been taken.
    #[cfg_attr(
        any(target_os = "macos", not(test)),
        expect(dead_code, reason = "the share's encoder reads each picture's own size")
    )]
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
    /// The content's sound isn't captured, so the share has none:
    /// reported before the first [`CaptureEvent::Sized`].
    #[cfg_attr(
        all(target_os = "macos", not(test)),
        expect(dead_code, reason = "ScreenCaptureKit captures the content's sound with it")
    )]
    NoSound,
    /// The capture is over. Reported once.
    Ended(CaptureEnd),
}

/// Why a capture is over.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CaptureEnd {
    /// The person ended it: picked nothing, or stopped it from the
    /// system's own controls.
    ByPerson,
    /// It failed.
    Failed(ShareError),
}
