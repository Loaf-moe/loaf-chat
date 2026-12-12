# Desktop sign-in on Linux Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** `loaf-desktop` builds, tests and runs on Linux: it keeps the
session in the Secret Service, signs in through the system browser and a
loopback listener, and CI builds and tests it.

**Architecture:** The `target_os = "macos"` gates widen to
`any(macos, linux)`. Each port has a per-OS implementation behind `cfg` in
`platform/`: the shared `keyring-core` `Keychain` takes the zbus Secret
Service store on Linux, with its own error mapping; a new
`platform/loopback.rs` implements `AuthBrowser` with a tokio `TcpListener`
on `127.0.0.1:0` and `xdg-open`. Startup picks the data folder and device
name per OS. Windows stays an empty binary.

**Tech Stack:** Rust 1.100, `gpui-pre-platform` 0.3.14 (`wayland`, `x11`),
`keyring-core` 1.1, `zbus-secret-service-keyring-store` 1.0.1
(`rt-async-io-crypto-rust`), `secret-service` 5.2 (only to downcast its
error), tokio (`net`, `io-util`, `process`, `time`, `macros`).

**Spec:** `docs/superpowers/specs/2026-11-29-sign-in-desktop-design.md`,
section "Linux and Windows, next" (and "Mise and CI").

## Global Constraints

- Stacked on `feat/desktop-sign-in` (PR #29); branch
  `claude/linux-compatibility-539b56`, PR against `feat/desktop-sign-in`.
- No `loaf-core` changes.
- macOS keeps working: every macOS-only item stays under
  `cfg(target_os = "macos")`; nothing macOS-specific is deleted.
- Linux only in this plan. Windows (Credential Manager, `ShellExecute`,
  `%APPDATA%`) is a later piece; on Windows the crate stays an empty binary.
- Lints: workspace pedantic + restriction, `-D warnings`; no unwrap,
  expect, panic or indexing outside tests; silencing is
  `#[expect(lint, reason)]`. No new `unsafe`.
- Error mapping (spec): no Secret Service running → `Unavailable`, a
  dismissed prompt → `Denied`.
- Loopback (spec): `redirect_uri()` binds `127.0.0.1:0`, keeps it, returns
  `http://127.0.0.1:<port>/callback`; a second call replaces the listener;
  a bind failure is `CouldntOpen`. `authenticate(url)` takes the listener
  (none bound → `CouldntOpen`), opens `url` with `xdg-open` (failure →
  `CouldntOpen`), answers `GET /callback?…` with the page "you're signed
  in. you can close this tab and go back to loaf 🍞" and resolves with the
  full callback URL; any other request gets a 404 and it keeps waiting.
  Requests are read up to 8 KiB with a 10 s read timeout per connection.
  Dropping the future closes the port. It never reports `Cancelled`.
- `device_name`: `Loaf Chat on Linux`. Data folder: `$XDG_DATA_HOME`
  (ignored unless absolute) else `~/.local/share`, then `moe.loaf.chat`.
- Every runnable step is a mise task; `mise run check` is the gate.

## Already in the worktree (uncommitted)

Written before this plan, code-first. Task 1 re-runs the red step for it.

- `Cargo.lock`, `crates/loaf-desktop/Cargo.toml`: shared deps under
  `cfg(any(target_os = "macos", target_os = "linux"))`; Apple crates under
  macOS; a Linux table with `gpui_platform` `wayland`/`x11`,
  `secret-service`, tokio `io-util net process time`, and the zbus store.
  Dev-deps under `any(macos, linux)`.
- `src/main.rs`: modules gated on `any(macos, linux)`.
- `src/platform.rs`: `auth_browser` macOS-only, `loopback` Linux-only, and
  `ports()` picks `loopback::Loopback::default()` on Linux.
- `src/platform/secret_store.rs`: `store_error` calls a per-OS
  `platform_error`; macOS keeps `status_error`; Linux adds
  `service_error(&secret_service::Error) -> Option<SecretStoreError>` and
  three tests.

## Files

| File | Responsibility |
|---|---|
| `crates/loaf-desktop/Cargo.toml` | per-OS dependency tables |
| `src/main.rs` | module gates |
| `src/platform.rs` | which port implementation each OS gets |
| `src/platform/secret_store.rs` | `Keychain` over keyring-core; per-OS error mapping |
| `src/platform/loopback.rs` (new) | Linux `AuthBrowser`: loopback listener + `xdg-open` |
| `src/startup.rs` | per-OS data folder and device name |
| `src/quit.rs` | quit shortcut: ⌘Q on macOS, Ctrl+Q elsewhere |
| `mise.toml`, `.github/workflows/ci.yml` | `linux-deps` task; CI installs it |
| `docs/superpowers/specs/2026-11-29-sign-in-desktop-design.md` | "Mise and CI" says Linux is built |

---

### Task 1: Secret Service `SecretStore`

**Files:**
- Modify: `crates/loaf-desktop/src/platform/secret_store.rs` (already edited)
- Test: same file, `mod tests`

**Interfaces:**
- Produces: `Keychain::new() -> Result<Keychain, SecretStoreError>` on
  Linux (same name as macOS); `pub const fn service_error(&secret_service::Error) -> Option<SecretStoreError>`.

- [ ] **Step 1: Make the mapping wrong to see the tests fail.** In
  `service_error`, temporarily make every arm return `None`:

```rust
pub const fn service_error(_error: &Service) -> Option<SecretStoreError> {
    None
}
```

- [ ] **Step 2: Run the Linux tests to verify they fail**

Run: `cargo nextest run -p loaf-desktop secret_store`
Expected: `dismissed_prompt_is_denied` FAILS (got `Unavailable`),
`no_service_or_locked_is_unavailable` FAILS (got `Other`),
`other_service_errors_keep_their_words` and
`storage_access_without_a_status_is_unavailable` and `bad_encoding_is_other` PASS.

- [ ] **Step 3: Restore the mapping**

```rust
#[cfg(target_os = "linux")]
#[must_use]
#[expect(
    clippy::wildcard_enum_match_arm,
    reason = "secret-service's Error is non_exhaustive; every other case keeps its words as Other"
)]
pub const fn service_error(error: &Service) -> Option<SecretStoreError> {
    match *error {
        Service::Prompt => Some(SecretStoreError::Denied),
        Service::Locked | Service::Unavailable | Service::PromptDisconnected => Some(SecretStoreError::Unavailable),
        _ => None,
    }
}
```

- [ ] **Step 4: Run the tests to verify they pass**

Run: `cargo nextest run -p loaf-desktop secret_store`
Expected: PASS (the round-trip test stays ignored).

- [ ] **Step 5: Round-trip against the real Secret Service on this machine**

Run: `cargo nextest run -p loaf-desktop round_trip_in_login_keychain --run-ignored only`
Expected: PASS (gnome-keyring answers `org.freedesktop.secrets` here). If a
"choose a password for the new keyring" prompt appears, that's the default
collection being created; finish it and rerun.

- [ ] **Step 6: Commit** (Task 2 adds `loopback.rs`, which `platform.rs`
  already names; so commit Task 1 and 2 together if the crate doesn't
  build without it. Otherwise:)

```bash
git add Cargo.lock crates/loaf-desktop/Cargo.toml crates/loaf-desktop/src/main.rs crates/loaf-desktop/src/platform/secret_store.rs
git commit -m "feat(desktop): keep the session in the Secret Service on Linux"
```

### Task 2: Loopback `AuthBrowser`

**Files:**
- Create: `crates/loaf-desktop/src/platform/loopback.rs`
- Modify: `crates/loaf-desktop/Cargo.toml` (Linux tokio gains `macros`)
- Modify: `crates/loaf-desktop/src/platform.rs` (already names it)

**Interfaces:**
- Consumes: `loaf_core::ports::auth_browser::{AuthBrowser, AuthBrowserError}`.
- Produces: `pub struct Loopback`, `impl Default for Loopback` (opens with
  `xdg_open`), `pub fn Loopback::new(open: Opener) -> Self`,
  `pub type Opener = fn(&Url) -> io::Result<()>`,
  `pub fn xdg_open(url: &Url) -> io::Result<()>`.

- [ ] **Step 1: Write the module skeleton and the failing tests.** Create
  `loopback.rs` with the types and stubbed methods, so the tests compile
  and fail:

```rust
//! The browser step on Linux: the system browser, and a listener on
//! 127.0.0.1 that the provider sends the browser back to.

use std::io;
use std::sync::{Mutex, MutexGuard, PoisonError};

use async_trait::async_trait;
use loaf_core::ports::auth_browser::{AuthBrowser, AuthBrowserError};
use tokio::net::TcpListener;
use url::Url;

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
pub fn xdg_open(_url: &Url) -> io::Result<()> {
    Err(io::Error::other("not yet"))
}

#[async_trait]
impl AuthBrowser for Loopback {
    async fn redirect_uri(&self) -> Result<Url, AuthBrowserError> {
        Err(AuthBrowserError::CouldntOpen)
    }

    async fn authenticate(&self, _url: Url) -> Result<Url, AuthBrowserError> {
        Err(AuthBrowserError::CouldntOpen)
    }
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
        assert_eq!(callback.as_str(), format!("http://127.0.0.1:{port}/callback?code=abc&state=xyz"));
    }

    #[tokio::test]
    async fn other_paths_get_404_and_it_keeps_waiting() {
        let (port, task) = waiting().await;
        let response = get(port, "/favicon.ico").await;
        assert!(response.starts_with("HTTP/1.1 404 Not Found\r\n"), "{response}");
        assert!(!task.is_finished());
        get(port, "/callback?code=abc").await;
        assert!(task.await.unwrap().is_ok());
    }

    #[tokio::test]
    async fn a_silent_connection_does_not_hold_up_the_callback() {
        let (port, task) = waiting().await;
        // A browser's preconnect: opened, never written to.
        let _silent = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).await.unwrap();
        get(port, "/callback?code=abc").await;
        let result = timeout(Duration::from_secs(2), task).await.unwrap().unwrap();
        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn dropping_frees_the_port() {
        let (port, task) = waiting().await;
        task.abort();
        assert!(task.await.unwrap_err().is_cancelled());
        assert!(TcpStream::connect((Ipv4Addr::LOCALHOST, port)).await.is_err());
    }

    #[tokio::test]
    async fn a_second_redirect_replaces_the_first() {
        let loopback = quiet();
        let first = loopback.redirect_uri().await.unwrap().port().unwrap();
        let second = loopback.redirect_uri().await.unwrap().port().unwrap();
        assert_ne!(first, second);
        assert!(TcpStream::connect((Ipv4Addr::LOCALHOST, first)).await.is_err());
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
```

- [ ] **Step 2: Run the tests to verify they fail**

Run: `cargo nextest run -p loaf-desktop loopback`
Expected: every test except `nothing_bound_couldnt_open` FAILS
(`redirect_uri` returns `CouldntOpen`). `nothing_bound_couldnt_open`
passing now is expected; it guards the real code.

- [ ] **Step 3: Add `macros` to the Linux tokio features** in
  `crates/loaf-desktop/Cargo.toml`:

```toml
tokio = { version = "1.54.1", features = ["io-util", "macros", "net", "process", "time"] }
```

- [ ] **Step 4: Implement.** Replace the stubs (keep the tests):

```rust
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
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.map_err(couldnt_open)?;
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
```

Note on `stream.take(MAX_REQUEST)`: `take` consumes its receiver, so it is
called on `&mut TcpStream` (which is `AsyncRead`); write
`(&mut *stream).take(MAX_REQUEST)` if the compiler asks for it.

- [ ] **Step 5: Run the tests to verify they pass**

Run: `cargo nextest run -p loaf-desktop loopback`
Expected: 8 PASS.

- [ ] **Step 6: Lint**

Run: `cargo clippy -p loaf-desktop --all-targets --locked -- -D warnings`
Expected: clean. Fix what restriction lints flag in place (e.g. a lint on
`tokio::select!`'s expansion gets `#[expect(lint, reason = "tokio::select! expansion")]`
on `authenticate`).

- [ ] **Step 7: Commit**

```bash
git add crates/loaf-desktop/Cargo.toml Cargo.lock crates/loaf-desktop/src/platform.rs crates/loaf-desktop/src/platform/loopback.rs
git commit -m "feat(desktop): sign in through the system browser and a loopback listener on Linux"
```

### Task 3: Per-OS startup and the quit shortcut

**Files:**
- Modify: `crates/loaf-desktop/src/startup.rs` (`data_dir`, `start`, tests)
- Modify: `crates/loaf-desktop/src/quit.rs` (binding, test)

**Interfaces:**
- Produces: `fn data_dir() -> PathBuf` (both OSes);
  Linux: `fn linux_data_dir(xdg_data_home: Option<OsString>, home: Option<PathBuf>) -> PathBuf`;
  `const DEVICE_NAME: &str`.

- [ ] **Step 1: Write the failing tests** in `startup.rs`'s `mod tests`:

```rust
    #[cfg(target_os = "linux")]
    #[test]
    fn xdg_data_home_holds_the_data() {
        let dir = super::linux_data_dir(Some("/data".into()), Some("/home/me".into()));
        assert_eq!(dir, std::path::PathBuf::from("/data/moe.loaf.chat"));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_relative_xdg_data_home_is_ignored() {
        let dir = super::linux_data_dir(Some("data".into()), Some("/home/me".into()));
        assert_eq!(dir, std::path::PathBuf::from("/home/me/.local/share/moe.loaf.chat"));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn without_xdg_data_home_the_data_is_in_local_share() {
        let dir = super::linux_data_dir(None, Some("/home/me".into()));
        assert_eq!(dir, std::path::PathBuf::from("/home/me/.local/share/moe.loaf.chat"));
    }
```

And in `quit.rs`, the shortcut test becomes platform-neutral (GPUI's
`secondary` is ⌘ on macOS and Ctrl elsewhere):

```rust
    #[gpui::test]
    fn the_quit_shortcut_quits(cx: &mut TestAppContext) {
        let quit = Rc::new(Cell::new(false));
        let flag = Rc::clone(&quit);
        cx.update(|cx| install(cx, move |_| flag.set(true)));
        let (_, cx) = themed_window(cx, WindowAppearance::Light, |_, _| Empty);
        cx.simulate_keystrokes(QUIT_KEYSTROKE);
        assert!(quit.get());
    }
```

(replacing `command_q_quits`; import `QUIT_KEYSTROKE` from `super`).

- [ ] **Step 2: Run them to verify they fail**

Run: `cargo nextest run -p loaf-desktop startup quit`
Expected: the three data-folder tests fail to compile (`linux_data_dir`
missing); fix nothing else yet. After a stub `fn linux_data_dir(..) -> PathBuf { PathBuf::new() }`,
they FAIL on the assertion. `the_quit_shortcut_quits` FAILS on Linux
(binding is `cmd-q`).

- [ ] **Step 3: Implement.** In `startup.rs`, replace `data_dir` and the
  hard-coded device name:

```rust
/// The name the session's device gets on the homeserver.
#[cfg(target_os = "macos")]
const DEVICE_NAME: &str = "Loaf Chat on macOS";
/// The name the session's device gets on the homeserver.
#[cfg(target_os = "linux")]
const DEVICE_NAME: &str = "Loaf Chat on Linux";

/// Where the app keeps the Matrix store and its logs.
#[cfg(target_os = "macos")]
fn data_dir() -> PathBuf {
    home_dir()
        .unwrap_or_default()
        .join("Library/Application Support/moe.loaf.chat")
}

/// Where the app keeps the Matrix store and its logs.
#[cfg(target_os = "linux")]
fn data_dir() -> PathBuf {
    linux_data_dir(var_os("XDG_DATA_HOME"), home_dir())
}

/// `$XDG_DATA_HOME/moe.loaf.chat`, or `~/.local/share/moe.loaf.chat`
/// when it's unset or relative (the XDG spec says to ignore a relative one).
#[cfg(target_os = "linux")]
fn linux_data_dir(xdg_data_home: Option<OsString>, home: Option<PathBuf>) -> PathBuf {
    xdg_data_home
        .map(PathBuf::from)
        .filter(|dir| dir.is_absolute())
        .or_else(|| home.map(|home| home.join(".local/share")))
        .unwrap_or_default()
        .join("moe.loaf.chat")
}
```

with imports `#[cfg(target_os = "linux")] use std::env::var_os;` and
`#[cfg(target_os = "linux")] use std::ffi::OsString;`, and in `start()`:

```rust
        device_name: DEVICE_NAME.to_owned(),
```

In `quit.rs`, bind a per-OS keystroke and update the module doc. (GPUI's
`secondary-` modifier is rejected by `KeyBinding::new`, which parses
without the host OS: `InvalidKeystrokeError { keystroke: "secondary-q" }`.
The test simulates `QUIT_KEYSTROKE` instead of `"secondary-q"`.)

```rust
//! Quitting: closing the app's one window quits, and so does the quit
//! shortcut (⌘Q on macOS, Ctrl+Q elsewhere) or the app menu.
...
#[cfg(target_os = "macos")]
pub const QUIT_KEYSTROKE: &str = "cmd-q";
#[cfg(target_os = "linux")]
pub const QUIT_KEYSTROKE: &str = "ctrl-q";
...
    cx.bind_keys([KeyBinding::new(QUIT_KEYSTROKE, Quit, None)]);
```

- [ ] **Step 4: Run them to verify they pass**

Run: `cargo nextest run -p loaf-desktop startup quit`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add crates/loaf-desktop/src/startup.rs crates/loaf-desktop/src/quit.rs
git commit -m "feat(desktop): Linux data folder and device name; Ctrl+Q quits off macOS"
```

### Task 4: The whole suite, CI and docs

**Files:**
- Modify: `mise.toml` (task `linux-deps`)
- Modify: `.github/workflows/ci.yml` (call it; timeout)
- Modify: `docs/superpowers/specs/2026-11-29-sign-in-desktop-design.md` ("Mise and CI")

- [ ] **Step 1: Run the gate on this machine**

Run: `mise run check`
Expected: fmt, clippy, build and every test green, the screen tests
included (GPUI's test platform needs no display). Fix what fails before
going on; a screen test that fails only on Linux is a real finding, not
something to gate off.

- [ ] **Step 2: Add the task** to `mise.toml`, after `dependencies`:

```toml
[tasks.linux-deps]
description = "Install the system libraries GPUI links on Linux (Ubuntu, as CI runs)"
run = "sudo apt-get update && sudo apt-get install -y --no-install-recommends pkg-config libxkbcommon-dev libxkbcommon-x11-dev libwayland-dev libfontconfig-dev libfreetype-dev"
```

(The `-sys` crates that link at build time on Linux: `xkbcommon` with x11,
`wayland-sys`, `yeslogic-fontconfig-sys`, `freetype-sys`. Vulkan is loaded
at run time by `ash`, so it needs no `-dev` package to build or test.)

- [ ] **Step 3: Check the package list in a clean Ubuntu**

Run (cold build, ~10–15 min, in the background):

```bash
docker run --rm -v "$PWD":/src -w /src ubuntu:24.04 bash -c 'apt-get update && apt-get install -y curl build-essential cmake sudo git && curl -sSf https://sh.rustup.rs | sh -s -- -y --default-toolchain 1.100.0 && . ~/.cargo/env && sed -n "/tasks.linux-deps/,/^run/p" mise.toml | sed -n "s/^run = \"\(.*\)\"/\1/p" | bash && CARGO_TARGET_DIR=/tmp/target cargo build -p loaf-desktop --all-targets --locked'
```

Expected: builds. A missing library shows up as a pkg-config error naming
it; add its `-dev` package to the task and rerun.

- [ ] **Step 4: Call it in CI** — in `.github/workflows/ci.yml`, after
  `jdx/mise-action`:

```yaml
      - run: mise run linux-deps
```

and raise `timeout-minutes` to cover a cold build with GPUI, updating the
comment above it with the cold time measured in Step 3 (keep the cached
time line; it is re-measured on the PR's second CI run).

- [ ] **Step 5: Update the spec's "Mise and CI"** to say what's true now:

```markdown
`loaf-desktop` is built for macOS and Linux. Shared dependencies sit under
`[target.'cfg(any(target_os = "macos", target_os = "linux"))'.dependencies]`,
each OS's own under its target table, and `main.rs` gates its modules the
same way, so on Windows the crate builds as an empty binary. CI's Linux job
runs `mise run linux-deps` (GPUI's system libraries) before building.
Locally, `mise run check` covers all of it.
```

- [ ] **Step 6: Commit**

```bash
git add mise.toml .github/workflows/ci.yml docs/superpowers/specs/2026-11-29-sign-in-desktop-design.md
git commit -m "ci: build and test loaf-desktop on Linux"
```

### Task 5: Live on this machine

No code unless something is broken; anything found gets its own failing
test first where it can.

- [ ] **Step 1: Run the app:** `mise run desktop`. Check and screenshot:
  the window opens (Wayland, compositor `umbriel`); it has a way to move
  and close it (if the compositor doesn't draw decorations, note it — window
  chrome is a spec non-goal, so it's reported, not fixed here); Lora,
  Outfit and IBM Plex Mono render at their weights (the variable fonts are
  the known risk: if weights all look the same, the spec's fallback is
  static instances of the weights used); light and dark follow the system.
- [ ] **Step 2: Sign in with loaf.moe by browser.** The default browser
  opens on loaf.moe; after signing in the tab shows the cream page and the
  app shows the signed-in placeholder. Cancel from the app mid-way stops
  it (the port closes: `ss -ltn | grep 127.0.0.1` shows it gone).
- [ ] **Step 3: Restore.** Quit with Ctrl+Q, reopen: it opens signed in.
  `secret-tool search service moe.loaf.chat` lists the entries.
- [ ] **Step 4: Sign out**, and the entries are gone.
- [ ] **Step 5: Report** what was and wasn't checked, with screenshots.
