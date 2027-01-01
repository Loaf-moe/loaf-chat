//! What every integration test starts from: a homeserver on a local port,
//! the core's fake ports, and the app's window opened on them.

use alloc::sync::Arc;
use core::future::Future;
use core::net::Ipv4Addr;
use core::sync::atomic::{AtomicBool, Ordering};
use core::time::Duration;
use std::sync::Mutex;
use std::thread::sleep;
use std::time::Instant;

use gpui::{
    Bounds, Modifiers, Pixels, PlatformTextSystem, Point, ScrollDelta, ScrollEvent, TestAppContext, TestDispatcher,
    VisualTestContext, point, px,
};
use loaf_core::core::{AppState, CoreConfig, Platform};
use loaf_core::fakes::{FakeMediaEngine, FakeSecretStore, FakeSettingsStore, FakeWebPages, ScriptedAuthBrowser};
use loaf_core::ports::secret_store::SecretStore as _;
use loaf_core::rooms::SyncState;
use loaf_core::session::{Account, SessionState};
use loaf_core::test_support::{
    HeldResponse, RoomListAnswer, SLIDING_SYNC_PATH, SyncedRoom, break_sync_setup, mount_sliding_sync,
    room_list_answer, room_list_sync,
};
#[cfg(target_os = "linux")]
use loaf_desktop::Unavailable;
use loaf_desktop::{Bridge, PictureFrames, SharePicks, SystemAppearance, init, open_window};
#[cfg(target_os = "linux")]
use loaf_desktop::{SharePicker, share_picks};
use matrix_sdk::test_utils::mocks::MatrixMockServer;
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::io::AsyncReadExt as _;
use tokio::net::TcpListener;
use tokio::runtime::Runtime;
use tokio::sync::Notify;
use url::Url;
use wiremock::matchers::{body_partial_json, method, path, path_regex};
use wiremock::{Match, Mock, Request, Respond, ResponseTemplate};

/// The secret store's key for the session, as the core names it.
const SESSION_KEY: &str = "session";

/// A server that accepts requests and never answers them, and reports when
/// a request arrives (its connection is accepted) and when a client gives
/// up on one (any of its connections closes).
pub struct HangingServer {
    /// Its base URL.
    uri: String,
    /// Signalled when a connection is accepted.
    arrived: Arc<Notify>,
    /// Signalled when a client closes its connection.
    abandoned: Arc<Notify>,
}

impl HangingServer {
    /// Listens on a free local port.
    pub async fn start() -> Self {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let uri = format!("http://{}", listener.local_addr().unwrap());
        let arrived = Arc::new(Notify::new());
        let abandoned = Arc::new(Notify::new());
        let (on_arrival, on_abandon) = (Arc::clone(&arrived), Arc::clone(&abandoned));
        tokio::spawn(async move {
            loop {
                let (mut stream, _) = listener.accept().await.unwrap();
                on_arrival.notify_one();
                let on_abandon = Arc::clone(&on_abandon);
                tokio::spawn(async move {
                    let mut buffer = [0_u8; 1024];
                    // Reads the request, then waits: 0 is the client hanging up.
                    while stream.read(&mut buffer).await.is_ok_and(|read| read > 0) {}
                    on_abandon.notify_one();
                });
            }
        });
        Self {
            uri,
            arrived,
            abandoned,
        }
    }

    /// Its base URL.
    pub fn uri(&self) -> &str {
        &self.uri
    }

    /// Resolves once a request has arrived.
    pub async fn wait_for_request(&self) {
        self.arrived.notified().await;
    }

    /// Resolves once a client has given up on its request.
    pub async fn wait_for_abandoned_request(&self) {
        self.abandoned.notified().await;
    }
}

/// Where the scripted browser says the provider sends it back to.
pub const REDIRECT: &str = "http://127.0.0.1:4567/callback";

/// A homeserver on a local port answering only what a test mounts.
pub struct Homeserver {
    /// The wiremock server, for mounting answers a test writes itself.
    pub mock: MatrixMockServer,
}

impl Homeserver {
    /// Answers `/versions`, which discovery needs.
    pub async fn new() -> Self {
        let mock = MatrixMockServer::new().await;
        mock.mock_versions().ok().mount().await;
        Self { mock }
    }

    /// What the person types to reach it.
    pub fn address(&self) -> String {
        self.mock.uri()
    }

    /// The name the app shows for it: the address without its scheme.
    pub fn name(&self) -> String {
        self.address().trim_start_matches("http://").to_owned()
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

    /// Password and no OAuth: the common case.
    pub async fn mount_password_flow(&self) {
        self.mount_no_oauth().await;
        self.mount_login_flows(json!([{ "type": "m.login.password" }])).await;
    }

    /// Two SSO providers and password, no OAuth.
    pub async fn mount_sso_and_password_flows(&self) {
        self.mount_no_oauth().await;
        self.mount_login_flows(json!([
            { "type": "m.login.sso", "identity_providers": [
                { "id": "github", "name": "GitHub" },
                { "id": "kanidm", "name": "Kanidm" },
            ] },
            { "type": "m.login.password" },
        ]))
        .await;
    }

    /// Accepts `user` with `password` as `@alice:example.org`.
    pub async fn mount_password_login(&self, user: &str, password: &str) {
        self.mount_password_answer(user, password, login_ok()).await;
    }

    /// Answers a password `/login` for `user` and `password` with `response`.
    pub async fn mount_password_answer(&self, user: &str, password: &str, response: impl Respond + 'static) {
        Mock::given(method("POST"))
            .and(path("/_matrix/client/v3/login"))
            .and(body_partial_json(json!({
                "type": "m.login.password",
                "identifier": { "type": "m.id.user", "user": user },
                "password": password,
            })))
            .respond_with(response)
            .mount(&self.mock)
            .await;
    }

    /// Accepts a `/login` with any login token as `@alice:example.org`.
    pub async fn mount_login_token_login(&self) {
        Mock::given(method("POST"))
            .and(path("/_matrix/client/v3/login"))
            .and(body_partial_json(json!({ "type": "m.login.token" })))
            .respond_with(login_ok())
            .mount(&self.mock)
            .await;
    }

    /// Accepts `/logout`.
    pub async fn mount_logout(&self) {
        Mock::given(method("POST"))
            .and(path("/_matrix/client/v3/logout"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
            .mount(&self.mock)
            .await;
    }

    /// Holds the next `/logout` answer until the test releases it. Answers
    /// once, before any other answer.
    pub async fn hold_logout(&self) -> HeldResponse {
        let (held, responder) = HeldResponse::new(ResponseTemplate::new(200).set_body_json(json!({})));
        Mock::given(method("POST"))
            .and(path("/_matrix/client/v3/logout"))
            .respond_with(responder)
            .up_to_n_times(1)
            .with_priority(1)
            .mount(&self.mock)
            .await;
        held
    }

    /// Takes alice by password, lets her sign out, and syncs `rooms` by
    /// Simplified Sliding Sync, counting `total` rooms. Mount before she
    /// signs in: signing in keeps the server's `/versions`. Returns the
    /// room list's answer, for the test to change.
    pub async fn mount_synced_account(&self, rooms: &[SyncedRoom], total: u32) -> RoomListAnswer {
        self.mount_password_flow().await;
        self.mount_password_login("alice", "pw").await;
        self.mount_logout().await;
        mount_sliding_sync(&self.mock, rooms, total).await
    }

    /// Holds the room list's next sync answer, holding `rooms` of `total`,
    /// until the test releases it. Answers once, before any other answer.
    pub async fn hold_room_list(&self, rooms: &[SyncedRoom], total: u32) -> HeldResponse {
        let (held, responder) = HeldResponse::new(room_list_answer(rooms, total));
        room_list_sync()
            .respond_with(responder)
            .up_to_n_times(1)
            .with_priority(1)
            .mount(&self.mock)
            .await;
        held
    }

    /// Answers alice's display name with `name` until the test changes it.
    pub async fn mount_display_name(&self, name: &str) -> DisplayNameAnswer {
        let answer = DisplayNameAnswer(Arc::new(Mutex::new(display_name_ok(name))));
        Mock::given(method("GET"))
            .and(path_regex("^/_matrix/client/v3/profile/[^/]+/displayname$"))
            .respond_with(answer.clone())
            .mount(&self.mock)
            .await;
        answer
    }

    /// Takes the server down until the returned value is dropped: sync and
    /// `/versions` answer a 404 with no Matrix body, as a proxy in front of
    /// a stopped homeserver does. matrix-sdk doesn't retry a 404, so the
    /// outage shows at once.
    pub async fn take_down(&self) -> ServerDown {
        let down = Arc::new(AtomicBool::new(true));
        for requests in [
            Mock::given(method("POST")).and(path(SLIDING_SYNC_PATH)),
            Mock::given(method("GET")).and(path("/_matrix/client/versions")),
        ] {
            requests
                .and(WhileDown(Arc::clone(&down)))
                .respond_with(ResponseTemplate::new(404))
                .with_priority(1)
                .mount(&self.mock)
                .await;
        }
        ServerDown(down)
    }

    /// How many requests the server received.
    pub async fn request_count(&self) -> usize {
        self.mock.server().received_requests().await.unwrap_or_default().len()
    }

    /// How many password or token `/login`s the server received.
    pub async fn login_count(&self) -> usize {
        self.mock
            .server()
            .received_requests()
            .await
            .unwrap_or_default()
            .iter()
            .filter(|request| request.method.as_str() == "POST" && request.url.path() == "/_matrix/client/v3/login")
            .count()
    }
}

/// What the server answers alice's display name with, which a test changes
/// while the app runs.
#[derive(Clone)]
pub struct DisplayNameAnswer(Arc<Mutex<ResponseTemplate>>);

impl DisplayNameAnswer {
    /// Answers every later ask with `name`.
    pub fn set(&self, name: &str) {
        *self.0.lock().unwrap() = display_name_ok(name);
    }
}

impl Respond for DisplayNameAnswer {
    fn respond(&self, _request: &Request) -> ResponseTemplate {
        self.0.lock().unwrap().clone()
    }
}

/// The server's answer to a display-name ask when the name is `name`.
fn display_name_ok(name: &str) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_json(json!({ "displayname": name }))
}

/// The server is down until this is dropped.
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

/// A successful `/login`.
pub fn login_ok() -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_json(json!({
        "access_token": "syt_access",
        "refresh_token": "syr_refresh",
        "device_id": "DEVICE1",
        "user_id": "@alice:example.org",
    }))
}

/// A Matrix error answer, with `extra` fields in its body.
pub fn matrix_error(status: u16, errcode: &str, extra: Value) -> ResponseTemplate {
    let mut body = json!({ "errcode": errcode, "error": "no" });
    if let (Some(body), Value::Object(extra)) = (body.as_object_mut(), extra) {
        body.extend(extra);
    }
    ResponseTemplate::new(status).set_body_json(body)
}

/// The ports a test controls, and the tokio runtime its homeservers run on.
pub struct Ports {
    /// The keychain.
    pub secrets: Arc<FakeSecretStore>,
    /// Where the app keeps its own settings.
    pub settings: Arc<FakeSettingsStore>,
    /// The system browser.
    pub browser: Arc<ScriptedAuthBrowser>,
    /// Carries no media; records what the core asks of it.
    pub media: Arc<FakeMediaEngine>,
    /// The web, as link previews see it.
    pub web_pages: Arc<FakeWebPages>,
    /// The frames of the pictures the app draws.
    pub frames: PictureFrames,
    /// The picker's two ends.
    pub picks: Picks,
    /// The app's data folder.
    pub data_dir: TempDir,
    /// Runs the mock homeservers, which need tokio.
    pub runtime: Runtime,
}

/// The picker's two ends: a test asks through `picker`, as a capture does,
/// and the app answers.
pub struct Picks {
    /// Where a capture's requests go.
    #[cfg(target_os = "linux")]
    pub picker: SharePicker,
    /// The requests the app answers.
    pub requests: SharePicks,
}

impl Picks {
    fn new() -> Self {
        #[cfg(target_os = "linux")]
        {
            let (picker, requests) = share_picks();
            Self { picker, requests }
        }
        #[cfg(target_os = "macos")]
        Self { requests: SharePicks }
    }
}

impl Ports {
    pub fn new() -> Self {
        Self {
            secrets: Arc::new(FakeSecretStore::new()),
            settings: Arc::new(FakeSettingsStore::new()),
            browser: ScriptedAuthBrowser::new(Url::parse(REDIRECT).unwrap()),
            media: FakeMediaEngine::new(),
            web_pages: Arc::new(FakeWebPages::new()),
            frames: PictureFrames::default(),
            picks: Picks::new(),
            data_dir: TempDir::new().unwrap(),
            runtime: Runtime::new().unwrap(),
        }
    }

    /// Runs `future` (a homeserver's set-up) on the test's tokio runtime.
    pub fn block_on<T>(&self, future: impl Future<Output = T>) -> T {
        self.runtime.block_on(future)
    }

    /// A bridge to a core on these ports.
    pub fn bridge(&self) -> Bridge {
        let config = CoreConfig {
            data_dir: self.data_dir.path().to_owned(),
            device_name: "Loaf test".to_owned(),
            platform: Platform {
                secrets: Arc::<FakeSecretStore>::clone(&self.secrets),
                auth_browser: Arc::<ScriptedAuthBrowser>::clone(&self.browser),
                media: Arc::<FakeMediaEngine>::clone(&self.media),
                settings: Arc::<FakeSettingsStore>::clone(&self.settings),
                web_pages: Arc::<FakeWebPages>::clone(&self.web_pages),
            },
        };
        self.block_on(Bridge::start(config, self.frames.clone(), self.picks.requests.clone()))
            .unwrap()
    }

    /// Signs alice in on `server` and quits, leaving her session stored for
    /// the next launch.
    pub fn store_session(&self, server: &Homeserver) {
        let bridge = self.bridge();
        let address = server.address();
        self.block_on(async move {
            let state = bridge.core().session().state().get();
            let SessionState::SignedOut(signed_out) = state else {
                panic!("already signed in");
            };
            let server = signed_out.discover(&address).await.unwrap();
            server.password_sign_in().unwrap().sign_in("alice", "pw").await.unwrap();
        });
    }

    /// Signs alice in on `server` and quits, leaving her session stored with
    /// a store that won't set the sync up, so the next launch can't restore
    /// it.
    pub fn store_session_that_wont_sync(&self, server: &Homeserver) {
        let bridge = self.bridge();
        let session = Arc::clone(bridge.core().session());
        let address = server.address();
        self.block_on(async move {
            let SessionState::SignedOut(signed_out) = session.state().get() else {
                panic!("already signed in");
            };
            let server = signed_out.discover(&address).await.unwrap();
            server.password_sign_in().unwrap().sign_in("alice", "pw").await.unwrap();
            let SessionState::SignedIn(account) = session.state().get() else {
                panic!("not signed in");
            };
            break_sync_setup(&account).await.unwrap();
        });
    }

    /// Overwrites the stored session with text no version can read.
    pub fn corrupt_stored_session(&self) {
        self.block_on(self.secrets.set(SESSION_KEY, "{")).unwrap();
    }

    /// Signs alice in on `server`, waits for her first sync to finish, and
    /// quits, leaving a session that has synced for the next launch. Fails
    /// if the sync ends before it is ready.
    pub fn store_synced_session(&self, server: &Homeserver) {
        let bridge = self.bridge();
        let session = Arc::clone(bridge.core().session());
        let address = server.address();
        self.block_on(async move {
            let SessionState::SignedOut(signed_out) = session.state().get() else {
                panic!("already signed in");
            };
            let server = signed_out.discover(&address).await.unwrap();
            server.password_sign_in().unwrap().sign_in("alice", "pw").await.unwrap();
            let SessionState::SignedIn(account) = session.state().get() else {
                panic!("not signed in");
            };
            let mut states = account.rooms().sync().unwrap();
            let mut ready = matches!(states.get(), SyncState::Ready { reachable: _ });
            while !ready {
                let Some(state) = states.next().await else {
                    panic!("the sync ended before it was ready");
                };
                ready = matches!(state, SyncState::Ready { reachable: _ });
            }
            session.set_app_state(AppState::Background).await;
        });
    }
}

/// Signs alice in on `server` from outside the window, as another part of
/// the app would, and returns her account.
pub fn sign_in(cx: &mut VisualTestContext, ports: &Ports, server: &Homeserver) -> Account {
    let session = cx.read(|cx| Arc::clone(cx.global::<Bridge>().core().session()));
    let SessionState::SignedOut(signed_out) = session.state().get() else {
        panic!("signed in already");
    };
    let address = server.address();
    ports.block_on(async move {
        let server = signed_out.discover(&address).await.unwrap();
        server.password_sign_in().unwrap().sign_in("alice", "pw").await.unwrap();
    });
    account(cx)
}

/// The signed-in account.
pub fn account(cx: &mut VisualTestContext) -> Account {
    let session = cx.read(|cx| Arc::clone(cx.global::<Bridge>().core().session()));
    let SessionState::SignedIn(account) = session.state().get() else {
        panic!("not signed in");
    };
    account
}

/// Launches the app on `ports` as `run` does, signing in from `home`, and
/// returns its window.
pub fn open_app(cx: &mut TestAppContext, ports: &Ports, home: String) -> &'static mut VisualTestContext {
    open_app_on(cx, ports, home, platform_system())
}

/// What the system reports on this platform.
#[cfg(target_os = "macos")]
pub const fn platform_system() -> SystemAppearance {
    SystemAppearance::Window
}

/// What the system reports on this platform to a build without portal
/// support.
#[cfg(target_os = "linux")]
pub const fn platform_system() -> SystemAppearance {
    SystemAppearance::Unavailable(Unavailable::NotBuilt)
}

/// The app open on `ports`, the system reporting `system`.
pub fn open_app_on(
    cx: &mut TestAppContext,
    ports: &Ports,
    home: String,
    system: SystemAppearance,
) -> &'static mut VisualTestContext {
    cx.executor().allow_parking();
    let bridge = ports.bridge();
    cx.update(|cx| {
        init(cx);
        open_window(Ok(bridge), system, home, cx);
    });
    let window = cx.update(|cx| cx.windows().first().copied()).unwrap();
    let window = VisualTestContext::from_window(window, cx).into_mut();
    window.run_until_parked();
    window
}

/// The debug label of the button labelled `label`.
pub fn button(label: &str) -> String {
    format!("button {label}")
}

/// The debug label of the icon button labelled `label`.
pub fn icon_button(label: &str) -> String {
    format!("icon-button {label}")
}

/// The debug label of the text reading `words`.
pub fn text(words: &str) -> String {
    format!("text {words}")
}

/// The debug label of the tooltip saying `words`.
pub fn tooltip(words: &str) -> String {
    format!("tooltip {words}")
}

/// The debug label of the heading reading `words`.
pub fn heading(words: &str) -> String {
    format!("heading {words}")
}

/// The debug label of the field named `name`.
pub fn field(name: &str) -> String {
    format!("field {name}")
}

/// The debug label of the field named `name` while it holds `value`.
pub fn field_holding(name: &str, value: &str) -> String {
    format!("field {name}: {value}")
}

/// The debug label of the hint reading `hint` under the field named `name`.
pub fn field_hint(name: &str, hint: &str) -> String {
    format!("field {name} hint: {hint}")
}

/// The debug label of the error reading `words`: under a field, or an error
/// banner with a title only.
pub fn error(words: &str) -> String {
    format!("error: {words}")
}

/// The debug label of the error banner titled `title` over `body`.
pub fn error_banner(title: &str, body: &str) -> String {
    format!("error: {title} {body}")
}

/// The debug label of the notice banner titled `title` over `body`.
pub fn banner(title: &str, body: &str) -> String {
    format!("banner: {title} {body}")
}

/// The debug label of the list section labelled `label`.
pub fn list_section(label: &str) -> String {
    format!("list-section {label}")
}

/// The debug label of the list row named `name`.
pub fn list_row(name: &str) -> String {
    format!("list-row {name}")
}

/// The debug label of the person named `name` in a people grid.
pub fn person(name: &str) -> String {
    format!("person {name}")
}

/// The debug label of the pane's header for the room named `name`.
pub fn pane_header(name: &str) -> String {
    format!("pane-header {name}")
}

/// Whether the window shows the element labelled `label`.
pub fn is_shown(cx: &mut VisualTestContext, label: &str) -> bool {
    // `debug_bounds` takes a `&'static str`; a test leaks a few labels.
    cx.debug_bounds(Box::leak(label.to_owned().into_boxed_str())).is_some()
}

/// Runs the app until `done` holds, waiting in real time for the core's work
/// on tokio threads the test executor can't see, and returns whether it held
/// within 30 s: a debug build of the core takes seconds to sign in when the
/// suite runs in parallel.
fn holds_in_time(cx: &mut VisualTestContext, mut done: impl FnMut(&mut VisualTestContext) -> bool) -> bool {
    let start = Instant::now();
    loop {
        cx.run_until_parked();
        if done(cx) {
            return true;
        }
        if start.elapsed() >= Duration::from_secs(30) {
            return false;
        }
        sleep(Duration::from_millis(20));
    }
}

/// Runs the app until `done` holds; fails when it doesn't in time.
#[track_caller]
pub fn wait_until(cx: &mut VisualTestContext, done: impl FnMut(&mut VisualTestContext) -> bool) {
    assert!(holds_in_time(cx, done), "timed out waiting");
}

/// Runs the app until it shows `label`; fails when it doesn't in time.
#[track_caller]
pub fn wait_for(cx: &mut VisualTestContext, label: &str) {
    assert!(
        holds_in_time(cx, |cx| is_shown(cx, label)),
        "timed out waiting for {label:?}"
    );
}

/// Runs the app until it no longer shows `label`, letting the app's own
/// timers run too, so what fades out can go; fails when it still shows it.
#[track_caller]
pub fn wait_until_gone(cx: &mut VisualTestContext, label: &str) {
    let gone = holds_in_time(cx, |cx| {
        cx.executor().advance_clock(Duration::from_millis(20));
        cx.run_until_parked();
        !is_shown(cx, label)
    });
    assert!(gone, "timed out waiting for {label:?} to go");
}

/// Where the element labelled `label` is drawn.
pub fn bounds(cx: &mut VisualTestContext, label: &str) -> Bounds<Pixels> {
    cx.debug_bounds(Box::leak(label.to_owned().into_boxed_str()))
        .unwrap_or_else(|| panic!("nothing labelled {label:?}"))
}

/// Clicks the middle of the element labelled `label`.
pub fn click(cx: &mut VisualTestContext, label: &str) {
    let center = bounds(cx, label).center();
    cx.simulate_click(center, Modifiers::none());
}

/// Scrolls the list whose first row is labelled `first` to its end, where
/// the one labelled `last` is drawn and scrolling further doesn't move it.
/// The rows come in batches, and each one moves the end down.
#[track_caller]
pub fn scroll_to_end(cx: &mut VisualTestContext, first: &str, last: &str) {
    let position = bounds(cx, first).center();
    wait_until(cx, |cx| {
        scroll_down(cx, position);
        if !is_shown(cx, last) {
            return false;
        }
        let before = bounds(cx, last);
        scroll_down(cx, position);
        is_shown(cx, last) && bounds(cx, last) == before
    });
}

/// Scrolls what is under `position` down, further than any list here is
/// long.
fn scroll_down(cx: &mut VisualTestContext, position: Point<Pixels>) {
    cx.simulate_event(ScrollEvent {
        position,
        delta: ScrollDelta::Pixels(point(px(0.0), px(-100_000.0))),
        ..ScrollEvent::default()
    });
    cx.run_until_parked();
}

/// Select all, then delete, as gpui-component binds it on each OS.
#[cfg(target_os = "macos")]
const CLEAR_FIELD: &str = "cmd-a backspace";
/// Select all, then delete, as gpui-component binds it on each OS.
#[cfg(target_os = "linux")]
const CLEAR_FIELD: &str = "ctrl-a backspace";

/// Replaces the text of the field named `field` the way a person does:
/// click it, select all, type.
pub fn type_into(cx: &mut VisualTestContext, field: &str, text: &str) {
    click(cx, &self::field(field));
    cx.simulate_keystrokes(CLEAR_FIELD);
    cx.simulate_input(text);
}

/// A test app whose windows shape and paint text as the platform's own text
/// system does, with Loaf's fonts once `init` registers them.
pub fn real_text() -> TestAppContext {
    TestAppContext::build_with_text_system(TestDispatcher::new(0), None, platform_text())
}

/// The text system GPUI's Linux platform builds, without the machine's fonts.
#[cfg(target_os = "linux")]
fn platform_text() -> Arc<dyn PlatformTextSystem> {
    Arc::new(gpui_wgpu::CosmicTextSystem::new_without_system_fonts("Outfit"))
}

/// The text system GPUI's macOS platform builds.
#[cfg(target_os = "macos")]
fn platform_text() -> Arc<dyn PlatformTextSystem> {
    Arc::new(gpui_apple::AppleTextSystem::new())
}

/// The glyphs painted with ink whose centres lie inside `bounds`, in window
/// pixels, grouped into lines from top to bottom, each left to right.
#[expect(
    clippy::float_arithmetic,
    reason = "scaled pixels back to window pixels; half a glyph's height"
)]
pub fn glyph_lines(cx: &mut VisualTestContext, bounds: Bounds<Pixels>) -> Vec<Vec<Bounds<Pixels>>> {
    let mut glyphs: Vec<Bounds<Pixels>> = cx.update(|window, _| {
        let scale = window.scale_factor();
        window
            .painted_sprites()
            .into_iter()
            .filter(|sprite| sprite.color.a > 0.0)
            .map(|sprite| {
                let drawn = sprite.bounds;
                Bounds::new(
                    point(px(drawn.origin.x.0 / scale), px(drawn.origin.y.0 / scale)),
                    gpui::size(px(drawn.size.width.0 / scale), px(drawn.size.height.0 / scale)),
                )
            })
            .filter(|glyph| bounds.contains(&glyph.center()))
            .collect()
    });
    let tallest = glyphs
        .iter()
        .map(|glyph| glyph.size.height.as_f32())
        .fold(0.0, f32::max);
    glyphs.sort_by(|one, other| one.center().y.as_f32().total_cmp(&other.center().y.as_f32()));
    let mut lines: Vec<Vec<Bounds<Pixels>>> = Vec::new();
    for glyph in glyphs {
        match lines.last_mut() {
            Some(line) if (glyph.center().y.as_f32() - line[0].center().y.as_f32()).abs() < tallest / 2.0 => {
                line.push(glyph);
            }
            _ => lines.push(vec![glyph]),
        }
    }
    for line in &mut lines {
        line.sort_by(|one, other| one.origin.x.as_f32().total_cmp(&other.origin.x.as_f32()));
    }
    lines
}
