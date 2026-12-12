//! The desktop's implementations of the core's platform ports.

use alloc::sync::Arc;

use loaf_core::core::Platform;
use loaf_core::ports::secret_store::SecretStoreError;

pub mod auth_browser;
pub mod secret_store;

/// The ports for this platform.
///
/// # Errors
///
/// The Keychain couldn't be opened.
pub fn ports() -> Result<Platform, SecretStoreError> {
    Ok(Platform {
        secrets: Arc::new(secret_store::Keychain::new()?),
        auth_browser: Arc::new(auth_browser::WebAuthSheet),
    })
}
