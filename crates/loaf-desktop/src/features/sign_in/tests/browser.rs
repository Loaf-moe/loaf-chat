//! The sign-in screen's browser step.

use alloc::sync::Arc;

use gpui::{Entity, Modifiers, TestAppContext, VisualTestContext};
use loaf_core::ports::auth_browser::AuthBrowserError;
use loaf_core::session::SessionState;
use url::Url;

use super::super::{Screen, SignInScreen};
use super::{sso_and_password, wait_for};
use crate::bridge::Bridge;
use crate::test_support::{Homeserver, Ports, REDIRECT, Step, eventually, sign_in_window};

fn click(cx: &mut VisualTestContext, selector: &'static str) {
    let bounds = cx.debug_bounds(selector).unwrap();
    cx.simulate_click(bounds.center(), Modifiers::none());
}

/// The choices of an SSO server whose browser follows `steps`.
fn choices<'cx>(
    cx: &'cx mut TestAppContext,
    ports: &Ports,
    steps: Vec<Step>,
) -> (Homeserver, Entity<SignInScreen>, &'cx mut VisualTestContext) {
    for step in steps {
        ports.browser.then(step);
    }
    let server = ports.block_on(async {
        let server = sso_and_password().await;
        server.accepts_login_token().await;
        server
    });
    let (screen, cx) = sign_in_window(cx, ports, server.address());
    wait_for(cx, &screen, |screen| matches!(screen, Screen::Choose { .. }));
    (server, screen, cx)
}

/// What the choices show, if the screen is on them.
#[derive(Debug, PartialEq, Eq)]
enum Choices {
    /// Not on the choices.
    Elsewhere,
    /// On them, with no error.
    Clean,
    /// On them, showing an error.
    Error(String),
}

fn choose_error(cx: &mut VisualTestContext, screen: &Entity<SignInScreen>) -> Choices {
    cx.read(|cx| match screen.read(cx).screen() {
        Screen::Choose { error: Some(error), .. } => Choices::Error(error.clone()),
        Screen::Choose { error: None, .. } => Choices::Clean,
        _ => Choices::Elsewhere,
    })
}

#[gpui::test]
fn browser_shows_finish(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (_server, screen, cx) = choices(cx, &ports, vec![Step::Hold]);
    click(cx, "button continue with GitHub");
    wait_for(cx, &screen, |screen| matches!(screen, Screen::Browser { .. }));
    assert!(cx.debug_bounds("button cancel").is_some());
}

#[gpui::test]
fn cancel_returns_to_choose(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (_server, screen, cx) = choices(cx, &ports, vec![Step::Hold]);
    click(cx, "button continue with GitHub");
    eventually(cx, |_| ports.browser.opened() == 1);
    click(cx, "button cancel");
    assert_eq!(choose_error(cx, &screen), Choices::Clean);
    eventually(cx, |_| ports.browser.drops() == 1);
}

#[gpui::test]
fn cancelled_result_returns_silently(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (_server, screen, cx) = choices(cx, &ports, vec![Step::Answer(Err(AuthBrowserError::Cancelled))]);
    click(cx, "button continue with GitHub");
    eventually(cx, |cx| {
        choose_error(cx, &screen) == Choices::Clean && ports.browser.opened() == 1
    });
}

#[gpui::test]
fn unfinished_provider_shows_error(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let no_token = Url::parse(REDIRECT).unwrap();
    let (_server, screen, cx) = choices(cx, &ports, vec![Step::Answer(Ok(no_token))]);
    click(cx, "button continue with GitHub");
    eventually(cx, |cx| matches!(choose_error(cx, &screen), Choices::Error(_)));
    assert_eq!(
        choose_error(cx, &screen),
        Choices::Error("GitHub didn't finish signing you in. try again?".to_owned())
    );
}

#[gpui::test]
fn double_press_starts_one(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (_server, _screen, cx) = choices(cx, &ports, vec![Step::Hold, Step::Hold]);
    let bounds = cx.debug_bounds("button continue with GitHub").unwrap();
    cx.simulate_click(bounds.center(), Modifiers::none());
    // The press gives way to "finish in your browser" at once: a second
    // press finds no button to press.
    assert!(cx.debug_bounds("button continue with GitHub").is_none());
    cx.simulate_click(bounds.center(), Modifiers::none());
    eventually(cx, |_| ports.browser.opened() == 1);
    // Cancelling drops the one live browser step; a second would show as a
    // second open or a second drop.
    click(cx, "button cancel");
    eventually(cx, |_| ports.browser.drops() == 1);
    assert_eq!(ports.browser.opened(), 1);
}

#[gpui::test]
fn sso_success_signs_in(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let callback = Url::parse(&format!("{REDIRECT}?loginToken=token")).unwrap();
    let (_server, _screen, cx) = choices(cx, &ports, vec![Step::Answer(Ok(callback))]);
    click(cx, "button continue with GitHub");
    let session = cx.read(|cx| Arc::clone(cx.global::<Bridge>().core().session()));
    eventually(cx, |_| matches!(session.state().get(), SessionState::SignedIn { .. }));
}
