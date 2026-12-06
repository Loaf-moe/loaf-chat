//! The sign-in screen's another server step.

use alloc::rc::Rc;
use core::time::Duration;
use std::thread::sleep;

use gpui::{Entity, Modifiers, TestAppContext, VisualTestContext};
use gpui_component::input::InputState;
use matrix_sdk::test_utils::mocks::MatrixMockServer;
use serde_json::json;
use wiremock::matchers::{method, path};
use wiremock::{Mock, ResponseTemplate};

use super::super::server_entry::Lookup;
use super::super::{Screen, SignInScreen};
use super::wait_for;
use crate::bridge::Bridge;
use crate::test_support::{Homeserver, Ports, eventually, sign_in_window, signed_out};

fn click(cx: &mut VisualTestContext, selector: &'static str) {
    let bounds = cx.debug_bounds(selector).unwrap();
    cx.simulate_click(bounds.center(), Modifiers::none());
}

/// Opens the server field from the first server's choices.
fn server_field<'cx>(
    cx: &'cx mut TestAppContext,
    ports: &Ports,
    home: &Homeserver,
) -> (Entity<SignInScreen>, Entity<InputState>, &'cx mut VisualTestContext) {
    let (screen, cx) = sign_in_window(cx, ports, home.address());
    wait_for(cx, &screen, |screen| matches!(screen, Screen::Choose { .. }));
    click(cx, "button use another server");
    wait_for(cx, &screen, |screen| matches!(screen, Screen::ServerEntry(_)));
    let field = cx.read(|cx| match screen.read(cx).screen() {
        Screen::ServerEntry(entry) => entry.field.clone(),
        _ => panic!("not on the server field"),
    });
    (screen, field, cx)
}

/// Select all, then delete, as gpui-component binds it on each OS.
#[cfg(target_os = "macos")]
const CLEAR_FIELD: &str = "cmd-a backspace";
/// Select all, then delete, as gpui-component binds it on each OS.
#[cfg(target_os = "linux")]
const CLEAR_FIELD: &str = "ctrl-a backspace";

/// Replaces the field's text the way a person does: select all, type.
fn type_in(cx: &mut VisualTestContext, field: &Entity<InputState>, text: &str) {
    field.update_in(cx, |field, window, cx| field.focus(window, cx));
    cx.simulate_keystrokes(CLEAR_FIELD);
    cx.simulate_input(text);
}

fn lookup<T>(cx: &mut VisualTestContext, screen: &Entity<SignInScreen>, read: impl Fn(&Lookup) -> T) -> T {
    cx.read(|cx| match screen.read(cx).screen() {
        Screen::ServerEntry(entry) => read(&entry.lookup),
        _ => panic!("not on the server field"),
    })
}

#[gpui::test]
fn debounces_then_discovers(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (home, other) = ports.block_on(async {
        let home = Homeserver::new().await;
        home.offers_password().await;
        let other = Homeserver::new().await;
        other.offers_password().await;
        (home, other)
    });
    let (screen, field, cx) = server_field(cx, &ports, &home);
    let address = other.address();
    let typing = [
        address.len().saturating_sub(2),
        address.len().saturating_sub(1),
        address.len(),
    ];
    for end in typing {
        type_in(cx, &field, address.get(..end).unwrap());
        cx.executor().advance_clock(Duration::from_millis(100));
        cx.run_until_parked();
        assert!(lookup(cx, &screen, |lookup| matches!(lookup, Lookup::Waiting { .. })));
    }
    cx.executor().advance_clock(Duration::from_millis(400));
    eventually(cx, |cx| {
        lookup(cx, &screen, |lookup| matches!(lookup, Lookup::Found { .. }))
    });
    let found = lookup(cx, &screen, |lookup| match lookup {
        Lookup::Found { server, prefill: _ } => server.name().to_owned(),
        _ => String::new(),
    });
    assert_eq!(found, other.address().trim_start_matches("http://"));
    click(cx, "button continue");
    wait_for(cx, &screen, |screen| matches!(screen, Screen::Choose { .. }));
}

#[gpui::test]
fn user_id_names_its_server(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let home = ports.block_on(async {
        let home = Homeserver::new().await;
        home.offers_password().await;
        home
    });
    let (screen, field, cx) = server_field(cx, &ports, &home);
    type_in(cx, &field, " @alice:127.0.0.1:1\n");
    cx.executor().advance_clock(Duration::from_millis(400));
    cx.run_until_parked();
    let host = lookup(cx, &screen, |lookup| match lookup {
        Lookup::Looking { host, _task: _ } => Some(host.clone()),
        _ => None,
    });
    assert_eq!(host.as_deref(), Some("127.0.0.1:1"));
}

#[gpui::test]
fn found_user_id_prefills_username(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let home = ports.block_on(async {
        let home = Homeserver::new().await;
        home.offers_password().await;
        home
    });
    let (screen, _field, cx) = server_field(cx, &ports, &home);
    let signed_out = cx.read(|cx| signed_out(cx.global::<Bridge>()));
    let address = home.address();
    let server = ports.block_on(async move { signed_out.discover(&address).await.unwrap() });
    screen.update(cx, |screen, cx| {
        screen.lookup_found(Rc::new(server), Some("@alice:example.org".to_owned()), cx);
    });
    click(cx, "button continue");
    click(cx, "button use a username and password");
    cx.run_until_parked();
    let username = cx.read(|cx| match screen.read(cx).screen() {
        Screen::Password(form) => form.username.read(cx).value().to_string(),
        _ => String::new(),
    });
    assert_eq!(username, "@alice:example.org");
}

#[gpui::test]
fn not_a_server_says_so(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let home = ports.block_on(async {
        let home = Homeserver::new().await;
        home.offers_password().await;
        home
    });
    let (screen, field, cx) = server_field(cx, &ports, &home);
    type_in(cx, &field, "hello world");
    cx.executor().advance_clock(Duration::from_millis(400));
    eventually(cx, |cx| {
        lookup(cx, &screen, |lookup| matches!(lookup, Lookup::Failed(_)))
    });
    let message = lookup(cx, &screen, |lookup| match lookup {
        Lookup::Failed(message) => message.clone(),
        _ => String::new(),
    });
    assert_eq!(message, "that doesn't look like a server");
}

#[gpui::test]
fn stale_lookup_is_dropped(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (home, slow, fast) = ports.block_on(async {
        let home = Homeserver::new().await;
        home.offers_password().await;
        let slow = MatrixMockServer::new().await;
        Mock::given(method("GET"))
            .and(path("/_matrix/client/versions"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(json!({ "versions": ["v1.15"] }))
                    .set_delay(Duration::from_secs(2)),
            )
            .mount(&slow)
            .await;
        let fast = Homeserver::new().await;
        fast.offers_password().await;
        (home, slow, fast)
    });
    let (screen, field, cx) = server_field(cx, &ports, &home);
    type_in(cx, &field, &slow.uri());
    cx.executor().advance_clock(Duration::from_millis(400));
    cx.run_until_parked();
    type_in(cx, &field, &fast.address());
    cx.executor().advance_clock(Duration::from_millis(400));
    eventually(cx, |cx| {
        lookup(cx, &screen, |lookup| matches!(lookup, Lookup::Found { .. }))
    });
    sleep(Duration::from_millis(2500));
    cx.run_until_parked();
    let found = lookup(cx, &screen, |lookup| match lookup {
        Lookup::Found { server, prefill: _ } => server.name().to_owned(),
        _ => String::new(),
    });
    assert_eq!(found, fast.address().trim_start_matches("http://"));
}
