//! The session rules against matrix-sdk's mock server, with real clients on
//! temp dirs and in-memory doubles for the platform ports.

use alloc::sync::Arc;
use core::time::Duration;
#[cfg(target_os = "linux")]
use std::fs::read_link;
use std::fs::{File, read_dir, read_to_string, remove_dir_all, remove_file, write};
use std::path::PathBuf;
#[cfg(target_os = "macos")]
use std::process::{self, Command};
use std::sync::Mutex;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread;
use std::time::SystemTime;

use matrix_sdk::ruma::api::error::RetryAfter;
use matrix_sdk::test_utils::mocks::MatrixMockServer;
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::task::spawn_blocking;
use tokio::time::{sleep, timeout};
use tracing::Level;
use tracing::subscriber::set_global_default;
use url::Url;
use wiremock::matchers::{body_partial_json, header, method, path, path_regex};
use wiremock::{Mock, Request, Respond, ResponseTemplate};

use super::sdk::{registered_redirect, retry_after};
use super::stored::{PASSPHRASE_KEY, SESSION_KEY, StoredAuth, StoredSession};
use super::*;
use crate::core::{AppState, Core, CoreConfig, Platform};
use crate::fakes::{FakeSecretStore, ScriptedAuthBrowser};
use crate::ports::auth_browser::AuthBrowserError;
use crate::ports::secret_store::{SecretStore as _, SecretStoreError};

const ACCESS: &str = "syt_access_secret";
const REFRESH: &str = "syr_refresh_secret";
const PASSWORD: &str = "hunter2-password-secret";
const REDIRECT: &str = "http://127.0.0.1:4567/callback";
/// A rate limit that doesn't fall on a whole second.
const RETRY_AFTER_MS: u32 = 1500;
/// Where a client reads its account's display name.
const DISPLAY_NAME_PATH: &str = "^/_matrix/client/v3/profile/[^/]+/displayname$";

/// A homeserver on a local port that answers only what a test mounts on it.
/// Discovery needs `/versions`, so that is always mounted.
struct MockHomeserver {
    /// The wiremock server, for mounting answers a test writes itself.
    mock: MatrixMockServer,
}

impl MockHomeserver {
    async fn new() -> Self {
        let mock = MatrixMockServer::new().await;
        mock.mock_versions().ok().mount().await;
        Self { mock }
    }

    /// What the person types to reach this server.
    fn address(&self) -> String {
        self.mock.uri()
    }

    /// The host `discover` keeps from [`Self::address`].
    fn host(&self) -> String {
        self.mock.uri().trim_start_matches("http://").to_owned()
    }

    /// Answers `GET /login` with these `flows`.
    async fn offers_logins(&self, flows: Value) {
        Mock::given(method("GET"))
            .and(path("/_matrix/client/v3/login"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "flows": flows })))
            .mount(&self.mock)
            .await;
    }

    /// Answers the OAuth metadata with `M_UNRECOGNIZED`.
    async fn offers_no_oauth(&self) {
        self.mock
            .oauth()
            .mock_server_metadata()
            .error_unrecognized()
            .mount()
            .await;
    }

    /// Publishes OAuth metadata with dynamic registration.
    async fn offers_oauth(&self) {
        self.mock.oauth().mock_server_metadata().ok().mount().await;
    }

    /// Accepts `alice` with [`PASSWORD`], handing out [`ACCESS`] and [`REFRESH`].
    async fn accepts_password(&self) {
        Mock::given(method("POST"))
            .and(path("/_matrix/client/v3/login"))
            .and(body_partial_json(json!({
                "type": "m.login.password",
                "identifier": { "type": "m.id.user", "user": "alice" },
                "password": PASSWORD,
                "refresh_token": true,
                "initial_device_display_name": "Loaf test",
            })))
            .respond_with(login_ok())
            .mount(&self.mock)
            .await;
    }

    /// Answers the token exchange and whoami an OAuth sign-in makes after
    /// the authorization page.
    async fn accepts_oauth_code(&self) {
        self.mock.oauth().mock_token().ok().mount().await;
        self.mock.mock_who_am_i().ok().mount().await;
    }

    /// Answers `/logout` with `response`, expecting it `times` times.
    async fn answers_logout(&self, response: ResponseTemplate, times: u64) {
        Mock::given(method("POST"))
            .and(path("/_matrix/client/v3/logout"))
            .respond_with(response)
            .expect(times)
            .mount(&self.mock)
            .await;
    }

    /// Answers alice's display name with "Alice".
    async fn answers_display_name(&self) {
        Mock::given(method("GET"))
            .and(path_regex(DISPLAY_NAME_PATH))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "displayname": "Alice" })))
            .mount(&self.mock)
            .await;
    }

    /// Answers alice's display name with an unknown token for [`ACCESS`],
    /// so the client refreshes with `refresh`, and with "Alice" for any
    /// other token.
    async fn expires_first_token(&self, refresh: ResponseTemplate) {
        self.answers_display_name_after_an_expired_token().await;
        Mock::given(method("POST"))
            .and(path("/_matrix/client/v3/refresh"))
            .respond_with(refresh)
            .mount(&self.mock)
            .await;
    }

    /// Rejects alice's display name with the first access token as expired,
    /// and answers it for any other.
    async fn answers_display_name_after_an_expired_token(&self) {
        Mock::given(method("GET"))
            .and(path_regex(DISPLAY_NAME_PATH))
            .and(header("authorization", format!("Bearer {ACCESS}").as_str()))
            .respond_with(matrix_error(401, "M_UNKNOWN_TOKEN", "Token expired"))
            .mount(&self.mock)
            .await;
        Mock::given(method("GET"))
            .and(path_regex(DISPLAY_NAME_PATH))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "displayname": "Alice" })))
            .mount(&self.mock)
            .await;
    }

    /// How many times the server was asked to refresh a token.
    async fn refreshes_asked(&self) -> usize {
        let requests = self.mock.server().received_requests().await.unwrap();
        requests
            .iter()
            .filter(|request| request.url.path() == "/_matrix/client/v3/refresh")
            .count()
    }
}

/// The device the app runs on: its data dir, keychain and system browser.
/// Launching it twice is quitting the app and opening it again.
struct TestDevice {
    data_dir: TempDir,
    secrets: Arc<FakeSecretStore>,
    browser: Arc<ScriptedAuthBrowser>,
}

impl TestDevice {
    fn new() -> Self {
        Self {
            data_dir: TempDir::new().unwrap(),
            secrets: Arc::new(FakeSecretStore::new()),
            browser: ScriptedAuthBrowser::new(REDIRECT),
        }
    }

    /// Starts Core on this device; any stored session is restored.
    async fn launch(&self) -> Arc<Core> {
        Core::start(CoreConfig {
            data_dir: self.data_dir.path().to_owned(),
            device_name: "Loaf test".into(),
            platform: Platform {
                secrets: Arc::<FakeSecretStore>::clone(&self.secrets),
                auth_browser: Arc::<ScriptedAuthBrowser>::clone(&self.browser),
            },
        })
        .await
        .unwrap()
    }

    fn store_dir(&self) -> PathBuf {
        self.data_dir.path().join("matrix")
    }

    /// What the keychain holds under `key`.
    async fn secret(&self, key: &str) -> Option<String> {
        self.secrets.get(key).await.unwrap()
    }

    /// The session in the keychain, if any.
    async fn stored_session(&self) -> Option<StoredSession> {
        self.secret(SESSION_KEY)
            .await
            .map(|secret| StoredSession::try_from(secret.as_str()).unwrap())
    }

    /// Some connection to the Matrix store is open: this process holds a
    /// file in the store's directory open. The files alone don't tell: SQLite
    /// can leave a `-shm` file behind after its last connection has closed.
    /// A store that was just closed can still be open for a moment:
    /// matrix-sdk hands each connection to another thread to close.
    /// Open files are named by their real path, so the store's directory
    /// is compared through the temp folder's real path (on macOS `/var` is a
    /// link to `/private/var`).
    fn has_open_store(&self) -> bool {
        let store_dir = self.data_dir.path().canonicalize().unwrap().join("matrix");
        open_files().iter().any(|open_file| open_file.starts_with(&store_dir))
    }

    /// Nothing of a session is left on this device.
    async fn is_wiped(&self) -> bool {
        !self.store_dir().exists()
            && self.secret(SESSION_KEY).await.is_none()
            && self.secret(PASSPHRASE_KEY).await.is_none()
    }
}

/// `homeserver` offers only a password; `device` launches and discovers it.
async fn launch_and_discover_password(homeserver: &MockHomeserver, device: &TestDevice) -> (Arc<Core>, PasswordSignIn) {
    homeserver.offers_logins(json!([{ "type": "m.login.password" }])).await;
    homeserver.offers_no_oauth().await;
    let core = device.launch().await;
    let server = signed_out(&core)
        .unwrap()
        .discover(&homeserver.address())
        .await
        .unwrap();
    (core, server.password_sign_in().unwrap())
}

/// `homeserver` offers SSO through GitHub; `device` launches and discovers it.
async fn launch_and_discover_sso(homeserver: &MockHomeserver, device: &TestDevice) -> (Arc<Core>, BrowserSignIn) {
    homeserver
        .offers_logins(json!([{ "type": "m.login.sso", "identity_providers": [{ "id": "gh", "name": "GitHub" }] }]))
        .await;
    homeserver.offers_no_oauth().await;
    let core = device.launch().await;
    let server = signed_out(&core)
        .unwrap()
        .discover(&homeserver.address())
        .await
        .unwrap();
    (core, server.browser_sign_ins().remove(0))
}

/// `homeserver` offers OAuth; `device` launches and discovers it.
async fn launch_and_discover_oauth(homeserver: &MockHomeserver, device: &TestDevice) -> (Arc<Core>, BrowserSignIn) {
    homeserver.offers_logins(json!([{ "type": "m.login.sso" }])).await;
    homeserver.offers_oauth().await;
    let core = device.launch().await;
    let server = signed_out(&core)
        .unwrap()
        .discover(&homeserver.address())
        .await
        .unwrap();
    (core, server.browser_sign_ins().remove(0))
}

/// `device` launched and signed in as alice by password on `homeserver`.
async fn launch_signed_in(homeserver: &MockHomeserver, device: &TestDevice) -> Arc<Core> {
    homeserver.accepts_password().await;
    let (core, password) = launch_and_discover_password(homeserver, device).await;
    password.sign_in("alice", PASSWORD).await.unwrap();
    core
}

/// Ends `core` as quitting the app does: in the background, then dropped.
async fn quit(core: Arc<Core>) {
    core.session().set_app_state(AppState::Background).await;
    drop(core);
}

fn login_ok() -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_json(json!({
        "access_token": ACCESS,
        "refresh_token": REFRESH,
        "device_id": "DEVICE1",
        "user_id": "@alice:example.org",
    }))
}

fn matrix_error(status: u16, errcode: &str, message: &str) -> ResponseTemplate {
    ResponseTemplate::new(status).set_body_json(json!({ "errcode": errcode, "error": message }))
}

/// The current state of `core`'s session.
fn state(core: &Core) -> SessionState {
    core.session().state().get()
}

/// Where signing in starts; `None` when `core` is signed in.
fn signed_out(core: &Core) -> Option<SignedOut> {
    match state(core) {
        SessionState::SignedOut(handle) => Some(handle),
        SessionState::SignedIn(_) => None,
    }
}

/// The signed-in account; `None` when `core` is signed out.
fn account(core: &Core) -> Option<Account> {
    match state(core) {
        SessionState::SignedOut(_) => None,
        SessionState::SignedIn(signed_in) => Some(signed_in),
    }
}

/// `core` is signed in as alice on the device [`login_ok`] names.
fn is_alice(core: &Core) -> bool {
    account(core)
        .is_some_and(|alice| alice.user().as_str() == "@alice:example.org" && alice.device().as_str() == "DEVICE1")
}

fn is_signed_in(core: &Core) -> bool {
    account(core).is_some()
}

fn is_signed_out(core: &Core) -> bool {
    signed_out(core).is_some()
}

/// The real paths of the files this process holds open, from `/proc`.
#[cfg(target_os = "linux")]
fn open_files() -> Vec<PathBuf> {
    read_dir("/proc/self/fd")
        .unwrap()
        .filter_map(|descriptor| read_link(descriptor.unwrap().path()).ok())
        .collect()
}

/// The real paths of the files this process holds open. macOS has no
/// `/proc`, and its `/dev/fd` entries don't link to their files; `lsof`
/// ships with the system and names them.
#[cfg(target_os = "macos")]
fn open_files() -> Vec<PathBuf> {
    let listing = Command::new("lsof")
        .args(["-a", "-n", "-p", &process::id().to_string(), "-F", "n"])
        .output()
        .unwrap();
    String::from_utf8(listing.stdout)
        .unwrap()
        .lines()
        .filter_map(|line| line.strip_prefix('n'))
        .map(PathBuf::from)
        .collect()
}

/// Waits until `condition` holds, failing the test after five seconds.
async fn eventually(mut condition: impl AsyncFnMut() -> bool) {
    timeout(Duration::from_secs(5), async {
        while !condition().await {
            sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
}

/// The callback a provider sends back to `page`'s redirect with `query` and its `state`.
fn callback_from(page: &Url, query: &[(&str, &str)]) -> Url {
    let mut callback = Url::parse(REDIRECT).unwrap();
    {
        let mut pairs = callback.query_pairs_mut();
        pairs.extend_pairs(query);
        if let Some((_, state)) = page.query_pairs().find(|(key, _)| key == "state") {
            pairs.append_pair("state", &state);
        }
    }
    callback
}

/// An answer the test holds back: [`HeldResponse::arrived`] resolves once
/// the request reaches the server, and the server answers only after
/// [`HeldResponse::release`]. A test acts in that window knowing the
/// request is in flight, rather than guessing it from a sleep.
struct HeldResponse {
    /// Signalled by the server when the request arrives.
    arrived: Arc<Mutex<Receiver<()>>>,
    /// Lets the server answer.
    release: Sender<()>,
}

impl HeldResponse {
    /// A held `answer`, and the responder to mount it with.
    fn new(answer: ResponseTemplate) -> (Self, HoldsResponse) {
        let (arrived_sender, arrived) = channel();
        let (release, release_receiver) = channel();
        let held = Self {
            arrived: Arc::new(Mutex::new(arrived)),
            release,
        };
        let responder = HoldsResponse {
            answer,
            arrived: Mutex::new(arrived_sender),
            release: Mutex::new(release_receiver),
        };
        (held, responder)
    }

    /// Waits until the request has reached the server.
    async fn arrived(&self) {
        let arrived = Arc::clone(&self.arrived);
        spawn_blocking(move || arrived.lock().unwrap().recv().unwrap())
            .await
            .unwrap();
    }

    /// Lets the server answer.
    fn release(&self) {
        self.release.send(()).unwrap();
    }
}

/// The server side of [`HeldResponse`]. wiremock runs its server on a
/// thread of its own, so blocking here holds only the mock server.
struct HoldsResponse {
    /// What the server answers once released.
    answer: ResponseTemplate,
    /// Tells the test the request arrived.
    arrived: Mutex<Sender<()>>,
    /// Waits for the test to let it answer.
    release: Mutex<Receiver<()>>,
}

impl Respond for HoldsResponse {
    fn respond(&self, _request: &Request) -> ResponseTemplate {
        // A test that already failed has dropped its ends; answer anyway.
        self.arrived.lock().unwrap().send(()).unwrap_or_default();
        self.release.lock().unwrap().recv().unwrap_or_default();
        self.answer.clone()
    }
}

/// Mounts a held `login_ok` for `POST /login`.
async fn held_login(homeserver: &MockHomeserver) -> HeldResponse {
    let (held, responder) = HeldResponse::new(login_ok());
    Mock::given(method("POST"))
        .and(path("/_matrix/client/v3/login"))
        .respond_with(responder)
        .mount(&homeserver.mock)
        .await;
    held
}

fn empty_ok() -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_json(json!({}))
}

// ---- Discovery and methods ----

#[tokio::test]
async fn found_server_reports_oauth_and_password() {
    let homeserver = MockHomeserver::new().await;
    let device = TestDevice::new();
    homeserver.offers_logins(json!([{ "type": "m.login.password" }])).await;
    homeserver.offers_oauth().await;
    let core = device.launch().await;

    let server = signed_out(&core)
        .unwrap()
        .discover(&homeserver.address())
        .await
        .unwrap();
    assert_eq!(server.name(), homeserver.host());
    assert!(server.password_sign_in().is_some());
    let browser = server.browser_sign_ins();
    assert_eq!(browser.len(), 1);
    assert_eq!(browser[0].name(), homeserver.host());
}

#[tokio::test]
async fn oauth_hides_sso() {
    let homeserver = MockHomeserver::new().await;
    let device = TestDevice::new();
    homeserver
        .offers_logins(json!([
            { "type": "m.login.sso", "identity_providers": [{ "id": "gh", "name": "GitHub" }] },
        ]))
        .await;
    homeserver.offers_oauth().await;
    let core = device.launch().await;

    let server = signed_out(&core)
        .unwrap()
        .discover(&homeserver.address())
        .await
        .unwrap();
    let names: Vec<_> = server
        .browser_sign_ins()
        .iter()
        .map(|browser| browser.name().to_owned())
        .collect();
    assert_eq!(names, [homeserver.host()]);
}

#[tokio::test]
async fn sso_keeps_order_and_falls_back_to_the_id() {
    let homeserver = MockHomeserver::new().await;
    let device = TestDevice::new();
    homeserver
        .offers_logins(json!([{ "type": "m.login.sso", "identity_providers": [
        { "id": "gh", "name": "GitHub" },
        { "id": "kanidm", "name": "" },
    ] }]))
        .await;
    homeserver.offers_no_oauth().await;
    let core = device.launch().await;

    let server = signed_out(&core)
        .unwrap()
        .discover(&homeserver.address())
        .await
        .unwrap();
    let names: Vec<_> = server
        .browser_sign_ins()
        .iter()
        .map(|browser| browser.name().to_owned())
        .collect();
    assert_eq!(names, ["GitHub", "kanidm"]);
    assert!(server.password_sign_in().is_none());
}

#[tokio::test]
async fn sso_with_no_providers_is_one_method_named_after_the_server() {
    let homeserver = MockHomeserver::new().await;
    let device = TestDevice::new();
    homeserver.offers_logins(json!([{ "type": "m.login.sso" }])).await;
    let core = device.launch().await;

    // Wiremock's bare 404 for the OAuth metadata, as a proxy would send.
    let server = signed_out(&core)
        .unwrap()
        .discover(&homeserver.address())
        .await
        .unwrap();
    let browser = server.browser_sign_ins();
    assert_eq!(browser.len(), 1);
    assert_eq!(browser[0].name(), homeserver.host());
}

#[tokio::test]
async fn nothing_usable_is_a_server_with_no_methods() {
    let homeserver = MockHomeserver::new().await;
    let device = TestDevice::new();
    homeserver.offers_logins(json!([{ "type": "m.login.token" }])).await;
    homeserver.offers_no_oauth().await;
    let core = device.launch().await;

    let server = signed_out(&core)
        .unwrap()
        .discover(&homeserver.address())
        .await
        .unwrap();
    assert!(server.password_sign_in().is_none());
    assert!(server.browser_sign_ins().is_empty());
}

#[tokio::test]
async fn implausible_input_is_not_a_server() {
    let device = TestDevice::new();
    let core = device.launch().await;
    assert_eq!(
        signed_out(&core).unwrap().discover("not a server").await.unwrap_err(),
        DiscoverError::NotAServer
    );
}

#[tokio::test]
async fn a_server_that_doesnt_answer_is_couldnt_reach() {
    let device = TestDevice::new();
    let core = device.launch().await;
    assert_eq!(
        signed_out(&core)
            .unwrap()
            .discover("http://127.0.0.1:1")
            .await
            .unwrap_err(),
        DiscoverError::CouldntReach(Unreachable::Connect)
    );
}

#[tokio::test]
async fn a_web_server_that_isnt_matrix_is_not_matrix() {
    // No `/versions`, no well-known: a plain web server answering 404s.
    let web_server = MatrixMockServer::new().await;
    let device = TestDevice::new();
    let core = device.launch().await;
    assert_eq!(
        signed_out(&core)
            .unwrap()
            .discover(&web_server.uri())
            .await
            .unwrap_err(),
        DiscoverError::CouldntReach(Unreachable::NotMatrix)
    );
}

#[tokio::test]
async fn discover_while_signed_in_is_not_signed_out() {
    let homeserver = MockHomeserver::new().await;
    let device = TestDevice::new();
    homeserver.accepts_password().await;
    let (core, password) = launch_and_discover_password(&homeserver, &device).await;
    let from_before = signed_out(&core).unwrap();
    password.sign_in("alice", PASSWORD).await.unwrap();
    assert_eq!(
        from_before.discover(&homeserver.address()).await.unwrap_err(),
        DiscoverError::NotSignedOut
    );
}

#[test]
fn a_user_id_names_its_server() {
    let user = UserId::try_from(" @alice:loaf.moe:8448 ").unwrap();
    assert_eq!(user.as_str(), "@alice:loaf.moe:8448");
    assert_eq!(user.server_name(), "loaf.moe:8448");
}

#[test]
fn text_that_isnt_a_user_id_says_why() {
    for (text, why) in [
        ("alice", InvalidUserId::MissingAt),
        ("@alice", InvalidUserId::MissingServer),
        ("@alice:", InvalidUserId::MissingServer),
        ("@:loaf.moe", InvalidUserId::EmptyUsername),
        ("@al ice:loaf.moe", InvalidUserId::HasSpaces),
    ] {
        assert_eq!(UserId::try_from(text), Err(why), "{text:?}");
    }
}

#[test]
fn a_stored_user_id_that_isnt_one_is_corrupt() {
    let stored: Result<UserId, _> = serde_json::from_str("\"alice\"");
    stored.unwrap_err();
}

// ---- Password ----

#[tokio::test]
async fn right_credentials_sign_in_and_keep_the_session() {
    let homeserver = MockHomeserver::new().await;
    let device = TestDevice::new();
    let core = launch_signed_in(&homeserver, &device).await;

    assert!(is_alice(&core));
    let stored = device.stored_session().await.unwrap();
    assert_eq!(
        stored.auth,
        StoredAuth::Matrix {
            access_token: ACCESS.into(),
            refresh_token: Some(REFRESH.into()),
        }
    );
    assert_eq!(stored.homeserver.as_str().trim_end_matches('/'), homeserver.address());
    assert!(
        device
            .secret(PASSPHRASE_KEY)
            .await
            .is_some_and(|passphrase| passphrase.len() >= 32)
    );
    assert!(device.store_dir().exists());
}

#[tokio::test]
async fn username_is_trimmed() {
    let homeserver = MockHomeserver::new().await;
    let device = TestDevice::new();
    homeserver.accepts_password().await;
    let (core, password) = launch_and_discover_password(&homeserver, &device).await;
    password.sign_in("  alice ", PASSWORD).await.unwrap();
    assert!(is_alice(&core));
}

#[tokio::test]
async fn empty_fields_are_refused_without_a_request() {
    let homeserver = MockHomeserver::new().await;
    let device = TestDevice::new();
    Mock::given(method("POST"))
        .and(path("/_matrix/client/v3/login"))
        .respond_with(login_ok())
        .expect(0)
        .mount(&homeserver.mock)
        .await;
    let (_core, password) = launch_and_discover_password(&homeserver, &device).await;

    let no_user = password.sign_in("   ", PASSWORD).await.unwrap_err();
    assert_eq!(no_user, PasswordError::Empty(EmptyFields::Username));
    let no_password = password.sign_in("alice", "").await.unwrap_err();
    assert_eq!(no_password, PasswordError::Empty(EmptyFields::Password));
    let neither = password.sign_in("", "").await.unwrap_err();
    assert_eq!(neither, PasswordError::Empty(EmptyFields::Both));
}

#[tokio::test]
async fn a_handle_signs_in_after_a_wrong_password() {
    let homeserver = MockHomeserver::new().await;
    let device = TestDevice::new();
    Mock::given(method("POST"))
        .and(path("/_matrix/client/v3/login"))
        .and(body_partial_json(json!({ "password": "wrong" })))
        .respond_with(matrix_error(403, "M_FORBIDDEN", "Invalid password"))
        .mount(&homeserver.mock)
        .await;
    homeserver.accepts_password().await;
    let (core, password) = launch_and_discover_password(&homeserver, &device).await;

    let failed = password.sign_in("alice", "wrong").await.unwrap_err();
    assert_eq!(failed, PasswordError::WrongPassword);
    assert!(is_signed_out(&core));
    assert!(device.is_wiped().await);

    password.sign_in("alice", PASSWORD).await.unwrap();
    assert!(is_alice(&core));
}

#[tokio::test]
async fn rate_limit_is_rounded_up_and_requested_once() {
    let homeserver = MockHomeserver::new().await;
    let device = TestDevice::new();
    Mock::given(method("POST"))
        .and(path("/_matrix/client/v3/login"))
        .respond_with(ResponseTemplate::new(429).set_body_json(json!({
            "errcode": "M_LIMIT_EXCEEDED",
            "error": "Too many requests",
            "retry_after_ms": RETRY_AFTER_MS,
        })))
        .expect(1)
        .mount(&homeserver.mock)
        .await;
    let (_core, password) = launch_and_discover_password(&homeserver, &device).await;

    let failed = password.sign_in("alice", PASSWORD).await.unwrap_err();
    assert_eq!(
        failed,
        PasswordError::RateLimited {
            retry_after: Duration::from_secs(2)
        }
    );
}

#[tokio::test]
async fn rate_limit_reads_the_retry_after_header() {
    let homeserver = MockHomeserver::new().await;
    let device = TestDevice::new();
    Mock::given(method("POST"))
        .and(path("/_matrix/client/v3/login"))
        .respond_with(matrix_error(429, "M_LIMIT_EXCEEDED", "Too many requests").insert_header("Retry-After", "5"))
        .mount(&homeserver.mock)
        .await;
    let (_core, password) = launch_and_discover_password(&homeserver, &device).await;

    let failed = password.sign_in("alice", PASSWORD).await.unwrap_err();
    assert_eq!(
        failed,
        PasswordError::RateLimited {
            retry_after: Duration::from_secs(5)
        }
    );
}

#[tokio::test]
async fn a_proxy_error_page_is_unreachable_with_its_status() {
    let response = ResponseTemplate::new(502).set_body_string("<html>Bad Gateway</html>");
    assert_eq!(
        password_error_for(response).await,
        PasswordError::CouldntReach(Unreachable::Status { code: 502 })
    );
}

#[test]
fn retry_after_defaults_to_thirty_seconds() {
    assert_eq!(retry_after(None, SystemTime::now()), Duration::from_secs(30));
}

#[test]
fn retry_after_rounds_up_to_whole_seconds() {
    let now = SystemTime::now();
    let delay = |millis| retry_after(Some(&RetryAfter::Delay(Duration::from_millis(millis))), now);
    assert_eq!(delay(2000), Duration::from_secs(2));
    assert_eq!(delay(2001), Duration::from_secs(3));
    let at = retry_after(Some(&RetryAfter::DateTime(now + Duration::from_millis(2200))), now);
    assert_eq!(at, Duration::from_secs(3));
}

#[test]
fn retry_after_is_at_least_a_second() {
    let now = SystemTime::now();
    assert_eq!(
        retry_after(Some(&RetryAfter::Delay(Duration::ZERO)), now),
        Duration::from_secs(1)
    );
    let past = retry_after(Some(&RetryAfter::DateTime(now - Duration::from_secs(10))), now);
    assert_eq!(past, Duration::from_secs(1));
}

/// What a password sign-in fails with when `/login` answers `response`.
async fn password_error_for(response: ResponseTemplate) -> PasswordError {
    let homeserver = MockHomeserver::new().await;
    let device = TestDevice::new();
    Mock::given(method("POST"))
        .and(path("/_matrix/client/v3/login"))
        .respond_with(response)
        .mount(&homeserver.mock)
        .await;
    let (_core, password) = launch_and_discover_password(&homeserver, &device).await;
    password.sign_in("alice", PASSWORD).await.unwrap_err()
}

#[tokio::test]
async fn account_problems_have_their_own_errors() {
    for (response, expected) in [
        (
            matrix_error(403, "M_USER_DEACTIVATED", "This account is gone"),
            AccountError::Deactivated,
        ),
        (
            matrix_error(401, "M_USER_LOCKED", "Locked by an admin"),
            AccountError::Locked,
        ),
        (
            ResponseTemplate::new(403).set_body_json(json!({
                "errcode": "M_RESOURCE_LIMIT_EXCEEDED",
                "error": "Monthly active user limit reached",
                "admin_contact": "mailto:admin@example.org",
            })),
            AccountError::ServerFull {
                admin_contact: "mailto:admin@example.org".into(),
            },
        ),
    ] {
        assert_eq!(password_error_for(response).await, PasswordError::Account(expected));
    }
}

#[tokio::test]
async fn invalid_username_is_its_own_error() {
    let response = matrix_error(400, "M_INVALID_USERNAME", "Bad username");
    assert_eq!(password_error_for(response).await, PasswordError::InvalidUsername);
}

#[tokio::test]
async fn other_server_errors_keep_the_code_and_the_servers_text() {
    let response = matrix_error(400, "M_UNKNOWN", "Something went wrong");
    assert_eq!(
        password_error_for(response).await,
        PasswordError::Refused(Refusal {
            code: "M_UNKNOWN".into(),
            message: "Something went wrong".into(),
        })
    );
    let custom = matrix_error(403, "ORG_EXAMPLE_TERMS", "Accept the terms first");
    assert_eq!(
        password_error_for(custom).await,
        PasswordError::Refused(Refusal {
            code: "ORG_EXAMPLE_TERMS".into(),
            message: "Accept the terms first".into(),
        })
    );
    assert_eq!(
        password_error_for(ResponseTemplate::new(418)).await,
        PasswordError::Refused(Refusal {
            code: "418".into(),
            message: "I'm a teapot".into(),
        })
    );
}

// ---- Browser ----

#[tokio::test]
async fn sso_signs_in_with_the_login_token() {
    let homeserver = MockHomeserver::new().await;
    let device = TestDevice::new();
    Mock::given(method("POST"))
        .and(path("/_matrix/client/v3/login"))
        .and(body_partial_json(json!({
            "type": "m.login.token",
            "token": "login-token",
            "refresh_token": true,
        })))
        .respond_with(login_ok())
        .expect(1)
        .mount(&homeserver.mock)
        .await;
    let (core, browser) = launch_and_discover_sso(&homeserver, &device).await;
    device.browser.then(|page| {
        assert!(page.path().ends_with("/login/sso/redirect/gh"), "{page}");
        assert!(
            page.query_pairs()
                .any(|(key, value)| key == "redirectUrl" && value == REDIRECT)
        );
        Ok(callback_from(page, &[("loginToken", "login-token")]))
    });

    browser.sign_in().await.unwrap();

    assert!(is_alice(&core));
}

#[tokio::test]
async fn refused_login_token_is_provider_didnt_finish() {
    let homeserver = MockHomeserver::new().await;
    let device = TestDevice::new();
    Mock::given(method("POST"))
        .and(path("/_matrix/client/v3/login"))
        .respond_with(matrix_error(403, "M_FORBIDDEN", "Invalid token"))
        .mount(&homeserver.mock)
        .await;
    let (core, browser) = launch_and_discover_sso(&homeserver, &device).await;
    device
        .browser
        .then(|page| Ok(callback_from(page, &[("loginToken", "stale")])));

    let failed = browser.sign_in().await.unwrap_err();
    assert_eq!(failed, BrowserError::ProviderDidntFinish);
    assert!(is_signed_out(&core));
    assert!(device.is_wiped().await);
}

#[tokio::test]
async fn login_token_refused_without_a_matrix_error_is_provider_didnt_finish() {
    let homeserver = MockHomeserver::new().await;
    let device = TestDevice::new();
    Mock::given(method("POST"))
        .and(path("/_matrix/client/v3/login"))
        .respond_with(ResponseTemplate::new(403).set_body_string("Forbidden"))
        .mount(&homeserver.mock)
        .await;
    let (_core, browser) = launch_and_discover_sso(&homeserver, &device).await;
    device
        .browser
        .then(|page| Ok(callback_from(page, &[("loginToken", "stale")])));

    let failed = browser.sign_in().await.unwrap_err();
    assert_eq!(failed, BrowserError::ProviderDidntFinish);
}

#[tokio::test]
async fn sso_account_problems_are_account_errors() {
    let homeserver = MockHomeserver::new().await;
    let device = TestDevice::new();
    Mock::given(method("POST"))
        .and(path("/_matrix/client/v3/login"))
        .respond_with(matrix_error(403, "M_USER_DEACTIVATED", "This account is gone"))
        .mount(&homeserver.mock)
        .await;
    let (_core, browser) = launch_and_discover_sso(&homeserver, &device).await;
    device
        .browser
        .then(|page| Ok(callback_from(page, &[("loginToken", "login-token")])));

    let failed = browser.sign_in().await.unwrap_err();
    assert_eq!(failed, BrowserError::Account(AccountError::Deactivated));
    assert!(device.is_wiped().await);
}

#[tokio::test]
async fn closed_browser_is_cancelled() {
    let homeserver = MockHomeserver::new().await;
    let device = TestDevice::new();
    let (_core, browser) = launch_and_discover_sso(&homeserver, &device).await;

    let closed = browser.sign_in().await.unwrap_err();
    assert_eq!(closed, BrowserError::Cancelled);
}

#[tokio::test]
async fn a_browser_that_wont_open_is_browser_didnt_open() {
    let homeserver = MockHomeserver::new().await;
    let device = TestDevice::new();
    let (_core, browser) = launch_and_discover_sso(&homeserver, &device).await;

    device.browser.then(|_page| Err(AuthBrowserError::CouldntOpen));
    let didnt_open = browser.sign_in().await.unwrap_err();
    assert_eq!(didnt_open, BrowserError::BrowserDidntOpen);
}

#[tokio::test]
async fn oauth_registers_without_the_loopback_port_and_signs_in() {
    let homeserver = MockHomeserver::new().await;
    let device = TestDevice::new();
    Mock::given(method("POST"))
        .and(path("/oauth2/registration"))
        .and(body_partial_json(json!({
            "application_type": "native",
            "client_name": "Loaf Chat",
            "client_uri": "https://loaf.moe/",
            "redirect_uris": ["http://127.0.0.1/callback"],
            "grant_types": ["authorization_code", "refresh_token"],
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "client_id": "loaf-client" })))
        .expect(1)
        .mount(&homeserver.mock)
        .await;
    homeserver.accepts_oauth_code().await;
    let (core, browser) = launch_and_discover_oauth(&homeserver, &device).await;
    device.browser.then(|page| {
        assert!(
            page.query_pairs()
                .any(|(key, value)| key == "redirect_uri" && value == REDIRECT)
        );
        Ok(callback_from(page, &[("code", "authorization-code")]))
    });

    browser.sign_in().await.unwrap();

    assert!(is_signed_in(&core));
    assert!(matches!(
        device.stored_session().await.unwrap().auth,
        StoredAuth::OAuth { client_id, access_token: _, refresh_token: _ } if client_id == "loaf-client"
    ));
}

#[tokio::test]
async fn oauth_declined_on_the_providers_page_is_declined() {
    let homeserver = MockHomeserver::new().await;
    let device = TestDevice::new();
    homeserver.mock.oauth().mock_registration().ok().mount().await;
    let (core, browser) = launch_and_discover_oauth(&homeserver, &device).await;
    device
        .browser
        .then(|page| Ok(callback_from(page, &[("error", "access_denied")])));

    let failed = browser.sign_in().await.unwrap_err();
    assert_eq!(failed, BrowserError::Declined);
    assert!(is_signed_out(&core));
}

#[tokio::test]
async fn a_server_without_dynamic_registration_refuses_registration() {
    let homeserver = MockHomeserver::new().await;
    let device = TestDevice::new();
    homeserver.offers_logins(json!([{ "type": "m.login.sso" }])).await;
    homeserver
        .mock
        .oauth()
        .mock_server_metadata()
        .ok_without_registration()
        .mount()
        .await;
    let core = device.launch().await;
    let browser = signed_out(&core)
        .unwrap()
        .discover(&homeserver.address())
        .await
        .unwrap()
        .browser_sign_ins()
        .remove(0);

    let failed = browser.sign_in().await.unwrap_err();
    assert_eq!(failed, BrowserError::RegistrationRefused);
}

#[test]
fn empty_fields_name_what_was_empty() {
    assert_eq!(EmptyFields::of(" ", "pw"), Some(EmptyFields::Username));
    assert_eq!(EmptyFields::of("alice", ""), Some(EmptyFields::Password));
    assert_eq!(EmptyFields::of("", ""), Some(EmptyFields::Both));
    assert_eq!(EmptyFields::of("alice", "pw"), None);
}

#[tokio::test]
async fn oauth_retried_after_a_cancel_signs_in() {
    let homeserver = MockHomeserver::new().await;
    let device = TestDevice::new();
    homeserver.mock.oauth().mock_registration().ok().mount().await;
    homeserver.accepts_oauth_code().await;
    let (core, browser) = launch_and_discover_oauth(&homeserver, &device).await;

    let failed = browser.sign_in().await.unwrap_err();
    assert_eq!(failed, BrowserError::Cancelled);

    device
        .browser
        .then(|page| Ok(callback_from(page, &[("code", "authorization-code")])));
    browser.sign_in().await.unwrap();
    assert!(is_signed_in(&core));
}

#[test]
fn only_loopback_redirects_lose_their_port() {
    for (redirect, registered) in [
        ("http://127.0.0.1:4567/callback", "http://127.0.0.1/callback"),
        ("http://[::1]:4567/callback", "http://[::1]/callback"),
        ("http://localhost:4567/callback", "http://localhost/callback"),
        ("https://loaf.moe:8443/callback", "https://loaf.moe:8443/callback"),
        ("moe.loaf.chat:/callback", "moe.loaf.chat:/callback"),
    ] {
        assert_eq!(registered_redirect(&Url::parse(redirect).unwrap()).as_str(), registered);
    }
}

// ---- One at a time ----

#[tokio::test]
async fn sign_in_during_another_is_busy() {
    let homeserver = MockHomeserver::new().await;
    let device = TestDevice::new();
    let login = held_login(&homeserver).await;
    let (core, first) = launch_and_discover_password(&homeserver, &device).await;
    let second = first.clone();

    let (first_result, second_result) = tokio::join!(first.sign_in("alice", PASSWORD), async {
        login.arrived().await;
        let second_result = second.sign_in("alice", PASSWORD).await;
        login.release();
        second_result
    });
    first_result.unwrap();
    assert_eq!(second_result.unwrap_err(), PasswordError::NotStarted(NotStarted::Busy));
    assert!(is_alice(&core));
}

#[tokio::test]
async fn sign_in_after_success_with_another_handle_is_not_signed_out() {
    let homeserver = MockHomeserver::new().await;
    let device = TestDevice::new();
    homeserver.accepts_password().await;
    let (_core, first) = launch_and_discover_password(&homeserver, &device).await;
    let second = first.clone();

    first.sign_in("alice", PASSWORD).await.unwrap();
    assert_eq!(
        second.sign_in("alice", PASSWORD).await.unwrap_err(),
        PasswordError::NotStarted(NotStarted::NotSignedOut)
    );
}

#[tokio::test]
async fn dropping_a_sign_in_before_the_server_answers_stops_it() {
    let homeserver = MockHomeserver::new().await;
    let device = TestDevice::new();
    let login = held_login(&homeserver).await;
    let (core, password) = launch_and_discover_password(&homeserver, &device).await;

    let sign_in = tokio::spawn(async move { password.sign_in("alice", PASSWORD).await });
    login.arrived().await;
    assert!(device.has_open_store());
    sign_in.abort();
    // The aborted task drops its client: the store closes with it.
    eventually(async || !device.has_open_store()).await;
    login.release();
    assert!(is_signed_out(&core));
    assert!(device.stored_session().await.is_none());
}

#[tokio::test]
async fn a_sign_in_dropped_after_the_server_answered_is_kept() {
    let homeserver = MockHomeserver::new().await;
    let device = TestDevice::new();
    homeserver.accepts_password().await;
    let (core, password) = launch_and_discover_password(&homeserver, &device).await;
    let held = device.secrets.hold_sets().await;

    let mut sign_in = Box::pin(password.sign_in("alice", PASSWORD));
    // The session is only written once the server has answered.
    tokio::select! {
        _ = &mut sign_in => panic!("signed in while the secret store was held"),
        () = device.secrets.set_arrived() => {}
    }
    drop(sign_in);
    drop(held);

    eventually(async || is_alice(&core)).await;
    assert!(device.stored_session().await.is_some());
}

#[tokio::test]
async fn background_closes_the_signed_in_store() {
    let homeserver = MockHomeserver::new().await;
    let device = TestDevice::new();
    let core = launch_signed_in(&homeserver, &device).await;
    assert!(device.has_open_store());

    core.session().set_app_state(AppState::Background).await;
    eventually(async || !device.has_open_store()).await;
}

#[tokio::test]
async fn foreground_after_background_opens_the_store_again() {
    let homeserver = MockHomeserver::new().await;
    let device = TestDevice::new();
    homeserver.answers_display_name().await;
    let core = launch_signed_in(&homeserver, &device).await;

    core.session().set_app_state(AppState::Background).await;
    core.session().set_app_state(AppState::Foreground).await;
    assert!(device.has_open_store());
    assert_eq!(account(&core).unwrap().display_name().await, Ok(Some("Alice".into())));
}

#[tokio::test]
async fn a_sign_in_that_finishes_in_the_background_closes_its_store() {
    let homeserver = MockHomeserver::new().await;
    let device = TestDevice::new();
    let login = held_login(&homeserver).await;
    let (core, password) = launch_and_discover_password(&homeserver, &device).await;

    let (signed_in, ()) = tokio::join!(password.sign_in("alice", PASSWORD), async {
        login.arrived().await;
        core.session().set_app_state(AppState::Background).await;
        login.release();
    });
    signed_in.unwrap();
    assert!(is_alice(&core));
    eventually(async || !device.has_open_store()).await;
}

// ---- Keeping the session across launches ----

#[tokio::test]
async fn nothing_stored_starts_signed_out() {
    let device = TestDevice::new();
    let core = device.launch().await;
    assert!(is_signed_out(&core));
}

#[tokio::test]
async fn stored_session_restores_offline_with_the_keys_made_at_sign_in() {
    let homeserver = MockHomeserver::new().await;
    let device = TestDevice::new();
    let first_core = launch_signed_in(&homeserver, &device).await;
    let key = account(&first_core).unwrap().device_key().to_owned();
    quit(first_core).await;

    // Point the stored session at a port nothing listens on.
    let mut stored = device.stored_session().await.unwrap();
    stored.homeserver = Url::parse("http://127.0.0.1:1").unwrap();
    let secret = String::try_from(&stored).unwrap();
    device.secrets.set(SESSION_KEY, &secret).await.unwrap();

    let core = device.launch().await;
    assert!(is_alice(&core));
    assert_eq!(account(&core).unwrap().device_key(), key);
}

#[tokio::test]
async fn an_account_that_was_signed_out_says_so() {
    let homeserver = MockHomeserver::new().await;
    let device = TestDevice::new();
    let core = launch_signed_in(&homeserver, &device).await;
    homeserver.answers_logout(empty_ok(), 1).await;
    let alice = account(&core).unwrap();
    alice.sign_out().await;

    assert_eq!(alice.display_name().await, Err(ProfileError::SignedOut));
}

#[tokio::test]
async fn an_account_that_was_signed_out_cant_sign_a_later_one_out() {
    let homeserver = MockHomeserver::new().await;
    let device = TestDevice::new();
    // Each login makes a device of its own, as a real server's does.
    for device_id in ["DEVICE1", "DEVICE2"] {
        Mock::given(method("POST"))
            .and(path("/_matrix/client/v3/login"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "access_token": ACCESS,
                "refresh_token": REFRESH,
                "device_id": device_id,
                "user_id": "@alice:example.org",
            })))
            .up_to_n_times(1)
            .mount(&homeserver.mock)
            .await;
    }
    homeserver.answers_logout(empty_ok(), 1).await;
    let (core, password) = launch_and_discover_password(&homeserver, &device).await;
    let mut states = core.session().state();
    assert!(matches!(states.next().await, Some(SessionState::SignedOut(_))));
    password.sign_in("alice", PASSWORD).await.unwrap();
    let Some(SessionState::SignedIn(first)) = states.next().await else {
        return assert!(is_signed_in(&core));
    };
    first.sign_out().await;
    password.sign_in("alice", PASSWORD).await.unwrap();

    first.sign_out().await;
    assert_eq!(first.display_name().await, Err(ProfileError::SignedOut));
    assert!(account(&core).is_some_and(|second| second.device().as_str() == "DEVICE2"));
}

#[tokio::test]
async fn failed_secret_write_fails_sign_in_logs_out_and_wipes() {
    for failing_key in [SESSION_KEY, PASSPHRASE_KEY] {
        let homeserver = MockHomeserver::new().await;
        let device = TestDevice::new();
        homeserver.accepts_password().await;
        homeserver.answers_logout(empty_ok(), 1).await;
        let (core, password) = launch_and_discover_password(&homeserver, &device).await;
        device.secrets.fail_next_set_of(failing_key);

        let failed = password.sign_in("alice", PASSWORD).await.unwrap_err();
        assert_eq!(
            failed,
            PasswordError::CouldntFinish(FinishError::Secrets(SecretStoreError::Unavailable)),
            "{failing_key}"
        );
        assert!(is_signed_out(&core));
        assert!(device.is_wiped().await, "{failing_key}");
    }
}

#[tokio::test]
async fn a_login_the_client_wont_take_logs_its_token_out() {
    let homeserver = MockHomeserver::new().await;
    let device = TestDevice::new();
    let login = held_login(&homeserver).await;
    Mock::given(method("POST"))
        .and(path("/_matrix/client/v3/logout"))
        .and(header("authorization", format!("Bearer {ACCESS}").as_str()))
        .respond_with(empty_ok())
        .expect(1)
        .mount(&homeserver.mock)
        .await;
    let (core, password) = launch_and_discover_password(&homeserver, &device).await;

    let (signed_in, ()) = tokio::join!(password.sign_in("alice", PASSWORD), async {
        login.arrived().await;
        // The store breaks while the server is still answering.
        for entry in read_dir(device.store_dir()).unwrap() {
            write(entry.unwrap().path(), "not a database").unwrap();
        }
        login.release();
    });
    let error = signed_in.unwrap_err();
    assert!(
        matches!(error, PasswordError::CouldntFinish(FinishError::Sdk { message: _ })),
        "{error:?}"
    );
    assert!(is_signed_out(&core));
    assert!(device.is_wiped().await);
}

#[tokio::test]
async fn secret_store_error_at_start_signs_out_without_wiping() {
    let homeserver = MockHomeserver::new().await;
    let device = TestDevice::new();
    quit(launch_signed_in(&homeserver, &device).await).await;
    device.secrets.fail_next_get();

    let core = device.launch().await;
    assert!(is_signed_out(&core));
    assert!(device.store_dir().exists());
    assert!(device.secret(SESSION_KEY).await.is_some());
    assert!(device.secret(PASSPHRASE_KEY).await.is_some());
}

#[tokio::test]
async fn corrupt_session_wipes() {
    let homeserver = MockHomeserver::new().await;
    let device = TestDevice::new();
    quit(launch_signed_in(&homeserver, &device).await).await;
    device.secrets.set(SESSION_KEY, "{").await.unwrap();

    let core = device.launch().await;
    assert!(is_signed_out(&core));
    assert!(device.is_wiped().await);
}

#[tokio::test]
async fn store_that_wont_restore_wipes() {
    let homeserver = MockHomeserver::new().await;
    let device = TestDevice::new();
    quit(launch_signed_in(&homeserver, &device).await).await;
    device.secrets.set(PASSPHRASE_KEY, "not-the-passphrase").await.unwrap();

    let core = device.launch().await;
    assert!(is_signed_out(&core));
    assert!(device.is_wiped().await);
}

#[tokio::test]
async fn secrets_left_without_their_store_are_wiped_at_start() {
    let homeserver = MockHomeserver::new().await;
    let device = TestDevice::new();
    quit(launch_signed_in(&homeserver, &device).await).await;
    remove_dir_all(device.store_dir()).unwrap();

    let core = device.launch().await;
    assert!(is_signed_out(&core));
    assert!(device.is_wiped().await);
}

fn refreshed_tokens() -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_json(json!({
        "access_token": "syt_refreshed_secret",
        "refresh_token": "syr_refreshed_secret",
    }))
}

#[tokio::test]
async fn refreshed_tokens_reach_the_secret_store() {
    let homeserver = MockHomeserver::new().await;
    let device = TestDevice::new();
    let core = launch_signed_in(&homeserver, &device).await;
    homeserver.expires_first_token(refreshed_tokens()).await;

    assert_eq!(account(&core).unwrap().display_name().await, Ok(Some("Alice".into())));

    eventually(async || {
        device.stored_session().await.is_some_and(|stored| {
            stored.auth
                == StoredAuth::Matrix {
                    access_token: "syt_refreshed_secret".into(),
                    refresh_token: Some("syr_refreshed_secret".into()),
                }
        })
    })
    .await;
    assert!(is_alice(&core));
}

/// The stored session holds the tokens [`refreshed_tokens`] hands out.
async fn has_stored_refreshed_tokens(device: &TestDevice) -> bool {
    device.stored_session().await.is_some_and(|stored| {
        stored.auth
            == StoredAuth::Matrix {
                access_token: "syt_refreshed_secret".into(),
                refresh_token: Some("syr_refreshed_secret".into()),
            }
    })
}

#[tokio::test]
async fn refreshed_tokens_the_secret_store_refused_are_written_again() {
    let homeserver = MockHomeserver::new().await;
    let device = TestDevice::new();
    let core = launch_signed_in(&homeserver, &device).await;
    homeserver.expires_first_token(refreshed_tokens()).await;
    device.secrets.fail_next_set_of(SESSION_KEY);

    account(&core).unwrap().display_name().await.unwrap();

    eventually(async || has_stored_refreshed_tokens(&device).await).await;
    assert!(is_alice(&core));
}

#[tokio::test]
async fn going_to_the_background_writes_tokens_the_secret_store_refused() {
    let homeserver = MockHomeserver::new().await;
    let device = TestDevice::new();
    let core = launch_signed_in(&homeserver, &device).await;
    homeserver.expires_first_token(refreshed_tokens()).await;
    device.secrets.fail_next_set_of(SESSION_KEY);
    account(&core).unwrap().display_name().await.unwrap();
    device.secrets.set_failed().await;
    assert!(!has_stored_refreshed_tokens(&device).await);

    core.session().set_app_state(AppState::Background).await;
    assert!(has_stored_refreshed_tokens(&device).await);
}

#[tokio::test]
async fn a_refresh_the_server_couldnt_answer_keeps_the_session() {
    let homeserver = MockHomeserver::new().await;
    let device = TestDevice::new();
    let core = launch_signed_in(&homeserver, &device).await;
    // matrix-sdk's own refresh, then the one that asks why it failed: both
    // reach a gateway error. The third, after the test asks again, works.
    Mock::given(method("POST"))
        .and(path("/_matrix/client/v3/refresh"))
        .respond_with(ResponseTemplate::new(502).set_body_string("Bad Gateway"))
        .up_to_n_times(2)
        .mount(&homeserver.mock)
        .await;
    Mock::given(method("POST"))
        .and(path("/_matrix/client/v3/refresh"))
        .respond_with(refreshed_tokens())
        .mount(&homeserver.mock)
        .await;
    homeserver.answers_display_name_after_an_expired_token().await;

    account(&core).unwrap().display_name().await.unwrap_err();
    eventually(async || homeserver.refreshes_asked().await >= 2).await;
    // Asked again, the token is refreshed; the watcher writes it only if it
    // kept the session through the gateway errors.
    account(&core).unwrap().display_name().await.unwrap();
    eventually(async || has_stored_refreshed_tokens(&device).await).await;
    assert!(is_alice(&core));
    assert!(device.store_dir().exists());
}

#[tokio::test]
async fn unrefreshable_token_signs_out_and_wipes() {
    let homeserver = MockHomeserver::new().await;
    let device = TestDevice::new();
    let core = launch_signed_in(&homeserver, &device).await;
    homeserver
        .expires_first_token(matrix_error(401, "M_UNKNOWN_TOKEN", "Refresh token revoked"))
        .await;

    account(&core).unwrap().display_name().await.unwrap_err();

    eventually(async || is_signed_out(&core)).await;
    eventually(async || device.is_wiped().await).await;
}

#[tokio::test]
async fn sign_out_wipes_even_when_server_logout_fails() {
    let homeserver = MockHomeserver::new().await;
    let device = TestDevice::new();
    let core = launch_signed_in(&homeserver, &device).await;
    homeserver.answers_logout(ResponseTemplate::new(500), 1).await;

    account(&core).unwrap().sign_out().await;
    assert!(is_signed_out(&core));
    assert!(device.is_wiped().await);
}

#[tokio::test]
async fn second_sign_out_in_flight_does_nothing() {
    let homeserver = MockHomeserver::new().await;
    let device = TestDevice::new();
    let core = launch_signed_in(&homeserver, &device).await;
    let (logout, responder) = HeldResponse::new(empty_ok());
    Mock::given(method("POST"))
        .and(path("/_matrix/client/v3/logout"))
        .respond_with(responder)
        .expect(1)
        .mount(&homeserver.mock)
        .await;

    let alice = account(&core).unwrap();
    tokio::join!(alice.sign_out(), async {
        logout.arrived().await;
        alice.sign_out().await;
        logout.release();
    });
    assert!(is_signed_out(&core));
    assert!(device.is_wiped().await);
}

#[tokio::test]
async fn signing_in_again_after_signing_out_works() {
    let homeserver = MockHomeserver::new().await;
    let device = TestDevice::new();
    let core = launch_signed_in(&homeserver, &device).await;
    homeserver.answers_logout(empty_ok(), 1).await;
    account(&core).unwrap().sign_out().await;

    let server = signed_out(&core)
        .unwrap()
        .discover(&homeserver.address())
        .await
        .unwrap();
    server
        .password_sign_in()
        .unwrap()
        .sign_in("alice", PASSWORD)
        .await
        .unwrap();
    assert!(is_alice(&core));
}

#[tokio::test]
async fn sign_in_futures_are_send() {
    fn assert_send<T>(_: &T)
    where
        T: Send,
    {
    }
    let homeserver = MockHomeserver::new().await;
    let device = TestDevice::new();
    let (core, password) = launch_and_discover_password(&homeserver, &device).await;
    let other_homeserver = MockHomeserver::new().await;
    let browser = launch_and_discover_sso(&other_homeserver, &TestDevice::new()).await.1;
    let signed_out_handle = signed_out(&core).unwrap();
    assert_send(&signed_out_handle.discover("loaf.moe"));
    assert_send(&password.sign_in("alice", PASSWORD));
    assert_send(&browser.sign_in());
    let third_homeserver = MockHomeserver::new().await;
    let signed_in = launch_signed_in(&third_homeserver, &TestDevice::new()).await;
    let alice = account(&signed_in).unwrap();
    assert_send(&alice.sign_out());
    assert_send(&alice.display_name());
}

#[tokio::test]
async fn a_signed_in_core_can_be_dropped_on_a_plain_thread() {
    let homeserver = MockHomeserver::new().await;
    let device = TestDevice::new();
    let signed_in = launch_signed_in(&homeserver, &device).await;
    thread::spawn(move || drop(signed_in)).join().unwrap();

    // A restored client holds open store connections, whose pool needs a
    // tokio reactor to close.
    let restored = device.launch().await;
    assert!(is_alice(&restored));
    thread::spawn(move || drop(restored)).join().unwrap();
}

#[tokio::test]
async fn a_store_that_lost_its_keys_is_wiped_at_start() {
    let homeserver = MockHomeserver::new().await;
    let device = TestDevice::new();
    quit(launch_signed_in(&homeserver, &device).await).await;
    // What a half-finished delete leaves: the store without its key database.
    for entry in read_dir(device.store_dir()).unwrap() {
        let file = entry.unwrap();
        if file.file_name().to_string_lossy().contains("crypto") {
            remove_file(file.path()).unwrap();
        }
    }

    let core = device.launch().await;
    assert!(is_signed_out(&core));
    assert!(device.is_wiped().await);
}

// ---- Logs ----

#[tokio::test]
async fn logs_of_every_sign_in_refresh_and_sign_out_carry_no_secrets() {
    let logs_dir = TempDir::new().unwrap();
    let log_path = logs_dir.path().join("trace.log");
    let subscriber = tracing_subscriber::fmt()
        .with_max_level(Level::TRACE)
        .with_writer(Mutex::new(File::create(&log_path).unwrap()))
        .finish();
    // Global, so the core's runtime threads log here too; nextest runs
    // each test in a process of its own.
    set_global_default(subscriber).unwrap();

    let homeserver = MockHomeserver::new().await;
    let device = TestDevice::new();
    let core = launch_signed_in(&homeserver, &device).await;
    let passphrase = device.secret(PASSPHRASE_KEY).await.unwrap();
    homeserver.expires_first_token(refreshed_tokens()).await;
    account(&core).unwrap().display_name().await.unwrap();
    eventually(async || {
        device.stored_session().await.is_some_and(|stored| {
            matches!(&stored.auth, StoredAuth::Matrix { access_token, refresh_token: _ } if access_token == "syt_refreshed_secret")
        })
    })
    .await;
    homeserver.answers_logout(empty_ok(), 1).await;
    account(&core).unwrap().sign_out().await;

    // The same through SSO, whose login token is a secret too.
    let sso_homeserver = MockHomeserver::new().await;
    let sso_device = TestDevice::new();
    Mock::given(method("POST"))
        .and(path("/_matrix/client/v3/login"))
        .respond_with(login_ok())
        .mount(&sso_homeserver.mock)
        .await;
    let (sso_core, sso) = launch_and_discover_sso(&sso_homeserver, &sso_device).await;
    sso_device
        .browser
        .then(|page| Ok(callback_from(page, &[("loginToken", "login_token_secret")])));
    sso.sign_in().await.unwrap();
    assert!(is_alice(&sso_core));

    // And through OAuth: the authorization code and the tokens it buys.
    let oauth_homeserver = MockHomeserver::new().await;
    let oauth_device = TestDevice::new();
    Mock::given(method("POST"))
        .and(path("/oauth2/registration"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "client_id": "loaf-client" })))
        .mount(&oauth_homeserver.mock)
        .await;
    oauth_homeserver
        .mock
        .oauth()
        .mock_token()
        .ok_with_tokens("oat_access_secret", "ort_refresh_secret")
        .mount()
        .await;
    oauth_homeserver
        .mock
        .mock_who_am_i()
        .expect_access_token("oat_access_secret")
        .ok()
        .mount()
        .await;
    let (oauth_core, oauth) = launch_and_discover_oauth(&oauth_homeserver, &oauth_device).await;
    oauth_device
        .browser
        .then(|page| Ok(callback_from(page, &[("code", "authorization_code_secret")])));
    oauth.sign_in().await.unwrap();
    assert!(is_signed_in(&oauth_core));
    let oauth_passphrase = oauth_device.secret(PASSPHRASE_KEY).await.unwrap();

    let logs = read_to_string(&log_path).unwrap();
    // The capture works: the SDK's per-request line is there.
    assert!(logs.contains("Sending request"));
    for secret in [
        ACCESS,
        REFRESH,
        PASSWORD,
        "syt_refreshed_secret",
        "syr_refreshed_secret",
        &passphrase,
        "login_token_secret",
        "authorization_code_secret",
        "oat_access_secret",
        "ort_refresh_secret",
        &oauth_passphrase,
    ] {
        assert!(!logs.contains(secret), "logs contain {secret:?}");
    }
}
