//! Signing in through the system browser: SSO and OAuth.

use loaf_core::ports::auth_browser::AuthBrowserError;
use loaf_core::session::{AccountError, BrowserError};
use serde_json::json;
use wiremock::matchers::{body_partial_json, method, path};
use wiremock::{Mock, ResponseTemplate};

use crate::support::{
    MockHomeserver, REDIRECT, TestDevice, callback_from, is_alice, is_signed_in, is_signed_out,
    launch_and_discover_oauth, launch_and_discover_sso, login_ok, matrix_error, signed_out_state,
};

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
    device.browser.answer_next(|page| {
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
        .answer_next(|page| Ok(callback_from(page, &[("loginToken", "stale")])));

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
        .answer_next(|page| Ok(callback_from(page, &[("loginToken", "stale")])));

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
        .answer_next(|page| Ok(callback_from(page, &[("loginToken", "login-token")])));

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

    device
        .browser
        .answer_next(|_page| Err(AuthBrowserError::couldnt_open("no browser")));
    let didnt_open = browser.sign_in().await.unwrap_err();
    assert_eq!(
        didnt_open,
        BrowserError::BrowserDidntOpen {
            message: "no browser".to_owned()
        }
    );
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
    homeserver.mount_oauth_code_exchange().await;
    let (core, browser) = launch_and_discover_oauth(&homeserver, &device).await;
    device.browser.answer_next(|page| {
        assert!(
            page.query_pairs()
                .any(|(key, value)| key == "redirect_uri" && value == REDIRECT)
        );
        Ok(callback_from(page, &[("code", "authorization-code")]))
    });

    browser.sign_in().await.unwrap();

    assert!(is_signed_in(&core));
    let stored = device.stored_session().await.unwrap();
    assert_eq!(stored["auth"]["kind"], "OAuth");
    assert_eq!(stored["auth"]["client_id"], "loaf-client");
}

#[tokio::test]
async fn oauth_declined_on_the_providers_page_is_declined() {
    let homeserver = MockHomeserver::new().await;
    let device = TestDevice::new();
    homeserver.mock.oauth().mock_registration().ok().mount().await;
    let (core, browser) = launch_and_discover_oauth(&homeserver, &device).await;
    device
        .browser
        .answer_next(|page| Ok(callback_from(page, &[("error", "access_denied")])));

    let failed = browser.sign_in().await.unwrap_err();
    assert_eq!(failed, BrowserError::Declined);
    assert!(is_signed_out(&core));
}

#[tokio::test]
async fn a_server_without_dynamic_registration_refuses_registration() {
    let homeserver = MockHomeserver::new().await;
    let device = TestDevice::new();
    homeserver.mount_login_flows(json!([{ "type": "m.login.sso" }])).await;
    homeserver
        .mock
        .oauth()
        .mock_server_metadata()
        .ok_without_registration()
        .mount()
        .await;
    let core = device.launch().await;
    let browser = signed_out_state(&core)
        .unwrap()
        .discover(&homeserver.address())
        .await
        .unwrap()
        .browser_sign_ins()
        .remove(0);

    let failed = browser.sign_in().await.unwrap_err();
    assert_eq!(failed, BrowserError::RegistrationRefused);
}

#[tokio::test]
async fn oauth_retried_after_a_cancel_signs_in() {
    let homeserver = MockHomeserver::new().await;
    let device = TestDevice::new();
    homeserver.mock.oauth().mock_registration().ok().mount().await;
    homeserver.mount_oauth_code_exchange().await;
    let (core, browser) = launch_and_discover_oauth(&homeserver, &device).await;

    let failed = browser.sign_in().await.unwrap_err();
    assert_eq!(failed, BrowserError::Cancelled);

    device
        .browser
        .answer_next(|page| Ok(callback_from(page, &[("code", "authorization-code")])));
    browser.sign_in().await.unwrap();
    assert!(is_signed_in(&core));
}
