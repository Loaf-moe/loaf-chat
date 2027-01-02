//! What every integration test starts from: a homeserver on a local port,
//! a device with in-memory platform ports, and the waits and checks they share.

use alloc::sync::Arc;
use core::panic::Location;
use core::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use core::time::Duration;
use std::fs::read_dir;
#[cfg(target_os = "linux")]
use std::fs::read_link;
use std::path::{Path, PathBuf};
#[cfg(target_os = "macos")]
use std::process::{self, Command};
use std::sync::Mutex;

use loaf_core::core::{AppState, Core, CoreConfig, Platform};
use loaf_core::fakes::{FakeMediaEngine, FakeSecretStore, FakeSettingsStore, ScriptedAuthBrowser};
use loaf_core::ports::secret_store::SecretStore as _;
use loaf_core::session::{Account, BrowserSignIn, PasswordSignIn, RestoreError, SessionState, SignedOut};
use loaf_core::test_support::{
    HeldResponse, SLIDING_SYNC_PATH, SyncedRoom, hierarchy_answer, room_list_answer, room_list_sync,
};
use matrix_sdk::test_utils::mocks::MatrixMockServer;
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::time::{sleep, timeout};
use url::Url;
use wiremock::matchers::{body_partial_json, header, method, path, path_regex};
use wiremock::{Match, Mock, MockBuilder, Request, Respond, ResponseTemplate};

pub const ACCESS: &str = "syt_access_secret";
pub const REFRESH: &str = "syr_refresh_secret";
pub const PASSWORD: &str = "hunter2-password-secret";
pub const REDIRECT: &str = "http://127.0.0.1:4567/callback";
/// The secret-store entry a session is saved under. Saved sessions must stay
/// readable across versions, so tests read the entry by its literal name.
pub const SESSION_KEY: &str = "session";
/// The secret-store entry holding the passphrase that encrypts the Matrix store.
pub const PASSPHRASE_KEY: &str = "store-passphrase";
/// A rate limit that doesn't fall on a whole second.
pub const RETRY_AFTER_MS: u32 = 1500;
/// Where a client asks which Matrix versions and features a server has.
pub const VERSIONS_PATH: &str = "/_matrix/client/versions";
/// Where a client reads its account's display name.
pub const DISPLAY_NAME_PATH: &str = "^/_matrix/client/v3/profile/[^/]+/displayname$";

/// A homeserver on a local port that answers only what a test mounts on it.
/// Discovery needs `/versions`, so that is always mounted.
pub struct MockHomeserver {
    /// The wiremock server, for mounting answers a test writes itself.
    pub mock: MatrixMockServer,
}

impl MockHomeserver {
    pub async fn new() -> Self {
        let mock = MatrixMockServer::new().await;
        mock.mock_versions().ok().mount().await;
        Self { mock }
    }

    /// What the person types to reach this server.
    pub fn address(&self) -> String {
        self.mock.uri()
    }

    /// The host `discover` keeps from [`Self::address`].
    pub fn host(&self) -> String {
        self.mock.uri().trim_start_matches("http://").to_owned()
    }

    /// Answers `GET /login` with these `flows`.
    pub async fn mount_login_flows(&self, flows: Value) {
        Mock::given(method("GET"))
            .and(path("/_matrix/client/v3/login"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "flows": flows })))
            .mount(&self.mock)
            .await;
    }

    /// Answers the OAuth metadata with `M_UNRECOGNIZED`.
    pub async fn mount_no_oauth(&self) {
        self.mock
            .oauth()
            .mock_server_metadata()
            .error_unrecognized()
            .mount()
            .await;
    }

    /// Publishes OAuth metadata with dynamic registration.
    pub async fn mount_oauth(&self) {
        self.mock.oauth().mock_server_metadata().ok().mount().await;
    }

    /// Accepts `alice` with [`PASSWORD`], handing out [`ACCESS`] and [`REFRESH`].
    pub async fn mount_password_login(&self) {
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
    pub async fn mount_oauth_code_exchange(&self) {
        self.mock.oauth().mock_token().ok().mount().await;
        self.mock.mock_who_am_i().ok().mount().await;
    }

    /// Answers `/logout` with `response`, expecting it `times` times.
    pub async fn mount_logout(&self, response: impl Respond + 'static, times: u64) {
        Mock::given(method("POST"))
            .and(path("/_matrix/client/v3/logout"))
            .respond_with(response)
            .expect(times)
            .mount(&self.mock)
            .await;
    }

    /// Answers alice's display name with "Alice".
    pub async fn mount_display_name(&self) {
        Mock::given(method("GET"))
            .and(path_regex(DISPLAY_NAME_PATH))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "displayname": "Alice" })))
            .mount(&self.mock)
            .await;
    }

    /// Answers alice's display name with `name` until the test changes it.
    pub async fn mount_display_name_answer(&self, name: &str) -> DisplayNameAnswer {
        let answer = DisplayNameAnswer::new(name);
        Mock::given(method("GET"))
            .and(path_regex(DISPLAY_NAME_PATH))
            .respond_with(answer.clone())
            .mount(&self.mock)
            .await;
        answer
    }

    /// Holds alice's display name, "Alice", until the test releases it.
    pub async fn hold_display_name(&self) -> HeldResponse {
        let (held, responder) =
            HeldResponse::new(ResponseTemplate::new(200).set_body_json(json!({ "displayname": "Alice" })));
        Mock::given(method("GET"))
            .and(path_regex(DISPLAY_NAME_PATH))
            .respond_with(responder)
            .mount(&self.mock)
            .await;
        held
    }

    /// Answers alice's display name with an unknown token for [`ACCESS`],
    /// so the client refreshes with `refresh`, and with "Alice" for any
    /// other token.
    pub async fn mount_expired_first_token(&self, refresh: ResponseTemplate) {
        self.mount_display_name_after_expired_token().await;
        Mock::given(method("POST"))
            .and(path("/_matrix/client/v3/refresh"))
            .respond_with(refresh)
            .mount(&self.mock)
            .await;
    }

    /// Rejects alice's display name with the first access token as expired,
    /// and answers it for any other.
    pub async fn mount_display_name_after_expired_token(&self) {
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
    pub async fn refresh_count(&self) -> usize {
        let requests = self.mock.server().received_requests().await.unwrap();
        requests
            .iter()
            .filter(|request| request.url.path() == "/_matrix/client/v3/refresh")
            .count()
    }
}

/// The device the app runs on: its data dir, keychain and system browser.
/// Launching it twice is quitting the app and opening it again.
pub struct TestDevice {
    pub data_dir: TempDir,
    pub secrets: Arc<FakeSecretStore>,
    pub settings: Arc<FakeSettingsStore>,
    pub browser: Arc<ScriptedAuthBrowser>,
    /// Carries no media; records what the core asks of it.
    pub media: Arc<FakeMediaEngine>,
}

impl TestDevice {
    pub fn new() -> Self {
        Self {
            data_dir: TempDir::new().unwrap(),
            secrets: Arc::new(FakeSecretStore::new()),
            settings: Arc::new(FakeSettingsStore::new()),
            browser: ScriptedAuthBrowser::new(Url::parse(REDIRECT).unwrap()),
            media: FakeMediaEngine::new(),
        }
    }

    /// Starts Core on this device; any stored session is restored.
    pub async fn launch(&self) -> Arc<Core> {
        Core::start(CoreConfig {
            data_dir: self.data_dir.path().to_owned(),
            device_name: "Loaf test".into(),
            platform: Platform {
                secrets: Arc::<FakeSecretStore>::clone(&self.secrets),
                auth_browser: Arc::<ScriptedAuthBrowser>::clone(&self.browser),
                media: Arc::<FakeMediaEngine>::clone(&self.media),
                settings: Arc::<FakeSettingsStore>::clone(&self.settings),
            },
        })
        .await
        .unwrap()
    }

    /// The Matrix store's directory: the one store directory on the
    /// device, or `matrix` in the data directory, which doesn't exist, when
    /// there is none. Panics when there are several.
    pub fn store_dir(&self) -> PathBuf {
        let mut dirs = self.store_dirs();
        assert!(dirs.len() <= 1, "several store directories: {dirs:?}");
        self.data_dir.path().join(dirs.pop().unwrap_or_else(|| "matrix".into()))
    }

    /// The names of the store directories in the data directory: `matrix`
    /// and every `matrix-…`.
    pub fn store_dirs(&self) -> Vec<String> {
        let mut names: Vec<String> = read_dir(self.data_dir.path())
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|name| name == "matrix" || name.starts_with("matrix-"))
            .collect();
        names.sort();
        names
    }

    /// Holds the store's crypto database locked, as another copy of the
    /// app writing to it would, until the returned connection is dropped.
    /// Exclusive locking mode keeps readers out too, which WAL otherwise
    /// lets through a write.
    pub fn lock_store(&self) -> rusqlite::Connection {
        let connection = rusqlite::Connection::open(self.store_dir().join("matrix-sdk-crypto.sqlite3")).unwrap();
        connection
            .execute_batch("PRAGMA locking_mode = EXCLUSIVE; BEGIN EXCLUSIVE; COMMIT;")
            .unwrap();
        connection
    }

    /// What the keychain holds under `key`.
    pub async fn secret(&self, key: &str) -> Option<String> {
        self.secrets.get(key).await.unwrap()
    }

    /// The saved session in the keychain, as the JSON it is saved as.
    pub async fn stored_session(&self) -> Option<Value> {
        self.secret(SESSION_KEY)
            .await
            .map(|secret| serde_json::from_str(&secret).unwrap())
    }

    /// Some connection to the Matrix store is open: this process holds a
    /// file in the store's directory open. The files alone don't tell: SQLite
    /// can leave a `-shm` file behind after its last connection has closed.
    /// A store that was just closed can still be open for a moment:
    /// matrix-sdk hands each connection to another thread to close.
    /// Open files are named by their real path, so the store's directory
    /// is compared through the temp folder's real path (on macOS `/var` is a
    /// link to `/private/var`).
    pub fn has_open_store(&self) -> bool {
        let store_dir = self
            .data_dir
            .path()
            .canonicalize()
            .unwrap()
            .join(self.store_dir().file_name().unwrap());
        holds_a_file_open_in(&store_dir)
    }

    /// Waits until the store that was just closed holds no file open.
    /// Windows refuses to move or delete a folder while one is.
    pub async fn wait_for_closed_store(&self) {
        wait_until(async || !self.has_open_store()).await;
    }

    /// The store and the session are still on the device.
    pub async fn keeps_session_data(&self) -> bool {
        self.store_dir().exists() && self.secret(SESSION_KEY).await.is_some()
    }

    /// Nothing of a session is left on this device.
    pub async fn is_wiped(&self) -> bool {
        self.store_dirs().is_empty()
            && self.secret(SESSION_KEY).await.is_none()
            && self.secret(PASSPHRASE_KEY).await.is_none()
    }
}

/// `homeserver` offers only a password; `device` launches and discovers it.
pub async fn launch_and_discover_password(
    homeserver: &MockHomeserver,
    device: &TestDevice,
) -> (Arc<Core>, PasswordSignIn) {
    homeserver
        .mount_login_flows(json!([{ "type": "m.login.password" }]))
        .await;
    homeserver.mount_no_oauth().await;
    let core = device.launch().await;
    let server = signed_out_state(&core)
        .unwrap()
        .discover(&homeserver.address())
        .await
        .unwrap();
    (core, server.password_sign_in().unwrap())
}

/// `homeserver` offers SSO through GitHub; `device` launches and discovers it.
pub async fn launch_and_discover_sso(homeserver: &MockHomeserver, device: &TestDevice) -> (Arc<Core>, BrowserSignIn) {
    homeserver
        .mount_login_flows(json!([{ "type": "m.login.sso", "identity_providers": [{ "id": "gh", "name": "GitHub" }] }]))
        .await;
    homeserver.mount_no_oauth().await;
    let core = device.launch().await;
    let server = signed_out_state(&core)
        .unwrap()
        .discover(&homeserver.address())
        .await
        .unwrap();
    (core, server.browser_sign_ins().remove(0))
}

/// `homeserver` offers OAuth; `device` launches and discovers it.
pub async fn launch_and_discover_oauth(homeserver: &MockHomeserver, device: &TestDevice) -> (Arc<Core>, BrowserSignIn) {
    homeserver.mount_login_flows(json!([{ "type": "m.login.sso" }])).await;
    homeserver.mount_oauth().await;
    let core = device.launch().await;
    let server = signed_out_state(&core)
        .unwrap()
        .discover(&homeserver.address())
        .await
        .unwrap();
    (core, server.browser_sign_ins().remove(0))
}

/// `device` launched and signed in as alice by password on `homeserver`.
pub async fn launch_signed_in(homeserver: &MockHomeserver, device: &TestDevice) -> Arc<Core> {
    homeserver.mount_password_login().await;
    // Launching and signing in are large futures; boxed, they stay out of
    // every test's own.
    let (core, password) = Box::pin(launch_and_discover_password(homeserver, device)).await;
    Box::pin(password.sign_in("alice", PASSWORD)).await.unwrap();
    core
}

/// Ends `core` as quitting the app does: in the background, then dropped.
pub async fn quit(core: Arc<Core>) {
    core.session().set_app_state(AppState::Background).await;
    drop(core);
}

pub fn login_ok() -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_json(json!({
        "access_token": ACCESS,
        "refresh_token": REFRESH,
        "device_id": "DEVICE1",
        "user_id": "@alice:example.org",
    }))
}

pub fn matrix_error(status: u16, errcode: &str, message: &str) -> ResponseTemplate {
    ResponseTemplate::new(status).set_body_json(json!({ "errcode": errcode, "error": message }))
}

/// The current state of `core`'s session.
pub fn state(core: &Core) -> SessionState {
    core.session().state().get()
}

/// Where signing in starts; `None` when `core` is signed in.
pub fn signed_out_state(core: &Core) -> Option<SignedOut> {
    match state(core) {
        SessionState::SignedOut(handle) => Some(handle),
        SessionState::SignedIn(_) => None,
    }
}

/// The signed-in account; `None` when `core` is signed out.
pub fn account(core: &Core) -> Option<Account> {
    match state(core) {
        SessionState::SignedOut(_) => None,
        SessionState::SignedIn(signed_in) => Some(signed_in),
    }
}

/// `core` is signed in as alice on the device [`login_ok`] names.
pub fn is_alice(core: &Core) -> bool {
    account(core)
        .is_some_and(|alice| alice.user().as_str() == "@alice:example.org" && alice.device().as_str() == "DEVICE1")
}

pub fn is_signed_in(core: &Core) -> bool {
    account(core).is_some()
}

pub fn is_signed_out(core: &Core) -> bool {
    signed_out_state(core).is_some()
}

/// Why the stored session didn't restore at start; `None` when `core` is
/// signed in, or signed out with no such reason.
pub fn restore_error(core: &Core) -> Option<RestoreError> {
    signed_out_state(core)?.restore_error()
}

/// Whether this process holds a file in `dir` open.
#[cfg(not(target_os = "windows"))]
fn holds_a_file_open_in(dir: &Path) -> bool {
    open_files().iter().any(|open_file| open_file.starts_with(dir))
}

/// Whether a file in `dir` is held open. Windows opens a file that nobody
/// else may read or write only when nobody holds it, and fails with a
/// sharing violation when somebody does. The open leaves the file free to
/// delete, so it never stands in the way of a store's removal.
#[cfg(target_os = "windows")]
fn holds_a_file_open_in(dir: &Path) -> bool {
    use std::fs::OpenOptions;
    use std::os::windows::fs::OpenOptionsExt as _;

    /// `FILE_SHARE_DELETE`.
    const SHARE_DELETE: u32 = 0x4;
    /// `ERROR_SHARING_VIOLATION`.
    const SHARING_VIOLATION: i32 = 32;

    read_dir(dir).is_ok_and(|files| {
        files.flatten().any(|file| {
            OpenOptions::new()
                .read(true)
                .share_mode(SHARE_DELETE)
                .open(file.path())
                .is_err_and(|error| error.raw_os_error() == Some(SHARING_VIOLATION))
        })
    })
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

/// Waits until `condition` holds, failing the test after five seconds and
/// naming the line that waited.
#[track_caller]
pub fn wait_until(mut condition: impl AsyncFnMut() -> bool) -> impl Future<Output = ()> {
    let waiting = Location::caller();
    async move {
        let held = timeout(Duration::from_secs(5), async {
            while !condition().await {
                sleep(Duration::from_millis(10)).await;
            }
        })
        .await;
        assert!(
            held.is_ok(),
            "what {waiting} waited for didn't happen within five seconds"
        );
    }
}

/// Waits as [`wait_until`] does, and on failure also says what `seen`
/// reports: the state the test was watching.
#[track_caller]
pub fn wait_until_or_say(
    mut condition: impl AsyncFnMut() -> bool,
    seen: impl AsyncFnOnce() -> String,
) -> impl Future<Output = ()> {
    let waiting = Location::caller();
    async move {
        let held = timeout(Duration::from_secs(5), async {
            while !condition().await {
                sleep(Duration::from_millis(10)).await;
            }
        })
        .await;
        if held.is_err() {
            let seen = seen().await;
            panic!("what {waiting} waited for didn't happen within five seconds; seen: {seen}");
        }
    }
}

/// The callback a provider sends back to `page`'s redirect with `query` and its `state`.
pub fn callback_from(page: &Url, query: &[(&str, &str)]) -> Url {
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

/// The tokens a refresh hands out.
pub fn refreshed_tokens() -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_json(json!({
        "access_token": "syt_refreshed_secret",
        "refresh_token": "syr_refreshed_secret",
    }))
}

/// Holds `/login`'s answer until the test releases it.
pub async fn hold_login(homeserver: &MockHomeserver) -> HeldResponse {
    let (held, responder) = HeldResponse::new(login_ok());
    Mock::given(method("POST"))
        .and(path("/_matrix/client/v3/login"))
        .respond_with(responder)
        .mount(&homeserver.mock)
        .await;
    held
}

pub fn empty_ok() -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_json(json!({}))
}

/// Holds the next answer to the room list's sync, holding `rooms` of
/// `total`, until the test releases it. Answers once, before any answer
/// mounted earlier or later without a hold.
pub async fn hold_room_list(homeserver: &MockHomeserver, rooms: &[SyncedRoom], total: u32) -> HeldResponse {
    let (held, responder) = HeldResponse::new(room_list_answer(rooms, total));
    room_list_sync()
        .respond_with(responder)
        .up_to_n_times(1)
        .with_priority(1)
        .mount(&homeserver.mock)
        .await;
    held
}

/// How many sliding sync requests the server has had, for any connection.
pub async fn sliding_sync_requests(homeserver: &MockHomeserver) -> usize {
    let requests = homeserver.mock.server().received_requests().await.unwrap();
    requests
        .iter()
        .filter(|request| request.url.path() == SLIDING_SYNC_PATH)
        .count()
}

/// What the server answers alice's display name with, which a test
/// changes while the client runs, and how many times it was asked.
#[derive(Clone)]
pub struct DisplayNameAnswer {
    /// The answer to the next ask.
    answer: Arc<Mutex<ResponseTemplate>>,
    /// Asks answered so far.
    asked: Arc<AtomicUsize>,
}

impl DisplayNameAnswer {
    fn new(name: &str) -> Self {
        Self {
            answer: Arc::new(Mutex::new(display_name_ok(name))),
            asked: Arc::default(),
        }
    }

    /// Answers every later ask with `name`.
    pub fn set(&self, name: &str) {
        *self.answer.lock().unwrap() = display_name_ok(name);
    }

    /// Answers every later ask with a 404 that has no Matrix body, as a
    /// proxy in front of a stopped homeserver does; matrix-sdk doesn't
    /// retry it.
    pub fn refuse(&self) {
        *self.answer.lock().unwrap() = ResponseTemplate::new(404);
    }

    /// How many asks the server has answered.
    pub fn asked(&self) -> usize {
        self.asked.load(Ordering::SeqCst)
    }
}

impl Respond for DisplayNameAnswer {
    fn respond(&self, _request: &Request) -> ResponseTemplate {
        let answer = self.answer.lock().unwrap().clone();
        self.asked.fetch_add(1, Ordering::SeqCst);
        answer
    }
}

/// The server's answer to a display-name ask when the name is `name`.
fn display_name_ok(name: &str) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_json(json!({ "displayname": name }))
}

/// The server answers sync and `/versions` with a 404 that has no Matrix
/// body, as a proxy in front of a stopped homeserver does, until this is
/// dropped. matrix-sdk doesn't retry a 404, so the outage shows at once.
pub struct ServerDown(Arc<AtomicBool>);

impl Drop for ServerDown {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

/// Matches every request while the server is down.
struct WhileDown(Arc<AtomicBool>);

impl Match for WhileDown {
    fn matches(&self, _request: &Request) -> bool {
        self.0.load(Ordering::SeqCst)
    }
}

/// Takes `homeserver` down until the returned value is dropped.
pub async fn take_server_down(homeserver: &MockHomeserver) -> ServerDown {
    let down = Arc::new(AtomicBool::new(true));
    for requests in [
        Mock::given(method("POST")).and(path(SLIDING_SYNC_PATH)),
        Mock::given(method("GET")).and(path(VERSIONS_PATH)),
    ] {
        mount_outage(homeserver, requests, &down).await;
    }
    ServerDown(down)
}

/// Takes `homeserver`'s `/versions` down, and nothing else, until the
/// returned value is dropped.
pub async fn take_versions_down(homeserver: &MockHomeserver) -> ServerDown {
    let down = Arc::new(AtomicBool::new(true));
    mount_outage(homeserver, Mock::given(method("GET")).and(path(VERSIONS_PATH)), &down).await;
    ServerDown(down)
}

/// Answers `requests` with a 404 that has no Matrix body while `down` is
/// set, before any other answer mounted for them.
async fn mount_outage(homeserver: &MockHomeserver, requests: MockBuilder, down: &Arc<AtomicBool>) {
    requests
        .and(WhileDown(Arc::clone(down)))
        .respond_with(ResponseTemplate::new(404))
        .with_priority(1)
        .mount(&homeserver.mock)
        .await;
}

/// Holds the next answer to `space`'s hierarchy, holding `children`, until
/// the test releases it. Answers once, before any answer mounted earlier
/// or later without a hold.
pub async fn hold_hierarchy(homeserver: &MockHomeserver, space: &str, children: &[SyncedRoom]) -> HeldResponse {
    let (held, responder) = HeldResponse::new(hierarchy_answer(space, children));
    Mock::given(method("GET"))
        .and(path_regex(format!(
            "^/_matrix/client/v1/rooms/{}/hierarchy$",
            space
                .replace('.', "\\.")
                .replace(':', "(?::|%3A|%3a)")
                .replace('!', "(?:!|%21)")
        )))
        .respond_with(responder)
        .up_to_n_times(1)
        .with_priority(1)
        .mount(&homeserver.mock)
        .await;
    held
}
