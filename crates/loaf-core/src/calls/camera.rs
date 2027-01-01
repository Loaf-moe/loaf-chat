//! This device's camera in a call, and the machine's cameras.

use core::fmt;

use super::CallError;
use super::reports::Reports;

/// What the machine calls one of its cameras; it stays the same while the
/// camera comes and goes.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct CameraId(String);

impl CameraId {
    /// The id as the machine gives it.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl From<String> for CameraId {
    /// The camera the machine calls `id`.
    fn from(id: String) -> Self {
        Self(id)
    }
}

impl From<&str> for CameraId {
    /// The camera the machine calls `id`.
    fn from(id: &str) -> Self {
        Self(id.to_owned())
    }
}

/// One of the machine's cameras.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Camera {
    /// What the machine calls it.
    pub id: CameraId,
    /// Its name, for people.
    pub name: String,
}

impl Camera {
    /// The camera the machine calls `id`, named `name` for people.
    #[must_use]
    pub fn new(id: impl Into<CameraId>, name: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
        }
    }
}

/// The machine's cameras.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Cameras {
    /// What can be captured from.
    pub cameras: Vec<Camera>,
    /// The camera the system uses by default; `None` when the machine has
    /// no camera, or lists none.
    pub default: Option<CameraId>,
    /// Whether the machine has cameras the system doesn't list: a Linux
    /// desktop's portal names them only once it lets this app use them.
    pub unlisted: bool,
}

impl Cameras {
    /// The machine's `cameras`, of which the system uses `default`.
    #[must_use]
    pub const fn new(cameras: Vec<Camera>, default: Option<CameraId>) -> Self {
        Self {
            cameras,
            default,
            unlisted: false,
        }
    }

    /// Cameras the system has and doesn't list yet.
    #[must_use]
    pub const fn unlisted() -> Self {
        Self {
            cameras: Vec::new(),
            default: None,
            unlisted: true,
        }
    }

    /// Where the camera `choice` is captured from is among the cameras:
    /// the chosen one when the machine has it, the system's default
    /// otherwise; `None` when the machine has no camera.
    #[must_use]
    pub fn chosen_index(&self, choice: &CameraChoice) -> Option<usize> {
        let index_of = |id: &CameraId| self.cameras.iter().position(|camera| camera.id == *id);
        let chosen = match choice {
            CameraChoice::SystemDefault => None,
            CameraChoice::Camera(id) => index_of(id),
        };
        chosen.or_else(|| index_of(self.default.as_ref()?))
    }

    /// The camera `choice` is captured from; see [`Self::chosen_index`].
    #[must_use]
    pub fn chosen(&self, choice: &CameraChoice) -> Option<&Camera> {
        self.cameras.get(self.chosen_index(choice)?)
    }
}

/// Which camera a call captures from.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum CameraChoice {
    /// Whichever the system uses by default.
    #[default]
    SystemDefault,
    /// This one.
    Camera(CameraId),
}

impl From<Option<CameraId>> for CameraChoice {
    /// The choice of `camera`, or of the system's default for none.
    fn from(camera: Option<CameraId>) -> Self {
        camera.map_or(Self::SystemDefault, Self::Camera)
    }
}

/// This device's camera in the call.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CameraState {
    /// Not captured.
    Off {
        /// Why it last couldn't be started or stopped being sent in this
        /// call; `None` when it was never on, or was turned off.
        unseen: Option<NotSeen>,
    },
    /// Turned on; not sent yet.
    Starting,
    /// Captured and sent.
    On,
}

/// What a camera was being asked to do when it failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CameraStep {
    /// To open.
    Open,
    /// To give pictures of the size and format asked for.
    Configure,
    /// To give its next frame, after it had started.
    Capture,
}

/// A part of a capture session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionPart {
    /// The camera, which the session reads.
    Input,
    /// Where the session delivers the camera's frames.
    Output,
}

impl fmt::Display for SessionPart {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Input => "input",
            Self::Output => "output",
        })
    }
}

/// Why a camera isn't captured.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum CameraError {
    /// The operating system refused this app the camera.
    #[error("the operating system refused access to the camera")]
    AccessRefused,
    /// The operating system asked the person for the camera and got no
    /// answer.
    #[error("the operating system got no answer about the camera")]
    AccessUnanswered,
    /// The operating system couldn't be asked for the camera.
    #[error("the operating system couldn't be asked for the camera: {text}")]
    AccessNotAsked {
        /// The system's own text.
        text: String,
    },
    /// This machine has no camera.
    #[error("this machine has no camera")]
    NoCamera,
    /// The system doesn't let this account open the camera at `path`.
    #[error("the system doesn't permit opening the camera at {path}")]
    NotPermitted {
        /// Where the system has the camera, such as `/dev/video0`.
        path: String,
    },
    /// Another app holds `camera` and doesn't share it.
    #[error("{camera} is in use by another app")]
    InUse {
        /// The camera's name.
        camera: String,
    },
    /// `camera` was unplugged or switched off.
    #[error("{camera} was disconnected")]
    Disconnected {
        /// The camera's name.
        camera: String,
    },
    /// `camera` gives pictures only in `format`, which isn't captured.
    #[error("{camera} gives only {format} pictures")]
    WrongFormat {
        /// The camera's name.
        camera: String,
        /// The format it gives, as the system names it.
        format: String,
    },
    /// `camera` settled on frames `width` by `height` whose rows are
    /// `stride` bytes apart, a size no frame has.
    #[error("{camera} gives frames of {width} by {height} with {stride}-byte rows, which no frame has")]
    UnusableFrameSize {
        /// The camera's name.
        camera: String,
        /// A frame's width in pixels.
        width: u32,
        /// A frame's height in pixels.
        height: u32,
        /// How many bytes apart a frame's rows are.
        stride: u32,
    },
    /// The system's capture session refused `part` of `camera`.
    #[error("the capture session refused {camera}'s {part}")]
    SessionRefused {
        /// The camera's name.
        camera: String,
        /// What the session refused.
        part: SessionPart,
    },
    /// `camera` failed at `step` for a reason with no variant of its own.
    #[error("{camera} failed: {text} ({code})")]
    Failed {
        /// The camera's name.
        camera: String,
        /// What it was being asked to do.
        step: CameraStep,
        /// The system's code for the failure, such as `os error 5`.
        code: String,
        /// The system's own text.
        text: String,
    },
    /// `camera` gave a frame of `bytes` bytes where a whole one has `whole`.
    #[error("{camera} gave a frame of {bytes} bytes, not the {whole} of a whole one")]
    ShortFrame {
        /// The camera's name.
        camera: String,
        /// How many bytes the frame had.
        bytes: usize,
        /// How many bytes a whole frame has.
        whole: usize,
    },
    /// The system stopped capturing `camera` and gave no error.
    #[error("the system stopped capturing {camera} and gave no error")]
    StoppedWithoutError {
        /// The camera's name.
        camera: String,
    },
    /// The system couldn't start the thread that reads `camera`.
    #[error("the thread that reads {camera} couldn't be started: {text}")]
    ThreadNotStarted {
        /// The camera's name.
        camera: String,
        /// The system's own text.
        text: String,
    },
    /// The code that captures the camera ended without reporting why.
    #[error("the camera's capture ended without reporting why")]
    CaptureLost,
    /// The camera's pictures can't be encoded to be sent.
    #[error("the camera's video can't be encoded: {message}")]
    NotEncoded {
        /// Why, in the encoder's own words.
        message: String,
    },
}

/// Each time this device's camera couldn't be started or stopped being
/// sent in the account's calls, with the reason, as it happens.
pub type CameraFailures = Reports<NotSeen>;

/// Why this device isn't seen in its call, while the call goes on.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum NotSeen {
    /// Its own backend isn't connected, for the reason held.
    #[error("the call's own backend can't be connected: {0}")]
    Backend(CallError),
    /// The camera isn't captured, for the reason held.
    #[error(transparent)]
    Camera(#[from] CameraError),
    /// The backend at `host` gave no answer when it was sent the camera.
    #[error("can't reach {host}")]
    BackendUnreachable {
        /// The host of the backend's `LiveKit` server.
        host: String,
    },
    /// The backend at `host` didn't take this device's camera.
    #[error("{host} didn't take the camera: {text}")]
    CameraNotSent {
        /// The host of the backend's `LiveKit` server.
        host: String,
        /// The media engine's own text.
        text: String,
    },
    /// The backend at `host` has no camera of this device's after the
    /// connection to it came back.
    #[error("{host} has no camera of this device's after reconnecting")]
    CameraNotSentAgain {
        /// The host of the backend's `LiveKit` server.
        host: String,
    },
}

#[cfg(test)]
mod unit_tests {
    use super::*;

    /// The camera named `name`.
    fn camera(name: &str) -> Camera {
        Camera::new(name, name)
    }

    /// A machine with a built-in camera, its default, and a webcam.
    fn machine() -> Cameras {
        Cameras::new(vec![camera("Built-in"), camera("Webcam")], Some("Built-in".into()))
    }

    #[test]
    fn a_chosen_camera_the_machine_has_is_used() {
        let webcam = CameraChoice::Camera("Webcam".into());

        assert_eq!(machine().chosen(&webcam), Some(&camera("Webcam")));
    }

    #[test]
    fn the_default_stands_in_for_a_chosen_camera_that_is_gone() {
        let gone = CameraChoice::Camera("Studio Display Camera".into());

        assert_eq!(machine().chosen(&gone), Some(&camera("Built-in")));
        assert_eq!(
            machine().chosen(&CameraChoice::SystemDefault),
            Some(&camera("Built-in"))
        );
    }

    #[test]
    fn a_machine_with_no_camera_has_none_to_use() {
        let webcam = CameraChoice::Camera("Webcam".into());

        assert_eq!(Cameras::default().chosen(&webcam), None);
        assert_eq!(Cameras::default().chosen(&CameraChoice::SystemDefault), None);
    }
}
