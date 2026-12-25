//! This device's screen share in a call.

use super::CallError;
use super::reports::Reports;
use crate::ports::media_engine::ShareUnsent;

/// This device's screen share in the call.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ShareState {
    /// Nothing is shared.
    #[default]
    Off,
    /// Asked for: the person is picking what to share, or it isn't sent
    /// yet.
    Starting,
    /// Captured and sent.
    On,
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

/// How a share is sent.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ShareQuality {
    /// The largest picture it is sent at.
    pub resolution: ShareResolution,
    /// The most frames a second it is sent at.
    pub frame_rate: ShareFrameRate,
}

/// Whether this machine's screen can be shared.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScreenSharing {
    /// It can.
    Available,
    /// What carries the call's media doesn't capture this system's screen.
    Unavailable,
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
    /// What captures the screen stopped without the system failing it.
    #[error("the screen capture stopped: {text}")]
    CaptureStopped {
        /// What stopped it.
        text: String,
    },
}

impl ShareError {
    /// Whether the capture had started when it failed.
    #[must_use]
    pub const fn stopped_a_running_share(&self) -> bool {
        match self {
            Self::Failed {
                step,
                domain: _,
                code: _,
                text: _,
            } => matches!(step, ShareStep::Capture),
            Self::Unavailable => false,
            Self::CaptureStopped { text: _ } => true,
        }
    }
}

/// Each time this device's screen share couldn't be started or stopped
/// being sent without the person ending it, with the reason, as it happens.
pub type ShareFailures = Reports<NotShared>;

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

    /// Whether the share was running when this ended it.
    #[must_use]
    pub const fn stopped_a_running_share(&self) -> bool {
        match self {
            Self::Capture(error) => error.stopped_a_running_share(),
            Self::ShareNotSentAgain { host: _ } => true,
            Self::Backend(_) | Self::BackendUnreachable { host: _ } | Self::ShareNotSent { host: _, text: _ } => false,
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

    #[test]
    fn only_a_failure_after_the_start_stopped_a_running_share() {
        let failed_at = |step| {
            NotShared::Capture(ShareError::Failed {
                step,
                domain: "com.apple.ScreenCaptureKit.SCStreamErrorDomain".to_owned(),
                code: -3801,
                text: "The stream failed".to_owned(),
            })
        };

        assert!(failed_at(ShareStep::Capture).stopped_a_running_share());
        assert!(!failed_at(ShareStep::Start).stopped_a_running_share());
        assert!(!failed_at(ShareStep::Pick).stopped_a_running_share());
    }

    #[test]
    fn a_resolution_and_a_frame_rate_are_found_by_their_numbers() {
        assert_eq!(ShareResolution::from_rows(Some(1440)), Some(ShareResolution::P1440));
        assert_eq!(ShareResolution::from_rows(None), Some(ShareResolution::Source));
        assert_eq!(ShareResolution::from_rows(Some(480)), None);
        assert_eq!(ShareFrameRate::from_frames_a_second(60), Some(ShareFrameRate::Fps60));
        assert_eq!(ShareFrameRate::from_frames_a_second(24), None);
    }
}
