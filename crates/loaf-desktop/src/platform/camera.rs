//! The machine's cameras, and capturing one.

/// Capture through `AVFoundation`.
#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
pub use macos::{CameraFrame, Capture, list};

/// Capture through `PipeWire`, reached through the desktop's camera portal.
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
pub use linux::{CameraFrame, Capture, list};

use loaf_core::calls::CameraError;

/// The width a camera is captured at, and its track made for.
pub const CAPTURE_WIDTH: u32 = 1280;
/// The height a camera is captured at, and its track made for.
pub const CAPTURE_HEIGHT: u32 = 720;

/// What a camera that is captured reports, on a thread of the capture's.
pub enum Captured {
    /// It took a frame.
    Frame(CameraFrame),
    /// It stopped giving frames, and won't start again. Reported once.
    Stopped(CameraError),
}
