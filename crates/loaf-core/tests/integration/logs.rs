//! Logs carry no secrets.

use std::fs::{File, read_to_string};
use std::sync::Mutex;

use loaf_core::ports::secret_store::SecretStore as _;
use serde_json::json;
use tempfile::TempDir;
use tracing::Level;
use tracing::subscriber::set_global_default;
use wiremock::matchers::{method, path};
use wiremock::{Mock, ResponseTemplate};

use crate::support::{
    ACCESS, MockHomeserver, PASSWORD, REFRESH, SESSION_KEY, TestDevice, account, callback_from, empty_ok, is_alice,
    is_signed_in, launch_and_discover_oauth, launch_and_discover_sso, launch_signed_in, login_ok, refreshed_tokens,
    restore_error, wait_until,
};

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
    let passphrase = device.stored_session().await.unwrap()["passphrase"]
        .as_str()
        .unwrap()
        .to_owned();
    homeserver.mount_expired_first_token(refreshed_tokens()).await;
    account(&core).unwrap().display_name().await.unwrap();
    wait_until(async || {
        device
            .stored_session()
            .await
            .is_some_and(|stored| stored["auth"]["access_token"] == "syt_refreshed_secret")
    })
    .await;
    homeserver.mount_logout(empty_ok(), 1).await;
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
        .answer_next(|page| Ok(callback_from(page, &[("loginToken", "login_token_secret")])));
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
        .answer_next(|page| Ok(callback_from(page, &[("code", "authorization_code_secret")])));
    oauth.sign_in().await.unwrap();
    assert!(is_signed_in(&oauth_core));
    let oauth_passphrase = oauth_device.stored_session().await.unwrap()["passphrase"]
        .as_str()
        .unwrap()
        .to_owned();

    // A stored session that won't read, with a token where its `auth`
    // object belongs, so the parser's own text would quote it.
    let unreadable_device = TestDevice::new();
    unreadable_device
        .secrets
        .set(SESSION_KEY, r#"{"auth":"syt_unreadable_secret"}"#)
        .await
        .unwrap();
    let unreadable_core = unreadable_device.launch().await;
    assert!(restore_error(&unreadable_core).is_some());

    let logs = read_to_string(&log_path).unwrap();
    // The capture works: the SDK's per-request line is there.
    assert!(logs.contains("Sending request"));
    for secret in [
        ACCESS,
        REFRESH,
        PASSWORD,
        "syt_refreshed_secret",
        "syr_refreshed_secret",
        "syt_unreadable_secret",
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
