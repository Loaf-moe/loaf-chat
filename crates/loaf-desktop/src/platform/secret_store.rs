//! The session's secrets in the OS keychain: the macOS Keychain, or the
//! Secret Service on Linux.

/// The Secret Service.
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
use self::linux::{Store, platform_error};

/// The macOS Keychain.
#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
use self::macos::{Store, platform_error};

use alloc::sync::Arc;

use async_trait::async_trait;
use keyring_core::{CredentialStore, Entry, Error};
use loaf_core::ports::secret_store::{SecretStore, SecretStoreError};
use tokio::task::spawn_blocking;

use crate::identity::BUNDLE_ID;

/// The Keychain service every Loaf entry is filed under.
const SERVICE: &str = BUNDLE_ID;

/// Generic passwords in the login keychain (or the default Secret Service
/// collection), one per key, under one service.
pub struct Keychain {
    /// The OS keychain.
    store: Arc<CredentialStore>,
    /// The service the entries are filed under.
    service: &'static str,
}

impl Keychain {
    /// The app's entries in the OS keychain.
    ///
    /// # Errors
    ///
    /// The store's error, mapped as [`store_error`] does.
    pub fn new() -> Result<Self, SecretStoreError> {
        Self::with_service(SERVICE)
    }

    /// Entries under `service`; tests use their own.
    fn with_service(service: &'static str) -> Result<Self, SecretStoreError> {
        let store: Arc<CredentialStore> = Store::new().map_err(store_error)?;
        Ok(Self { store, service })
    }

    /// Runs `call` on the entry for `key` on a blocking thread: keychain calls block.
    async fn with_entry<T, F>(&self, key: &str, call: F) -> Result<T, SecretStoreError>
    where
        T: Send + 'static,
        F: FnOnce(&Entry) -> keyring_core::Result<T> + Send + 'static,
    {
        let store = Arc::clone(&self.store);
        let service = self.service;
        let key = key.to_owned();
        spawn_blocking(move || call(&Entry::new_in_store(&store, service, &key)?))
            .await
            .map_err(|error| SecretStoreError::Other {
                message: error.to_string(),
            })?
            .map_err(store_error)
    }
}

#[async_trait]
impl SecretStore for Keychain {
    async fn get(&self, key: &str) -> Result<Option<String>, SecretStoreError> {
        self.with_entry(key, |entry| match entry.get_password() {
            Ok(value) => Ok(Some(value)),
            Err(Error::NoEntry) => Ok(None),
            Err(error) => Err(error),
        })
        .await
    }

    async fn set(&self, key: &str, value: &str) -> Result<(), SecretStoreError> {
        let value = value.to_owned();
        self.with_entry(key, move |entry| entry.set_password(&value)).await
    }

    async fn delete(&self, key: &str) -> Result<(), SecretStoreError> {
        self.with_entry(key, |entry| match entry.delete_credential() {
            Ok(()) | Err(Error::NoEntry) => Ok(()),
            Err(error) => Err(error),
        })
        .await
    }
}

/// The port's error for a store error, by the platform's own error where it
/// carries one. (Both types are foreign here, so this can't be a `From`.)
#[must_use]
#[expect(
    clippy::wildcard_enum_match_arm,
    reason = "keyring's Error is non_exhaustive; every other case is Other"
)]
pub fn store_error(error: Error) -> SecretStoreError {
    // The port's case drops the platform's words; the log keeps them.
    tracing::warn!(%error, "the secret store failed");
    match error {
        Error::NoStorageAccess(platform) => platform_error(&*platform).unwrap_or(SecretStoreError::Locked),
        Error::PlatformFailure(platform) => platform_error(&*platform).unwrap_or_else(|| SecretStoreError::Other {
            message: platform.to_string(),
        }),
        other => SecretStoreError::Other {
            message: other.to_string(),
        },
    }
}

#[cfg(test)]
mod unit_tests {
    use std::io;

    use keyring_core::Error;
    use loaf_core::ports::secret_store::{SecretStore as _, SecretStoreError};

    use super::{Keychain, store_error};

    #[test]
    fn storage_access_without_a_platform_error_is_locked() {
        let error = Error::NoStorageAccess(Box::new(io::Error::other("locked")));
        assert_eq!(store_error(error), SecretStoreError::Locked);
    }

    #[test]
    fn bad_encoding_is_other() {
        assert!(matches!(
            store_error(Error::BadEncoding(vec![0xff])),
            SecretStoreError::Other { message: _ }
        ));
    }

    /// Touches the OS keychain, so it runs only on request.
    #[tokio::test]
    #[ignore = "uses the real OS keychain"]
    async fn round_trip_in_login_keychain() {
        let keychain = Keychain::with_service("moe.loaf.chat.test").unwrap();
        keychain.set("probe", "value").await.unwrap();
        assert_eq!(keychain.get("probe").await.unwrap().as_deref(), Some("value"));
        keychain.delete("probe").await.unwrap();
        assert_eq!(keychain.get("probe").await.unwrap(), None);
        keychain.delete("probe").await.unwrap();
    }
}
