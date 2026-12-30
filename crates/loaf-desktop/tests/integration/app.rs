//! The window follows the session: a stored session opens signed in, and
//! signing in or out anywhere swaps the page.

use alloc::sync::Arc;

use gpui::TestAppContext;
use loaf_core::rooms::RequiredFeature;
use loaf_core::session::SessionState;
use loaf_desktop::Bridge;
use loaf_desktop::messages;
use loaf_desktop::refocus;
#[cfg(target_os = "macos")]
use loaf_desktop::{Failure, init, open_window};

#[cfg(target_os = "macos")]
use crate::support::platform_system;
use crate::support::{Homeserver, Ports, button, click, error_banner, is_shown, open_app, wait_for};

/// A password server that takes alice and lets her sign out.
fn start_server(ports: &Ports) -> Homeserver {
    ports.block_on(async {
        let server = Homeserver::new().await;
        server.mount_password_flow().await;
        server.mount_password_login("alice", "pw").await;
        server.mount_logout().await;
        server
    })
}

#[gpui::test]
fn a_stored_session_opens_signed_in(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let server = start_server(&ports);
    ports.store_session(&server);
    let cx = open_app(cx, &ports, server.address());
    // The mock server signs alice in as @alice:example.org, and has no
    // sliding sync: the first-sync page says so.
    wait_for(
        cx,
        &error_banner(
            &messages::cant_sync_with("example.org"),
            &messages::lacks_feature("example.org", RequiredFeature::SimplifiedSlidingSync),
        ),
    );
    assert!(is_shown(cx, &button(messages::SIGN_OUT)));
}

#[gpui::test]
fn sign_out_returns_to_sign_in(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let server = start_server(&ports);
    ports.store_session(&server);
    let cx = open_app(cx, &ports, server.address());
    wait_for(cx, &button(messages::SIGN_OUT));
    click(cx, &button(messages::SIGN_OUT));
    wait_for(cx, &button(messages::USE_A_PASSWORD));
}

#[gpui::test]
fn the_window_follows_a_session_changed_outside_it(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let server = start_server(&ports);
    let cx = open_app(cx, &ports, server.address());
    wait_for(cx, &button(messages::USE_A_PASSWORD));

    let session = cx.read(|cx| Arc::clone(cx.global::<Bridge>().core().session()));
    let SessionState::SignedOut(signed_out) = session.state().get() else {
        panic!("signed in already");
    };
    let address = server.address();
    ports.block_on(async move {
        let server = signed_out.discover(&address).await.unwrap();
        server.password_sign_in().unwrap().sign_in("alice", "pw").await.unwrap();
    });
    wait_for(cx, &button(messages::SIGN_OUT));

    let SessionState::SignedIn(account) = session.state().get() else {
        panic!("not signed in");
    };
    ports.block_on(account.sign_out());
    wait_for(cx, &button(messages::USE_A_PASSWORD));
}

#[cfg(target_os = "macos")]
#[gpui::test]
fn the_sign_in_page_has_the_window_chrome(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let server = start_server(&ports);
    let cx = open_app(cx, &ports, server.address());
    wait_for(cx, &button(messages::USE_A_PASSWORD));
    assert!(is_shown(cx, "window chrome"));
}

#[cfg(target_os = "macos")]
#[gpui::test]
fn the_failure_face_has_the_window_chrome(cx: &mut TestAppContext) {
    let failure = Failure {
        heading: messages::LOAF_COULDNT_START.to_owned(),
        detail: "why".to_owned(),
    };
    cx.update(|cx| {
        init(cx);
        open_window(Err(failure), platform_system(), "loaf.moe".to_owned(), cx);
    });
    let window = cx.update(|cx| cx.windows().first().copied()).unwrap();
    let cx = gpui::VisualTestContext::from_window(window, cx).into_mut();
    wait_for(cx, &button(messages::TRY_AGAIN));
    assert!(is_shown(cx, "window chrome"));
    assert!(is_shown(
        cx,
        &format!("start failure {}: why", messages::LOAF_COULDNT_START)
    ));
}

#[gpui::test]
fn refocus_brings_the_window_forward(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let server = start_server(&ports);
    let cx = open_app(cx, &ports, server.address());
    cx.deactivate_window();
    // Outside the window's own update, as the platform calls it.
    cx.update(|_, cx| cx.defer(refocus));
    cx.run_until_parked();
    assert!(cx.update(|window, _| window.is_window_active()));
}
