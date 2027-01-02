//! Whether the operating system lets this app use the microphone. macOS
//! asks the person once and keeps the answer; Linux asks nothing.

/// Whether this app may use the microphone.
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(
    target_os = "linux",
    expect(dead_code, reason = "Linux asks nothing, so it only ever allows")
)]
pub enum MicrophoneAccess {
    /// It may.
    Allowed,
    /// The person or a policy refused it; only the system's settings
    /// change that.
    Refused,
    /// The person hasn't been asked yet.
    NotAsked,
    /// The system couldn't be asked, in its own words: an app with no
    /// usage description can't ask.
    Unaskable {
        /// The system's own text.
        text: String,
    },
}

/// The page of System Settings that lists the apps allowed the microphone.
#[cfg(target_os = "macos")]
pub const MICROPHONE_SETTINGS: Option<&str> =
    Some("x-apple.systempreferences:com.apple.preference.security?Privacy_Microphone");

/// Linux has no settings page that allows an app the microphone.
#[cfg(target_os = "linux")]
pub const MICROPHONE_SETTINGS: Option<&str> = None;

/// Whether this app may use the microphone, as the system has it now.
#[cfg(target_os = "macos")]
#[must_use]
pub fn microphone_access() -> MicrophoneAccess {
    use macos_privacy::{Permission, status};

    status(Permission::Microphone)
        .known()
        .map_or(MicrophoneAccess::Refused, MicrophoneAccess::from)
}

/// Whether this app may use the microphone: always, on Linux.
#[cfg(target_os = "linux")]
#[must_use]
pub const fn microphone_access() -> MicrophoneAccess {
    MicrophoneAccess::Allowed
}

/// Whether this app may use the microphone, after macOS has asked the
/// person when it hadn't yet: resolves with their answer.
#[cfg(target_os = "macos")]
pub async fn request_microphone_access() -> MicrophoneAccess {
    use macos_privacy::{Requestable, request};

    match request(Requestable::Microphone).await {
        Ok(status) => status.into(),
        Err(error) => {
            tracing::error!(%error, "macOS couldn't be asked for the microphone");
            MicrophoneAccess::Unaskable {
                text: error.to_string(),
            }
        }
    }
}

/// Whether this app may use the microphone: always, on Linux.
#[cfg(target_os = "linux")]
pub async fn request_microphone_access() -> MicrophoneAccess {
    MicrophoneAccess::Allowed
}

#[cfg(target_os = "macos")]
impl From<macos_privacy::AuthorizationStatus> for MicrophoneAccess {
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
