//! Signing in with a username and password.

use gpui::{TestAppContext, VisualTestContext};
use loaf_core::test_support::HeldResponse;
use serde_json::json;
use wiremock::Respond;

use crate::support::{Homeserver, Ports, click, is_shown, login_ok, matrix_error, open_app, type_into, wait_for};

/// Opens the password form on a password-only server answering `alice` and
/// `pw` with `response`.
fn open_password_form(
    cx: &mut TestAppContext,
    ports: &Ports,
    response: impl Respond + 'static,
) -> (Homeserver, &'static mut VisualTestContext) {
    let server = ports.block_on(async {
        let server = Homeserver::new().await;
        server.mount_password_flow().await;
        server.mount_password_answer("alice", "pw", response).await;
        server
    });
    let cx = open_app(cx, ports, server.address());
    wait_for(cx, "button use a password");
    click(cx, "button use a password");
    wait_for(cx, "button sign in");
    (server, cx)
}

#[gpui::test]
fn a_wrong_password_keeps_the_fields_and_focuses_the_password(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (server, cx) = open_password_form(cx, &ports, matrix_error(403, "M_FORBIDDEN", json!({})));
    type_into(cx, "username", "alice");
    type_into(cx, "password", "pw");
    click(cx, "button sign in");
    wait_for(
        cx,
        &format!("error: That password is wrong for @alice:{}.", server.name()),
    );
    assert!(is_shown(cx, "field username: alice"));
    assert!(is_shown(cx, "field password: pw"));
    // Typing lands in the password field.
    cx.simulate_input("x");
    assert!(is_shown(cx, "field password: pwx"));
}

#[gpui::test]
fn an_empty_username_says_so_and_focuses_it(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (_server, cx) = open_password_form(cx, &ports, login_ok());
    type_into(cx, "password", "pw");
    click(cx, "button sign in");
    wait_for(cx, "error: Enter your username.");
    cx.simulate_input("a");
    assert!(is_shown(cx, "field username: a"));
}

#[gpui::test]
fn a_rate_limit_counts_down(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let limited = matrix_error(429, "M_LIMIT_EXCEEDED", json!({ "retry_after_ms": 3000_u32 }));
    let (_server, cx) = open_password_form(cx, &ports, limited);
    type_into(cx, "username", "alice");
    type_into(cx, "password", "pw");
    click(cx, "button sign in");
    wait_for(cx, "button try again in 3s");
    assert!(is_shown(
        cx,
        "error: couldn't sign in Too many tries. Wait a moment, then try again."
    ));
}

#[gpui::test]
fn editing_during_the_countdown_doesnt_send_another_try(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let limited = matrix_error(429, "M_LIMIT_EXCEEDED", json!({ "retry_after_ms": 3000_u32 }));
    let (server, cx) = open_password_form(cx, &ports, limited);
    type_into(cx, "username", "alice");
    type_into(cx, "password", "pw");
    click(cx, "button sign in");
    wait_for(cx, "button try again in 3s");
    type_into(cx, "password", "pw2");
    click(cx, "button try again in 3s");
    cx.run_until_parked();
    assert!(is_shown(cx, "button try again in 3s"));
    assert_eq!(ports.block_on(server.login_count()), 1);
}

#[gpui::test]
fn signing_in_disables_the_button_until_it_finishes(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (login, held) = HeldResponse::new(login_ok());
    let (server, cx) = open_password_form(cx, &ports, held);
    type_into(cx, "username", "alice");
    type_into(cx, "password", "pw");
    click(cx, "button sign in");
    ports.block_on(login.wait_for_request());
    cx.run_until_parked();
    assert!(is_shown(cx, "button signing in"));
    click(cx, "button signing in");
    login.release();
    wait_for(cx, "button sign out");
    assert_eq!(ports.block_on(server.login_count()), 1);
}

#[gpui::test]
fn the_right_password_signs_in(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (_server, cx) = open_password_form(cx, &ports, login_ok());
    type_into(cx, "username", "alice");
    type_into(cx, "password", "pw");
    click(cx, "button sign in");
    wait_for(cx, "button sign out");
}
