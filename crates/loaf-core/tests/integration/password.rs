//! Signing in with a username and password.

use core::time::Duration;

use loaf_core::session::{AccountError, EmptyFields, PasswordError, Refusal, Unreachable};
use serde_json::json;
use wiremock::matchers::{body_partial_json, method, path};
use wiremock::{Mock, ResponseTemplate};

use crate::support::{
    ACCESS, MockHomeserver, PASSWORD, REFRESH, RETRY_AFTER_MS, TestDevice, is_alice, is_signed_out,
    launch_and_discover_password, launch_signed_in, login_ok, matrix_error,
};

#[tokio::test]
async fn right_credentials_sign_in_and_keep_the_session() {
    let homeserver = MockHomeserver::new().await;
    let device = TestDevice::new();
    let core = launch_signed_in(&homeserver, &device).await;

    assert!(is_alice(&core));
    let stored = device.stored_session().await.unwrap();
    assert_eq!(
        stored["auth"],
        json!({ "kind": "Matrix", "access_token": ACCESS, "refresh_token": REFRESH })
    );
    assert_eq!(
        stored["homeserver"].as_str().unwrap().trim_end_matches('/'),
        homeserver.address()
    );
    assert!(
        stored["passphrase"]
            .as_str()
            .is_some_and(|passphrase| passphrase.len() >= 32)
    );
    assert!(device.store_dir().exists());
}

#[tokio::test]
async fn username_is_trimmed() {
    let homeserver = MockHomeserver::new().await;
    let device = TestDevice::new();
    homeserver.mount_password_login().await;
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
    homeserver.mount_password_login().await;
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

/// What a password sign-in fails with when `/login` answers `response`.
async fn password_error_for(response: ResponseTemplate) -> PasswordError {
    let homeserver = MockHomeserver::new().await;
    let device = TestDevice::new();
    Mock::given(method("POST"))
        .and(path("/_matrix/client/v3/login"))
        .respond_with(response)
        .mount(&homeserver.mock)
        .await;
    // Launching and signing in are large futures; boxed, they stay out of
    // every test's own.
    let (_core, password) = Box::pin(launch_and_discover_password(&homeserver, &device)).await;
    Box::pin(password.sign_in("alice", PASSWORD)).await.unwrap_err()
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

#[tokio::test]
async fn a_typed_at_is_optional() {
    let homeserver = MockHomeserver::new().await;
    let device = TestDevice::new();
    homeserver.mount_password_login().await;
    let (core, password) = launch_and_discover_password(&homeserver, &device).await;
    password.sign_in("@alice", PASSWORD).await.unwrap();
    assert!(is_alice(&core));
}

#[tokio::test]
async fn an_id_on_another_server_sends_no_password() {
    let homeserver = MockHomeserver::new().await;
    // The address names a server through its well-known, so its name is known.
    homeserver
        .mock
        .mock_well_known()
        .ok_with_homeserver_url(&homeserver.address())
        .mount()
        .await;
    Mock::given(method("POST"))
        .and(path("/_matrix/client/v3/login"))
        .respond_with(login_ok())
        .expect(0)
        .mount(&homeserver.mock)
        .await;
    let device = TestDevice::new();
    let (_core, password) = launch_and_discover_password(&homeserver, &device).await;
    assert_eq!(
        password.sign_in("sam:matrix.org", PASSWORD).await.unwrap_err(),
        PasswordError::OtherServer {
            user: "@sam:matrix.org".to_owned(),
            server: "matrix.org".to_owned(),
        }
    );
}
