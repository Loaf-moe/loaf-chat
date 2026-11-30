//! The desktop's implementations of the core's platform ports.

use alloc::sync::Arc;

use async_trait::async_trait;
use loaf_core::core::Platform;
use loaf_core::ports::auth_browser::{AuthBrowser, AuthBrowserError};
use loaf_core::ports::secret_store::{SecretStore, SecretStoreError};
use url::Url;

/// The ports for this platform.
#[must_use]
pub fn ports() -> Platform {
    Platform {
        secrets: Arc::new(NoSecrets),
        auth_browser: Arc::new(NoBrowser),
    }
}

/// Stands in until the Keychain store lands.
struct NoSecrets;

#[async_trait]
impl SecretStore for NoSecrets {
    async fn get(&self, _key: &str) -> Result<Option<String>, SecretStoreError> {
        Err(SecretStoreError::Unavailable)
    }
    async fn set(&self, _key: &str, _value: &str) -> Result<(), SecretStoreError> {
        Err(SecretStoreError::Unavailable)
    }
    async fn delete(&self, _key: &str) -> Result<(), SecretStoreError> {
        Err(SecretStoreError::Unavailable)
    }
}

/// Stands in until the macOS sheet lands.
struct NoBrowser;

#[async_trait]
impl AuthBrowser for NoBrowser {
    async fn redirect_uri(&self) -> Result<Url, AuthBrowserError> {
        Err(AuthBrowserError::CouldntOpen)
    }
    async fn authenticate(&self, _url: Url) -> Result<Url, AuthBrowserError> {
        Err(AuthBrowserError::CouldntOpen)
    }
}
