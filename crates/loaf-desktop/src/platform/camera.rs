//! The machine's cameras, and capturing one.

/// Capture through `AVFoundation`.
#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
pub use macos::{CameraFrame, Capture, list};

/// Linux, which captures no camera yet.
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
pub use linux::{CameraFrame, Capture, list};

use loaf_core::ports::media_engine::MediaError;

/// What a camera that is captured reports, on a thread of the capture's.
#[cfg_attr(
    target_os = "linux",
    expect(dead_code, reason = "Linux captures no camera yet, so nothing is reported")
)]
pub enum Captured {
    /// It took a frame.
    Frame(CameraFrame),
    /// It stopped giving frames, and won't start again. Reported once.
    Stopped(MediaError),
}
