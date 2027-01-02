//! What the app says on Linux alone, by where it shows.

use loaf_core::ports::secret_store::SecretStoreError;

// A start that failed.

/// The heading when the Secret Service couldn't be reached.
pub const COULDNT_OPEN_SECRET_STORE: &str = "couldn't reach the Secret Service";

// Sign-in.

/// Why the Secret Service couldn't be used, as a clause a sentence takes.
#[must_use]
pub fn secret_store_cause(error: &SecretStoreError) -> String {
    match error {
        SecretStoreError::NotRunning => "no Secret Service is running (org.freedesktop.secrets)".to_owned(),
        SecretStoreError::NoDefault => "the Secret Service has no default collection".to_owned(),
        SecretStoreError::Locked => "the Secret Service's default collection is locked".to_owned(),
        SecretStoreError::Denied => "the Secret Service's unlock prompt was dismissed".to_owned(),
        SecretStoreError::PromptFailed => "the Secret Service's unlock prompt closed before it was answered".to_owned(),
        SecretStoreError::Other { message } => format!("the Secret Service failed: {message}"),
    }
}

// The account's call.

/// The line under [`NO_MICROPHONE`](super::NO_MICROPHONE).
pub const NO_INPUT_DEVICE_HERE: &str = "This computer has no input device.";
/// The line under [`CAMERA_BLOCKED`](super::CAMERA_BLOCKED).
pub const CAMERA_REFUSED: &str = "The desktop portal denied loaf access to the camera.";
/// What is asked for the camera, as a sentence that says it couldn't be
/// asked starts.
pub(super) const CAMERA_ASKED_OF: &str = "The desktop's portal";
/// The line under [`NO_CAMERA`](super::NO_CAMERA).
pub const NO_CAMERA_HERE: &str = "This computer has no camera.";
/// What captures the screen on this system, as a sentence names it.
pub(super) const CAPTURING_SYSTEM: &str = "the desktop";
