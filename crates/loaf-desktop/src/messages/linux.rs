//! What the app says on screen on Linux.

use loaf_core::ports::secret_store::SecretStoreError;

#[cfg(feature = "portal")]
use crate::platform::portal::{PORTAL, PortalError};

/// The switch for every process of the microphone at once.
#[cfg(feature = "pipewire")]
pub const MICROPHONE_PROCESSING: &str = "microphone processing";

/// The switch for taking the call's own sound out of the microphone.
#[cfg(feature = "pipewire")]
pub const ECHO_CANCELLATION: &str = "echo cancellation";

/// The switch for cutting rumble below the voice.
#[cfg(feature = "pipewire")]
pub const HIGH_PASS_FILTER: &str = "high-pass filter";

/// The switch for taking noise out of the microphone.
#[cfg(feature = "pipewire")]
pub const NOISE_SUPPRESSION: &str = "noise suppression";

/// The switch for levelling the voice to an even loudness.
#[cfg(feature = "pipewire")]
pub const GAIN_CONTROL: &str = "automatic gain control";

/// The heading when the Secret Service couldn't be reached.
pub const COULDNT_OPEN_SECRET_STORE: &str = "couldn't reach the Secret Service";

/// Why the Secret Service couldn't be used, as a sentence.
#[must_use]
pub fn secret_store_cause(error: &SecretStoreError) -> String {
    match error {
        SecretStoreError::NotRunning => {
            "No Secret Service is running: there's no session bus, or nothing on it provides org.freedesktop.secrets."
                .to_owned()
        }
        SecretStoreError::NoDefault => "The Secret Service has no default collection.".to_owned(),
        SecretStoreError::Locked => "The Secret Service's default collection is locked.".to_owned(),
        SecretStoreError::Denied => "The Secret Service's unlock prompt was dismissed.".to_owned(),
        SecretStoreError::PromptFailed => {
            "The Secret Service's unlock prompt closed before it was answered.".to_owned()
        }
        SecretStoreError::Other { message } => {
            format!("The Secret Service failed: {}.", message.trim_end_matches('.'))
        }
    }
}

/// The line under [`NO_MICROPHONE`](super::NO_MICROPHONE).
pub const NO_INPUT_DEVICE_HERE: &str = "This computer has no input device.";

/// The line under [`NO_CAMERA`](super::NO_CAMERA).
pub const NO_CAMERA_HERE: &str = "This computer has no camera.";

/// Why `PipeWire` can't be used, to capture, to play, or to list devices.
#[cfg(feature = "pipewire")]
#[must_use]
pub fn pipewire_unreachable(cause: &str) -> String {
    format!("can't reach PipeWire: {cause}")
}
/// Why the call's sound stopped being played, in `PipeWire`'s words.
#[cfg(feature = "pipewire")]
#[must_use]
pub fn pipewire_stopped_playing(cause: &str) -> String {
    format!("PipeWire stopped playing: {cause}")
}
/// Why the microphone stopped being sent, in `PipeWire`'s words.
#[cfg(feature = "pipewire")]
#[must_use]
pub fn pipewire_stopped(cause: &str) -> String {
    format!("PipeWire stopped capturing the microphone: {cause}")
}

/// What went wrong asking the settings portal.
#[cfg(feature = "portal")]
pub(super) fn portal_cause(error: &PortalError) -> String {
    match error {
        PortalError::NoBus { message } => format!("there's no session bus to ask: {message}"),
        PortalError::NotProvided => {
            format!("nothing on the session bus provides {PORTAL}: xdg-desktop-portal isn't running or installed")
        }
        PortalError::NoSettings { message } => format!("{PORTAL} doesn't answer for its settings: {message}"),
    }
}

#[cfg(test)]
mod unit_tests {
    #[cfg(feature = "portal")]
    use super::super::system_appearance_unavailable;
    use super::super::unit_tests::secret_store_errors;
    use super::secret_store_cause;
    #[cfg(feature = "portal")]
    use crate::platform::portal::PortalError;
    #[cfg(feature = "portal")]
    use crate::platform::system_settings::Unavailable;

    #[test]
    fn every_secret_store_cause_names_the_secret_service() {
        for error in secret_store_errors() {
            let cause = secret_store_cause(&error);
            assert!(cause.contains("Secret Service"), "{cause}");
            assert!(!cause.to_lowercase().contains("keychain"), "{cause}");
        }
    }

    #[cfg(feature = "portal")]
    #[test]
    fn a_missing_portal_names_it_and_the_program() {
        let why = system_appearance_unavailable(&Unavailable::Portal(PortalError::NotProvided));
        assert!(why.contains("org.freedesktop.portal.Desktop"), "{why}");
        assert!(why.contains("xdg-desktop-portal"), "{why}");
    }

    #[cfg(feature = "portal")]
    #[test]
    fn a_portal_that_cant_be_asked_keeps_its_words() {
        let causes = [
            PortalError::NoBus {
                message: "Address not found".to_owned(),
            },
            PortalError::NoSettings {
                message: "Unknown interface".to_owned(),
            },
        ];
        for cause in causes {
            let why = system_appearance_unavailable(&Unavailable::Portal(cause));
            assert!(
                why.contains("Address not found") || why.contains("Unknown interface"),
                "{why}"
            );
            assert!(why.starts_with(char::is_uppercase) && why.ends_with('.'), "{why}");
        }
    }
}
