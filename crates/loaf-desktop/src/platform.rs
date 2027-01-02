//! The desktop's implementations of the core's platform ports.

use alloc::sync::Arc;
use std::path::Path;

use frust_auth_session::{AuthSessionError, AuthSessionOutcome};
use loaf_core::core::Platform;
use loaf_core::ports::auth_browser::AuthBrowserError;
use loaf_core::ports::secret_store::SecretStoreError;
use url::Url;

#[cfg(target_os = "macos")]
pub mod auth_browser;
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub mod camera;
pub mod device_access;
#[cfg(any(target_os = "linux", target_os = "windows"))]
pub mod loopback;
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub mod media_engine;
#[cfg(any(target_os = "windows", test))]
pub mod no_calls;
#[cfg(target_os = "linux")]
mod pipewire_video;
#[cfg(any(target_os = "macos", target_os = "linux"))]
mod pixels;
#[cfg(target_os = "linux")]
pub(crate) mod portal;
pub mod reduced_motion;
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub mod screen_capture;
pub mod secret_store;
pub mod settings_store;

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub use self::media_engine::PictureFrames;
#[cfg(target_os = "windows")]
pub use self::no_calls::PictureFrames;

/// Whether this build carries calls. Windows's doesn't yet.
#[must_use]
pub const fn carries_calls() -> bool {
    cfg!(not(target_os = "windows"))
}

/// The ports for this platform, its settings kept in `data_dir`, and the
/// frames of the pictures its media engine's calls carry.
///
/// # Errors
///
/// The secret store couldn't be opened.
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub fn ports(data_dir: &Path) -> Result<(Platform, PictureFrames), SecretStoreError> {
    let media = media_engine::LiveKitEngine::default();
    let frames = media.picture_frames();
    let platform = Platform {
        secrets: Arc::new(secret_store::Keychain::new()?),
        #[cfg(target_os = "macos")]
        auth_browser: Arc::new(auth_browser::WebAuthSheet),
        #[cfg(target_os = "linux")]
        auth_browser: Arc::new(loopback::Loopback::default()),
        media: Arc::new(media),
        settings: Arc::new(settings_store::SettingsFile::new(data_dir)),
    };
    Ok((platform, frames))
}

/// The ports for Windows, whose media engine carries no calls, and the
/// frames of no pictures.
///
/// # Errors
///
/// Credential Manager couldn't be opened.
#[cfg(target_os = "windows")]
pub fn ports(data_dir: &Path) -> Result<(Platform, PictureFrames), SecretStoreError> {
    let platform = Platform {
        secrets: Arc::new(secret_store::Keychain::new()?),
        auth_browser: Arc::new(loopback::Loopback::default()),
        media: Arc::new(no_calls::NoCalls),
        settings: Arc::new(settings_store::SettingsFile::new(data_dir)),
    };
    Ok((platform, PictureFrames))
}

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
