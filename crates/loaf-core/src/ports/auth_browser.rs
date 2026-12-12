//! The system browser that browser sign-ins happen in, and why one failed.

use core::fmt::Display;

use async_trait::async_trait;
use url::Url;

/// The system browser a sign-in with OAuth or SSO happens in.
#[async_trait]
pub trait AuthBrowser: Send + Sync {
    /// Where the provider sends the browser back to. Desktop binds its
    /// loopback listener here, so the port is known; Apple returns its
    /// callback scheme.
    async fn redirect_uri(&self) -> Result<Url, AuthBrowserError>;
    /// Opens `url` and resolves with the URL the browser came back to.
    /// Dropping the future closes the pending page.
    async fn authenticate(&self, url: Url) -> Result<Url, AuthBrowserError>;
}

/// Why a browser sign-in came back without a callback.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum AuthBrowserError {
    /// The person closed the page before the provider sent them back.
    #[error("browser sign-in was cancelled")]
    Cancelled,
    /// The platform couldn't open a browser for the page; `message` says why.
    #[error("browser couldn't be opened: {message}")]
    CouldntOpen { message: String },
}

impl AuthBrowserError {
    /// [`AuthBrowserError::CouldntOpen`], because of `cause`.
    pub fn couldnt_open(cause: impl Display) -> Self {
        Self::CouldntOpen {
            message: cause.to_string(),
        }
    }
}
