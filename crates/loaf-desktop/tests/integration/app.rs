//! The window follows the session: a stored session opens signed in, and
//! signing in or out anywhere swaps the page.

use alloc::sync::Arc;

use gpui::TestAppContext;
use loaf_core::session::SessionState;
use loaf_desktop::Bridge;

use crate::support::{Homeserver, Ports, click, open_app, wait_for};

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
    wait_for(cx, "button sign out");
}

#[gpui::test]
fn sign_out_returns_to_sign_in(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let server = start_server(&ports);
    ports.store_session(&server);
    let cx = open_app(cx, &ports, server.address());
    wait_for(cx, "button sign out");
    click(cx, "button sign out");
    wait_for(cx, "button use a username and password");
}

#[gpui::test]
fn the_window_follows_a_session_changed_outside_it(cx: &mut TestAppContext) {
    let ports = Ports::new();
    let server = start_server(&ports);
    let cx = open_app(cx, &ports, server.address());
    wait_for(cx, "button use a username and password");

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
    wait_for(cx, "button use a username and password");
}
