//! Where the platform keeps secrets, and why it couldn't.

use async_trait::async_trait;

/// Where the platform keeps secrets: the OS's own secret store.
#[async_trait]
pub trait SecretStore: Send + Sync {
    /// Returns what is stored under `key`; `None` when nothing is.
    async fn get(&self, key: &str) -> Result<Option<String>, SecretStoreError>;
    /// Stores `value` under `key`, replacing what was there. The value is
    /// kept once this returns `Ok`.
    async fn set(&self, key: &str, value: &str) -> Result<(), SecretStoreError>;
    /// Deletes what is stored under `key`; deleting nothing is `Ok`.
    async fn delete(&self, key: &str) -> Result<(), SecretStoreError>;
}

/// Why the platform's secret store couldn't be used.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SecretStoreError {
    /// There is no store service to talk to.
    #[error("no secret store is running")]
    NotRunning,
    /// The store has no default collection to keep secrets in.
    #[error("the secret store has no default collection")]
    NoDefault,
    /// The store stayed locked after this app asked for it to be unlocked.
    #[error("the secret store is locked")]
    Locked,
    /// The person or the platform refused this app access.
    #[error("access to the secret store was denied")]
    Denied,
    /// The prompt to unlock the store ended without an answer.
    #[error("the secret store's unlock prompt closed before it was answered")]
    PromptFailed,
    /// Anything else the platform reported, in its own words.
    #[error("the secret store failed: {message}")]
    Other { message: String },
}
