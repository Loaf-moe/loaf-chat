//! Credential Manager's store. Its errors have no case of the port's.

use core::error::Error as StdError;

use loaf_core::ports::secret_store::SecretStoreError;
pub(super) use windows_native_keyring_store::Store;

/// No case of the port's for a Credential Manager error: the store keeps
/// the Windows error code inside a type of its own.
pub(super) const fn platform_error(_error: &(dyn StdError + Send + Sync + 'static)) -> Option<SecretStoreError> {
    None
}
