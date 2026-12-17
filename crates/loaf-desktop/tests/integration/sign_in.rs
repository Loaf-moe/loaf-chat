//! Opening on a server: its ways in, no way in, and no answer.

use matrix_sdk::test_utils::mocks::MatrixMockServer;
use serde_json::json;
use wiremock::matchers::{method, path};
use wiremock::{Mock, ResponseTemplate};

use core::time::Duration;

use gpui::{VisualTestContext, px};

use crate::support::{Homeserver, Ports, click, is_shown, open_app, type_into, wait_for, wait_until};

#[gpui::test]
fn opens_on_the_servers_ways_in(cx: &mut gpui::TestAppContext) {
    let ports = Ports::new();
    let server = ports.block_on(async {
        let server = Homeserver::new().await;
        server.mount_sso_and_password_flows().await;
        server
    });
    let cx = open_app(cx, &ports, server.address());
    wait_for(cx, "button continue with GitHub");
    assert!(is_shown(cx, "button continue with Kanidm"));
    assert!(is_shown(cx, "button use a password"));
    assert!(is_shown(cx, "button use another server"));
}

#[gpui::test]
fn a_server_with_no_way_in_says_so(cx: &mut gpui::TestAppContext) {
    let ports = Ports::new();
    let server = ports.block_on(async {
        let server = Homeserver::new().await;
        server.mount_no_oauth().await;
        server.mount_login_flows(json!([{ "type": "m.login.dummy" }])).await;
        server
    });
    let cx = open_app(cx, &ports, server.address());
    wait_for(
        cx,
        &format!(
            "error: can't sign in to {} It offers no way in that loaf supports.",
            server.name()
        ),
    );
    assert!(is_shown(cx, "button use another server"));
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
    wait_for(cx, "button use a password");
}

#[gpui::test]
fn a_long_server_name_fits_the_column(cx: &mut gpui::TestAppContext) {
    let ports = Ports::new();
    // Nothing listens on port 1, so the long address can't be reached.
    let home = format!("http://127.0.0.1:1/{}", "a".repeat(60));
    let cx = open_app(cx, &ports, home.clone());
    let banner = format!("error: can't reach {home} Check your connection, then try again.");
    wait_for(cx, &banner);
    let column = cx.debug_bounds("sign-in column").unwrap();
    assert!(column.size.width <= px(340.0), "{column:?}");
    let fits = |cx: &mut VisualTestContext, label: &str| {
        let bounds = cx.debug_bounds(Box::leak(label.to_owned().into_boxed_str())).unwrap();
        assert!(
            bounds.left() >= column.left() && bounds.right() <= column.right(),
            "{label}: {bounds:?}"
        );
    };
    fits(cx, &banner);

    click(cx, "button use another server");
    wait_for(cx, "field server");
    fits(cx, &format!("button back to {home} label"));
    let typed = format!("http://127.0.0.1:1/{}", "b".repeat(60));
    type_into(cx, "server", &typed);
    // The lookup waits for typing to pause, on the test clock.
    cx.executor().advance_clock(Duration::from_millis(400));
    // The lookup line is a hint while it looks and an error once it fails.
    let lines = [
        format!("field server hint: looking for {typed}"),
        format!("error: Can't reach {typed}. Check your connection, then try again."),
    ];
    let mut shown = None;
    wait_until(cx, |cx| {
        shown = lines.iter().find(|line| is_shown(cx, line)).cloned();
        shown.is_some()
    });
    if let Some(line) = shown {
        fits(cx, &line);
    }
}

#[gpui::test]
#[expect(clippy::arithmetic_side_effects, reason = "two pixel positions in a small window")]
fn a_column_that_fits_sits_in_the_middle_of_the_window(cx: &mut gpui::TestAppContext) {
    let ports = Ports::new();
    let server = ports.block_on(async {
        let server = Homeserver::new().await;
        server.mount_sso_and_password_flows().await;
        server
    });
    let cx = open_app(cx, &ports, server.address());
    wait_for(cx, "button use another server");
    let window = cx.update(|window, _| window.viewport_size());
    let column = cx.debug_bounds("sign-in column").unwrap();
    let last = cx.debug_bounds("button use another server").unwrap();
    // The column ends at its last button, as far from the window's bottom
    // as it starts from its top.
    assert_eq!(column.bottom(), last.bottom(), "{column:?}");
    assert_eq!(
        column.top() + column.bottom(),
        window.height,
        "{column:?} in {window:?}"
    );
}
