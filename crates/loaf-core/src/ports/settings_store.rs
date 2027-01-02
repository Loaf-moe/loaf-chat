//! Where the app's own settings are kept, apart from any account.

use core::fmt;

use async_trait::async_trait;

use crate::settings::AppSettings;

/// Keeps the app's settings on the device; signing out leaves them.
#[async_trait]
pub trait SettingsStore: Send + Sync {
    /// The settings kept; `None` when none ever were.
    async fn read(&self) -> Result<Option<AppSettings>, SettingsReadError>;

    /// Keeps `settings` in place of what was kept, whole or not at all: a
    /// write that fails leaves what was kept before.
    async fn write(&self, settings: AppSettings) -> Result<(), SettingsWriteError>;
}

/// The kept settings couldn't be read, or aren't settings this app reads.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("couldn't read the settings: {cause}")]
pub struct SettingsReadError {
    /// Why, in the words of whatever failed: the system's for a file that
    /// can't be read, the parser's for one that doesn't parse.
    pub cause: String,
}

impl SettingsReadError {
    /// The read that failed because of `cause`.
    pub fn new(cause: impl fmt::Display) -> Self {
        Self {
            cause: cause.to_string(),
        }
    }
}

/// The settings couldn't be kept.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("couldn't save the settings: {cause}")]
pub struct SettingsWriteError {
    /// Why, in the words of whatever failed.
    pub cause: String,
}

impl SettingsWriteError {
    /// The write that failed because of `cause`.
    pub fn new(cause: impl fmt::Display) -> Self {
        Self {
            cause: cause.to_string(),
        }
    }
}
