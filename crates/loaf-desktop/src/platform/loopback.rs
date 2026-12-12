//! The browser step on Linux: the system browser, and a listener on
//! 127.0.0.1 that the provider sends the browser back to, both from
//! `frust-auth-session`. The listener can't see the tab closing, so it
//! never reports `Cancelled`: the person cancels in the app.
//!
//! Any local process or web page can reach a loopback port, and an SSO
//! callback carries no `state` to check. So each redirect has a random
//! secret in its path, and only a request to that path is the callback.

use core::fmt::Display;
use core::time::Duration;
use std::sync::{Mutex, MutexGuard, PoisonError};

use async_trait::async_trait;
use frust_auth_session::{LoopbackOptions, LoopbackSession};
use loaf_core::ports::auth_browser::{AuthBrowser, AuthBrowserError};
use rand::distr::{Alphanumeric, SampleString as _};
use url::Url;

use super::browser_result;

/// Where the callback path starts; the redirect's secret follows it.
const CALLBACK_PATH: &str = "/callback/";
/// How many characters of secret a redirect carries (about 190 bits).
const SECRET_LENGTH: usize = 32;
/// How long the listener waits for the browser to come back; the longest
/// the crate allows.
const WAIT: Duration = Duration::from_hours(1);

/// Signs in through the system browser and a loopback listener.
#[derive(Default)]
pub struct Loopback {
    /// Bound by `redirect_uri`, taken by `authenticate`.
    bound: Mutex<Option<LoopbackSession>>,
}

#[async_trait]
impl AuthBrowser for Loopback {
    async fn redirect_uri(&self) -> Result<Url, AuthBrowserError> {
        let mut bound = lock(&self.bound);
        // One listener is open at a time, so the last redirect's closes
        // before this one binds.
        drop(bound.take());
        let secret = Alphanumeric.sample_string(&mut rand::rng(), SECRET_LENGTH);
        let mut options = LoopbackOptions::new(format!("{CALLBACK_PATH}{secret}"));
        options.timeout = WAIT;
        let session = LoopbackSession::bind(options).map_err(log_bind_failure)?;
        let redirect = Url::parse(session.redirect_uri()).map_err(log_bind_failure)?;
        *bound = Some(session);
        drop(bound);
        Ok(redirect)
    }

    /// Opens `url` in the system browser. Dropping the future closes the
    /// listener.
    async fn authenticate(&self, url: Url) -> Result<Url, AuthBrowserError> {
        let session = lock(&self.bound)
            .take()
            .ok_or_else(|| log_bind_failure("no redirect was bound"))?;
        tracing::info!("waiting for the browser on the loopback");
        browser_result(session.start(url.as_str()).await)
    }
}

/// Locks `mutex`, carrying on past a panic in another holder.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Logs why there is no listener to come back to, as the port's error.
fn log_bind_failure(error: impl Display) -> AuthBrowserError {
    tracing::warn!(%error, "the loopback listener couldn't start");
    AuthBrowserError::couldnt_open(error)
}

#[cfg(test)]
mod unit_tests {
    use core::net::Ipv4Addr;
    use std::net::TcpStream;

    use loaf_core::ports::auth_browser::{AuthBrowser as _, AuthBrowserError};
    use url::Url;

    use super::Loopback;

    #[tokio::test]
    async fn redirect_is_a_loopback_callback_with_a_secret() {
        let redirect = Loopback::default().redirect_uri().await.unwrap();
        assert_eq!(redirect.scheme(), "http");
        assert_eq!(redirect.host_str(), Some("127.0.0.1"));
        assert_ne!(redirect.port(), Some(0));
        let secret = redirect.path().strip_prefix("/callback/").unwrap();
        assert_eq!(secret.len(), 32);
        assert!(secret.chars().all(|character| character.is_ascii_alphanumeric()));
    }

    #[tokio::test]
    async fn a_second_redirect_replaces_the_first() {
        let loopback = Loopback::default();
        let first = loopback.redirect_uri().await.unwrap();
        let second = loopback.redirect_uri().await.unwrap();
        assert_ne!(first.path(), second.path());
        assert_ne!(first.port(), second.port());
        TcpStream::connect((Ipv4Addr::LOCALHOST, first.port().unwrap())).unwrap_err();
    }

    #[tokio::test]
    async fn nothing_bound_couldnt_open() {
        let page = Url::parse("https://auth.example/authorize").unwrap();
        assert_eq!(
            Loopback::default().authenticate(page).await,
            Err(AuthBrowserError::couldnt_open("no redirect was bound"))
        );
    }

    #[tokio::test]
    async fn a_page_that_isnt_https_couldnt_open_and_frees_the_port() {
        let loopback = Loopback::default();
        let redirect = loopback.redirect_uri().await.unwrap();
        let page = Url::parse("http://auth.example/authorize").unwrap();
        assert_eq!(
            loopback.authenticate(page).await,
            Err(AuthBrowserError::couldnt_open(
                "auth session: request URL is not an absolute https URL or the callback is invalid"
            ))
        );
        TcpStream::connect((Ipv4Addr::LOCALHOST, redirect.port().unwrap())).unwrap_err();
    }
}
