//! Signing in through the system browser.

use gpui::{TestAppContext, VisualTestContext};
use loaf_core::fakes::ScriptedAuthBrowser;
use loaf_core::ports::auth_browser::AuthBrowserError;
use loaf_core::session::BrowserError;
use loaf_desktop::messages;
use url::Url;

use crate::support::{
    Homeserver, Ports, REDIRECT, bounds, button, click, error_banner, is_shown, open_app, wait_for, wait_until,
};

/// The ways in of an SSO server, its browser scripted by `script`.
fn open_choices(
    cx: &mut TestAppContext,
    ports: &Ports,
    script: impl FnOnce(&ScriptedAuthBrowser),
) -> (Homeserver, &'static mut VisualTestContext) {
    script(&ports.browser);
    let server = ports.block_on(async {
        let server = Homeserver::new().await;
        server.mount_sso_and_password_flows().await;
        server.mount_login_token_login().await;
        server
    });
    let cx = open_app(cx, ports, server.address());
    wait_for(cx, &button(&messages::continue_with("GitHub")));
    (server, cx)
}

#[gpui::test]
fn an_open_browser_shows_finish_in_your_browser(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (_server, cx) = open_choices(cx, &ports, ScriptedAuthBrowser::hold);
    click(cx, &button(&messages::continue_with("GitHub")));
    wait_for(cx, &button(messages::CANCEL));
}

#[gpui::test]
fn cancel_closes_the_browser_and_goes_back(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (_server, cx) = open_choices(cx, &ports, ScriptedAuthBrowser::hold);
    click(cx, &button(&messages::continue_with("GitHub")));
    wait_until(cx, |_| ports.browser.pages_opened() == 1);
    click(cx, &button(messages::CANCEL));
    wait_for(cx, &button(&messages::continue_with("GitHub")));
    assert!(!is_shown(cx, "error"));
    wait_until(cx, |_| ports.browser.pages_dropped() == 1);
}

#[gpui::test]
fn a_browser_the_person_closed_goes_back_quietly(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (_server, cx) = open_choices(cx, &ports, |browser| {
        browser.answer_next(|_| Err(AuthBrowserError::Cancelled));
    });
    click(cx, &button(&messages::continue_with("GitHub")));
    wait_until(cx, |cx| {
        ports.browser.pages_opened() == 1 && is_shown(cx, &button(&messages::continue_with("GitHub")))
    });
    assert!(!is_shown(cx, "error"));
}

#[gpui::test]
fn a_provider_that_didnt_finish_says_so(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (server, cx) = open_choices(cx, &ports, |browser| {
        browser.answer_next(|_| Ok(Url::parse(REDIRECT).unwrap()));
    });
    click(cx, &button(&messages::continue_with("GitHub")));
    let cause = messages::browser_error(&server.name(), "GitHub", &BrowserError::ProviderDidntFinish).unwrap();
    wait_for(cx, &error_banner(messages::COULDNT_SIGN_IN, &cause));
}

#[gpui::test]
fn a_double_press_opens_one_browser(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (_server, cx) = open_choices(cx, &ports, |browser| {
        browser.hold();
        browser.hold();
    });
    let middle = bounds(cx, &button(&messages::continue_with("GitHub"))).center();
    cx.simulate_click(middle, gpui::Modifiers::none());
    // The press gives way to "finish in your browser" at once: a second
    // press finds no button to press.
    assert!(!is_shown(cx, &button(&messages::continue_with("GitHub"))));
    cx.simulate_click(middle, gpui::Modifiers::none());
    wait_until(cx, |_| ports.browser.pages_opened() == 1);
    // Cancelling drops the one live browser step; a second would show as a
    // second open or a second drop.
    click(cx, &button(messages::CANCEL));
    wait_until(cx, |_| ports.browser.pages_dropped() == 1);
    assert_eq!(ports.browser.pages_opened(), 1);
}

#[gpui::test]
fn sso_signs_in(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let (_server, cx) = open_choices(cx, &ports, |browser| {
        browser.answer_next(|_| Ok(Url::parse(&format!("{REDIRECT}?loginToken=token")).unwrap()));
    });
    click(cx, &button(&messages::continue_with("GitHub")));
    wait_for(cx, &button(messages::SIGN_OUT));
}
