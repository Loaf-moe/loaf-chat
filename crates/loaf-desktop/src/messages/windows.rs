//! What the app says on Windows alone, by where it shows.

use loaf_core::ports::secret_store::SecretStoreError;

// A start that failed.

/// The heading when Credential Manager couldn't be opened.
pub const COULDNT_OPEN_SECRET_STORE: &str = "couldn't open Credential Manager";

// Sign-in.

/// Why Credential Manager couldn't be used, as a clause a sentence takes.
/// Its errors all arrive as `Other`, with Windows's own words.
#[must_use]
pub fn secret_store_cause(error: &SecretStoreError) -> String {
    match error {
        SecretStoreError::Other { message } => format!("Credential Manager failed: {message}"),
        SecretStoreError::NotRunning
        | SecretStoreError::NoDefault
        | SecretStoreError::Locked
        | SecretStoreError::Denied
        | SecretStoreError::PromptFailed => format!("Credential Manager failed: {error}"),
    }
}

// The account's call. Calls aren't on Windows yet, and these are Linux's words.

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
