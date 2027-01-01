//! This device's screen share in a call.

use super::CallError;
use super::reports::Reports;
use crate::ports::media_engine::ShareUnsent;

/// This device's screen share in the call.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ShareState {
    /// Nothing is shared.
    Off {
        /// How the share last failed in this call; `None` when none was
        /// started, or the last one was ended by the person.
        unshared: Option<ShareFailure>,
    },
    /// Asked for: the person is picking what to share, or it isn't sent
    /// yet.
    Starting,
    /// Captured and sent, or paused.
    On {
        /// What it shows.
        showing: ShareShowing,
        /// Whether the person paused it: nothing is captured or sent, and
        /// the others see its last picture, marked paused.
        paused: bool,
    },
}

/// What a share that is sent shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShareShowing {
    /// The screen or window shared.
    pub content: SharedContent,
    /// Whether it can be sent at its own size: `false` when it is larger
    /// than the encoder takes, and is sent at 1440p.
    pub source_fits: bool,
}

impl Default for ShareShowing {
    /// A screen that can be sent at its own size: what a share that says
    /// nothing more shows.
    fn default() -> Self {
        Self {
            content: SharedContent::Screen,
            source_fits: true,
        }
    }
}

/// The screen or window a share shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SharedContent {
    /// A whole screen, or whatever the system's picker shared.
    Screen,
    /// One window.
    Window {
        /// Its title.
        title: String,
        /// Whether it is on screen; one that isn't sends its last picture.
        on_screen: bool,
    },
    /// Whichever window is focused, followed as focus moves.
    FocusedWindow {
        /// The title of the window shared now.
        title: String,
        /// Whether it is on screen; one that isn't, or was closed, sends
        /// its last picture until another is focused.
        on_screen: bool,
    },
}

/// The largest picture a share is sent at. Smaller content is sent at its
/// own size.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ShareResolution {
    /// 720 rows.
    P720,
    /// 1080 rows.
    #[default]
    P1080,
    /// 1440 rows.
    P1440,
    /// The content's own size, never scaled.
    Source,
}

impl ShareResolution {
    /// The most rows a share at this resolution has; `None` for the
    /// content's own.
    #[must_use]
    pub const fn rows(self) -> Option<u16> {
        match self {
            Self::P720 => Some(720),
            Self::P1080 => Some(1080),
            Self::P1440 => Some(1440),
            Self::Source => None,
        }
    }

    /// The resolution whose most rows are `rows`; `None` when there is no
    /// such resolution.
    #[must_use]
    pub fn from_rows(rows: Option<u16>) -> Option<Self> {
        [Self::P720, Self::P1080, Self::P1440, Self::Source]
            .into_iter()
            .find(|resolution| resolution.rows() == rows)
    }
}

/// The most frames a second a share is sent at.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ShareFrameRate {
    /// 15 frames a second.
    Fps15,
    /// 30 frames a second.
    #[default]
    Fps30,
    /// 60 frames a second.
    Fps60,
}

impl ShareFrameRate {
    /// The frames a second this rate allows.
    #[must_use]
    pub const fn frames_a_second(self) -> u8 {
        match self {
            Self::Fps15 => 15,
            Self::Fps30 => 30,
            Self::Fps60 => 60,
        }
    }

    /// The rate that allows `frames` a second; `None` when there is no
    /// such rate.
    #[must_use]
    pub fn from_frames_a_second(frames: u8) -> Option<Self> {
        [Self::Fps15, Self::Fps30, Self::Fps60]
            .into_iter()
            .find(|rate| rate.frames_a_second() == frames)
    }
}

/// Whether the cursor is drawn in a shared picture.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ShareCursor {
    /// It is.
    #[default]
    Shown,
    /// It isn't.
    Hidden,
}

/// Whether the shared content's sound is sent with it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ShareSound {
    /// It is.
    #[default]
    Sent,
    /// It isn't.
    Off,
}

/// How a share is sent.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ShareQuality {
    /// The largest picture it is sent at.
    pub resolution: ShareResolution,
    /// The most frames a second it is sent at.
    pub frame_rate: ShareFrameRate,
    /// Whether the cursor is drawn in it.
    pub cursor: ShareCursor,
    /// Whether its sound is sent.
    pub sound: ShareSound,
}

/// Whether this machine's screen can be shared.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ScreenSharing {
    /// It can.
    Available,
    /// It can't, for this reason.
    Unavailable(Unshareable),
}

/// Why this machine's screen can't be shared.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Unshareable {
    /// The account has signed out.
    SignedOut,
    /// The session isn't an X session, the one display server whose screen
    /// is captured on Linux.
    NoX11Session,
    /// The X server lacks an extension the capture uses.
    NoXExtension {
        /// The extension's X name, such as `DAMAGE`.
        name: String,
    },
    /// The X server doesn't hand its picture to the GPU: DRI3 with glamor
    /// is off.
    NoGpuExport,
    /// No VA-API H.264 encoder with video processing opened on `device`.
    NoEncoder {
        /// The X server's render node, such as `/dev/dri/renderD128`.
        device: String,
    },
    /// The X server failed a request the capture checks with, or has a
    /// screen it doesn't capture.
    XServer {
        /// What failed, in X's terms, such as `X11 RRQueryVersion error 1:
        /// Request`.
        failure: String,
    },
}

/// What a screen capture was doing when the system failed it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShareStep {
    /// Asking the person what to share.
    Pick,
    /// Starting to capture what was picked.
    Start,
    /// Capturing, after it had started.
    Capture,
}

/// Why a screen isn't captured.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ShareError {
    /// The system failed the capture at `step`.
    #[error("the system failed the screen capture: {text} ({domain} {code})")]
    Failed {
        /// What the capture was doing.
        step: ShareStep,
        /// The domain of the system's error.
        domain: String,
        /// The system's code for the error, in that domain.
        code: i64,
        /// The system's own text.
        text: String,
    },
    /// What carries the call's media doesn't capture this system's screen.
    #[error("this system's screen can't be captured")]
    Unavailable,
    /// The capture stopped reporting, and the system failed nothing.
    #[error("the screen capture stopped without an error from the system")]
    CaptureLost,
}

/// Each time this device's screen share couldn't be started or stopped
/// being sent without the person ending it, with the reason, as it happens.
pub type ShareFailures = Reports<ShareFailure>;

/// A share of this device's that failed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShareFailure {
    /// Why it isn't shared.
    pub why: NotShared,
    /// How far the share was when it failed.
    pub during: SharePhase,
}

impl ShareFailure {
    /// A share that failed for `why` when it was as far as `during`.
    #[must_use]
    pub const fn new(why: NotShared, during: SharePhase) -> Self {
        Self { why, during }
    }
}

/// How far a share was when it failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SharePhase {
    /// It was starting: nobody saw it.
    Starting,
    /// It was sent.
    Running,
}

/// Why this device's screen isn't shared in its call, while the call goes
/// on.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum NotShared {
    /// Its own backend isn't connected, for the reason held.
    #[error("the call's own backend can't be connected: {0}")]
    Backend(CallError),
    /// The screen isn't captured, for the reason held.
    #[error(transparent)]
    Capture(#[from] ShareError),
    /// The backend at `host` gave no answer when it was sent the share.
    #[error("can't reach {host}")]
    BackendUnreachable {
        /// The host of the backend's `LiveKit` server.
        host: String,
    },
    /// The backend at `host` didn't take this device's share.
    #[error("{host} didn't take the screen share: {text}")]
    ShareNotSent {
        /// The host of the backend's `LiveKit` server.
        host: String,
        /// The media engine's own text.
        text: String,
    },
    /// The backend at `host` has no share of this device's after the
    /// connection to it came back.
    #[error("{host} has no screen share of this device's after reconnecting")]
    ShareNotSentAgain {
        /// The host of the backend's `LiveKit` server.
        host: String,
    },
}

impl NotShared {
    /// Why the share isn't sent to the backend at `host`, from what its
    /// connection reported.
    pub(crate) fn from_unsent(unsent: ShareUnsent, host: &str) -> Self {
        let host = host.to_owned();
        match unsent {
            ShareUnsent::Share(error) => Self::Capture(error),
            ShareUnsent::Unreachable => Self::BackendUnreachable { host },
            ShareUnsent::NotTaken { message } => Self::ShareNotSent { host, text: message },
            ShareUnsent::NotSentAgain => Self::ShareNotSentAgain { host },
        }
    }
}

#[cfg(test)]
mod unit_tests {
    use super::*;

    #[test]
    fn a_share_the_backend_refused_names_the_backend() {
        let refused = ShareUnsent::NotTaken {
            message: "track limit reached".to_owned(),
        };

        assert_eq!(
            NotShared::from_unsent(refused, "call.loaf.example"),
            NotShared::ShareNotSent {
                host: "call.loaf.example".to_owned(),
                text: "track limit reached".to_owned(),
            }
        );
        assert_eq!(
            NotShared::from_unsent(ShareUnsent::Unreachable, "call.loaf.example"),
            NotShared::BackendUnreachable {
                host: "call.loaf.example".to_owned(),
            }
        );
        assert_eq!(
            NotShared::from_unsent(ShareUnsent::NotSentAgain, "call.loaf.example"),
            NotShared::ShareNotSentAgain {
                host: "call.loaf.example".to_owned(),
            }
        );
    }
}
