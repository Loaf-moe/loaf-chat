//! The macOS Keychain: its store, and its errors as the port names them.

use core::error::Error as StdError;

pub(super) use apple_native_keyring_store::keychain::Store;
use loaf_core::ports::secret_store::SecretStoreError;
use security_framework::base::Error as Status;

/// The port's error for a Keychain `OSStatus`.
#[must_use]
fn status_error(code: i32, message: String) -> SecretStoreError {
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
pub(super) fn platform_error(error: &(dyn StdError + Send + Sync + 'static)) -> Option<SecretStoreError> {
    error
        .downcast_ref::<Status>()
        .map(|status| status_error(status.code(), status.to_string()))
}

#[cfg(test)]
mod unit_tests {
    use loaf_core::ports::secret_store::SecretStoreError;
    use objc2_security::{
        errSecAuthFailed, errSecInteractionNotAllowed, errSecInvalidKeychain, errSecInvalidOwnerEdit,
        errSecMissingEntitlement, errSecNoSuchKeychain, errSecNotAvailable, errSecUserCanceled, errSecWrPerm,
    };

    use super::status_error;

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
    fn a_locked_keychain_is_locked() {
        assert_eq!(
            status_error(errSecInteractionNotAllowed, "no".to_owned()),
            SecretStoreError::Locked
        );
    }

    #[test]
    fn no_keychain_service_is_not_running() {
        assert_eq!(
            status_error(errSecNotAvailable, "no".to_owned()),
            SecretStoreError::NotRunning
        );
    }

    #[test]
    fn a_missing_keychain_is_no_default() {
        assert_eq!(
            status_error(errSecNoSuchKeychain, "no".to_owned()),
            SecretStoreError::NoDefault
        );
    }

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
}
