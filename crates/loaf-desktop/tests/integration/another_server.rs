//! Finding another server from the server field.

use core::time::Duration;

use gpui::{TestAppContext, VisualTestContext};

use loaf_core::session::DiscoverError;
use loaf_desktop::messages;
use tokio::time::timeout;

use crate::support::{
    HangingServer, Homeserver, Ports, button, click, error, field, field_hint, is_shown, open_app, type_into, wait_for,
};

/// A password-only server to start from.
fn start_password_server(ports: &Ports) -> Homeserver {
    ports.block_on(async {
        let home = Homeserver::new().await;
        home.mount_password_flow().await;
        home
    })
}

/// Opens the server field from `home`'s ways in.
fn open_server_field(cx: &mut TestAppContext, ports: &Ports, home: &Homeserver) -> &'static mut VisualTestContext {
    let cx = open_app(cx, ports, home.address());
    wait_for(cx, &button(messages::USE_ANOTHER_SERVER));
    click(cx, &button(messages::USE_ANOTHER_SERVER));
    wait_for(cx, &field(messages::SERVER));
    cx
}

#[gpui::test]
fn the_server_is_looked_up_once_typing_pauses(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let home = start_password_server(&ports);
    let other = start_password_server(&ports);
    let cx = open_server_field(cx, &ports, &home);
    let address = other.address();
    for end in [
        address.len().saturating_sub(2),
        address.len().saturating_sub(1),
        address.len(),
    ] {
        type_into(cx, messages::SERVER, address.get(..end).unwrap());
        cx.executor().advance_clock(Duration::from_millis(100));
        cx.run_until_parked();
        assert_eq!(ports.block_on(other.request_count()), 0, "looked up while typing");
    }
    cx.executor().advance_clock(Duration::from_millis(400));
    wait_for(cx, &field_hint(messages::SERVER, &messages::found(&other.name())));
    click(cx, &button(messages::CONTINUE));
    wait_for(cx, &button(messages::USE_A_PASSWORD));
}

#[gpui::test]
fn a_user_id_is_looked_up_on_its_server(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let home = start_password_server(&ports);
    let cx = open_server_field(cx, &ports, &home);
    type_into(cx, messages::SERVER, " @alice:127.0.0.1:1");
    cx.executor().advance_clock(Duration::from_millis(400));
    cx.run_until_parked();
    assert!(is_shown(
        cx,
        &field_hint(messages::SERVER, &messages::looking_for("127.0.0.1:1"))
    ));
}

#[gpui::test]
fn text_that_isnt_a_server_says_so(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let home = start_password_server(&ports);
    let cx = open_server_field(cx, &ports, &home);
    type_into(cx, messages::SERVER, "hello world");
    cx.executor().advance_clock(Duration::from_millis(400));
    wait_for(
        cx,
        &error(&messages::discover_error("hello world", &DiscoverError::NotAServer)),
    );
}

#[gpui::test]
fn a_slow_lookup_doesnt_replace_a_later_one(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let home = start_password_server(&ports);
    let (slow, fast) = ports.block_on(async {
        let fast = Homeserver::new().await;
        fast.mount_password_flow().await;
        (HangingServer::start().await, fast)
    });
    let cx = open_server_field(cx, &ports, &home);
    type_into(cx, messages::SERVER, slow.uri());
    cx.executor().advance_clock(Duration::from_millis(400));
    cx.run_until_parked();
    ports.block_on(slow.wait_for_request());
    type_into(cx, messages::SERVER, &fast.address());
    cx.executor().advance_clock(Duration::from_millis(400));
    let found = field_hint(messages::SERVER, &messages::found(&fast.name()));
    wait_for(cx, &found);
    // Dropped, the stale request closes at once; only a lookup kept alive
    // would hold it until the HTTP client's own 30 s timeout.
    ports
        .block_on(async { timeout(Duration::from_secs(5), slow.wait_for_abandoned_request()).await })
        .unwrap();
    cx.run_until_parked();
    assert!(is_shown(cx, &found));
}
