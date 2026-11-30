//! Test doubles for the platform ports, a homeserver on a local port, and a
//! bridge wired to them.
#![cfg(test)]

use alloc::sync::Arc;
use core::future::Future;
use core::time::Duration;
use std::collections::HashMap;
use std::sync::Mutex;
use std::thread::sleep;
use std::time::Instant;

use async_trait::async_trait;
use gpui::TestAppContext;
use loaf_core::core::{CoreConfig, Platform};
use loaf_core::ports::auth_browser::{AuthBrowser, AuthBrowserError};
use loaf_core::ports::secret_store::{SecretStore, SecretStoreError};
use matrix_sdk::test_utils::mocks::MatrixMockServer;
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::runtime::Runtime;
use url::Url;
use wiremock::matchers::{body_partial_json, method, path};
use wiremock::{Mock, ResponseTemplate};

use crate::bridge::Bridge;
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

/// An `AuthBrowser` for tests that don't open pages: every page is a
/// browser the person closed.
#[derive(Default)]
pub struct ScriptedBrowser;

#[async_trait]
impl AuthBrowser for ScriptedBrowser {
    async fn redirect_uri(&self) -> Result<Url, AuthBrowserError> {
        Ok(Url::parse(REDIRECT).unwrap())
    }

    async fn authenticate(&self, _url: Url) -> Result<Url, AuthBrowserError> {
        Err(AuthBrowserError::Cancelled)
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
    pub async fn answers_password(&self, user: &str, password: &str, response: ResponseTemplate) {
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

    pub async fn accepts_logout(&self) {
        Mock::given(method("POST"))
            .and(path("/_matrix/client/v3/logout"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
            .mount(&self.mock)
            .await;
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
        Bridge::start(CoreConfig {
            data_dir: self.data_dir.path().to_owned(),
            device_name: "Loaf test".to_owned(),
            platform: Platform {
                secrets: Arc::<MemorySecrets>::clone(&self.secrets),
                auth_browser: Arc::<ScriptedBrowser>::clone(&self.browser),
            },
        })
        .unwrap()
    }
}

/// Runs the app until `done` holds, waiting in real time for the core's work
/// on tokio threads the test executor can't see. Fails after 5 s.
pub fn eventually(cx: &mut TestAppContext, mut done: impl FnMut(&mut TestAppContext) -> bool) {
    let start = Instant::now();
    loop {
        cx.run_until_parked();
        if done(cx) {
            return;
        }
        assert!(start.elapsed() < Duration::from_secs(5), "timed out waiting");
        sleep(Duration::from_millis(20));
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
