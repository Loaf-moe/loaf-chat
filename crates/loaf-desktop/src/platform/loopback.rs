//! The browser step on Linux: the system browser, and a listener on
//! 127.0.0.1 that the provider sends the browser back to. The listener
//! can't see the tab closing, so it never reports `Cancelled`: the person
//! cancels in the app.
//!
//! Any local process or web page can reach a loopback port, and an SSO
//! callback carries no `state` to check. So each redirect has a random
//! secret in its path, and only a request to that path is the callback.

use core::fmt::Display;
use core::future::pending;
use core::net::Ipv4Addr;
use core::time::Duration;
use std::io;
use std::process::Stdio;
use std::sync::Mutex;

use async_trait::async_trait;
use loaf_core::ports::auth_browser::{AuthBrowser, AuthBrowserError};
use rand::distr::{Alphanumeric, SampleString as _};
use tokio::io::{AsyncBufReadExt as _, AsyncReadExt as _, AsyncWriteExt as _, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::process::{Child, Command};
use tokio::task::JoinSet;
use tokio::time::timeout;
use url::Url;

use super::lock;

/// Where the callback path starts; the redirect's secret follows it.
const CALLBACK_PATH: &str = "/callback/";
/// How many characters of secret a redirect carries (about 190 bits).
const SECRET_LENGTH: usize = 32;
/// The most of one request that is read.
const MAX_REQUEST: u64 = 8 * 1024;
/// How long one connection gets to send its request.
const READ_TIMEOUT: Duration = Duration::from_secs(10);
/// What the browser shows once it's back from signing in.
const SIGNED_IN: &str = "you're signed in. you can close this tab and go back to loaf 🍞";
/// What it shows when the provider sent back an error; the app says what.
const NOT_SIGNED_IN: &str = "you can close this tab and go back to loaf 🍞";
/// The answer to anything but the callback.
const NOT_FOUND: &str = "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";

/// Starts the system browser on a page; the child exits non-zero if it
/// couldn't open it.
pub type Opener = fn(&Url) -> io::Result<Child>;

/// A listener and the one path on it that is the callback.
struct Bound {
    /// Bound on 127.0.0.1 at a free port.
    listener: TcpListener,
    /// `/callback/<secret>`.
    callback_path: String,
}

/// Signs in through the system browser and a loopback listener.
pub struct Loopback {
    /// Bound by `redirect_uri`, taken by `authenticate`.
    bound: Mutex<Option<Bound>>,
    /// How the page is opened; tests pass their own.
    open: Opener,
}

impl Loopback {
    /// A loopback that opens pages with `open`.
    #[must_use]
    pub const fn new(open: Opener) -> Self {
        Self {
            bound: Mutex::new(None),
            open,
        }
    }
}

impl Default for Loopback {
    fn default() -> Self {
        Self::new(xdg_open)
    }
}

/// Starts `xdg-open` on `url`; it goes through the desktop portal in a
/// Flatpak, and exits non-zero when there is no browser to hand the page to.
///
/// # Errors
///
/// `xdg-open` couldn't be started.
pub fn xdg_open(url: &Url) -> io::Result<Child> {
    Command::new("xdg-open")
        .arg(url.as_str())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
}

#[async_trait]
impl AuthBrowser for Loopback {
    async fn redirect_uri(&self) -> Result<Url, AuthBrowserError> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
            .await
            .map_err(couldnt_open)?;
        let port = listener.local_addr().map_err(couldnt_open)?.port();
        let secret = Alphanumeric.sample_string(&mut rand::rng(), SECRET_LENGTH);
        let callback_path = format!("{CALLBACK_PATH}{secret}");
        let redirect = Url::parse(&format!("http://127.0.0.1:{port}{callback_path}")).map_err(couldnt_open)?;
        *lock(&self.bound) = Some(Bound {
            listener,
            callback_path,
        });
        Ok(redirect)
    }

    async fn authenticate(&self, url: Url) -> Result<Url, AuthBrowserError> {
        let Bound {
            listener,
            callback_path,
        } = lock(&self.bound)
            .take()
            .ok_or_else(|| couldnt_open("no redirect was bound"))?;
        let port = listener.local_addr().map_err(couldnt_open)?.port();
        let opener = (self.open)(&url).map_err(couldnt_open)?;
        let browser_failed = failure(opener);
        tokio::pin!(browser_failed);
        tracing::info!(port, "waiting for the browser on the loopback");
        // Connections are answered side by side, so a browser's idle
        // preconnect doesn't hold up the callback. Dropping the set aborts them.
        let mut connections = JoinSet::new();
        loop {
            tokio::select! {
                error = &mut browser_failed => return Err(error),
                accepted = listener.accept() => {
                    let (stream, _) = accepted.map_err(couldnt_open)?;
                    connections.spawn(answer(stream, port, callback_path.clone()));
                }
                Some(answered) = connections.join_next(), if !connections.is_empty() => {
                    if let Ok(Some(callback)) = answered {
                        return Ok(callback);
                    }
                }
            }
        }
    }
}

/// Resolves if the browser `opener` started exits with an error; once it
/// has handed the page on, never.
async fn failure(mut opener: Child) -> AuthBrowserError {
    match opener.wait().await {
        Ok(status) if status.success() => pending().await,
        Ok(status) => couldnt_open(status),
        Err(error) => couldnt_open(error),
    }
}

/// Reads one request, answers it, and returns the callback URL if it was one.
async fn answer(mut stream: TcpStream, port: u16, callback_path: String) -> Option<Url> {
    let request_line = timeout(READ_TIMEOUT, read_request(&mut stream)).await.ok()?.ok()?;
    let callback = callback_url(&request_line, port, &callback_path);
    let response = match &callback {
        Some(url) if url.query_pairs().any(|(key, _)| key == "error") => page(NOT_SIGNED_IN),
        Some(_) => page(SIGNED_IN),
        None => NOT_FOUND.to_owned(),
    };
    if let Err(error) = stream.write_all(response.as_bytes()).await {
        // The browser may already be gone; the callback still counts.
        tracing::debug!(%error, "couldn't answer the browser");
    }
    callback
}

/// A 200 response with a page that shows `message`.
fn page(message: &str) -> String {
    let body = format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\"><title>Loaf Chat</title></head>\
<body style=\"margin:0;min-height:100vh;display:flex;align-items:center;justify-content:center;\
background:#FFF7ED;color:#003049;font:18px system-ui,sans-serif\"><p>{message}</p></body></html>"
    );
    format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
}

/// Reads a request's head, up to [`MAX_REQUEST`], and returns its first line.
/// The whole head is read so closing the socket doesn't reset it under the
/// browser before the page arrives.
async fn read_request(stream: &mut TcpStream) -> io::Result<String> {
    let mut reader = BufReader::new(stream.take(MAX_REQUEST));
    let mut request_line = String::new();
    reader.read_line(&mut request_line).await?;
    let mut header = String::new();
    // A blank line ("\r\n") ends the head; 0 is the end of the stream.
    while reader.read_line(&mut header).await? > 2 {
        header.clear();
    }
    Ok(request_line)
}

/// The callback URL a `GET <callback_path>?…` request line names, on `port`.
fn callback_url(request_line: &str, port: u16, callback_path: &str) -> Option<Url> {
    let mut parts = request_line.split_ascii_whitespace();
    let (Some("GET"), Some(target)) = (parts.next(), parts.next()) else {
        return None;
    };
    if !target.starts_with('/') {
        return None;
    }
    let url = Url::parse(&format!("http://127.0.0.1:{port}{target}")).ok()?;
    (url.path() == callback_path).then_some(url)
}

/// Logs why the browser step couldn't start, as the port's error.
fn couldnt_open(error: impl Display) -> AuthBrowserError {
    tracing::warn!(%error, "the browser step couldn't start");
    AuthBrowserError::couldnt_open(error)
}

#[cfg(test)]
mod tests {
    use alloc::sync::Arc;
    use core::net::Ipv4Addr;
    use std::io;

    use loaf_core::ports::auth_browser::{AuthBrowser as _, AuthBrowserError};
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    use tokio::net::TcpStream;
    use tokio::process::Command;
    use tokio::task::JoinHandle;
    use url::Url;

    use super::Loopback;

    /// A browser that opens nothing and exits at once; the tests play its part.
    fn quiet() -> Loopback {
        Loopback::new(|_| Command::new("true").spawn())
    }

    /// Sends `GET target` to the loopback on `port` and returns the response.
    async fn get(port: u16, target: &str) -> String {
        let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).await.unwrap();
        let request = format!("GET {target} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAccept: text/html\r\n\r\n");
        stream.write_all(request.as_bytes()).await.unwrap();
        let mut response = String::new();
        stream.read_to_string(&mut response).await.unwrap();
        response
    }

    /// Binds a redirect and starts `authenticate` on it.
    async fn waiting() -> (Url, JoinHandle<Result<Url, AuthBrowserError>>) {
        let loopback = Arc::new(quiet());
        let redirect = loopback.redirect_uri().await.unwrap();
        let page = Url::parse("https://auth.example/authorize").unwrap();
        let task = tokio::spawn(async move { loopback.authenticate(page).await });
        (redirect, task)
    }

    /// The port and `path?query` of a request to `redirect` with `query`.
    fn callback(redirect: &Url, query: &str) -> (u16, String) {
        (redirect.port().unwrap(), format!("{}?{query}", redirect.path()))
    }

    #[tokio::test]
    async fn redirect_is_a_loopback_callback_with_a_secret() {
        let redirect = quiet().redirect_uri().await.unwrap();
        assert_eq!(redirect.scheme(), "http");
        assert_eq!(redirect.host_str(), Some("127.0.0.1"));
        assert_ne!(redirect.port(), Some(0));
        let secret = redirect.path().strip_prefix("/callback/").unwrap();
        assert_eq!(secret.len(), 32);
        assert!(secret.chars().all(|character| character.is_ascii_alphanumeric()));
    }

    #[tokio::test]
    async fn each_redirect_has_its_own_secret() {
        let loopback = quiet();
        let first = loopback.redirect_uri().await.unwrap();
        let second = loopback.redirect_uri().await.unwrap();
        assert_ne!(first.path(), second.path());
    }

    #[tokio::test]
    async fn callback_resolves_with_its_url_and_gets_the_page() {
        let (redirect, task) = waiting().await;
        let (port, target) = callback(&redirect, "code=abc&state=xyz");
        let response = get(port, &target).await;
        assert!(response.starts_with("HTTP/1.1 200 OK\r\n"), "{response}");
        assert!(response.contains("you're signed in. you can close this tab and go back to loaf 🍞"));
        let resolved = task.await.unwrap().unwrap();
        assert_eq!(resolved.as_str(), format!("http://127.0.0.1:{port}{target}"));
    }

    #[tokio::test]
    async fn an_error_callback_resolves_but_doesnt_say_signed_in() {
        let (redirect, task) = waiting().await;
        let (port, target) = callback(&redirect, "error=access_denied&state=xyz");
        let response = get(port, &target).await;
        assert!(response.starts_with("HTTP/1.1 200 OK\r\n"), "{response}");
        assert!(!response.contains("signed in"), "{response}");
        assert!(
            response.contains("you can close this tab and go back to loaf 🍞"),
            "{response}"
        );
        let resolved = task.await.unwrap().unwrap();
        assert_eq!(resolved.query(), Some("error=access_denied&state=xyz"));
    }

    #[tokio::test]
    async fn other_paths_get_404_and_it_keeps_waiting() {
        let (redirect, task) = waiting().await;
        let (port, target) = callback(&redirect, "code=abc");
        let response = get(port, "/favicon.ico").await;
        assert!(response.starts_with("HTTP/1.1 404 Not Found\r\n"), "{response}");
        assert!(!task.is_finished());
        get(port, &target).await;
        task.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn a_callback_without_the_secret_gets_404_and_it_keeps_waiting() {
        let (redirect, task) = waiting().await;
        let (port, target) = callback(&redirect, "loginToken=real");
        for forged in ["/callback?loginToken=forged", "/callback/wrong?loginToken=forged"] {
            let response = get(port, forged).await;
            assert!(
                response.starts_with("HTTP/1.1 404 Not Found\r\n"),
                "{forged}: {response}"
            );
        }
        assert!(!task.is_finished());
        get(port, &target).await;
        let resolved = task.await.unwrap().unwrap();
        assert_eq!(resolved.query(), Some("loginToken=real"));
    }

    #[tokio::test]
    async fn a_silent_connection_does_not_hold_up_other_requests() {
        let (redirect, task) = waiting().await;
        let (port, target) = callback(&redirect, "code=abc");
        // A browser's preconnect: opened, never written to. Answered one at
        // a time, it would be read until its timeout and closed before the
        // next request got its answer.
        let silent = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).await.unwrap();
        get(port, "/favicon.ico").await;
        let mut byte = [0_u8; 1];
        let still_open = silent.try_read(&mut byte).unwrap_err();
        assert_eq!(still_open.kind(), io::ErrorKind::WouldBlock);
        get(port, &target).await;
        task.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn dropping_frees_the_port() {
        let (redirect, task) = waiting().await;
        task.abort();
        assert!(task.await.unwrap_err().is_cancelled());
        TcpStream::connect((Ipv4Addr::LOCALHOST, redirect.port().unwrap()))
            .await
            .unwrap_err();
    }

    #[tokio::test]
    async fn a_second_redirect_replaces_the_first() {
        let loopback = quiet();
        let first = loopback.redirect_uri().await.unwrap().port().unwrap();
        let second = loopback.redirect_uri().await.unwrap().port().unwrap();
        assert_ne!(first, second);
        TcpStream::connect((Ipv4Addr::LOCALHOST, first)).await.unwrap_err();
    }

    #[tokio::test]
    async fn nothing_bound_couldnt_open() {
        let page = Url::parse("https://auth.example/authorize").unwrap();
        assert_eq!(
            quiet().authenticate(page).await,
            Err(AuthBrowserError::couldnt_open("no redirect was bound"))
        );
    }

    #[tokio::test]
    async fn a_browser_that_wont_start_couldnt_open() {
        let loopback = Loopback::new(|_| Err(io::Error::other("no browser")));
        loopback.redirect_uri().await.unwrap();
        let page = Url::parse("https://auth.example/authorize").unwrap();
        assert_eq!(
            loopback.authenticate(page).await,
            Err(AuthBrowserError::couldnt_open("no browser"))
        );
    }

    #[tokio::test]
    async fn a_browser_that_exits_with_an_error_couldnt_open() {
        // `xdg-open` with no browser to hand to exits non-zero.
        let loopback = Loopback::new(|_| Command::new("false").spawn());
        loopback.redirect_uri().await.unwrap();
        let page = Url::parse("https://auth.example/authorize").unwrap();
        assert_eq!(
            loopback.authenticate(page).await,
            Err(AuthBrowserError::couldnt_open("exit status: 1"))
        );
    }
}
