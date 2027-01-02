//! Opening on a server: its ways in, no way in, and no answer.

use loaf_core::session::{DiscoverError, Unreachable};
use loaf_desktop::messages;
use matrix_sdk::test_utils::mocks::MatrixMockServer;
use serde_json::json;
use wiremock::matchers::{method, path};
use wiremock::{Mock, ResponseTemplate};

use core::time::Duration;

use gpui::{VisualTestContext, px};

use crate::support::{
    Homeserver, Ports, bounds, button, click, error, error_banner, field, field_hint, is_shown, open_app, type_into,
    wait_for, wait_until,
};

#[gpui::test]
fn opens_on_the_servers_ways_in(cx: &mut gpui::TestAppContext) {
    let ports = Ports::new();
    let server = ports.block_on(async {
        let server = Homeserver::new().await;
        server.mount_sso_and_password_flows().await;
        server
    });
    let cx = open_app(cx, &ports, server.address());
    wait_for(cx, &button(&messages::continue_with("GitHub")));
    assert!(is_shown(cx, &button(&messages::continue_with("Kanidm"))));
    assert!(is_shown(cx, &button(messages::USE_A_PASSWORD)));
    assert!(is_shown(cx, &button(messages::USE_ANOTHER_SERVER)));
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
        &error_banner(&messages::cant_sign_in_to(&server.name()), messages::OFFERS_NO_WAY_IN),
    );
    assert!(is_shown(cx, &button(messages::USE_ANOTHER_SERVER)));
}

#[gpui::test]
fn try_again_finds_a_server_that_wasnt_answering(cx: &mut gpui::TestAppContext) {
    let ports = Ports::new();
    // Nothing answers `/versions` yet, so the first discovery fails.
    let mock = ports.block_on(MatrixMockServer::new());
    let cx = open_app(cx, &ports, mock.uri());
    wait_for(cx, &button(messages::TRY_AGAIN));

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
    click(cx, &button(messages::TRY_AGAIN));
    wait_for(cx, &button(messages::USE_A_PASSWORD));
}

#[gpui::test]
fn a_long_server_name_fits_the_column(cx: &mut gpui::TestAppContext) {
    let ports = Ports::new();
    // Nothing listens on port 1, so the long address can't be reached.
    let home = format!("http://127.0.0.1:1/{}", "a".repeat(60));
    let cx = open_app(cx, &ports, home.clone());
    let messages::BannerText { title, body } =
        messages::BannerText::for_discover(&home, &DiscoverError::CouldntReach(Unreachable::Connect));
    let banner = error_banner(&title, &body);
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

    click(cx, &button(messages::USE_ANOTHER_SERVER));
    wait_for(cx, &field(messages::SERVER));
    fits(cx, &format!("{} label", button(&messages::back_to(&home))));
    let typed = format!("http://127.0.0.1:1/{}", "b".repeat(60));
    type_into(cx, messages::SERVER, &typed);
    // The lookup waits for typing to pause, on the test clock.
    cx.executor().advance_clock(Duration::from_millis(400));
    // The lookup line is a hint while it looks and an error once it fails.
    let lines = [
        field_hint(messages::SERVER, &messages::looking_for(&typed)),
        error(&messages::discover_error(
            &typed,
            &DiscoverError::CouldntReach(Unreachable::Connect),
        )),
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
    wait_for(cx, &button(messages::USE_ANOTHER_SERVER));
    let window = cx.update(|window, _| window.viewport_size());
    let column = cx.debug_bounds("sign-in column").unwrap();
    let last = bounds(cx, &button(messages::USE_ANOTHER_SERVER));
    // The column ends at its last button, as far from the window's bottom
    // as it starts from its top.
    assert_eq!(column.bottom(), last.bottom(), "{column:?}");
    assert_eq!(
        column.top() + column.bottom(),
        window.height,
        "{column:?} in {window:?}"
    );
}
