//! The window follows the session: a stored session opens signed in, and
//! signing in or out anywhere swaps the page.

use alloc::sync::Arc;

use gpui::TestAppContext;
use loaf_core::session::SessionState;
use loaf_desktop::Bridge;
use loaf_desktop::refocus;
#[cfg(target_os = "macos")]
use loaf_desktop::{Failure, init, open_window};

use crate::support::{Homeserver, Ports, click, is_shown, open_app, wait_for};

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
        "error: can't sync with example.org example.org doesn't support Simplified Sliding Sync (MSC4186).",
    );
    assert!(is_shown(cx, "button sign out"));
}

#[gpui::test]
fn sign_out_returns_to_sign_in(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let server = start_server(&ports);
    ports.store_session(&server);
    let cx = open_app(cx, &ports, server.address());
    wait_for(cx, "button sign out");
    click(cx, "button sign out");
    wait_for(cx, "button use a password");
}

#[gpui::test]
fn the_window_follows_a_session_changed_outside_it(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let server = start_server(&ports);
    let cx = open_app(cx, &ports, server.address());
    wait_for(cx, "button use a password");

    let session = cx.read(|cx| Arc::clone(cx.global::<Bridge>().core().session()));
    let SessionState::SignedOut(signed_out) = session.state().get() else {
        panic!("signed in already");
    };
    let address = server.address();
    ports.block_on(async move {
        let server = signed_out.discover(&address).await.unwrap();
        server.password_sign_in().unwrap().sign_in("alice", "pw").await.unwrap();
    });
    wait_for(cx, "button sign out");

    let SessionState::SignedIn(account) = session.state().get() else {
        panic!("not signed in");
    };
    ports.block_on(account.sign_out());
    wait_for(cx, "button use a password");
}

#[cfg(target_os = "macos")]
#[gpui::test]
fn the_sign_in_page_has_the_window_chrome(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let server = start_server(&ports);
    let cx = open_app(cx, &ports, server.address());
    wait_for(cx, "button use a password");
    assert!(is_shown(cx, "window chrome"));
}

#[cfg(target_os = "macos")]
#[gpui::test]
fn the_failure_face_has_the_window_chrome(cx: &mut TestAppContext) {
    let failure = Failure {
        heading: "loaf couldn't start".to_owned(),
        detail: "why".to_owned(),
    };
    cx.update(|cx| {
        init(cx);
        open_window(Err(failure), "loaf.moe".to_owned(), cx);
    });
    let window = cx.update(|cx| cx.windows().first().copied()).unwrap();
    let cx = gpui::VisualTestContext::from_window(window, cx).into_mut();
    wait_for(cx, "button try again");
    assert!(is_shown(cx, "window chrome"));
    assert!(is_shown(cx, "start failure loaf couldn't start: why"));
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
