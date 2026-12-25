//! This device's camera in a call, and the machine's cameras.

use super::CallError;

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

/// One of the machine's cameras.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Camera {
    /// What the machine calls it.
    pub id: CameraId,
    /// Its name, for people.
    pub name: String,
}

/// The machine's cameras.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Cameras {
    /// What can be captured from.
    pub cameras: Vec<Camera>,
    /// The name of the camera the system uses by default; `None` when the
    /// machine has no camera.
    pub default: Option<String>,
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

/// This device's camera in the call.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CameraState {
    /// Not captured.
    #[default]
    Off,
    /// Turned on; not sent yet.
    Starting,
    /// Captured and sent.
    On,
}

/// Why this device isn't seen in its call, while the call goes on.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum NotSeen {
    /// Its own backend isn't connected, for the reason held.
    #[error("the call's own backend can't be connected: {0}")]
    Backend(CallError),
    /// The operating system refused this app the camera.
    #[error("the operating system refused access to the camera")]
    CameraRefused,
    /// This machine has no camera, or the chosen one couldn't be opened or
    /// stopped giving frames.
    #[error("the camera couldn't be opened: {text}")]
    NoCamera {
        /// The media engine's own text.
        text: String,
    },
    /// The backend at `host` didn't take this device's camera.
    #[error("{host} didn't take the camera: {text}")]
    CameraNotSent {
        /// The host of the backend's `LiveKit` server.
        host: String,
        /// The media engine's own text.
        text: String,
    },
}
