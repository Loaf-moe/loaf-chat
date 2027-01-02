//! The session's secrets in the OS keychain: the macOS Keychain, the
//! Secret Service on Linux, or Credential Manager on Windows.

use alloc::sync::Arc;
use core::error::Error as StdError;

#[cfg(target_os = "macos")]
use apple_native_keyring_store::keychain::Store;
use async_trait::async_trait;
use keyring_core::{CredentialStore, Entry, Error};
use loaf_core::ports::secret_store::{SecretStore, SecretStoreError};
#[cfg(target_os = "linux")]
use secret_service::Error as Service;
#[cfg(target_os = "macos")]
use security_framework::base::Error as Status;
use tokio::task::spawn_blocking;
#[cfg(target_os = "windows")]
use windows_native_keyring_store::Store;
#[cfg(target_os = "linux")]
use zbus::fdo;
#[cfg(target_os = "linux")]
use zbus_secret_service_keyring_store::Store;

use crate::identity::BUNDLE_ID;

/// The Keychain service every Loaf entry is filed under.
const SERVICE: &str = BUNDLE_ID;

/// Generic passwords in the login keychain (or the default Secret Service
/// collection, or Credential Manager), one per key, under one service.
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
    match error {
        Error::NoStorageAccess(platform) | Error::PlatformFailure(platform) => platform_error(&*platform)
            .unwrap_or_else(|| SecretStoreError::Other {
                message: platform.to_string(),
            }),
        other => SecretStoreError::Other {
            message: other.to_string(),
        },
    }
}

/// The port's error for a Keychain `OSStatus`.
#[cfg(target_os = "macos")]
#[must_use]
pub fn status_error(code: i32, message: String) -> SecretStoreError {
    match code {
        // The person or the system refused this app.
        objc2_security::errSecUserCanceled
        | objc2_security::errSecAuthFailed
        | objc2_security::errSecWrPerm
        | objc2_security::errSecInvalidOwnerEdit => SecretStoreError::Denied,
        objc2_security::errSecInteractionNotAllowed => SecretStoreError::Locked,
        objc2_security::errSecNotAvailable => SecretStoreError::NotRunning,
        objc2_security::errSecNoSuchKeychain => SecretStoreError::NoDefault,
        _ => SecretStoreError::Other { message },
    }
}

/// The port's error for the `OSStatus` inside a store's platform error, if it has one.
#[cfg(target_os = "macos")]
fn platform_error(error: &(dyn StdError + Send + Sync + 'static)) -> Option<SecretStoreError> {
    error
        .downcast_ref::<Status>()
        .map(|status| status_error(status.code(), status.to_string()))
}

/// The port's error for a Secret Service error, where it names a case the
/// port has. `NoResult` comes from the `default` alias naming no collection;
/// the bus answers `ServiceUnknown` when nothing provides the Secret Service.
#[cfg(target_os = "linux")]
#[must_use]
#[expect(
    clippy::wildcard_enum_match_arm,
    reason = "secret-service's Error is non_exhaustive; every other case keeps its words as Other"
)]
pub fn service_error(error: &Service) -> Option<SecretStoreError> {
    match error {
        Service::Zbus(bus) => matches!(fdo::Error::from(bus.clone()), fdo::Error::ServiceUnknown(_))
            .then_some(SecretStoreError::NotRunning),
        Service::ZbusFdo(fdo::Error::ServiceUnknown(_)) | Service::Unavailable => Some(SecretStoreError::NotRunning),
        Service::NoResult => Some(SecretStoreError::NoDefault),
        Service::Locked => Some(SecretStoreError::Locked),
        Service::Prompt => Some(SecretStoreError::Denied),
        Service::PromptDisconnected => Some(SecretStoreError::PromptFailed),
        _ => None,
    }
}

/// The port's error for the Secret Service error inside a store's platform
/// error, if it has one the port names.
#[cfg(target_os = "linux")]
fn platform_error(error: &(dyn StdError + Send + Sync + 'static)) -> Option<SecretStoreError> {
    error.downcast_ref::<Service>().and_then(service_error)
}

/// No case of the port's for a Credential Manager error: the store keeps
/// the Windows error code inside a type of its own.
#[cfg(target_os = "windows")]
const fn platform_error(_error: &(dyn StdError + Send + Sync + 'static)) -> Option<SecretStoreError> {
    None
}

#[cfg(test)]
mod unit_tests {
    use std::io;

    use keyring_core::Error;
    use loaf_core::ports::secret_store::{SecretStore as _, SecretStoreError};

    #[cfg(target_os = "macos")]
    use objc2_security::{
        errSecAuthFailed, errSecInteractionNotAllowed, errSecInvalidKeychain, errSecInvalidOwnerEdit,
        errSecMissingEntitlement, errSecNoSuchKeychain, errSecNotAvailable, errSecUserCanceled, errSecWrPerm,
    };

    #[cfg(target_os = "linux")]
    use zbus::Message;
    #[cfg(target_os = "linux")]
    use zbus_secret_service_keyring_store::errors::decode_error;

    #[cfg(target_os = "macos")]
    use super::status_error;
    use super::{Keychain, store_error};

    #[cfg(target_os = "macos")]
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

    #[cfg(target_os = "macos")]
    #[test]
    fn a_locked_keychain_is_locked() {
        assert_eq!(
            status_error(errSecInteractionNotAllowed, "no".to_owned()),
            SecretStoreError::Locked
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn no_keychain_service_is_not_running() {
        assert_eq!(
            status_error(errSecNotAvailable, "no".to_owned()),
            SecretStoreError::NotRunning
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_missing_keychain_is_no_default() {
        assert_eq!(
            status_error(errSecNoSuchKeychain, "no".to_owned()),
            SecretStoreError::NoDefault
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn other_statuses_keep_their_words() {
        for code in [errSecMissingEntitlement, errSecInvalidKeychain] {
            assert_eq!(
                status_error(code, "its words".to_owned()),
                SecretStoreError::Other {
                    message: "its words".to_owned()
                },
                "{code}"
            );
        }
    }

    #[test]
    fn storage_access_without_a_platform_error_keeps_its_text() {
        let error = Error::NoStorageAccess(Box::new(io::Error::other("no access")));
        assert_eq!(
            store_error(error),
            SecretStoreError::Other {
                message: "no access".to_owned()
            }
        );
    }

    #[test]
    fn bad_encoding_is_other() {
        assert!(matches!(
            store_error(Error::BadEncoding(vec![0xff])),
            SecretStoreError::Other { message: _ }
        ));
    }

    /// The port's error for `error` wrapped as the store wraps it: no
    /// access for a lock, a missing result or a prompt, else a failure.
    #[cfg(target_os = "linux")]
    fn from_service(error: secret_service::Error) -> SecretStoreError {
        store_error(decode_error(error))
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn no_service_provider_is_not_running() {
        assert_eq!(
            from_service(secret_service::Error::Unavailable),
            SecretStoreError::NotRunning
        );
    }

    /// What secret-service reports when the bus has no Secret Service to
    /// start: the bus's own `ServiceUnknown` reply.
    #[cfg(target_os = "linux")]
    fn service_unknown() -> secret_service::Error {
        let call = Message::method_call("/org/freedesktop/secrets", "OpenSession")
            .unwrap()
            .destination("org.freedesktop.secrets")
            .unwrap()
            .build(&())
            .unwrap();
        let reply = Message::error(&call.header(), "org.freedesktop.DBus.Error.ServiceUnknown")
            .unwrap()
            .build(&("The name org.freedesktop.secrets was not provided by any .service files",))
            .unwrap();
        secret_service::Error::Zbus(zbus::Error::from(reply))
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_bus_with_no_secret_service_is_not_running() {
        assert_eq!(from_service(service_unknown()), SecretStoreError::NotRunning);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn no_default_collection_is_no_default() {
        assert_eq!(
            from_service(secret_service::Error::NoResult),
            SecretStoreError::NoDefault
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_collection_still_locked_is_locked() {
        assert_eq!(from_service(secret_service::Error::Locked), SecretStoreError::Locked);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn dismissed_prompt_is_denied() {
        assert_eq!(from_service(secret_service::Error::Prompt), SecretStoreError::Denied);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_prompt_cut_off_is_prompt_failed() {
        assert_eq!(
            from_service(secret_service::Error::PromptDisconnected),
            SecretStoreError::PromptFailed
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn other_service_errors_keep_their_words() {
        let error = Error::PlatformFailure(Box::new(secret_service::Error::Crypto("bad padding")));
        assert!(matches!(store_error(error), SecretStoreError::Other { message: _ }));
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
