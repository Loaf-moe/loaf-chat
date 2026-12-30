//! The desktop's implementations of the core's platform ports.

use alloc::sync::Arc;
use std::path::Path;

use frust_auth_session::{AuthSessionError, AuthSessionOutcome};
use loaf_core::core::Platform;
use loaf_core::links::http::{HttpWebPages, WebClientError};
use loaf_core::ports::auth_browser::AuthBrowserError;
use loaf_core::ports::secret_store::SecretStoreError;
use url::Url;

use self::media_engine::PictureFrames;

#[cfg(target_os = "macos")]
pub mod auth_browser;
pub mod camera;
pub mod device_access;
#[cfg(target_os = "linux")]
pub mod loopback;
pub mod media_engine;
mod pixels;
#[cfg(all(target_os = "linux", feature = "portal"))]
pub mod portal;
pub mod screen_capture;
pub mod secret_store;
pub mod settings_store;
pub mod system_settings;

/// A port couldn't be made.
#[derive(Debug, thiserror::Error)]
pub enum PortsError {
    /// The platform's secret store couldn't be opened.
    #[error(transparent)]
    SecretStore(#[from] SecretStoreError),
    /// The web client for link previews couldn't start.
    #[error(transparent)]
    WebClient(#[from] WebClientError),
}

/// The ports for this platform, keeping the app's settings in `data_dir`;
/// the frames of the pictures its media engine's calls carry; and the
/// requests to pick what to share its shares make.
///
/// # Errors
///
/// [`PortsError::SecretStore`] when the secret store couldn't be opened;
/// [`PortsError::WebClient`] when the web client couldn't start.
pub fn ports(data_dir: &Path) -> Result<(Platform, PictureFrames, SharePicks), PortsError> {
    #[cfg(target_os = "macos")]
    let (media, picks) = (media_engine::LiveKitEngine::default(), SharePicks);
    #[cfg(target_os = "linux")]
    let (media, picks) = {
        let (picker, requests) = screen_capture::picks::share_picks();
        (media_engine::LiveKitEngine::new(picker), requests)
    };
    let frames = media.picture_frames();
    let platform = Platform {
        secrets: Arc::new(secret_store::Keychain::new()?),
        #[cfg(target_os = "macos")]
        auth_browser: Arc::new(auth_browser::WebAuthSheet),
        #[cfg(target_os = "linux")]
        auth_browser: Arc::new(loopback::Loopback::default()),
        media: Arc::new(media),
        settings: Arc::new(settings_store::SettingsFile::new(data_dir)),
        web_pages: Arc::new(HttpWebPages::public()?),
    };
    Ok((platform, frames, picks))
}

/// The requests to pick what to share that the app's window answers.
#[cfg(target_os = "linux")]
pub type SharePicks = screen_capture::picks::PickRequests;

/// Nothing: macOS asks the system's picker.
#[cfg(target_os = "macos")]
#[derive(Clone, Copy, Debug, Default)]
pub struct SharePicks;

/// What a `frust-auth-session` session reports, as the port's result: its
/// callback URL, `Cancelled`, or `CouldntOpen` with the session's reason.
///
/// # Errors
///
/// The session was cancelled, failed, or called back with something that
/// isn't a URL.
pub fn browser_result(outcome: Result<AuthSessionOutcome, AuthSessionError>) -> Result<Url, AuthBrowserError> {
    match outcome {
        // The parse error names what is wrong with the URL, never the URL.
        Ok(AuthSessionOutcome::Callback(callback)) => Url::parse(&callback).map_err(|error| {
            tracing::error!(%error, "the browser's callback isn't a URL");
            AuthBrowserError::couldnt_open(format_args!("the callback isn't a URL: {error}"))
        }),
        Ok(AuthSessionOutcome::Cancelled) => Err(AuthBrowserError::Cancelled),
        // `AuthSessionOutcome` is non-exhaustive; a new outcome is no callback.
        Ok(_) => Err(AuthBrowserError::couldnt_open(
            "the browser step ended without a callback",
        )),
        Err(error) => {
            tracing::warn!(%error, "the browser step failed");
            Err(AuthBrowserError::couldnt_open(error))
        }
    }
}

#[cfg(test)]
mod unit_tests {
    use frust_auth_session::{AuthSessionError, AuthSessionOutcome};
    use loaf_core::ports::auth_browser::AuthBrowserError;
    use url::Url;

    use super::browser_result;

    #[test]
    fn callback_url_is_the_result() {
        let url = "moe.loaf.chat:/callback?loginToken=x";
        let outcome = Ok(AuthSessionOutcome::Callback(url.to_owned()));
        assert_eq!(browser_result(outcome), Ok(Url::parse(url).unwrap()));
    }

    #[test]
    fn a_cancelled_session_is_cancelled() {
        assert_eq!(
            browser_result(Ok(AuthSessionOutcome::Cancelled)),
            Err(AuthBrowserError::Cancelled)
        );
    }

    #[test]
    fn a_failed_session_couldnt_open_and_says_why() {
        assert_eq!(
            browser_result(Err(AuthSessionError::TimedOut)),
            Err(AuthBrowserError::couldnt_open(
                "auth session: timed out waiting for the authorization redirect"
            ))
        );
    }

    #[test]
    fn a_callback_that_isnt_a_url_couldnt_open() {
        assert_eq!(
            browser_result(Ok(AuthSessionOutcome::Callback("not a url".to_owned()))),
            Err(AuthBrowserError::couldnt_open(
                "the callback isn't a URL: relative URL without a base"
            ))
        );
    }
}
