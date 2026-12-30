//! The Secret Service: its store, and its errors as the port names them.

use core::error::Error as StdError;

use loaf_core::ports::secret_store::SecretStoreError;
use secret_service::Error as Service;
use zbus::fdo;
pub(super) use zbus_secret_service_keyring_store::Store;

/// The port's error for a Secret Service error, where it names a case the
/// port has. `NoResult` comes from the `default` alias naming no collection;
/// the bus answers `ServiceUnknown` when nothing provides the Secret Service.
#[must_use]
#[expect(
    clippy::wildcard_enum_match_arm,
    reason = "secret-service's Error is non_exhaustive; every other case keeps its words as Other"
)]
fn service_error(error: &Service) -> Option<SecretStoreError> {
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
pub(super) fn platform_error(error: &(dyn StdError + Send + Sync + 'static)) -> Option<SecretStoreError> {
    error.downcast_ref::<Service>().and_then(service_error)
}

#[cfg(test)]
mod unit_tests {
    use keyring_core::Error;
    use loaf_core::ports::secret_store::SecretStoreError;
    use zbus::Message;
    use zbus_secret_service_keyring_store::errors::decode_error;

    use super::super::store_error;

    /// The port's error for `error` wrapped as the store wraps it: no
    /// access for a lock, a missing result or a prompt, else a failure.
    fn from_service(error: secret_service::Error) -> SecretStoreError {
        store_error(decode_error(error))
    }

    #[test]
    fn no_service_provider_is_not_running() {
        assert_eq!(
            from_service(secret_service::Error::Unavailable),
            SecretStoreError::NotRunning
        );
    }

    /// What secret-service reports when the bus has no Secret Service to
    /// start: the bus's own `ServiceUnknown` reply.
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

    #[test]
    fn a_bus_with_no_secret_service_is_not_running() {
        assert_eq!(from_service(service_unknown()), SecretStoreError::NotRunning);
    }

    #[test]
    fn no_default_collection_is_no_default() {
        assert_eq!(
            from_service(secret_service::Error::NoResult),
            SecretStoreError::NoDefault
        );
    }

    #[test]
    fn a_collection_still_locked_is_locked() {
        assert_eq!(from_service(secret_service::Error::Locked), SecretStoreError::Locked);
    }

    #[test]
    fn dismissed_prompt_is_denied() {
        assert_eq!(from_service(secret_service::Error::Prompt), SecretStoreError::Denied);
    }

    #[test]
    fn a_prompt_cut_off_is_prompt_failed() {
        assert_eq!(
            from_service(secret_service::Error::PromptDisconnected),
            SecretStoreError::PromptFailed
        );
    }

    #[test]
    fn other_service_errors_keep_their_words() {
        let error = Error::PlatformFailure(Box::new(secret_service::Error::Crypto("bad padding")));
        assert!(matches!(store_error(error), SecretStoreError::Other { message: _ }));
    }
}
