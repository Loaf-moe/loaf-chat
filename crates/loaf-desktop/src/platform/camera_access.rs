//! Whether the operating system lets this app use the camera. macOS
//! asks the person once and keeps the answer; Linux asks nothing.

/// Whether this app may use the camera.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(
    target_os = "linux",
    expect(dead_code, reason = "Linux asks nothing, so it only ever allows")
)]
pub enum CameraAccess {
    /// It may.
    Allowed,
    /// The person or a policy refused it; only the system's settings
    /// change that.
    Refused,
    /// The person hasn't been asked yet.
    NotAsked,
}

/// The page of System Settings that lists the apps allowed the camera.
#[cfg(target_os = "macos")]
pub const CAMERA_SETTINGS: Option<&str> =
    Some("x-apple.systempreferences:com.apple.preference.security?Privacy_Camera");

/// Linux has no settings page that allows an app the camera.
#[cfg(target_os = "linux")]
#[expect(dead_code, reason = "the shell reads it with the next change")]
pub const CAMERA_SETTINGS: Option<&str> = None;

/// Whether this app may use the camera, as the system has it now.
#[cfg(target_os = "macos")]
#[must_use]
pub fn camera_access() -> CameraAccess {
    use macos_privacy::{Permission, status};

    status(Permission::Camera)
        .known()
        .map_or(CameraAccess::Refused, CameraAccess::from)
}

/// Whether this app may use the camera: always, on Linux.
#[cfg(target_os = "linux")]
#[must_use]
pub const fn camera_access() -> CameraAccess {
    CameraAccess::Allowed
}

/// Whether this app may use the camera, after macOS has asked the
/// person when it hadn't yet: resolves with their answer.
#[cfg(target_os = "macos")]
pub async fn request_camera_access() -> CameraAccess {
    use macos_privacy::{Requestable, request};

    match request(Requestable::Camera).await {
        Ok(status) => status.into(),
        Err(error) => {
            // An app with no usage description can't ask.
            tracing::error!(%error, "macOS couldn't be asked for the camera");
            CameraAccess::Refused
        }
    }
}

/// Whether this app may use the camera: always, on Linux.
#[cfg(target_os = "linux")]
pub async fn request_camera_access() -> CameraAccess {
    CameraAccess::Allowed
}

#[cfg(target_os = "macos")]
impl From<macos_privacy::AuthorizationStatus> for CameraAccess {
    /// macOS's answer, as the app acts on it: a policy's refusal is a
    /// refusal like the person's.
    fn from(status: macos_privacy::AuthorizationStatus) -> Self {
        use macos_privacy::AuthorizationStatus;

        match status {
            AuthorizationStatus::Authorized => Self::Allowed,
            AuthorizationStatus::Denied | AuthorizationStatus::Restricted => Self::Refused,
            AuthorizationStatus::NotDetermined => Self::NotAsked,
        }
    }
}
