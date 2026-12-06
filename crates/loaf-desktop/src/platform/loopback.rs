//! The browser step on Linux: the system browser, and a listener on
//! 127.0.0.1 that the provider sends the browser back to. The listener
//! can't see the tab closing, so it never reports `Cancelled`: the person
//! cancels in the app.

use core::fmt::Display;
use core::net::Ipv4Addr;
use core::time::Duration;
use std::io;
use std::process::Stdio;
use std::sync::{Mutex, MutexGuard, PoisonError};

use async_trait::async_trait;
use loaf_core::ports::auth_browser::{AuthBrowser, AuthBrowserError};
use tokio::io::{AsyncBufReadExt as _, AsyncReadExt as _, AsyncWriteExt as _, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::process::Command;
use tokio::task::JoinSet;
use tokio::time::timeout;
use url::Url;

/// The path the provider sends the browser back to.
const CALLBACK_PATH: &str = "/callback";
/// The most of one request that is read.
const MAX_REQUEST: u64 = 8 * 1024;
/// How long one connection gets to send its request.
const READ_TIMEOUT: Duration = Duration::from_secs(10);
/// What the browser shows once it's back.
const SIGNED_IN_PAGE: &str = "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\"><title>Loaf Chat</title></head>\
<body style=\"margin:0;min-height:100vh;display:flex;align-items:center;justify-content:center;\
background:#FFF7ED;color:#003049;font:18px system-ui,sans-serif\">\
<p>you're signed in. you can close this tab and go back to loaf 🍞</p></body></html>";
/// The answer to anything but the callback.
const NOT_FOUND: &str = "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";

/// Opens a page in the system browser.
pub type Opener = fn(&Url) -> io::Result<()>;

/// Signs in through the system browser and a loopback listener.
pub struct Loopback {
    /// Bound by `redirect_uri`, taken by `authenticate`.
    listener: Mutex<Option<TcpListener>>,
    /// How the page is opened; tests pass their own.
    open: Opener,
}

impl Loopback {
    /// A loopback that opens pages with `open`.
    #[must_use]
    pub const fn new(open: Opener) -> Self {
        Self {
            listener: Mutex::new(None),
            open,
        }
    }
}

impl Default for Loopback {
    fn default() -> Self {
        Self::new(xdg_open)
    }
}

/// Opens `url` with `xdg-open`, which goes through the desktop portal in a
/// Flatpak. It returns once the opener starts; the runtime reaps it.
///
/// # Errors
///
/// `xdg-open` couldn't be started.
pub fn xdg_open(url: &Url) -> io::Result<()> {
    Command::new("xdg-open")
        .arg(url.as_str())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(drop)
}

#[async_trait]
impl AuthBrowser for Loopback {
    async fn redirect_uri(&self) -> Result<Url, AuthBrowserError> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
            .await
            .map_err(couldnt_open)?;
        let port = listener.local_addr().map_err(couldnt_open)?.port();
        *lock(&self.listener) = Some(listener);
        Url::parse(&format!("http://127.0.0.1:{port}{CALLBACK_PATH}")).map_err(couldnt_open)
    }

    async fn authenticate(&self, url: Url) -> Result<Url, AuthBrowserError> {
        let listener = lock(&self.listener).take().ok_or(AuthBrowserError::CouldntOpen)?;
        let port = listener.local_addr().map_err(couldnt_open)?.port();
        (self.open)(&url).map_err(couldnt_open)?;
        tracing::info!(port, "waiting for the browser on the loopback");
        // Connections are answered side by side, so a browser's idle
        // preconnect doesn't hold up the callback. Dropping the set aborts them.
        let mut connections = JoinSet::new();
        loop {
            tokio::select! {
                accepted = listener.accept() => {
                    let (stream, _) = accepted.map_err(couldnt_open)?;
                    connections.spawn(answer(stream, port));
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

/// Reads one request, answers it, and returns the callback URL if it was one.
async fn answer(mut stream: TcpStream, port: u16) -> Option<Url> {
    let request_line = timeout(READ_TIMEOUT, read_request(&mut stream)).await.ok()?.ok()?;
    let callback = callback_url(&request_line, port);
    let response = if callback.is_some() {
        format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{SIGNED_IN_PAGE}",
            SIGNED_IN_PAGE.len()
        )
    } else {
        NOT_FOUND.to_owned()
    };
    if let Err(error) = stream.write_all(response.as_bytes()).await {
        // The browser may already be gone; the callback still counts.
        tracing::debug!(%error, "couldn't answer the browser");
    }
    callback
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

/// The callback URL a `GET /callback?…` request line names, on `port`.
fn callback_url(request_line: &str, port: u16) -> Option<Url> {
    let mut parts = request_line.split_ascii_whitespace();
    let (Some("GET"), Some(target)) = (parts.next(), parts.next()) else {
        return None;
    };
    if !target.starts_with('/') {
        return None;
    }
    let url = Url::parse(&format!("http://127.0.0.1:{port}{target}")).ok()?;
    (url.path() == CALLBACK_PATH).then_some(url)
}

/// Logs why the browser step couldn't start, as the port's error.
fn couldnt_open(error: impl Display) -> AuthBrowserError {
    tracing::warn!(%error, "the browser step couldn't start");
    AuthBrowserError::CouldntOpen
}

/// Locks `mutex`, carrying on past a panic in another holder.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use alloc::sync::Arc;
    use core::net::Ipv4Addr;
    use core::time::Duration;
    use std::io;

    use loaf_core::ports::auth_browser::{AuthBrowser as _, AuthBrowserError};
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    use tokio::net::TcpStream;
    use tokio::task::JoinHandle;
    use tokio::time::timeout;
    use url::Url;

    use super::Loopback;

    /// A browser that opens nothing; the tests play its part.
    fn quiet() -> Loopback {
        Loopback::new(|_| Ok(()))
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
    async fn waiting() -> (u16, JoinHandle<Result<Url, AuthBrowserError>>) {
        let loopback = Arc::new(quiet());
        let port = loopback.redirect_uri().await.unwrap().port().unwrap();
        let page = Url::parse("https://auth.example/authorize").unwrap();
        let task = tokio::spawn(async move { loopback.authenticate(page).await });
        (port, task)
    }

    #[tokio::test]
    async fn redirect_is_a_loopback_callback() {
        let redirect = quiet().redirect_uri().await.unwrap();
        assert_eq!(redirect.scheme(), "http");
        assert_eq!(redirect.host_str(), Some("127.0.0.1"));
        assert_eq!(redirect.path(), "/callback");
        assert_ne!(redirect.port(), Some(0));
    }

    #[tokio::test]
    async fn callback_resolves_with_its_url_and_gets_the_page() {
        let (port, task) = waiting().await;
        let response = get(port, "/callback?code=abc&state=xyz").await;
        assert!(response.starts_with("HTTP/1.1 200 OK\r\n"), "{response}");
        assert!(response.contains("you're signed in. you can close this tab and go back to loaf 🍞"));
        let callback = task.await.unwrap().unwrap();
        assert_eq!(
            callback.as_str(),
            format!("http://127.0.0.1:{port}/callback?code=abc&state=xyz")
        );
    }

    #[tokio::test]
    async fn other_paths_get_404_and_it_keeps_waiting() {
        let (port, task) = waiting().await;
        let response = get(port, "/favicon.ico").await;
        assert!(response.starts_with("HTTP/1.1 404 Not Found\r\n"), "{response}");
        assert!(!task.is_finished());
        get(port, "/callback?code=abc").await;
        task.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn a_silent_connection_does_not_hold_up_the_callback() {
        let (port, task) = waiting().await;
        // A browser's preconnect: opened, never written to.
        let _silent = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).await.unwrap();
        get(port, "/callback?code=abc").await;
        timeout(Duration::from_secs(2), task).await.unwrap().unwrap().unwrap();
    }

    #[tokio::test]
    async fn dropping_frees_the_port() {
        let (port, task) = waiting().await;
        task.abort();
        assert!(task.await.unwrap_err().is_cancelled());
        TcpStream::connect((Ipv4Addr::LOCALHOST, port)).await.unwrap_err();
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
        assert_eq!(quiet().authenticate(page).await, Err(AuthBrowserError::CouldntOpen));
    }

    #[tokio::test]
    async fn a_browser_that_wont_open_couldnt_open() {
        let loopback = Loopback::new(|_| Err(io::Error::other("no browser")));
        loopback.redirect_uri().await.unwrap();
        let page = Url::parse("https://auth.example/authorize").unwrap();
        assert_eq!(loopback.authenticate(page).await, Err(AuthBrowserError::CouldntOpen));
    }
}
