//! The browser step on macOS: `ASWebAuthenticationSession`, the system sheet
//! that shares Safari's sign-ins and returns to the app by itself, reached
//! through `frust-auth-session`.

use async_trait::async_trait;
use frust_auth_session::{AuthSession, AuthSessionCancel, AuthSessionRequest};
use loaf_core::ports::auth_browser::{AuthBrowser, AuthBrowserError};
use url::Url;

use super::browser_result;
use crate::identity::BUNDLE_ID;

/// The URL scheme the sheet watches for; the app's reverse domain.
const SCHEME: &str = BUNDLE_ID;

/// Signs in through the system's web authentication sheet.
pub struct WebAuthSheet;

#[async_trait]
impl AuthBrowser for WebAuthSheet {
    /// Where the provider sends the browser back to.
    async fn redirect_uri(&self) -> Result<Url, AuthBrowserError> {
        Url::parse(&format!("{SCHEME}:/callback")).map_err(|error| {
            tracing::error!(%error, "the redirect isn't a URL");
            AuthBrowserError::couldnt_open(error)
        })
    }

    async fn authenticate(&self, url: Url) -> Result<Url, AuthBrowserError> {
        let request = AuthSessionRequest::custom_scheme(url.as_str(), SCHEME);
        let (session, cancel) = AuthSession::start_with_cancel(request);
        let _closing = CloseOnDrop(cancel);
        browser_result(session.await)
    }
}

/// Closes the sheet when the `authenticate` future is dropped; closing a
/// finished session does nothing.
struct CloseOnDrop(AuthSessionCancel);

impl Drop for CloseOnDrop {
    fn drop(&mut self) {
        self.0.cancel();
    }
}

#[cfg(test)]
mod unit_tests {
    use loaf_core::ports::auth_browser::AuthBrowser as _;

    use super::WebAuthSheet;

    #[tokio::test]
    async fn redirect_is_apple_callback() {
        let redirect = WebAuthSheet.redirect_uri().await.unwrap();
        assert_eq!(redirect.as_str(), "moe.loaf.chat:/callback");
    }
}
