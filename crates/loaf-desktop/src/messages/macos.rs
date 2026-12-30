//! What the app says on screen on macOS.

use loaf_core::ports::secret_store::SecretStoreError;

/// The heading when the keychain couldn't be opened.
pub const COULDNT_OPEN_SECRET_STORE: &str = "couldn't open your keychain";

/// Why the keychain couldn't be used, as a sentence.
#[must_use]
pub fn secret_store_cause(error: &SecretStoreError) -> String {
    match error {
        SecretStoreError::NotRunning => "No keychain is available.".to_owned(),
        SecretStoreError::NoDefault => "There's no default keychain.".to_owned(),
        SecretStoreError::Locked => "Your keychain is locked.".to_owned(),
        SecretStoreError::Denied => "Keychain access was denied.".to_owned(),
        SecretStoreError::PromptFailed => "The keychain's unlock prompt closed before it was answered.".to_owned(),
        SecretStoreError::Other { message } => format!("Your keychain failed: {}.", message.trim_end_matches('.')),
    }
}

/// The line under [`NO_MICROPHONE`](super::NO_MICROPHONE).
pub const NO_INPUT_DEVICE_HERE: &str = "This Mac has no input device.";

/// The line under [`NO_CAMERA`](super::NO_CAMERA).
pub const NO_CAMERA_HERE: &str = "This Mac has no camera.";
