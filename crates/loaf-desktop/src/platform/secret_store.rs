//! The session's secrets in the macOS Keychain.

use alloc::sync::Arc;
use core::error::Error as StdError;

use apple_native_keyring_store::keychain::Store;
use async_trait::async_trait;
use keyring_core::{CredentialStore, Entry, Error};
use loaf_core::ports::secret_store::{SecretStore, SecretStoreError};
use security_framework::base::Error as Status;
use tokio::task::spawn_blocking;

use crate::identity::BUNDLE_ID;

/// The Keychain service every Loaf entry is filed under.
const SERVICE: &str = BUNDLE_ID;

/// Generic passwords in the login keychain, one per key, under one service.
pub struct Keychain {
    /// The login keychain.
    store: Arc<CredentialStore>,
    /// The service the entries are filed under.
    service: &'static str,
}

impl Keychain {
    /// The app's entries in the login keychain.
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

    /// Runs `call` on the entry for `key` on a blocking thread: Keychain calls block.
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

/// The port's error for a store error, by the Keychain's status code where it
/// carries one. (Both types are foreign here, so this can't be a `From`.)
#[must_use]
#[expect(
    clippy::wildcard_enum_match_arm,
    reason = "keyring's Error is non_exhaustive; every other case is Other"
)]
pub fn store_error(error: Error) -> SecretStoreError {
    match error {
        Error::NoStorageAccess(platform) => status_of(&*platform)
            .map_or(SecretStoreError::Unavailable, |(code, message)| {
                status_error(code, message)
            }),
        Error::PlatformFailure(platform) => status_of(&*platform).map_or_else(
            || SecretStoreError::Other {
                message: platform.to_string(),
            },
            |(code, message)| status_error(code, message),
        ),
        other => SecretStoreError::Other {
            message: other.to_string(),
        },
    }
}

/// The port's error for a Keychain `OSStatus`.
#[must_use]
pub fn status_error(code: i32, message: String) -> SecretStoreError {
    match code {
        // The person or the system refused this app.
        objc2_security::errSecUserCanceled
        | objc2_security::errSecAuthFailed
        | objc2_security::errSecWrPerm
        | objc2_security::errSecInvalidOwnerEdit => SecretStoreError::Denied,
        // The keychain is locked or missing; a later try may work.
        objc2_security::errSecInteractionNotAllowed
        | objc2_security::errSecNotAvailable
        | objc2_security::errSecNoSuchKeychain
        | objc2_security::errSecInvalidKeychain => SecretStoreError::Unavailable,
        _ => SecretStoreError::Other { message },
    }
}

/// The `OSStatus` and its text inside a store's platform error, if it has one.
fn status_of(error: &(dyn StdError + Send + Sync + 'static)) -> Option<(i32, String)> {
    error
        .downcast_ref::<Status>()
        .map(|status| (status.code(), status.to_string()))
}

#[cfg(test)]
mod unit_tests {
    use std::io;

    use keyring_core::Error;
    use loaf_core::ports::secret_store::{SecretStore as _, SecretStoreError};

    use objc2_security::{
        errSecAuthFailed, errSecInteractionNotAllowed, errSecInvalidKeychain, errSecInvalidOwnerEdit,
        errSecMissingEntitlement, errSecNoSuchKeychain, errSecNotAvailable, errSecUserCanceled, errSecWrPerm,
    };

    use super::{Keychain, status_error, store_error};

    #[test]
    fn refusals_are_denied() {
        let codes = [
            errSecUserCanceled,
            errSecAuthFailed,
            errSecWrPerm,
            errSecInvalidOwnerEdit,
        ];
        for code in codes {
            assert_eq!(status_error(code, "no".to_owned()), SecretStoreError::Denied, "{code}");
        }
    }

    #[test]
    fn locked_or_missing_keychains_are_unavailable() {
        let codes = [
            errSecInteractionNotAllowed,
            errSecNotAvailable,
            errSecNoSuchKeychain,
            errSecInvalidKeychain,
        ];
        for code in codes {
            assert_eq!(
                status_error(code, "no".to_owned()),
                SecretStoreError::Unavailable,
                "{code}"
            );
        }
    }

    #[test]
    fn other_statuses_keep_their_words() {
        assert_eq!(
            status_error(errSecMissingEntitlement, "missing entitlement".to_owned()),
            SecretStoreError::Other {
                message: "missing entitlement".to_owned()
            }
        );
    }

    #[test]
    fn storage_access_without_a_status_is_unavailable() {
        let error = Error::NoStorageAccess(Box::new(io::Error::other("locked")));
        assert_eq!(store_error(error), SecretStoreError::Unavailable);
    }

    #[test]
    fn bad_encoding_is_other() {
        assert!(matches!(
            store_error(Error::BadEncoding(vec![0xff])),
            SecretStoreError::Other { message: _ }
        ));
    }

    /// Touches the login keychain, so it runs only on request.
    #[tokio::test]
    #[ignore = "uses the real login keychain"]
    async fn round_trip_in_login_keychain() {
        let keychain = Keychain::with_service("moe.loaf.chat.test").unwrap();
        keychain.set("probe", "value").await.unwrap();
        assert_eq!(keychain.get("probe").await.unwrap().as_deref(), Some("value"));
        keychain.delete("probe").await.unwrap();
        assert_eq!(keychain.get("probe").await.unwrap(), None);
        keychain.delete("probe").await.unwrap();
    }
}
