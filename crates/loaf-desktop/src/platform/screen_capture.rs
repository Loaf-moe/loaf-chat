//! Capturing a screen, window or application the person picks, with its
//! sound.

/// Capture through `ScreenCaptureKit` and the system's picker.
#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
pub use macos::{SOUND_CHANNELS, SOUND_RATE, ScreenCapture, ScreenFrame};

/// Capture of a monitor on Xorg.
#[cfg(all(target_os = "linux", feature = "x11"))]
mod x11;
#[cfg(all(target_os = "linux", feature = "x11"))]
pub use x11::{SOUND_CHANNELS, SOUND_RATE, ScreenCapture, ScreenFrame, screen_sharing};

/// No capture: without Xorg, Linux's screen isn't shared.
#[cfg(all(target_os = "linux", not(feature = "x11")))]
mod linux;
#[cfg(all(target_os = "linux", not(feature = "x11")))]
pub use linux::{SOUND_CHANNELS, SOUND_RATE, ScreenCapture, ScreenFrame, screen_sharing};

/// Asking the person what to share, through Loaf's own picker.
#[cfg(target_os = "linux")]
pub mod picks;

/// Whether this system's screen can be shared.
#[cfg(target_os = "macos")]
#[must_use]
pub const fn screen_sharing() -> loaf_core::calls::ScreenSharing {
    macos::SCREEN_SHARING
}

/// Where a Linux capture's pictures go: it encodes them itself.
#[cfg(target_os = "linux")]
#[cfg_attr(
    not(feature = "x11"),
    expect(dead_code, reason = "without Xorg the screen isn't captured into it")
)]
pub struct ShareOutput {
    /// Where the encoded frames go to be sent.
    pub frames: NativeVideoSource,
    /// Where the sharer's own picture of the share goes.
    pub feed: VideoFeed,
}

#[cfg(target_os = "linux")]
use livekit::webrtc::video_source::native::NativeVideoSource;
use loaf_core::calls::{ShareError, ShareShowing};

#[cfg(target_os = "linux")]
use crate::ui::video::VideoFeed;

/// What a capture reports, on threads of the capture's.
#[cfg_attr(
    target_os = "linux",
    expect(
        dead_code,
        reason = "a Linux capture sends its frames itself, and its sound is taken through `PipeWire`"
    )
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
    /// What is captured, from here on: reported once the first pick is
    /// captured, and again each time that changes.
    #[cfg_attr(
        target_os = "macos",
        expect(dead_code, reason = "macOS's capture says nothing of what it shows")
    )]
    Showing(ShareShowing),
    /// The content changed and the system took a frame of it.
    Frame(ScreenFrame),
    /// 10 ms of the content's sound: interleaved 16-bit samples at
    /// [`SOUND_RATE`] in [`SOUND_CHANNELS`] channels.
    Sound(&'sound [i16]),
    /// Whose sound goes with what is captured, from here on: reported once
    /// the first pick is captured, and again each time that changes.
    #[cfg(target_os = "linux")]
    SoundFrom(SoundSource),
    /// The capture is over. Reported once.
    Ended(CaptureEnd),
}

/// Whose sound a Linux share sends with its picture.
#[cfg(target_os = "linux")]
#[cfg_attr(
    not(feature = "x11"),
    expect(dead_code, reason = "without Xorg nothing is captured, so no sound has a source")
)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SoundSource {
    /// Every app's, but Loaf's own.
    Apps,
    /// The app running as this process's.
    Process(u32),
}

/// Why a capture is over.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    all(target_os = "linux", not(feature = "x11")),
    expect(
        dead_code,
        reason = "without Xorg, Linux captures nothing, so its capture only ever fails"
    )
)]
pub enum CaptureEnd {
    /// The person ended it: picked nothing, or stopped it from the
    /// system's own controls.
    ByPerson,
    /// It failed.
    Failed(ShareError),
}
