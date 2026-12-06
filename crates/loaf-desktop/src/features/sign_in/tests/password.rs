//! The sign-in screen's password step.

use alloc::sync::Arc;
use core::time::Duration;

use gpui::{AppContext as _, Entity, Focusable as _, Modifiers, TestAppContext, VisualTestContext};
use gpui_component::input::InputState;
use loaf_core::session::SessionState;
use serde_json::json;
use wiremock::Respond;

use super::super::countdown::Countdown;
use super::super::{Screen, SignInScreen};
use super::wait_for;
use crate::bridge::Bridge;
use crate::test_support::{HeldResponse, Homeserver, Ports, eventually, login_ok, matrix_error, sign_in_window};

fn click(cx: &mut VisualTestContext, selector: &'static str) {
    let bounds = cx.debug_bounds(selector).unwrap();
    cx.simulate_click(bounds.center(), Modifiers::none());
}

/// Opens the password form on a password-only server answering `alice`
/// and `pw` with `response`.
fn password_form<'cx>(
    cx: &'cx mut TestAppContext,
    ports: &Ports,
    response: impl Respond + 'static,
) -> (Homeserver, Entity<SignInScreen>, &'cx mut VisualTestContext) {
    let server = ports.block_on(async {
        let server = Homeserver::new().await;
        server.offers_password().await;
        server.answers_password("alice", "pw", response).await;
        server
    });
    let (screen, cx) = sign_in_window(cx, ports, server.address());
    wait_for(cx, &screen, |screen| matches!(screen, Screen::Choose { .. }));
    click(cx, "button use a username and password");
    wait_for(cx, &screen, |screen| matches!(screen, Screen::Password(_)));
    (server, screen, cx)
}

/// The form's two fields.
fn fields(cx: &mut VisualTestContext, screen: &Entity<SignInScreen>) -> (Entity<InputState>, Entity<InputState>) {
    cx.read(|cx| match screen.read(cx).screen() {
        Screen::Password(form) => (form.username.clone(), form.password.clone()),
        _ => panic!("not on the password form"),
    })
}

fn type_in(cx: &mut VisualTestContext, field: &Entity<InputState>, text: &'static str) {
    field.update_in(cx, |field, window, cx| field.set_value(text, window, cx));
}

fn form_error(cx: &mut VisualTestContext, screen: &Entity<SignInScreen>) -> Option<String> {
    cx.read(|cx| match screen.read(cx).screen() {
        Screen::Password(form) => form.error.clone(),
        _ => None,
    })
}

#[gpui::test]
fn countdown_ticks(cx: &mut TestAppContext) {
    let countdown = cx.new(|cx| Countdown::start(3, cx));
    let label = |cx: &mut TestAppContext| cx.read(|cx| countdown.read(cx).label());
    assert_eq!(label(cx).as_deref(), Some("try again in 3s"));
    cx.executor().advance_clock(Duration::from_secs(1));
    assert_eq!(label(cx).as_deref(), Some("try again in 2s"));
    cx.executor().advance_clock(Duration::from_secs(1));
    assert_eq!(label(cx).as_deref(), Some("try again in 1s"));
    cx.executor().advance_clock(Duration::from_secs(1));
    assert_eq!(label(cx), None);
}

#[gpui::test]
fn wrong_password_keeps_fields(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (_server, screen, cx) = password_form(cx, &ports, matrix_error(403, "M_FORBIDDEN", json!({})));
    let (username, password) = fields(cx, &screen);
    type_in(cx, &username, "alice");
    type_in(cx, &password, "pw");
    click(cx, "button sign in");
    eventually(cx, |cx| form_error(cx, &screen).is_some());
    assert_eq!(
        form_error(cx, &screen).as_deref(),
        Some("that username and password don't match")
    );
    assert_eq!(cx.read(|cx| username.read(cx).value()), "alice");
    assert_eq!(cx.read(|cx| password.read(cx).value()), "pw");
    let focused = cx.update(|window, cx| password.read(cx).focus_handle(cx).is_focused(window));
    assert!(focused);
}

#[gpui::test]
fn empty_username_focuses_username(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (_server, screen, cx) = password_form(cx, &ports, login_ok());
    let (username, password) = fields(cx, &screen);
    type_in(cx, &password, "pw");
    click(cx, "button sign in");
    eventually(cx, |cx| form_error(cx, &screen).is_some());
    assert_eq!(form_error(cx, &screen).as_deref(), Some("enter your username"));
    let focused = cx.update(|window, cx| username.read(cx).focus_handle(cx).is_focused(window));
    assert!(focused);
}

#[gpui::test]
fn rate_limited_counts_down(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let limited = matrix_error(429, "M_LIMIT_EXCEEDED", json!({ "retry_after_ms": 3000_u32 }));
    let (_server, screen, cx) = password_form(cx, &ports, limited);
    let (username, password) = fields(cx, &screen);
    type_in(cx, &username, "alice");
    type_in(cx, &password, "pw");
    click(cx, "button sign in");
    eventually(cx, |cx| cx.debug_bounds("button try again in 3s").is_some());
    assert_eq!(
        form_error(cx, &screen).as_deref(),
        Some("too many tries, so take a breather")
    );
}

#[gpui::test]
fn editing_during_countdown_stays_disabled(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let limited = matrix_error(429, "M_LIMIT_EXCEEDED", json!({ "retry_after_ms": 3000_u32 }));
    let (server, screen, cx) = password_form(cx, &ports, limited);
    let (username, password) = fields(cx, &screen);
    type_in(cx, &username, "alice");
    type_in(cx, &password, "pw");
    click(cx, "button sign in");
    eventually(cx, |cx| cx.debug_bounds("button try again in 3s").is_some());
    type_in(cx, &password, "pw2");
    click(cx, "button try again in 3s");
    cx.run_until_parked();
    assert!(cx.debug_bounds("button try again in 3s").is_some());
    let logins = ports.block_on(server.logins());
    assert_eq!(logins, 1);
}

#[gpui::test]
fn running_disables_controls(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (login, held) = HeldResponse::new(login_ok());
    let (server, screen, cx) = password_form(cx, &ports, held);
    let (username, password) = fields(cx, &screen);
    type_in(cx, &username, "alice");
    type_in(cx, &password, "pw");
    click(cx, "button sign in");
    ports.block_on(login.arrived());
    cx.run_until_parked();
    assert!(cx.debug_bounds("button signing in…").is_some());
    click(cx, "button signing in…");
    login.release();
    let session = cx.read(|cx| Arc::clone(cx.global::<Bridge>().core().session()));
    eventually(cx, |_| matches!(session.state().get(), SessionState::SignedIn { .. }));
    assert_eq!(ports.block_on(server.logins()), 1);
}

#[gpui::test]
fn password_success_signs_in(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (_server, screen, cx) = password_form(cx, &ports, login_ok());
    let (username, password) = fields(cx, &screen);
    type_in(cx, &username, "alice");
    type_in(cx, &password, "pw");
    click(cx, "button sign in");
    let session = cx.read(|cx| Arc::clone(cx.global::<Bridge>().core().session()));
    eventually(cx, |_| matches!(session.state().get(), SessionState::SignedIn { .. }));
}
