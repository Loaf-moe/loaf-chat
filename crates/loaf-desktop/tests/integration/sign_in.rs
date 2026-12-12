//! Opening on a server: its ways in, no way in, and no answer.

use matrix_sdk::test_utils::mocks::MatrixMockServer;
use serde_json::json;
use wiremock::matchers::{method, path};
use wiremock::{Mock, ResponseTemplate};

use crate::support::{Homeserver, Ports, click, open_app, shows, wait_for};

#[gpui::test]
fn opens_on_the_servers_ways_in(cx: &mut gpui::TestAppContext) {
    let ports = Ports::new();
    let server = ports.block_on(async {
        let server = Homeserver::new().await;
        server.offers_sso_and_password().await;
        server
    });
    let cx = open_app(cx, &ports, server.address());
    wait_for(cx, "button continue with GitHub");
    assert!(shows(cx, "button continue with Kanidm"));
    assert!(shows(cx, "button use a username and password"));
    assert!(shows(cx, "button use another server"));
}

#[gpui::test]
fn a_server_with_no_way_in_says_so(cx: &mut gpui::TestAppContext) {
    let ports = Ports::new();
    let server = ports.block_on(async {
        let server = Homeserver::new().await;
        server.offers_no_oauth().await;
        server.offers_logins(json!([{ "type": "m.login.dummy" }])).await;
        server
    });
    let cx = open_app(cx, &ports, server.address());
    wait_for(
        cx,
        &format!(
            "subtitle can't sign in to {} from loaf: it offers no way in loaf supports",
            server.name()
        ),
    );
    assert!(shows(cx, "button use another server"));
}

#[gpui::test]
fn try_again_finds_a_server_that_wasnt_answering(cx: &mut gpui::TestAppContext) {
    let ports = Ports::new();
    // Nothing answers `/versions` yet, so the first discovery fails.
    let mock = ports.block_on(MatrixMockServer::new());
    let cx = open_app(cx, &ports, mock.uri());
    wait_for(cx, "button try again");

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
    click(cx, "button try again");
    wait_for(cx, "button use a username and password");
}
