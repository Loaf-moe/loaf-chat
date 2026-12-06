//! The desktop's implementations of the core's platform ports.

use alloc::sync::Arc;

use loaf_core::core::Platform;
use loaf_core::ports::secret_store::SecretStoreError;

#[cfg(target_os = "macos")]
pub mod auth_browser;
#[cfg(target_os = "linux")]
pub mod loopback;
pub mod secret_store;

/// The ports for this platform.
///
/// # Errors
///
/// The keychain couldn't be opened.
pub fn ports() -> Result<Platform, SecretStoreError> {
    Ok(Platform {
        secrets: Arc::new(secret_store::Keychain::new()?),
        #[cfg(target_os = "macos")]
        auth_browser: Arc::new(auth_browser::WebAuthSheet),
        #[cfg(target_os = "linux")]
        auth_browser: Arc::new(loopback::Loopback::default()),
    })
}
