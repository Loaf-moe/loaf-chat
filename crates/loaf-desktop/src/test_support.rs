//! Test doubles for the platform ports, a homeserver on a local port, and a
//! bridge wired to them.
#![cfg(test)]

use alloc::collections::VecDeque;
use alloc::sync::Arc;
use core::future::{Future, pending};
use core::net::{Ipv4Addr, SocketAddr};
use core::sync::atomic::{AtomicUsize, Ordering};
use core::time::Duration;
use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread::sleep;
use std::time::Instant;

use async_trait::async_trait;
use gpui::TestAppContext;
use loaf_core::core::{CoreConfig, Platform};
use loaf_core::ports::auth_browser::{AuthBrowser, AuthBrowserError};
use loaf_core::ports::secret_store::{SecretStore, SecretStoreError};
use loaf_core::session::{SessionState, SignedOut};
use matrix_sdk::test_utils::mocks::MatrixMockServer;
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::io::AsyncReadExt as _;
use tokio::net::TcpListener;
use tokio::runtime::Runtime;
use tokio::sync::Notify;
use tokio::task::spawn_blocking;
use url::Url;
use wiremock::matchers::{body_partial_json, method, path};
use wiremock::{Mock, Request, Respond, ResponseTemplate};

use crate::bridge::Bridge;
use crate::features::sign_in::SignInScreen;
use crate::ui::fonts;
use crate::ui::theme::Theme;

/// Where the scripted browser says the provider sends it back to.
pub const REDIRECT: &str = "http://127.0.0.1:4567/callback";

/// Secrets in memory.
#[derive(Default)]
pub struct MemorySecrets(Mutex<HashMap<String, String>>);

#[async_trait]
impl SecretStore for MemorySecrets {
    async fn get(&self, key: &str) -> Result<Option<String>, SecretStoreError> {
        Ok(self.0.lock().unwrap().get(key).cloned())
    }
    async fn set(&self, key: &str, value: &str) -> Result<(), SecretStoreError> {
        self.0.lock().unwrap().insert(key.to_owned(), value.to_owned());
        Ok(())
    }
    async fn delete(&self, key: &str) -> Result<(), SecretStoreError> {
        self.0.lock().unwrap().remove(key);
        Ok(())
    }
}

/// What the scripted browser does with the next page.
pub enum Step {
    /// Comes back with this result at once.
    Answer(Result<Url, AuthBrowserError>),
    /// Never comes back; counts a drop when the caller stops waiting.
    Hold,
}

/// An `AuthBrowser` that follows the steps a test queued. An unscripted page
/// is a browser the person closed.
#[derive(Default)]
pub struct ScriptedBrowser {
    steps: Mutex<VecDeque<Step>>,
    opened: AtomicUsize,
    drops: Arc<AtomicUsize>,
}

impl ScriptedBrowser {
    pub fn then(&self, step: Step) {
        self.steps.lock().unwrap().push_back(step);
    }

    /// How many pages were opened.
    pub fn opened(&self) -> usize {
        self.opened.load(Ordering::SeqCst)
    }

    /// How many held pages were dropped.
    pub fn drops(&self) -> usize {
        self.drops.load(Ordering::SeqCst)
    }
}

/// Counts a drop of the held page it lives in.
struct CountDrop(Arc<AtomicUsize>);

impl Drop for CountDrop {
    fn drop(&mut self) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }
}

#[async_trait]
impl AuthBrowser for ScriptedBrowser {
    async fn redirect_uri(&self) -> Result<Url, AuthBrowserError> {
        Ok(Url::parse(REDIRECT).unwrap())
    }

    async fn authenticate(&self, _url: Url) -> Result<Url, AuthBrowserError> {
        self.opened.fetch_add(1, Ordering::SeqCst);
        let step = self.steps.lock().unwrap().pop_front();
        match step {
            Some(Step::Answer(result)) => result,
            Some(Step::Hold) => {
                let _count = CountDrop(Arc::clone(&self.drops));
                pending().await
            }
            None => Err(AuthBrowserError::Cancelled),
        }
    }
}

/// A homeserver on a local port answering only what a test mounts.
pub struct Homeserver {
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

    pub async fn offers_logins(&self, flows: Value) {
        Mock::given(method("GET"))
            .and(path("/_matrix/client/v3/login"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "flows": flows })))
            .mount(&self.mock)
            .await;
    }

    pub async fn offers_no_oauth(&self) {
        self.mock
            .oauth()
            .mock_server_metadata()
            .error_unrecognized()
            .mount()
            .await;
    }

    /// Password and no OAuth: the common case.
    pub async fn offers_password(&self) {
        self.offers_no_oauth().await;
        self.offers_logins(json!([{ "type": "m.login.password" }])).await;
    }

    /// Accepts `user` with `password` as `@alice:example.org`.
    pub async fn accepts_password(&self, user: &str, password: &str) {
        self.answers_password(user, password, login_ok()).await;
    }

    /// Answers a password `/login` for `user` and `password` with `response`.
    pub async fn answers_password(&self, user: &str, password: &str, response: impl Respond + 'static) {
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

    /// How many password or token `/login`s the server received.
    pub async fn logins(&self) -> usize {
        self.mock
            .server()
            .received_requests()
            .await
            .unwrap_or_default()
            .iter()
            .filter(|request| request.method.as_str() == "POST" && request.url.path() == "/_matrix/client/v3/login")
            .count()
    }

    /// Accepts a `/login` with any login token as `@alice:example.org`.
    pub async fn accepts_login_token(&self) {
        Mock::given(method("POST"))
            .and(path("/_matrix/client/v3/login"))
            .and(body_partial_json(json!({ "type": "m.login.token" })))
            .respond_with(login_ok())
            .mount(&self.mock)
            .await;
    }

    pub async fn accepts_logout(&self) {
        Mock::given(method("POST"))
            .and(path("/_matrix/client/v3/logout"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
            .mount(&self.mock)
            .await;
    }
}

/// An answer the test holds back: [`HeldResponse::arrived`] resolves once
/// the request reaches the server, and the server answers only after
/// [`HeldResponse::release`]. A test acts in that window knowing the
/// request is in flight, rather than guessing it from a sleep.
pub struct HeldResponse {
    /// Signalled by the server when the request arrives.
    arrived: Arc<Mutex<Receiver<()>>>,
    /// Lets the server answer.
    release: Sender<()>,
}

impl HeldResponse {
    /// A held `answer`, and the responder to mount it with.
    pub fn new(answer: ResponseTemplate) -> (Self, HoldsResponse) {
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
    pub async fn arrived(&self) {
        let arrived = Arc::clone(&self.arrived);
        spawn_blocking(move || arrived.lock().unwrap().recv().unwrap())
            .await
            .unwrap();
    }

    /// Lets the server answer.
    pub fn release(&self) {
        self.release.send(()).unwrap();
    }
}

/// The server side of [`HeldResponse`]. wiremock runs its server on a
/// thread of its own, so blocking here holds only the mock server.
pub struct HoldsResponse {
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

/// A server that never answers. It reports when a request arrives and
/// when the client gives up on it (closes the connection), so a test can
/// see a dropped request was really abandoned.
pub struct HangingServer {
    /// Where it listens.
    address: SocketAddr,
    /// Signalled when a request arrives.
    arrived: Arc<Notify>,
    /// Signalled when a client closes its connection.
    abandoned: Arc<Notify>,
}

impl HangingServer {
    /// Listens on a free local port.
    pub async fn start() -> Self {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let address = listener.local_addr().unwrap();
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
            address,
            arrived,
            abandoned,
        }
    }

    /// Its base URL.
    pub fn uri(&self) -> String {
        format!("http://{}", self.address)
    }

    /// Resolves once a request has arrived.
    pub async fn arrived(&self) {
        self.arrived.notified().await;
    }

    /// Resolves once a client has given up on its request.
    pub async fn abandoned(&self) {
        self.abandoned.notified().await;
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

/// The ports a test controls.
pub struct Ports {
    pub secrets: Arc<MemorySecrets>,
    pub browser: Arc<ScriptedBrowser>,
    pub data_dir: TempDir,
    /// Runs the mock homeserver, which needs tokio.
    pub runtime: Runtime,
}

impl Ports {
    pub fn new() -> Self {
        Self {
            secrets: Arc::default(),
            browser: Arc::default(),
            data_dir: TempDir::new().unwrap(),
            runtime: Runtime::new().unwrap(),
        }
    }

    /// Runs `future` (a homeserver's set-up) on the test's tokio runtime.
    pub fn block_on<T>(&self, future: impl Future<Output = T>) -> T {
        self.runtime.block_on(future)
    }

    /// A bridge on these ports.
    pub fn bridge(&self) -> Bridge {
        self.block_on(Bridge::start(CoreConfig {
            data_dir: self.data_dir.path().to_owned(),
            device_name: "Loaf test".to_owned(),
            platform: Platform {
                secrets: Arc::<MemorySecrets>::clone(&self.secrets),
                auth_browser: Arc::<ScriptedBrowser>::clone(&self.browser),
            },
        }))
        .unwrap()
    }
}

/// Runs the app until `done` holds, waiting in real time for the core's work
/// on tokio threads the test executor can't see. Fails after 30 s: a debug
/// build of the core takes seconds to sign in when the suite runs in parallel.
pub fn eventually<C>(cx: &mut C, mut done: impl FnMut(&mut C) -> bool)
where
    C: RunUntilParked,
{
    let start = Instant::now();
    loop {
        cx.run_until_parked();
        if done(cx) {
            return;
        }
        assert!(start.elapsed() < Duration::from_secs(30), "timed out waiting");
        sleep(Duration::from_millis(20));
    }
}

/// A test context that can run its app until nothing is left to do.
pub trait RunUntilParked {
    fn run_until_parked(&mut self);
}

impl RunUntilParked for TestAppContext {
    fn run_until_parked(&mut self) {
        Self::run_until_parked(self);
    }
}

impl RunUntilParked for gpui::VisualTestContext {
    fn run_until_parked(&mut self) {
        Self::run_until_parked(self);
    }
}

/// Opens a test window on the root `build` makes, with the theme for
/// `appearance`, the fonts and gpui-component ready.
pub fn themed_window<V>(
    cx: &mut TestAppContext,
    appearance: gpui::WindowAppearance,
    build: impl FnOnce(&mut gpui::Window, &mut gpui::Context<V>) -> V,
) -> (gpui::Entity<V>, &mut gpui::VisualTestContext)
where
    V: gpui::Render,
{
    cx.update(|cx| {
        gpui_component::init(cx);
        fonts::register(cx).unwrap();
        cx.set_global(Theme::for_appearance(appearance));
    });
    cx.add_window_view(build)
}

/// A sign-in screen in a light test window, on a bridge over `ports`, whose
/// default server is `home`.
pub fn sign_in_window<'cx>(
    cx: &'cx mut TestAppContext,
    ports: &Ports,
    home: String,
) -> (gpui::Entity<SignInScreen>, &'cx mut gpui::VisualTestContext) {
    cx.executor().allow_parking();
    let bridge = ports.bridge();
    let signed_out = signed_out(&bridge);
    cx.update(|cx| cx.set_global(bridge));
    themed_window(cx, gpui::WindowAppearance::Light, move |window, cx| {
        SignInScreen::new(home, signed_out, window, cx)
    })
}

/// The signed-out handle of the session behind `bridge`, which must be
/// signed out.
pub fn signed_out(bridge: &Bridge) -> SignedOut {
    match bridge.core().session().state().get() {
        SessionState::SignedOut(signed_out) => signed_out,
        SessionState::SignedIn(account) => panic!("{account:?} is signed in"),
    }
}
