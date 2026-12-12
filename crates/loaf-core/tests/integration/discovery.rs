//! Finding a server from what the person types, and the ways in it offers.

use loaf_core::session::{DiscoverError, Unreachable};
use matrix_sdk::test_utils::mocks::MatrixMockServer;
use serde_json::json;

use crate::support::{MockHomeserver, PASSWORD, TestDevice, launch_and_discover_password, signed_out_state};

#[tokio::test]
async fn found_server_reports_oauth_and_password() {
    let homeserver = MockHomeserver::new().await;
    let device = TestDevice::new();
    homeserver
        .mount_login_flows(json!([{ "type": "m.login.password" }]))
        .await;
    homeserver.mount_oauth().await;
    let core = device.launch().await;

    let server = signed_out_state(&core)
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
        .mount_login_flows(json!([
            { "type": "m.login.sso", "identity_providers": [{ "id": "gh", "name": "GitHub" }] },
        ]))
        .await;
    homeserver.mount_oauth().await;
    let core = device.launch().await;

    let server = signed_out_state(&core)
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
        .mount_login_flows(json!([{ "type": "m.login.sso", "identity_providers": [
        { "id": "gh", "name": "GitHub" },
        { "id": "kanidm", "name": "" },
    ] }]))
        .await;
    homeserver.mount_no_oauth().await;
    let core = device.launch().await;

    let server = signed_out_state(&core)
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
    homeserver.mount_login_flows(json!([{ "type": "m.login.sso" }])).await;
    let core = device.launch().await;

    // Wiremock's bare 404 for the OAuth metadata, as a proxy would send.
    let server = signed_out_state(&core)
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
    homeserver.mount_login_flows(json!([{ "type": "m.login.token" }])).await;
    homeserver.mount_no_oauth().await;
    let core = device.launch().await;

    let server = signed_out_state(&core)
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
        signed_out_state(&core)
            .unwrap()
            .discover("not a server")
            .await
            .unwrap_err(),
        DiscoverError::NotAServer
    );
}

#[tokio::test]
async fn a_server_that_doesnt_answer_is_couldnt_reach() {
    let device = TestDevice::new();
    let core = device.launch().await;
    assert_eq!(
        signed_out_state(&core)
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
        signed_out_state(&core)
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
    homeserver.mount_password_login().await;
    let (core, password) = launch_and_discover_password(&homeserver, &device).await;
    let from_before = signed_out_state(&core).unwrap();
    password.sign_in("alice", PASSWORD).await.unwrap();
    assert_eq!(
        from_before.discover(&homeserver.address()).await.unwrap_err(),
        DiscoverError::NotSignedOut
    );
}
