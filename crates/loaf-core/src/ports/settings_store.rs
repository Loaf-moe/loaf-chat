//! Where the app's own settings are kept, apart from any account.

use async_trait::async_trait;

use crate::settings::AppSettings;

/// Keeps the app's settings on the device; signing out leaves them.
#[async_trait]
pub trait SettingsStore: Send + Sync {
    /// The settings kept; `None` when none ever were.
    ///
    /// # Errors
    ///
    /// [`SettingsStoreError::Unreadable`] when what is kept doesn't parse;
    /// [`SettingsStoreError::CouldntRead`] when it can't be read at all.
    async fn read(&self) -> Result<Option<AppSettings>, SettingsStoreError>;

    /// Keeps `settings` in place of what was kept, whole or not at all.
    ///
    /// # Errors
    ///
    /// [`SettingsStoreError::CouldntWrite`] when they can't be kept; what was
    /// kept before stays.
    async fn write(&self, settings: &AppSettings) -> Result<(), SettingsStoreError>;
}

/// Why the app's settings couldn't be read or kept.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SettingsStoreError {
    /// What is kept isn't settings this app reads, in the store's words.
    #[error("the kept settings are unreadable: {cause}")]
    Unreadable { cause: String },
    /// The kept settings couldn't be read, in the store's words.
    #[error("couldn't read the settings: {message}")]
    CouldntRead { message: String },
    /// The settings couldn't be kept, in the store's words.
    #[error("couldn't keep the settings: {message}")]
    CouldntWrite { message: String },
}
