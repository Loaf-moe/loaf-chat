//! The browser step on macOS: `ASWebAuthenticationSession`, the system sheet
//! that shares Safari's sign-ins and returns to the app by itself, reached
//! through `frust-auth-session`.

use async_trait::async_trait;
use frust_auth_session::{AuthSession, AuthSessionCancel, AuthSessionError, AuthSessionOutcome, AuthSessionRequest};
use loaf_core::ports::auth_browser::{AuthBrowser, AuthBrowserError};
use url::Url;

use crate::identity::BUNDLE_ID;

/// The URL scheme the sheet watches for; the app's reverse domain.
const SCHEME: &str = BUNDLE_ID;

/// Signs in through the system's web authentication sheet.
pub struct WebAuthSheet;

/// What the sheet reports, as the port's result. A callback that isn't a
/// URL, and every failure to present the sheet, is `CouldntOpen`.
pub fn browser_result(outcome: Result<AuthSessionOutcome, AuthSessionError>) -> Result<Url, AuthBrowserError> {
    match outcome {
        Ok(AuthSessionOutcome::Callback(callback)) => Url::parse(&callback).map_err(|error| {
            tracing::error!(%error, "the sheet's callback isn't a URL");
            AuthBrowserError::CouldntOpen
        }),
        Ok(AuthSessionOutcome::Cancelled) => Err(AuthBrowserError::Cancelled),
        // `AuthSessionOutcome` is non-exhaustive; a new outcome is no callback.
        Ok(_) => Err(AuthBrowserError::CouldntOpen),
        Err(error) => {
            tracing::warn!(%error, "web authentication sheet failed");
            Err(AuthBrowserError::CouldntOpen)
        }
    }
}

#[async_trait]
impl AuthBrowser for WebAuthSheet {
    /// Where the provider sends the browser back to.
    async fn redirect_uri(&self) -> Result<Url, AuthBrowserError> {
        Url::parse(&format!("{SCHEME}:/callback")).map_err(|error| {
            tracing::error!(%error, "the redirect isn't a URL");
            AuthBrowserError::CouldntOpen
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
    use frust_auth_session::{AuthSessionError, AuthSessionOutcome};
    use loaf_core::ports::auth_browser::{AuthBrowser as _, AuthBrowserError};
    use url::Url;

    use super::{WebAuthSheet, browser_result};

    #[tokio::test]
    async fn redirect_is_apple_callback() {
        let redirect = WebAuthSheet.redirect_uri().await.unwrap();
        assert_eq!(redirect.as_str(), "moe.loaf.chat:/callback");
    }

    #[test]
    fn callback_url_is_the_result() {
        let url = "moe.loaf.chat:/callback?loginToken=x";
        let outcome = Ok(AuthSessionOutcome::Callback(url.to_owned()));
        assert_eq!(browser_result(outcome), Ok(Url::parse(url).unwrap()));
    }

    #[test]
    fn a_closed_sheet_is_cancelled() {
        assert_eq!(
            browser_result(Ok(AuthSessionOutcome::Cancelled)),
            Err(AuthBrowserError::Cancelled)
        );
    }

    #[test]
    fn anything_else_couldnt_open() {
        assert_eq!(
            browser_result(Err(AuthSessionError::Busy)),
            Err(AuthBrowserError::CouldntOpen)
        );
        assert_eq!(
            browser_result(Ok(AuthSessionOutcome::Callback("not a url".to_owned()))),
            Err(AuthBrowserError::CouldntOpen)
        );
    }
}
