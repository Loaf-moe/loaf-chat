//! Signing in with a username and password.

use core::time::Duration;

use gpui::{TestAppContext, VisualTestContext};
use loaf_core::session::{EmptyFields, PasswordError};
use loaf_core::test_support::HeldResponse;
use loaf_desktop::messages;
use serde_json::json;
use wiremock::Respond;

use crate::support::{
    Homeserver, Ports, button, click, error, error_banner, field_holding, is_shown, login_ok, matrix_error, open_app,
    type_into, wait_for,
};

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
    wait_for(cx, &button(messages::USE_A_PASSWORD));
    click(cx, &button(messages::USE_A_PASSWORD));
    wait_for(cx, &button(messages::SIGN_IN));
    (server, cx)
}

#[gpui::test]
fn a_wrong_password_keeps_the_fields_and_focuses_the_password(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (server, cx) = open_password_form(cx, &ports, matrix_error(403, "M_FORBIDDEN", json!({})));
    type_into(cx, messages::USERNAME, "alice");
    type_into(cx, messages::PASSWORD, "pw");
    click(cx, &button(messages::SIGN_IN));
    wait_for(
        cx,
        &error(&messages::password_error(
            &server.name(),
            &format!("@alice:{}", server.name()),
            &PasswordError::WrongPassword,
        )),
    );
    assert!(is_shown(cx, &field_holding(messages::USERNAME, "alice")));
    assert!(is_shown(cx, &field_holding(messages::PASSWORD, "pw")));
    // Typing lands in the password field.
    cx.simulate_input("x");
    assert!(is_shown(cx, &field_holding(messages::PASSWORD, "pwx")));
}

#[gpui::test]
fn an_empty_username_says_so_and_focuses_it(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (server, cx) = open_password_form(cx, &ports, login_ok());
    type_into(cx, messages::PASSWORD, "pw");
    click(cx, &button(messages::SIGN_IN));
    let empty = PasswordError::Empty(EmptyFields::Username);
    wait_for(cx, &error(&messages::password_error(&server.name(), "", &empty)));
    cx.simulate_input("a");
    assert!(is_shown(cx, &field_holding(messages::USERNAME, "a")));
}

#[gpui::test]
fn a_rate_limit_counts_down(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let limited = matrix_error(429, "M_LIMIT_EXCEEDED", json!({ "retry_after_ms": 3000_u32 }));
    let (server, cx) = open_password_form(cx, &ports, limited);
    type_into(cx, messages::USERNAME, "alice");
    type_into(cx, messages::PASSWORD, "pw");
    click(cx, &button(messages::SIGN_IN));
    wait_for(cx, &button(&messages::try_again_in(3)));
    let rate_limit = PasswordError::RateLimited {
        retry_after: Duration::from_secs(3),
    };
    let cause = messages::password_error(&server.name(), "alice", &rate_limit);
    assert!(is_shown(cx, &error_banner(messages::COULDNT_SIGN_IN, &cause)));
}

#[gpui::test]
fn editing_during_the_countdown_doesnt_send_another_try(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let limited = matrix_error(429, "M_LIMIT_EXCEEDED", json!({ "retry_after_ms": 3000_u32 }));
    let (server, cx) = open_password_form(cx, &ports, limited);
    type_into(cx, messages::USERNAME, "alice");
    type_into(cx, messages::PASSWORD, "pw");
    click(cx, &button(messages::SIGN_IN));
    wait_for(cx, &button(&messages::try_again_in(3)));
    type_into(cx, messages::PASSWORD, "pw2");
    click(cx, &button(&messages::try_again_in(3)));
    cx.run_until_parked();
    assert!(is_shown(cx, &button(&messages::try_again_in(3))));
    assert_eq!(ports.block_on(server.login_count()), 1);
}

#[gpui::test]
fn signing_in_disables_the_button_until_it_finishes(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (login, held) = HeldResponse::new(login_ok());
    let (server, cx) = open_password_form(cx, &ports, held);
    type_into(cx, messages::USERNAME, "alice");
    type_into(cx, messages::PASSWORD, "pw");
    click(cx, &button(messages::SIGN_IN));
    ports.block_on(login.wait_for_request());
    cx.run_until_parked();
    assert!(is_shown(cx, &button(messages::SIGNING_IN)));
    click(cx, &button(messages::SIGNING_IN));
    login.release();
    wait_for(cx, &button(messages::SIGN_OUT));
    assert_eq!(ports.block_on(server.login_count()), 1);
}

#[gpui::test]
fn the_right_password_signs_in(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (_server, cx) = open_password_form(cx, &ports, login_ok());
    type_into(cx, messages::USERNAME, "alice");
    type_into(cx, messages::PASSWORD, "pw");
    click(cx, &button(messages::SIGN_IN));
    wait_for(cx, &button(messages::SIGN_OUT));
}
