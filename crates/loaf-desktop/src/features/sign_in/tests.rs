//! The sign-in screen against a homeserver on a local port.
#![expect(
    clippy::rest_pattern_accessible_field,
    clippy::wildcard_enum_match_arm,
    reason = "each test waits for one state and ignores the rest"
)]

use gpui::{Entity, VisualTestContext};
use matrix_sdk::test_utils::mocks::MatrixMockServer;
use serde_json::json;
use wiremock::matchers::{method, path};
use wiremock::{Mock, ResponseTemplate};

use super::{Screen, SignInScreen};
use crate::test_support::{Homeserver, Ports, eventually, sign_in_window};

/// Two SSO providers and password, no OAuth.
async fn sso_and_password() -> Homeserver {
    let server = Homeserver::new().await;
    server.offers_no_oauth().await;
    server
        .offers_logins(json!([
            { "type": "m.login.sso", "identity_providers": [
                { "id": "github", "name": "GitHub" },
                { "id": "kanidm", "name": "Kanidm" },
            ] },
            { "type": "m.login.password" },
        ]))
        .await;
    server
}

/// Runs until the screen satisfies `done`.
pub fn wait_for(cx: &mut VisualTestContext, screen: &Entity<SignInScreen>, done: impl Fn(&Screen) -> bool) {
    eventually(cx, |cx| cx.read(|cx| done(screen.read(cx).screen())));
}

#[gpui::test]
fn opens_on_choose(cx: &mut gpui::TestAppContext) {
    let ports = Ports::new();
    let server = ports.block_on(sso_and_password());
    let (screen, cx) = sign_in_window(cx, &ports, server.address());
    wait_for(cx, &screen, |screen| matches!(screen, Screen::Choose { .. }));
    assert!(cx.debug_bounds("button continue with GitHub").is_some());
    assert!(cx.debug_bounds("button continue with Kanidm").is_some());
    assert!(cx.debug_bounds("button use a username and password").is_some());
    assert!(cx.debug_bounds("button use another server").is_some());
}

#[gpui::test]
fn no_methods_is_no_way_in(cx: &mut gpui::TestAppContext) {
    let ports = Ports::new();
    let server = ports.block_on(async {
        let server = Homeserver::new().await;
        server.offers_no_oauth().await;
        server.offers_logins(json!([{ "type": "m.login.dummy" }])).await;
        server
    });
    let (screen, cx) = sign_in_window(cx, &ports, server.address());
    wait_for(cx, &screen, |screen| matches!(screen, Screen::NoWayIn { .. }));
    assert!(cx.debug_bounds("button use another server").is_some());
}

#[gpui::test]
fn unreachable_then_retry(cx: &mut gpui::TestAppContext) {
    let ports = Ports::new();
    // Nothing answers `/versions` yet, so the first discovery fails.
    let mock = ports.block_on(MatrixMockServer::new());
    let (screen, cx) = sign_in_window(cx, &ports, mock.uri());
    wait_for(cx, &screen, |screen| matches!(screen, Screen::Unreachable { .. }));

    ports.block_on(async {
        mock.mock_versions().ok().mount().await;
        mock.oauth().mock_server_metadata().error_unrecognized().mount().await;
        Mock::given(method("GET"))
            .and(path("/_matrix/client/v3/login"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(json!({ "flows": [{ "type": "m.login.password" }] })),
            )
            .mount(&mock)
            .await;
    });
    let bounds = cx.debug_bounds("button try again").unwrap();
    cx.simulate_click(bounds.center(), gpui::Modifiers::none());
    wait_for(cx, &screen, |screen| matches!(screen, Screen::Choose { .. }));
}

mod password;

mod another_server;

mod browser;
