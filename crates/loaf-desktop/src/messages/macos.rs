//! What the app says on macOS alone, by where it shows.

use loaf_core::ports::secret_store::SecretStoreError;

// A start that failed.

/// The heading when the keychain couldn't be opened.
pub const COULDNT_OPEN_SECRET_STORE: &str = "couldn't open your keychain";

// Sign-in.

/// Why the keychain couldn't be used, as a clause a sentence takes.
#[must_use]
pub fn secret_store_cause(error: &SecretStoreError) -> String {
    match error {
        SecretStoreError::NotRunning => "no keychain is available".to_owned(),
        SecretStoreError::NoDefault => "there's no default keychain".to_owned(),
        SecretStoreError::Locked => "your keychain is locked".to_owned(),
        SecretStoreError::Denied => "keychain access was denied".to_owned(),
        SecretStoreError::PromptFailed => "the keychain's unlock prompt closed before it was answered".to_owned(),
        SecretStoreError::Other { message } => format!("your keychain failed: {message}"),
    }
}

// The account's call.

/// The line under [`NO_MICROPHONE`](super::NO_MICROPHONE).
pub const NO_INPUT_DEVICE_HERE: &str = "This Mac has no input device.";
/// The line under [`CAMERA_BLOCKED`](super::CAMERA_BLOCKED).
pub const CAMERA_REFUSED: &str = "macOS denied loaf access to the camera.";
/// What is asked for the camera, as a sentence that says it couldn't be
/// asked starts.
pub(super) const CAMERA_ASKED_OF: &str = "macOS";
/// The line under [`NO_CAMERA`](super::NO_CAMERA).
pub const NO_CAMERA_HERE: &str = "This Mac has no camera.";
/// What captures the screen on this system, as a sentence names it.
pub(super) const CAPTURING_SYSTEM: &str = "macOS";
